//! Immich client for Tier I picture hacks (`[saver.immich]`).
//!
//! Resolves person and album names via Immich's REST API, searches for matching
//! non-trashed timeline images, and decodes `preview` thumbnails on the deck's
//! background thread. Credentials never appear in errors or logs.

use crate::pictures::{Picture, decode_bytes};
use anyhow::{Context, Result, anyhow, bail};
use layover_core::config::Immich;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::collections::HashSet;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const KEY_CMD_TIMEOUT: Duration = Duration::from_secs(20);
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
const PAGE_SIZE: usize = 1000;
const MAX_PEOPLE_PAGES: usize = 100;
const MAX_SEARCH_PAGES: usize = 200;

/// What `layover doctor` learns from querying Immich.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub count: usize,
    pub missing_people: Vec<String>,
    pub missing_albums: Vec<String>,
}

/// Authenticated Immich connection and the shuffled pool of matching asset IDs
/// for one saver run.
pub(crate) struct Session {
    agent: ureq::Agent,
    base: String,
    key: String,
    pub ids: Vec<String>,
}

struct QueryResult {
    session: Session,
    missing_people: Vec<String>,
    missing_albums: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PeopleResponse {
    #[serde(default)]
    has_next_page: bool,
    #[serde(default)]
    people: Vec<PersonItem>,
}

#[derive(Deserialize)]
struct PersonItem {
    id: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AlbumItem {
    id: String,
    #[serde(default)]
    album_name: String,
}

#[derive(Deserialize)]
struct SearchResponse {
    assets: SearchAssets,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchAssets {
    #[serde(default)]
    items: Vec<AssetItem>,
    #[serde(default)]
    next_cursor: Option<String>,
    #[serde(default)]
    next_page: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssetItem {
    id: String,
    #[serde(default)]
    is_trashed: Option<bool>,
    #[serde(default)]
    is_archived: Option<bool>,
}

enum PostOutcome<T> {
    Ok(T),
    BadRequest,
}

/// Whether `[saver.immich]` currently returns at least one matching picture.
/// Runs a single-item query so the daemon's background probe stays light.
pub fn has_any(cfg: &Immich) -> bool {
    match query(cfg, Some(1)) {
        Ok(res) => !res.session.ids.is_empty(),
        Err(_) => false,
    }
}

/// Inspect `[saver.immich]` for `layover doctor`: matching asset count and any
/// configured person or album names that did not match Immich.
pub fn inspect(cfg: &Immich) -> Result<Report> {
    let res = query(cfg, None)?;
    Ok(Report {
        count: res.session.ids.len(),
        missing_people: res.missing_people,
        missing_albums: res.missing_albums,
    })
}

/// Open an Immich session and collect every matching asset ID.
pub(crate) fn session(cfg: &Immich) -> Result<Session> {
    Ok(query(cfg, None)?.session)
}

/// Download the preview thumbnail for `asset_id` and decode it for the GPU.
pub(crate) fn fetch_picture(session: &Session, asset_id: &str, edge: u32) -> Result<Picture> {
    if asset_id.is_empty() || asset_id.contains(['/', '?', '#', '\\']) {
        bail!("invalid Immich asset ID");
    }
    let url = format!("{}/api/assets/{asset_id}/thumbnail?size=preview", session.base);
    let mut resp = session
        .agent
        .get(&url)
        .header("x-api-key", &session.key)
        .call()
        .map_err(|e| map_http_err(e, &session.key))?;
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(MAX_IMAGE_BYTES)
        .read_to_vec()
        .map_err(|e| anyhow!("{}", redact(&e.to_string(), &session.key)))?;
    decode_bytes(&bytes, edge)
}

fn query(cfg: &Immich, limit: Option<usize>) -> Result<QueryResult> {
    let base = cfg.base_url().context("saver.immich.url is empty")?;
    let key = resolve_key(cfg)?;
    let agent = make_agent(HTTP_TIMEOUT);

    let wanted_people = trim_nonempty(&cfg.people);
    let wanted_albums = trim_nonempty(&cfg.albums);

    let (person_ids, missing_people) = if wanted_people.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        resolve_people(&agent, &base, &key, &wanted_people)?
    };

    let (album_ids, missing_albums) = if wanted_albums.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        resolve_albums(&agent, &base, &key, &wanted_albums)?
    };

    // Guard against typos falling back to the unfiltered photo library.
    let ids = if (!wanted_people.is_empty() && person_ids.is_empty())
        || (!wanted_albums.is_empty() && album_ids.is_empty())
    {
        Vec::new()
    } else {
        search_ids(&agent, &base, &key, cfg, &person_ids, &album_ids, limit)?
    };

    Ok(QueryResult { session: Session { agent, base, key, ids }, missing_people, missing_albums })
}

fn trim_nonempty(items: &[String]) -> Vec<String> {
    items.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

fn expand_prog(raw: &str) -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    match raw.strip_prefix('~') {
        Some("") => home().unwrap_or_else(|| PathBuf::from(raw)),
        Some(rest) if rest.starts_with('/') => {
            home().map_or_else(|| PathBuf::from(raw), |h| h.join(rest.trim_start_matches('/')))
        }
        _ => PathBuf::from(raw),
    }
}

fn resolve_key(cfg: &Immich) -> Result<String> {
    if cfg.key_command.is_empty() {
        let key = cfg.api_key.trim();
        if key.is_empty() {
            bail!("saver.immich needs key_command or api_key");
        }
        return Ok(key.to_string());
    }
    let raw_prog = cfg.key_command[0].trim();
    if raw_prog.is_empty() {
        bail!("saver.immich.key_command starts with an empty program name");
    }
    let prog = expand_prog(raw_prog);
    let mut child = Command::new(&prog)
        .args(&cfg.key_command[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("cannot run saver.immich.key_command `{raw_prog}`"))?;

    let deadline = Instant::now() + KEY_CMD_TIMEOUT;
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("saver.immich.key_command took longer than 20 seconds");
        }
        std::thread::sleep(Duration::from_millis(50));
    };

    let mut out = String::new();
    if let Some(mut o) = child.stdout.take() {
        o.read_to_string(&mut out)?;
    }
    if !status.success() {
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = e.read_to_string(&mut err);
        }
        let first = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
        let first: String = first.chars().take(160).collect();
        let secret = out.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        if first.is_empty() {
            bail!("saver.immich.key_command failed ({status})");
        } else {
            bail!("saver.immich.key_command failed ({status}): {}", redact(&first, secret));
        }
    }
    let key = out
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .ok_or_else(|| anyhow!("saver.immich.key_command printed nothing"))?;
    Ok(key.to_string())
}

fn make_agent(timeout: Duration) -> ureq::Agent {
    let builder = ureq::Agent::config_builder();
    #[cfg(target_os = "macos")]
    let builder = builder.tls_config(
        ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build(),
    );
    builder
        .timeout_global(Some(timeout))
        .user_agent(concat!("layover/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn redact(msg: &str, secret: &str) -> String {
    if secret.is_empty() { msg.to_string() } else { msg.replace(secret, "[REDACTED]") }
}

fn map_http_err(err: ureq::Error, key: &str) -> anyhow::Error {
    match err {
        ureq::Error::StatusCode(code @ (401 | 403)) => {
            anyhow!("Immich rejected the API key (HTTP {code})")
        }
        ureq::Error::StatusCode(code) => anyhow!("Immich answered HTTP {code}"),
        ureq::Error::Timeout(_) => anyhow!("Immich timed out"),
        other => anyhow!("{}", redact(&other.to_string(), key)),
    }
}

fn get_json<T: DeserializeOwned>(agent: &ureq::Agent, url: &str, key: &str) -> Result<T> {
    let mut resp = agent
        .get(url)
        .header("x-api-key", key)
        .header("Accept", "application/json")
        .call()
        .map_err(|e| map_http_err(e, key))?;
    let text = resp
        .body_mut()
        .with_config()
        .limit(MAX_JSON_BYTES)
        .read_to_string()
        .map_err(|e| anyhow!("{}", redact(&e.to_string(), key)))?;
    serde_json::from_str(&text).with_context(|| format!("invalid JSON from {url}"))
}

fn post_json<T: DeserializeOwned>(
    agent: &ureq::Agent,
    url: &str,
    key: &str,
    body: &serde_json::Value,
) -> Result<PostOutcome<T>> {
    let payload = serde_json::to_vec(body)?;
    let mut resp = match agent
        .post(url)
        .header("x-api-key", key)
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .send(&payload)
    {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(400)) => return Ok(PostOutcome::BadRequest),
        Err(e) => return Err(map_http_err(e, key)),
    };
    let text = resp
        .body_mut()
        .with_config()
        .limit(MAX_JSON_BYTES)
        .read_to_string()
        .map_err(|e| anyhow!("{}", redact(&e.to_string(), key)))?;
    let parsed = serde_json::from_str(&text).with_context(|| format!("invalid JSON from {url}"))?;
    Ok(PostOutcome::Ok(parsed))
}

fn resolve_people(
    agent: &ureq::Agent,
    base: &str,
    key: &str,
    wanted: &[String],
) -> Result<(Vec<String>, Vec<String>)> {
    let target_lower: Vec<String> = wanted.iter().map(|w| w.to_lowercase()).collect();
    let mut found_for = vec![false; wanted.len()];
    let mut ids = Vec::new();
    let mut seen = HashSet::new();

    for page in 1..=MAX_PEOPLE_PAGES {
        let url = format!("{base}/api/people?page={page}&size={PAGE_SIZE}");
        let resp: PeopleResponse = get_json(agent, &url, key)?;
        if resp.people.is_empty() {
            break;
        }
        for person in &resp.people {
            let pname = person.name.trim();
            if pname.is_empty() {
                continue;
            }
            let pname_lower = pname.to_lowercase();
            let mut matched = false;
            for (idx, w) in target_lower.iter().enumerate() {
                if pname_lower == *w {
                    found_for[idx] = true;
                    matched = true;
                }
            }
            if matched && seen.insert(person.id.clone()) {
                ids.push(person.id.clone());
            }
        }
        if !resp.has_next_page {
            break;
        }
    }

    let missing =
        wanted.iter().zip(found_for).filter(|(_, ok)| !*ok).map(|(w, _)| w.clone()).collect();
    Ok((ids, missing))
}

fn resolve_albums(
    agent: &ureq::Agent,
    base: &str,
    key: &str,
    wanted: &[String],
) -> Result<(Vec<String>, Vec<String>)> {
    let url = format!("{base}/api/albums");
    let albums: Vec<AlbumItem> = get_json(agent, &url, key)?;
    let target_lower: Vec<String> = wanted.iter().map(|w| w.to_lowercase()).collect();
    let mut found_for = vec![false; wanted.len()];
    let mut ids = Vec::new();
    let mut seen = HashSet::new();

    for album in &albums {
        let aname = album.album_name.trim();
        if aname.is_empty() {
            continue;
        }
        let aname_lower = aname.to_lowercase();
        let mut matched = false;
        for (idx, w) in target_lower.iter().enumerate() {
            if aname_lower == *w {
                found_for[idx] = true;
                matched = true;
            }
        }
        if matched && seen.insert(album.id.clone()) {
            ids.push(album.id.clone());
        }
    }

    let missing =
        wanted.iter().zip(found_for).filter(|(_, ok)| !*ok).map(|(w, _)| w.clone()).collect();
    Ok((ids, missing))
}

fn collect_assets(
    items: &[AssetItem],
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
    cap: usize,
) {
    for item in items {
        if out.len() >= cap {
            break;
        }
        if item.is_trashed == Some(true) || item.is_archived == Some(true) {
            continue;
        }
        if seen.insert(item.id.clone()) {
            out.push(item.id.clone());
        }
    }
}

fn search_ids(
    agent: &ureq::Agent,
    base: &str,
    key: &str,
    cfg: &Immich,
    person_ids: &[String],
    album_ids: &[String],
    limit: Option<usize>,
) -> Result<Vec<String>> {
    let url = format!("{base}/api/search/metadata");
    let cap = limit.unwrap_or(crate::pictures::MAX_FILES).max(1);
    let page_size = limit.map_or(PAGE_SIZE, |n| n.clamp(1, PAGE_SIZE));

    let mut filter = serde_json::Map::new();
    filter.insert("type".into(), serde_json::json!({ "eq": "IMAGE" }));
    filter.insert("visibility".into(), serde_json::json!({ "eq": "timeline" }));
    filter.insert("trashedAt".into(), serde_json::json!({ "eq": null }));
    if !person_ids.is_empty() {
        filter.insert("personIds".into(), serde_json::json!({ "any": person_ids }));
    }
    if !album_ids.is_empty() {
        filter.insert("albumIds".into(), serde_json::json!({ "any": album_ids }));
    }
    if cfg.favorites {
        filter.insert("isFavorite".into(), serde_json::json!({ "eq": true }));
    }
    let filter_val = serde_json::Value::Object(filter);

    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor: Option<String> = None;

    for page_idx in 0..MAX_SEARCH_PAGES {
        let mut body = serde_json::Map::new();
        body.insert("size".into(), serde_json::json!(page_size));
        body.insert("filter".into(), filter_val.clone());
        if let Some(c) = cursor.as_deref() {
            body.insert("cursor".into(), serde_json::json!(c));
        }

        let resp: SearchResponse =
            match post_json(agent, &url, key, &serde_json::Value::Object(body))? {
                PostOutcome::Ok(r) => r,
                PostOutcome::BadRequest if page_idx == 0 => {
                    return search_legacy(agent, &url, key, cfg, person_ids, album_ids, limit);
                }
                PostOutcome::BadRequest => {
                    bail!("Immich rejected search metadata request (HTTP 400)")
                }
            };

        if resp.assets.items.is_empty() {
            break;
        }
        collect_assets(&resp.assets.items, &mut seen, &mut ids, cap);
        if ids.len() >= cap {
            break;
        }
        cursor = resp.assets.next_cursor.filter(|c| !c.is_empty());
        if cursor.is_none() {
            break;
        }
    }

    Ok(ids)
}

/// Fallback for pre-v3.2 Immich servers where `SearchFilter` returns HTTP 400.
/// Queries each `(person, album)` pair individually so `people` and `albums`
/// keep OR semantics within each list while intersecting across filters.
fn search_legacy(
    agent: &ureq::Agent,
    url: &str,
    key: &str,
    cfg: &Immich,
    person_ids: &[String],
    album_ids: &[String],
    limit: Option<usize>,
) -> Result<Vec<String>> {
    let cap = limit.unwrap_or(crate::pictures::MAX_FILES).max(1);
    let page_size = limit.map_or(PAGE_SIZE, |n| n.clamp(1, PAGE_SIZE));

    let people_iter: Vec<Option<&str>> = if person_ids.is_empty() {
        vec![None]
    } else {
        person_ids.iter().map(|s| Some(s.as_str())).collect()
    };
    let album_iter: Vec<Option<&str>> = if album_ids.is_empty() {
        vec![None]
    } else {
        album_ids.iter().map(|s| Some(s.as_str())).collect()
    };

    let mut ids = Vec::new();
    let mut seen = HashSet::new();

    for p_id in &people_iter {
        for a_id in &album_iter {
            let mut page = 1usize;
            for _ in 0..MAX_SEARCH_PAGES {
                let mut body = serde_json::Map::new();
                body.insert("type".into(), serde_json::json!("IMAGE"));
                body.insert("visibility".into(), serde_json::json!("timeline"));
                body.insert("withDeleted".into(), serde_json::json!(false));
                body.insert("page".into(), serde_json::json!(page));
                body.insert("size".into(), serde_json::json!(page_size));
                if let Some(pid) = p_id {
                    body.insert("personIds".into(), serde_json::json!([pid]));
                }
                if let Some(aid) = a_id {
                    body.insert("albumIds".into(), serde_json::json!([aid]));
                }
                if cfg.favorites {
                    body.insert("isFavorite".into(), serde_json::json!(true));
                }

                let resp: SearchResponse =
                    match post_json(agent, url, key, &serde_json::Value::Object(body))? {
                        PostOutcome::Ok(r) => r,
                        PostOutcome::BadRequest => {
                            bail!("Immich rejected search metadata request (HTTP 400)")
                        }
                    };
                if resp.assets.items.is_empty() {
                    break;
                }
                collect_assets(&resp.assets.items, &mut seen, &mut ids, cap);
                if ids.len() >= cap {
                    return Ok(ids);
                }
                let Some(next_str) = resp.assets.next_page.as_deref().filter(|s| !s.is_empty())
                else {
                    break;
                };
                let next_num = next_str.parse::<usize>().unwrap_or(page + 1);
                page = if next_num > page { next_num } else { page + 1 };
            }
        }
    }

    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pictures::Deck;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Clone, Debug)]
    struct RecordedReq {
        method: String,
        target: String,
        api_key: Option<String>,
        body: Option<serde_json::Value>,
    }

    type Handler =
        Arc<dyn Fn(&RecordedReq) -> (u16, &'static str, Vec<u8>) + Send + Sync + 'static>;

    struct MockServer {
        url: String,
        reqs: Arc<std::sync::Mutex<Vec<RecordedReq>>>,
        stop: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl MockServer {
        fn start<F>(handler: F) -> Self
        where
            F: Fn(&RecordedReq) -> (u16, &'static str, Vec<u8>) + Send + Sync + 'static,
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            listener.set_nonblocking(true).unwrap();
            let reqs = Arc::new(std::sync::Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let handler: Handler = Arc::new(handler);

            let reqs_bg = reqs.clone();
            let stop_bg = stop.clone();
            let handle = std::thread::spawn(move || {
                while !stop_bg.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let mut reader = BufReader::new(stream.try_clone().unwrap());
                            let mut start_line = String::new();
                            if reader.read_line(&mut start_line).unwrap_or(0) == 0 {
                                continue;
                            }
                            let mut parts = start_line.split_whitespace();
                            let method = parts.next().unwrap_or("").to_string();
                            let target = parts.next().unwrap_or("").to_string();

                            let mut len = 0usize;
                            let mut api_key = None;
                            loop {
                                let mut line = String::new();
                                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                                    break;
                                }
                                let trimmed = line.trim_end_matches(['\r', '\n']);
                                if trimmed.is_empty() {
                                    break;
                                }
                                if let Some((k, v)) = trimmed.split_once(':') {
                                    if k.eq_ignore_ascii_case("content-length") {
                                        len = v.trim().parse().unwrap_or(0);
                                    } else if k.eq_ignore_ascii_case("x-api-key") {
                                        api_key = Some(v.trim().to_string());
                                    }
                                }
                            }
                            let body = if len > 0 {
                                let mut buf = vec![0u8; len];
                                let _ = reader.read_exact(&mut buf);
                                serde_json::from_slice(&buf).ok()
                            } else {
                                None
                            };
                            let req = RecordedReq { method, target, api_key, body };
                            reqs_bg.lock().unwrap().push(req.clone());
                            let (status, ctype, data) = handler(&req);
                            let reason = match status {
                                200 => "OK",
                                400 => "Bad Request",
                                401 => "Unauthorized",
                                503 => "Service Unavailable",
                                _ => "Status",
                            };
                            let head = format!(
                                "HTTP/1.1 {status} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                data.len()
                            );
                            let _ = stream.write_all(head.as_bytes());
                            let _ = stream.write_all(&data);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self { url: format!("http://{addr}"), reqs, stop, handle: Some(handle) }
        }
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([(x * 255 / w) as u8, (y * 255 / h) as u8, 120, 255])
        });
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    fn cfg_for(url: &str) -> Immich {
        Immich {
            url: url.into(),
            key_command: vec![],
            api_key: "secret-test-key".into(),
            people: vec![],
            albums: vec![],
            favorites: false,
        }
    }

    #[test]
    fn people_and_albums_resolve_case_insensitively_across_pages() {
        let srv = MockServer::start(|req| {
            match req.target.as_str() {
            "/api/people?page=1&size=1000" => (
                200,
                "application/json",
                br#"{"hasNextPage":true,"people":[{"id":"p1","name":"  "},{"id":"p2","name":"Alice"}]}"#.to_vec(),
            ),
            "/api/people?page=2&size=1000" => (
                200,
                "application/json",
                br#"{"hasNextPage":false,"people":[{"id":"p3","name":"Bob"}]}"#.to_vec(),
            ),
            "/api/albums" => (
                200,
                "application/json",
                br#"[{"id":"a1","albumName":"Summer Trip"},{"id":"a2","albumName":"Other"}]"#.to_vec(),
            ),
            "/api/search/metadata" => (
                200,
                "application/json",
                br#"{"assets":{"items":[{"id":"img1"}],"nextCursor":null,"nextPage":null}}"#.to_vec(),
            ),
            _ => (404, "text/plain", b"not found".to_vec()),
        }
        });

        let mut cfg = cfg_for(&srv.url);
        cfg.people = vec!["alice".into(), "BOB".into(), "Nobody".into()];
        cfg.albums = vec!["summer trip".into(), "Missing Album".into()];
        let report = inspect(&cfg).unwrap();
        assert_eq!(report.count, 1);
        assert_eq!(report.missing_people, ["Nobody"]);
        assert_eq!(report.missing_albums, ["Missing Album"]);

        let reqs = srv.reqs.lock().unwrap();
        assert!(reqs.iter().all(|r| r.api_key.as_deref() == Some("secret-test-key")));
        let search = reqs.iter().find(|r| r.target == "/api/search/metadata").unwrap();
        assert_eq!(search.method, "POST");
        assert!(
            reqs.iter().filter(|r| r.target != "/api/search/metadata").all(|r| r.method == "GET")
        );
        let filter = &search.body.as_ref().unwrap()["filter"];
        assert_eq!(filter["personIds"]["any"], serde_json::json!(["p2", "p3"]));
        assert_eq!(filter["albumIds"]["any"], serde_json::json!(["a1"]));
    }

    #[test]
    fn unmatched_filter_returns_zero_instead_of_unfiltered_library() {
        let srv = MockServer::start(|req| match req.target.as_str() {
            "/api/people?page=1&size=1000" => (
                200,
                "application/json",
                br#"{"hasNextPage":false,"people":[{"id":"p1","name":"Alice"}]}"#.to_vec(),
            ),
            "/api/search/metadata" => panic!("must not query unfiltered library"),
            _ => (404, "text/plain", vec![]),
        });

        let mut cfg = cfg_for(&srv.url);
        cfg.people = vec!["Typo".into()];
        let report = inspect(&cfg).unwrap();
        assert_eq!(report.count, 0);
        assert_eq!(report.missing_people, ["Typo"]);
        assert!(!has_any(&cfg));
    }

    #[test]
    fn v3_search_filter_uses_any_and_cursor_pagination() {
        let srv = MockServer::start(|req| match req.target.as_str() {
            "/api/people?page=1&size=1000" => (
                200,
                "application/json",
                br#"{"hasNextPage":false,"people":[{"id":"p1","name":"Alice"}]}"#.to_vec(),
            ),
            "/api/search/metadata" => {
                let b = req.body.as_ref().unwrap();
                assert_eq!(b["filter"]["type"], serde_json::json!({ "eq": "IMAGE" }));
                assert_eq!(b["filter"]["visibility"], serde_json::json!({ "eq": "timeline" }));
                assert_eq!(b["filter"]["trashedAt"], serde_json::json!({ "eq": null }));
                assert_eq!(b["filter"]["isFavorite"], serde_json::json!({ "eq": true }));
                assert_eq!(b["filter"]["personIds"], serde_json::json!({ "any": ["p1"] }));
                if b.get("cursor").is_none() {
                    (
                        200,
                        "application/json",
                        br#"{"assets":{"items":[{"id":"1"},{"id":"2","isTrashed":true},{"id":"3","isArchived":true}],"nextCursor":"c2"}}"#.to_vec(),
                    )
                } else {
                    assert_eq!(b["cursor"], serde_json::json!("c2"));
                    (
                        200,
                        "application/json",
                        br#"{"assets":{"items":[{"id":"1"},{"id":"4"}],"nextCursor":null}}"#
                            .to_vec(),
                    )
                }
            }
            _ => (404, "text/plain", vec![]),
        });

        let mut cfg = cfg_for(&srv.url);
        cfg.people = vec!["Alice".into()];
        cfg.favorites = true;
        let sess = session(&cfg).unwrap();
        assert_eq!(sess.ids, ["1", "4"]);
    }

    #[test]
    fn pre_v3_fallback_unions_people_with_legacy_pages() {
        let srv = MockServer::start(|req| {
            match req.target.as_str() {
            "/api/people?page=1&size=1000" => (
                200,
                "application/json",
                br#"{"hasNextPage":false,"people":[{"id":"p1","name":"Alice"},{"id":"p2","name":"Bob"}]}"#.to_vec(),
            ),
            "/api/search/metadata" => {
                let b = req.body.as_ref().unwrap();
                if b.get("filter").is_some() {
                    return (400, "application/json", br#"{"message":"bad filter"}"#.to_vec());
                }
                assert_eq!(b["type"], "IMAGE");
                assert_eq!(b["visibility"], "timeline");
                assert_eq!(b["withDeleted"], false);
                let pid = b["personIds"][0].as_str().unwrap();
                let page = b["page"].as_u64().unwrap();
                match (pid, page) {
                    ("p1", 1) => (
                        200,
                        "application/json",
                        br#"{"assets":{"items":[{"id":"a1"}],"nextPage":"2"}}"#.to_vec(),
                    ),
                    ("p1", 2) => (
                        200,
                        "application/json",
                        br#"{"assets":{"items":[{"id":"shared"}],"nextPage":null}}"#.to_vec(),
                    ),
                    ("p2", 1) => (
                        200,
                        "application/json",
                        br#"{"assets":{"items":[{"id":"shared"},{"id":"b1"}],"nextPage":null}}"#.to_vec(),
                    ),
                    _ => (200, "application/json", br#"{"assets":{"items":[],"nextPage":null}}"#.to_vec()),
                }
            }
            _ => (404, "text/plain", vec![]),
        }
        });

        let mut cfg = cfg_for(&srv.url);
        cfg.people = vec!["Alice".into(), "Bob".into()];
        let sess = session(&cfg).unwrap();
        assert_eq!(sess.ids, ["a1", "shared", "b1"]);
    }

    #[test]
    fn has_any_requests_single_item() {
        let srv = MockServer::start(|req| match req.target.as_str() {
            "/api/search/metadata" => {
                assert_eq!(req.body.as_ref().unwrap()["size"], 1);
                (
                    200,
                    "application/json",
                    br#"{"assets":{"items":[{"id":"only"}],"nextCursor":"more"}}"#.to_vec(),
                )
            }
            _ => (404, "text/plain", vec![]),
        });
        assert!(has_any(&cfg_for(&srv.url)));

        let empty_srv = MockServer::start(|_| {
            (200, "application/json", br#"{"assets":{"items":[],"nextCursor":null}}"#.to_vec())
        });
        assert!(!has_any(&cfg_for(&empty_srv.url)));
    }

    #[test]
    fn fetch_and_deck_decode_previews_and_recover_after_outage() {
        let down = Arc::new(AtomicBool::new(true));
        let down_srv = down.clone();
        let wide = png_bytes(24, 8);
        let srv = MockServer::start(move |req| {
            if down_srv.load(Ordering::Relaxed) {
                return (503, "text/plain", b"starting up".to_vec());
            }
            match req.target.as_str() {
                "/api/search/metadata" => (
                    200,
                    "application/json",
                    br#"{"assets":{"items":[{"id":"asset-wide"}],"nextCursor":null}}"#.to_vec(),
                ),
                "/api/assets/asset-wide/thumbnail?size=preview" => (200, "image/png", wide.clone()),
                _ => (404, "text/plain", vec![]),
            }
        });

        let mut deck = Deck::immich(cfg_for(&srv.url), 0.5);
        let wait_end = Instant::now() + Duration::from_millis(250);
        while Instant::now() < wait_end {
            assert!(deck.take(16).is_none());
            std::thread::sleep(Duration::from_millis(10));
        }

        down.store(false, Ordering::Relaxed);
        let recover_end = Instant::now() + Duration::from_secs(10);
        let mut got = None;
        while Instant::now() < recover_end {
            if let Some(pic) = deck.take(16) {
                got = Some(pic);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let pic = got.expect("deck recovers after outage");
        assert_eq!(pic.edge, 16);
        assert!((pic.aspect - 3.0).abs() < 0.01);
        assert_eq!(deck.count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn key_command_reads_stdout_and_errors_on_failure() {
        let ok = Immich {
            url: "http://127.0.0.1:30041".into(),
            key_command: vec!["sh".into(), "-c".into(), "printf '\\n  top-secret-key  \\n'".into()],
            ..Default::default()
        };
        assert_eq!(resolve_key(&ok).unwrap(), "top-secret-key");

        let bad_exit = Immich {
            url: "http://127.0.0.1:30041".into(),
            key_command: vec!["sh".into(), "-c".into(), "echo boom >&2; exit 2".into()],
            ..Default::default()
        };
        let err = resolve_key(&bad_exit).unwrap_err().to_string();
        assert!(err.contains("boom"), "{err}");

        let empty = Immich {
            url: "http://127.0.0.1:30041".into(),
            key_command: vec!["true".into()],
            ..Default::default()
        };
        assert!(resolve_key(&empty).unwrap_err().to_string().contains("printed nothing"));
    }
}

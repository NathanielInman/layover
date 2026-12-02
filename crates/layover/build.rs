//! Puts the commit in the version, so a daemon, a saver and a drawer from
//! different builds can be told apart. Without git it is left out.

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

fn main() {
    let build = git(&["rev-parse", "--short=9", "HEAD"]).map(|h| format!(" ({h})"));
    println!("cargo:rustc-env=LAYOVER_BUILD={}", build.unwrap_or_default());
    println!("cargo:rerun-if-changed=build.rs");
    for name in ["HEAD", "logs/HEAD"] {
        if let Some(path) = git(&["rev-parse", "--path-format=absolute", "--git-path", name])
            && std::path::Path::new(&path).exists()
        {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}

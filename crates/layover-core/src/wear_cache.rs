//! The wear test's last results, `$LAYOVER_STATE_DIR/wear.json`. `layover
//! wear` writes it; the drawer's Hacks tab reads it.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WearCache {
    /// Unix seconds of the last run; each row has its own.
    pub measured_at: u64,
    /// Simulated minutes per hack of the last run; each row has its own.
    pub minutes: u32,
    pub hacks: Vec<WearRow>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WearRow {
    pub id: String,
    /// What it measured (`layover_hacks::wear::key`): the hack's shader, the
    /// renderer, the test and the care values. Empty in a file from before
    /// rows had one, which matches nothing, so the row counts as stale.
    #[serde(default)]
    pub key: String,
    /// Simulated minutes.
    #[serde(default)]
    pub minutes: u32,
    /// Unix seconds.
    #[serde(default)]
    pub measured_at: u64,
    pub average: f32,
    pub max_dwell_secs: u32,
    pub hot_spot: f32,
    pub share: [f32; 3],
    pub peak: f32,
    /// Every budget it broke against the config of the run, as sentences.
    pub failures: Vec<String>,
}

impl WearCache {
    pub fn load(path: &Path) -> Option<WearCache> {
        serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
    }

    /// Write atomically: a drawer reading mid-write sees the old file.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
    }

    /// Put in a hack's latest row and leave every other hack's alone.
    pub fn set(&mut self, row: WearRow) {
        self.measured_at = row.measured_at;
        self.minutes = row.minutes;
        match self.hacks.iter_mut().find(|r| r.id == row.id) {
            Some(r) => *r = row,
            None => self.hacks.push(row),
        }
    }

    pub fn row(&self, id: &str) -> Option<&WearRow> {
        self.hacks.iter().find(|r| r.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_a_file() {
        let dir = std::env::temp_dir().join(format!("layover-wear-{}", std::process::id()));
        let path = dir.join("wear.json");
        let c = WearCache {
            measured_at: 7,
            minutes: 60,
            hacks: vec![WearRow {
                id: "starfield".into(),
                max_dwell_secs: 2,
                ..Default::default()
            }],
        };
        c.save(&path).unwrap();
        assert_eq!(WearCache::load(&path).unwrap(), c);
        assert_eq!(WearCache::load(&path).unwrap().row("starfield").unwrap().max_dwell_secs, 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_from_before_rows_had_keys_still_loads_and_is_stale() {
        let old = r#"{"measured_at": 7, "minutes": 60, "hacks": [{"id": "starfield",
            "average": 0.1, "max_dwell_secs": 2, "hot_spot": 0.1,
            "share": [0.3, 0.3, 0.4], "peak": 0.5, "failures": []}]}"#;
        let c: WearCache = serde_json::from_str(old).unwrap();
        assert_eq!((c.measured_at, c.minutes), (7, 60));
        let row = c.row("starfield").unwrap();
        assert_eq!((row.key.as_str(), row.minutes, row.measured_at), ("", 0, 0));
    }

    #[test]
    fn a_new_row_leaves_the_others_as_they_were() {
        let row = |id: &str, minutes, at| WearRow {
            id: id.into(),
            minutes,
            measured_at: at,
            ..Default::default()
        };
        let mut c = WearCache::default();
        c.set(row("starfield", 60, 7));
        c.set(row("night-mail", 60, 8));
        c.set(row("night-mail", 1, 9));
        assert_eq!(c.hacks, [row("starfield", 60, 7), row("night-mail", 1, 9)]);
        assert_eq!((c.minutes, c.measured_at), (1, 9));
    }
}

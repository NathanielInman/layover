//! The daemon's socket: one JSON object per line each way.

use crate::config::Weight;
use crate::lamp::Lamp;
use bar_anchor::Anchor;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
pub enum Request {
    Status,
    /// Which build the daemon is.
    Version,
    /// Keep the connection open and send a lamp on every change.
    Watch,
    Hold {
        secs: u64,
    },
    Release,
    Now,
    Stop,
    /// Open the drawer from `anchor`, or close it when it is open.
    Toggle {
        #[serde(default)]
        anchor: Option<Anchor>,
    },
    /// Open the drawer from `anchor`.
    Show {
        #[serde(default)]
        anchor: Option<Anchor>,
    },
    /// Open the quick menu (the lamp's right click) from `anchor`, or close
    /// it when it is open.
    Menu {
        #[serde(default)]
        anchor: Option<Anchor>,
    },
    /// The drawer subscribes: snapshots and open/close events, one per line.
    Board,
    /// The saver subscribes: the Departure Board's rows and cheap mode, as a
    /// `feeds::LineUpdate` per line, now and on every change.
    Line,
    /// Set how often a hack comes up; the daemon writes `[saver]` in
    /// layover.toml, keeping its comments.
    Rotation {
        hack: String,
        weight: Weight,
    },
    /// Lengthen (or, negative, shorten) your hold by this many seconds; a
    /// hold that reaches zero is released. Starts one when none runs.
    Extend {
        secs: i64,
    },
    /// Audition is running: hold the line until this connection closes.
    Audition,
    /// Start the next run with this hack, or with no hack skip the one
    /// that would come next.
    Next {
        #[serde(default)]
        hack: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Reply {
    Lamp(Lamp),
    Error { error: String },
    Version { version: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_read_as_the_spec_writes_them() {
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"status"}"#).unwrap(),
            Request::Status
        );
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"hold","secs":3600}"#).unwrap(),
            Request::Hold { secs: 3600 }
        );
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"version"}"#).unwrap(),
            Request::Version
        );
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"explode"}"#).is_err());
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"toggle"}"#).unwrap(),
            Request::Toggle { anchor: None }
        );
        assert_eq!(serde_json::from_str::<Request>(r#"{"cmd":"board"}"#).unwrap(), Request::Board);
        assert_eq!(
            serde_json::from_str::<Request>(
                r#"{"cmd":"rotation","hack":"starfield","weight":"often"}"#
            )
            .unwrap(),
            Request::Rotation { hack: "starfield".into(), weight: Weight::Often }
        );
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"extend","secs":-900}"#).unwrap(),
            Request::Extend { secs: -900 }
        );
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"next"}"#).unwrap(),
            Request::Next { hack: None }
        );
    }

    #[test]
    fn replies_round_trip() {
        let lamp = Reply::Lamp(Lamp::new("armed", "Saver after 15m".into()));
        assert!(matches!(&lamp, Reply::Lamp(l) if l.text == crate::lamp::MOON));
        assert!(Lamp::off().text.is_empty(), "waybar hides the lamp while the daemon is off");
        let line = serde_json::to_string(&lamp).unwrap();
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), lamp);
        let v = Reply::Version { version: "0.1.0".into() };
        let line = serde_json::to_string(&v).unwrap();
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), v);
        let err = Reply::Error { error: "no".into() };
        let line = serde_json::to_string(&err).unwrap();
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), err);
    }
}

//! `WallTime` from configuration text, with the `serde` feature.

use serde::Deserialize;
use worldports::WallTime;

#[derive(Deserialize)]
struct Session {
    close: WallTime,
}

#[test]
fn a_wall_time_deserialises_from_rfc3339_text() {
    let s: Session = serde_json::from_str(r#"{ "close": "2026-12-09T21:00:00Z" }"#).expect("valid");
    assert_eq!(s.close.to_string(), "2026-12-09T21:00:00.000000000Z");
    let e = serde_json::from_str::<Session>(r#"{ "close": "16:00 ET" }"#).map(|_| ()).unwrap_err();
    assert!(e.to_string().starts_with("not an RFC 3339 time"), "{e}");
    let e = serde_json::from_str::<Session>(r#"{ "close": 1796806800 }"#).map(|_| ()).unwrap_err();
    assert!(e.to_string().contains("expected an RFC 3339 time such as `2026-12-09T21:00:00Z`"), "{e}");
}

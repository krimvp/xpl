//! `attention.rs` holds one type. This test holds its JSON shape, which the viewer reads: its keys, with
//! `null` written where the viewer's `WatchAttention` says `| null`.

use serde_json::json;
use xpl_core::{WatchAttention, WatchAttentionStatus, WatchState};

#[test]
fn watch_attention_reads_and_writes_the_json_of_the_typescript_interface() {
    let value = json!({
        "enabled": true,
        "instanceId": "i-1",
        "watch": { "state": "current", "stale": false, "generation": 3, "index": null, "error": null },
        "guides": [
            {
                "name": "overview",
                "path": null,
                "title": "Overview",
                "counts": { "moved": 1, "drifted": 0, "missing": 2 },
                "elements": [{ "id": "grp:a", "file": "src/a.ts", "status": "drifted" }],
                "errors": [],
                "resolveCommand": "xpl resolve overview",
                "revisionCommand": "xpl revision overview",
            },
        ],
    });
    let attention: WatchAttention = serde_json::from_value(value.clone()).expect("attention");
    assert_eq!(
        attention.watch.as_ref().map(|w| w.state),
        Some(WatchState::Current)
    );
    assert_eq!(
        attention.guides[0].elements[0].status,
        WatchAttentionStatus::Drifted
    );
    assert_eq!(
        serde_json::to_string(&attention).expect("JSON"),
        serde_json::to_string(&value).expect("JSON")
    );
    let none = json!({ "enabled": false, "instanceId": "i-2", "watch": null, "guides": [] });
    let off: WatchAttention = serde_json::from_value(none.clone()).expect("attention");
    assert_eq!(serde_json::to_value(&off).expect("JSON"), none);
}

//! The expected `tools/list` surface: the TypeScript capture plus the two optional `detail`
//! properties this build deliberately adds. The literals below are written out here rather than read
//! from `sangkar_tools`, so a change to a manifest shows up as a failing comparison and not as a
//! silently moved oracle. The capture file itself is never edited.

use serde_json::{Value, json};

const STATUS_DETAIL: &str = "Set to diagnostics for the language census, the config source, the graph path and size, per-path SHA-256, the unresolved bucket breakdown, the test census and health. Absent returns the compact answer.";
const SEARCH_DETAIL: &str = "Set to ranking to include each hit's raw bm25 score and in/out degree. Absent returns the compact answer without them.";

/// The recorded entries in their recorded order, with `detail` appended as the last property of
/// `status` and `search` only. Every other byte is the capture's.
pub fn with_detail_additions(recorded: &[Value]) -> Vec<Value> {
    recorded
        .iter()
        .map(|entry| {
            let (value, description) = match entry["name"].as_str() {
                Some("status") => ("diagnostics", STATUS_DETAIL),
                Some("search") => ("ranking", SEARCH_DETAIL),
                _ => return entry.clone(),
            };
            let mut entry = entry.clone();
            let properties = entry["inputSchema"]["properties"]
                .as_object_mut()
                .expect("a recorded tool has object properties");
            assert!(
                !properties.contains_key("detail"),
                "the capture already carries detail; the overlay would hide drift"
            );
            properties.insert(
                "detail".to_owned(),
                json!({"type": "string", "enum": [value], "description": description}),
            );
            entry
        })
        .collect()
}

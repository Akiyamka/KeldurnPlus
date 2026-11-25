//! The account's turned-in quests, from the `/api/play` admission's `quest_history`, for the
//! game's `KeldurnGetCompletedQuestIds` (`benilla-ui`'s `keldurn_quest`).
//!
//! The server sends one entry per character of the account:
//! `[{"name": "Fusionfox", "completed_quests": [5, 12, ...]}]`. The game reads it from the
//! environment as `Name=5,12,...;Other=...`.

use serde_json::Value;

/// The environment variable the game reads the history from.
pub const ENV: &str = "KELDURN_QUEST_HISTORY";

/// `quest_history` as [`ENV`]'s text. An entry without a usable name or a list of ids is skipped,
/// and so is an id that is not a whole number in `u32`; anything that is not a list encodes as
/// "", no history.
pub fn encode(history: &Value) -> String {
    let Some(entries) = history.as_array() else {
        return String::new();
    };
    let mut out = Vec::new();
    for entry in entries {
        let Some(name) = entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        if name.is_empty() || name.contains([';', '=', ',']) {
            continue;
        }
        let Some(ids) = entry.get("completed_quests").and_then(Value::as_array) else {
            continue;
        };
        let ids: Vec<String> = ids
            .iter()
            .filter_map(Value::as_u64)
            .filter_map(|id| u32::try_from(id).ok())
            .map(|id| id.to_string())
            .collect();
        out.push(format!("{name}={}", ids.join(",")));
    }
    out.join(";")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::encode;

    #[test]
    fn the_server_shape_encodes_per_character() {
        let history = json!([
            {"name": "Fusionfox", "completed_quests": [5, 12, 1701]},
            {"name": "Other", "completed_quests": []},
        ]);
        assert_eq!(encode(&history), "Fusionfox=5,12,1701;Other=");
    }

    #[test]
    fn malformed_entries_and_ids_are_skipped() {
        let history = json!([
            {"name": "A;B", "completed_quests": [1]},
            {"completed_quests": [2]},
            {"name": "NoList"},
            {"name": "Mixed", "completed_quests": [3, -1, "4", 5.5, 4294967296_u64, 6]},
        ]);
        assert_eq!(encode(&history), "Mixed=3,6");
        assert_eq!(encode(&json!(null)), "");
        assert_eq!(encode(&json!({})), "");
    }
}

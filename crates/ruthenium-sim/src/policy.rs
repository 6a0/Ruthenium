//! What a server says of Ruthenium's modules, on the `ruthenium:policy` channel.
//!
//! The client registers the channel (`minecraft:register`) as each configuration phase
//! ends and again at each login to a level, so that a Bukkit, Paper or proxy plugin may
//! send on it. A
//! message's payload is a JSON object in UTF-8, the whole payload:
//!
//! ```json
//! {"version": 1, "disable": ["zoom", "overlays"], "allow": []}
//! ```
//!
//! `disable` names modules by their ids, or `"*"` for every one a server may turn off;
//! `allow` names modules that stay off until a server allows them. Both may be left out.
//! Each message replaces the one before; the policy starts empty with every connection
//! and again when the server sends the client back to the configuration phase. Only
//! modules that are a server's to decide can be turned off: what only shows the player
//! what the game shows already stays. The public description is
//! `docs/server-policy.md`.

/// The channel's name.
pub const CHANNEL: &str = "ruthenium:policy";

/// The largest payload read; a larger one is ignored.
pub const MAX_BYTES: usize = 32 * 1024;
/// The most ids a list may hold, and the longest id.
const MAX_IDS: usize = 256;
const MAX_ID: usize = 64;

/// The modules a server has turned off or allowed, by id.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServerPolicy {
    /// Turned off.
    pub disabled: Vec<String>,
    /// Every module a server may turn off is off (`"*"` in `disable`).
    pub disable_all: bool,
    /// Allowed, of those that stay off until a server allows them.
    pub allowed: Vec<String>,
}

impl ServerPolicy {
    /// A policy that turns off these modules.
    pub fn disabling(ids: &[&str]) -> ServerPolicy {
        ServerPolicy {
            disabled: ids.iter().map(|&id| id.to_owned()).collect(),
            ..ServerPolicy::default()
        }
    }

    /// Whether the server has not turned off the module `id`.
    pub fn allows(&self, id: &str) -> bool {
        !self.disable_all && !self.disabled.iter().any(|d| d == id)
    }

    /// Whether the server allows the module `id`, one that is off until a server does.
    pub fn opts_in(&self, id: &str) -> bool {
        self.allowed.iter().any(|a| a == id)
    }

    /// Reads a message's payload. A field this client does not know is passed over, so
    /// a newer version's message is read for what it shares with version 1.
    pub fn read(payload: &[u8]) -> Result<ServerPolicy, String> {
        if payload.len() > MAX_BYTES {
            return Err(format!("{} bytes, more than {MAX_BYTES}", payload.len()));
        }
        let value: serde_json::Value =
            serde_json::from_slice(payload).map_err(|e| format!("not JSON: {e}"))?;
        let object = value.as_object().ok_or("not a JSON object")?;
        match object.get("version").and_then(serde_json::Value::as_u64) {
            Some(v) if v >= 1 => {}
            _ => return Err("no \"version\" of 1 or more".into()),
        }
        let list = |key: &str| -> Result<Vec<String>, String> {
            let Some(v) = object.get(key) else {
                return Ok(Vec::new());
            };
            let items = v
                .as_array()
                .ok_or_else(|| format!("\"{key}\" is not a list"))?;
            if items.len() > MAX_IDS {
                return Err(format!("\"{key}\" has more than {MAX_IDS} ids"));
            }
            items
                .iter()
                .map(|item| match item.as_str() {
                    Some(id) if !id.is_empty() && id.len() <= MAX_ID => Ok(id.to_owned()),
                    _ => Err(format!(
                        "\"{key}\" holds something that is not an id of 1 to {MAX_ID} characters"
                    )),
                })
                .collect()
        };
        let mut disabled = list("disable")?;
        let disable_all = disabled.iter().any(|d| d == "*");
        disabled.retain(|d| d != "*");
        Ok(ServerPolicy {
            disabled,
            disable_all,
            allowed: list("allow")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_turns_modules_off_and_allows_others() {
        let p = ServerPolicy::read(br#"{"version":1,"disable":["zoom","overlays"],"allow":["x"]}"#)
            .unwrap();
        assert!(!p.allows("zoom"));
        assert!(!p.allows("overlays"));
        assert!(p.allows("fps"));
        assert!(p.opts_in("x"));
        assert!(!p.opts_in("zoom"));
        assert!(!p.disable_all);
    }

    #[test]
    fn a_star_turns_off_everything_a_server_may() {
        let p = ServerPolicy::read(br#"{"version":1,"disable":["*"]}"#).unwrap();
        assert!(p.disable_all);
        assert!(!p.allows("zoom"));
        assert!(p.disabled.is_empty());
    }

    #[test]
    fn lists_may_be_left_out_and_unknown_fields_are_passed_over() {
        let p = ServerPolicy::read(br#"{"version":2,"later":{"a":1}}"#).unwrap();
        assert_eq!(p, ServerPolicy::default());
        assert!(p.allows("zoom"));
    }

    #[test]
    fn what_is_not_a_policy_is_refused() {
        for bad in [
            &b"not json"[..],
            br#"[1,2]"#,
            br#"{"disable":["zoom"]}"#,
            br#"{"version":0,"disable":["zoom"]}"#,
            br#"{"version":"1"}"#,
            br#"{"version":1,"disable":"zoom"}"#,
            br#"{"version":1,"disable":[1]}"#,
            br#"{"version":1,"disable":[""]}"#,
            br#"{"version":1,"allow":[null]}"#,
        ] {
            assert!(
                ServerPolicy::read(bad).is_err(),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
        let long = format!(
            r#"{{"version":1,"disable":["{}"]}}"#,
            "a".repeat(MAX_ID + 1)
        );
        assert!(ServerPolicy::read(long.as_bytes()).is_err());
        let many = format!(
            r#"{{"version":1,"disable":[{}]}}"#,
            vec![r#""a""#; MAX_IDS + 1].join(",")
        );
        assert!(ServerPolicy::read(many.as_bytes()).is_err());
        let mut huge = br#"{"version":1,"pad":""#.to_vec();
        huge.resize(MAX_BYTES + 1, b' ');
        assert!(ServerPolicy::read(&huge).unwrap_err().contains("more than"));
    }
}

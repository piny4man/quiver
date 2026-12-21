//! The sync group: proving membership to a device that has not heard of this
//! one yet, and checking member lists that other devices send.
//!
//! A device that pairs with one member learns every other member from it. The
//! others learn of the new device only when they next sync with a member that
//! knows it. Until then the new device gets in by a [`Knock`]: a keyed hash of
//! both endpoint ids under the group key, which only members hold.

use std::str::FromStr;

use iroh::EndpointId;
use quiver_core::{GroupKey, Member};
use serde::{Deserialize, Serialize};
use url::Url;

/// Keeps a knock from being reused as any other keyed hash of the group key.
const KNOCK_CONTEXT: &[u8] = b"quiver/group/knock/1";

/// What the dialing device sends first on a sync connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Knock {
    /// Proves the dialer holds the group key, see [`proof`].
    pub(crate) proof: [u8; 32],
    /// The dialer's name and relay, for a device that does not list it yet.
    pub(crate) name: String,
    pub(crate) relay: Option<String>,
}

/// The proof that `from` holds `key` when it dials `to`.
pub(crate) fn proof(key: &GroupKey, from: &EndpointId, to: &EndpointId) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_keyed(&key.key);
    hasher.update(KNOCK_CONTEXT);
    hasher.update(&key.epoch.to_be_bytes());
    hasher.update(from.as_bytes());
    hasher.update(to.as_bytes());
    *hasher.finalize().as_bytes()
}

/// Whether `knock` proves `from` holds `key`. Compares in constant time.
pub(crate) fn verify(key: &GroupKey, from: &EndpointId, to: &EndpointId, knock: &Knock) -> bool {
    blake3::Hash::from(proof(key, from, to)) == blake3::Hash::from(knock.proof)
}

/// The longest device name kept, in characters.
const MAX_NAME: usize = 64;

/// A name another device sent, trimmed and capped; `None` when empty.
pub(crate) fn clean_name(name: &str) -> Option<String> {
    let name: String = name.trim().chars().take(MAX_NAME).collect();
    (!name.is_empty()).then_some(name)
}

/// A relay another device sent, if it is one this device would use.
pub(crate) fn clean_relay(relay: Option<Url>) -> Option<Url> {
    relay.filter(|url| matches!(url.scheme(), "http" | "https"))
}

/// The records of a member list another device sent that make sense: an
/// endpoint id, a name and relay fit to keep. The rest are dropped.
pub(crate) fn clean_members(values: Vec<serde_json::Value>) -> Vec<Member> {
    values
        .into_iter()
        .filter_map(|value| serde_json::from_value::<Member>(value).ok())
        .filter(|member| EndpointId::from_str(&member.endpoint_id).is_ok() && member.version > 0)
        .map(|member| Member {
            name: member.name.as_deref().and_then(clean_name),
            relay: clean_relay(member.relay),
            ..member
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use iroh::SecretKey;
    use serde_json::json;

    use super::*;

    fn knock(proof: [u8; 32]) -> Knock {
        Knock {
            proof,
            name: "A".into(),
            relay: None,
        }
    }

    #[test]
    fn a_knock_proves_the_key_for_one_pair_of_devices_only() {
        let key = GroupKey::generate(1);
        let (a, b, c) = (
            SecretKey::generate().public(),
            SecretKey::generate().public(),
            SecretKey::generate().public(),
        );
        let from_a = knock(proof(&key, &a, &b));

        assert!(verify(&key, &a, &b, &from_a));
        assert!(!verify(&key, &c, &b, &from_a), "another dialer");
        assert!(!verify(&key, &a, &c, &from_a), "another device dialed");
        assert!(!verify(&key, &b, &a, &from_a), "the other way round");
        assert!(
            !verify(&GroupKey::generate(1), &a, &b, &from_a),
            "another key"
        );
        let next = GroupKey {
            epoch: 2,
            ..key.clone()
        };
        assert!(!verify(&next, &a, &b, &from_a), "another epoch");
    }

    #[test]
    fn members_that_make_no_sense_are_dropped() {
        let id = SecretKey::generate().public().to_string();
        let long = "x".repeat(100);
        let values = vec![
            json!({"endpoint_id": id, "name": format!("  {long} "), "relay": "ftp://relay.example.com/", "version": 2, "removed": false}),
            json!({"endpoint_id": "not an id", "name": null, "relay": null, "version": 1, "removed": false}),
            json!({"endpoint_id": id, "name": null, "relay": null, "version": 0, "removed": true}),
            json!({"endpoint_id": id}),
            json!("nonsense"),
        ];

        let members = clean_members(values);

        assert_eq!(
            members,
            [Member {
                endpoint_id: id,
                name: Some("x".repeat(MAX_NAME)),
                relay: None,
                version: 2,
                removed: false,
            }]
        );
    }
}

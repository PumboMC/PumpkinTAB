//! PumboPerms: who a player is, and what their rank gives them.
//!
//! PumboPerms is the permission plugin this tab list reads groups and rank
//! text from. It is optional. When it is not loaded every call here answers
//! [`None`]: placeholders stay as written and groups fall back to the host's
//! own permission nodes, `op-level-groups` and `default`.
//!
//! ## The messages
//!
//! PumboPerms answers JSON sent through the host's inter-plugin call
//! (`send_ipc_message` to `pumboperms`):
//!
//! - `{"op":"hello"}` -> the version, the ops and whether proxy rules are on.
//! - `{"op":"info","uuid":..,"world":..}` -> one player's name, rank, display
//!   name, prefix, suffix, groups, meta and weight.
//! - `{"op":"check","uuid":..,"node":..,"world":..,"op-level":N}` -> whether a
//!   node is granted, denied, or left undecided.
//!
//! `info` and `check` are sent directly: every PumboPerms release that speaks
//! this protocol answers both. `hello` is asked by `/tab info` and `/tab check`
//! to report what is loaded and whether PumboProx rules permissions.
//!
//! ## Why `info` and not `check` for every group
//!
//! `info` answers with every inherited group at once, in the same message that
//! carries the prefix and the rest of the placeholders. Asking `check` about
//! `group.<name>` once per configured group would add one inter-plugin call per
//! group per player per refresh for an answer the same message already holds.
//! `check` is asked only about an op-level group when `info` found no group
//! above `default`, so an explicit denial can still be respected.
//!
//! ## Behind PumboProx
//!
//! In passive mode a player who is offline or whose data has not arrived yet
//! is answered with `{"ok": false, "error": "proxy-rules", "passive": true}`.
//! That is the same as no answer here: the placeholders stay written and the
//! next refresh asks again. `world` is passed along; the proxy ignores it.

use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use pumpkin_plugin_api::host::ipc::send_ipc_message;
use serde::Deserialize;

use crate::{config::PERM_PLUGIN, state::recover};

/// How long a player's PumboPerms `info` reply is reused before asking again.
const INFO_CACHE_TTL: Duration = Duration::from_secs(2);
/// How long to pause PumboPerms `info`/`check` IPC after the plugin is unreachable.
const UNREACHABLE_BACKOFF: Duration = Duration::from_secs(30);
/// Above this size, expired entries are pruned when caching a new `info`.
const CACHE_PRUNE_THRESHOLD: usize = 256;

struct Cache {
    unreachable_until: Option<Instant>,
    info: BTreeMap<(String, String), (Instant, Info)>,
}

impl Cache {
    const fn new() -> Self {
        Self {
            unreachable_until: None,
            info: BTreeMap::new(),
        }
    }

    fn is_backed_off(&self, now: Instant) -> bool {
        self.unreachable_until.is_some_and(|until| now < until)
    }

    fn mark_unreachable(&mut self, now: Instant) {
        self.unreachable_until = Some(now + UNREACHABLE_BACKOFF);
    }

    fn mark_reachable(&mut self) {
        self.unreachable_until = None;
    }

    fn get_info(&mut self, uuid: &str, world: &str, now: Instant) -> Option<Info> {
        let key = (uuid.to_string(), world.to_string());
        if let Some((cached_at, info)) = self.info.get(&key) {
            if now.duration_since(*cached_at) < INFO_CACHE_TTL {
                return Some(info.clone());
            }
            self.info.remove(&key);
        }
        None
    }

    fn put_info(&mut self, uuid: &str, world: &str, info: Info, now: Instant) {
        if self.info.len() >= CACHE_PRUNE_THRESHOLD {
            self.info
                .retain(|_, (cached_at, _)| now.duration_since(*cached_at) < INFO_CACHE_TTL);
        }
        self.info
            .insert((uuid.to_string(), world.to_string()), (now, info));
    }

    fn forget_player(&mut self, uuid: &str) {
        self.info.retain(|(id, _), _| id != uuid);
    }

    fn clear(&mut self) {
        self.unreachable_until = None;
        self.info.clear();
    }
}

static CACHE: Mutex<Cache> = Mutex::new(Cache::new());

/// Drops cached PumboPerms info for one player (on join or leave).
pub fn forget_player(uuid: &str) {
    recover(CACHE.lock()).forget_player(uuid);
}

/// Clears the PumboPerms cache and unreachable backoff (on reload).
pub fn clear_cache() {
    recover(CACHE.lock()).clear();
}

/// What `hello` says PumboPerms can do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Hello {
    /// The PumboPerms version, for `/tab info`.
    pub version: String,
    /// The operations this version answers.
    pub ops: Vec<String>,
    /// Whether PumboProx rules permissions and the local data is a copy.
    pub passive: bool,
}

impl Hello {
    /// Whether PumboPerms listed `op` among the operations it answers.
    pub fn supports(&self, op: &str) -> bool {
        self.ops.iter().any(|listed| listed == op)
    }
}

/// One player as PumboPerms sees them in a world.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Info {
    /// The player's name as PumboPerms knows it.
    pub name: String,
    /// The primary group, the name ranks are built on.
    pub rank: String,
    /// The primary group's display name.
    pub rank_display: String,
    /// The prefix, with `&` colour codes on a single Pumpkin server.
    pub prefix: String,
    /// The suffix, with `&` colour codes on a single Pumpkin server.
    pub suffix: String,
    /// Every inherited group, most important first.
    pub groups: Vec<String>,
    /// Meta keys and their values.
    pub meta: BTreeMap<String, String>,
    /// The weight of the primary group; a version that did not send it reads 0.
    pub weight: i32,
}

impl Info {
    /// `%pumboperms_meta:<key>%`: one meta value, absent when PumboPerms has no
    /// such key. Unknown keys stay written, as they do in `fill`.
    pub fn meta(&self, key: &str) -> Option<String> {
        self.meta.get(key).cloned()
    }
}

/// The placeholder keys PumboPerms answers, one of which (`meta`) takes the meta
/// key as `arg`. Mirrors PumboPerms' own `ipc::placeholder`.
pub fn placeholder(info: &Info, key: &str, arg: Option<&str>) -> Option<String> {
    Some(match key {
        "prefix" => info.prefix.clone(),
        "suffix" => info.suffix.clone(),
        "rank" => info.rank_display.clone(),
        "group" => info.rank.clone(),
        "weight" => info.weight.to_string(),
        "groups" => info.groups.join(", "),
        "meta" => info.meta.get(arg?)?.clone(),
        _ => return None,
    })
}

/// Whether `name` is a PumboPerms placeholder, in its own `pumboperms_*` spelling
/// or the `perm_*` alias older configs use.
///
/// `meta:<key>` counts for any key: which meta keys exist is only known once
/// PumboPerms answers, and an absent key resolves to nothing and stays written.
pub fn is_placeholder(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("pumboperms_")
        .or_else(|| name.strip_prefix("perm_"))
    else {
        return false;
    };
    let key = rest.split_once(':').map_or(rest, |(key, _)| key);
    matches!(
        key,
        "prefix" | "suffix" | "rank" | "group" | "weight" | "groups" | "meta"
    )
}

/// Sends one request and returns the reply's JSON when PumboPerms said `ok`.
///
/// Updates the unreachable backoff whenever the IPC call itself fails.
async fn ask_raw(request: serde_json::Value) -> Option<serde_json::Value> {
    let message = serde_json::to_vec(&request).ok()?;
    let reply = match send_ipc_message(PERM_PLUGIN.to_string(), message).await {
        Ok(Ok(reply)) => {
            recover(CACHE.lock()).mark_reachable();
            reply
        }
        Ok(Err(_)) => {
            recover(CACHE.lock()).mark_reachable();
            return None;
        }
        Err(_) => {
            recover(CACHE.lock()).mark_unreachable(Instant::now());
            return None;
        }
    };
    answer(&reply)
}

async fn ask(request: serde_json::Value) -> Option<serde_json::Value> {
    if recover(CACHE.lock()).is_backed_off(Instant::now()) {
        return None;
    }
    ask_raw(request).await
}

/// Reads the `ok` reply in `reply`, or [`None`] for an error or unreadable one.
fn answer(reply: &[u8]) -> Option<serde_json::Value> {
    let value: serde_json::Value = serde_json::from_slice(reply).ok()?;
    (value.get("ok").and_then(serde_json::Value::as_bool) == Some(true)).then_some(value)
}

/// The boolean `check` gave in `value`, or [`None`] when it was undecided or
/// missing.
fn decision(value: &serde_json::Value) -> Option<bool> {
    value.get("value").and_then(serde_json::Value::as_bool)
}

/// Asks PumboPerms what it is and what it can do, or [`None`] when it is not
/// loaded. Bypasses the unreachable backoff so `/tab info` and `/tab check`
/// immediately notice a newly loaded PumboPerms.
pub async fn hello() -> Option<Hello> {
    let value = ask_raw(serde_json::json!({"op": "hello"})).await?;
    serde_json::from_value(value).ok()
}

/// One player's rank, prefix, suffix, groups and meta, or [`None`] when
/// PumboPerms cannot answer for them right now.
pub async fn info(uuid: &str, world: &str) -> Option<Info> {
    let now = Instant::now();
    {
        let mut cache = recover(CACHE.lock());
        if let Some(info) = cache.get_info(uuid, world, now) {
            return Some(info);
        }
        if cache.is_backed_off(now) {
            return None;
        }
    }
    let value = ask_raw(serde_json::json!({
        "op": "info",
        "uuid": uuid,
        "world": world,
    }))
    .await?;
    let info: Info = serde_json::from_value(value).ok()?;
    recover(CACHE.lock()).put_info(uuid, world, info.clone(), Instant::now());
    Some(info)
}

/// Whether `node` is granted (`Some(true)`), denied (`Some(false)`), or left
/// undecided (`None`) for `uuid`.
pub async fn check(uuid: &str, node: &str, world: &str, op_level: u8) -> Option<bool> {
    let value = ask(serde_json::json!({
        "op": "check",
        "uuid": uuid,
        "node": node,
        "world": world,
        "op-level": op_level,
    }))
    .await?;
    decision(&value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> Info {
        Info {
            name: "Steve".into(),
            rank: "vip".into(),
            rank_display: "VIP".into(),
            prefix: "&6[VIP] ".into(),
            suffix: " &7<3".into(),
            groups: vec!["vip".into(), "default".into()],
            meta: BTreeMap::from([("color".to_string(), "gold".to_string())]),
            weight: 100,
        }
    }

    #[test]
    fn a_hello_reply_lists_what_pumboperms_answers() {
        let hello: Hello = serde_json::from_value(
            answer(
                br#"{"ok":true,"plugin":"PumboPerms","version":"2.0.1","protocol":1,"ops":["hello","check","info","fill"]}"#,
            )
            .expect("ok"),
        )
        .expect("a hello");
        assert_eq!(hello.version, "2.0.1");
        assert!(hello.supports("info"));
        assert!(!hello.supports("rank-changed"));
        assert!(!hello.passive);
    }

    #[test]
    fn a_passive_hello_says_so() {
        let hello: Hello = serde_json::from_value(
            answer(br#"{"ok":true,"ops":["info"],"passive":true}"#).unwrap(),
        )
        .unwrap();
        assert!(hello.passive);
        assert!(hello.supports("info"));
    }

    #[test]
    fn an_info_reply_is_read_whole() {
        let info: Info = serde_json::from_value(
            answer(
                br#"{"ok":true,"name":"Steve","rank":"vip","rank_display":"VIP","prefix":"&6[VIP] ","suffix":"","groups":["vip","default"],"meta":{"color":"gold"},"weight":100}"#,
            )
            .expect("ok"),
        )
        .expect("an info");
        assert_eq!(info.rank, "vip");
        assert_eq!(info.rank_display, "VIP");
        assert_eq!(info.prefix, "&6[VIP] ");
        assert_eq!(info.groups, ["vip", "default"]);
        assert_eq!(info.meta("color").as_deref(), Some("gold"));
        assert_eq!(info.meta("missing"), None);
        assert_eq!(info.weight, 100);
    }

    #[test]
    fn a_missing_weight_reads_zero() {
        let info: Info = serde_json::from_value(
            answer(br#"{"ok":true,"rank":"default","groups":["default"]}"#).unwrap(),
        )
        .unwrap();
        assert_eq!(info.weight, 0);
        assert!(info.prefix.is_empty());
    }

    #[test]
    fn an_error_reply_is_no_answer() {
        assert!(answer(br#"{"ok":false,"error":"proxy-rules","passive":true}"#).is_none());
        assert!(answer(br#"{"ok":false,"error":"bad uuid"}"#).is_none());
        assert!(answer(b"not json").is_none());
    }

    #[test]
    fn a_check_reply_reads_true_false_and_undecided() {
        assert_eq!(
            decision(&answer(br#"{"ok":true,"value":true}"#).unwrap()),
            Some(true)
        );
        assert_eq!(
            decision(&answer(br#"{"ok":true,"value":false}"#).unwrap()),
            Some(false)
        );
        assert_eq!(
            decision(&answer(br#"{"ok":true,"value":null}"#).unwrap()),
            None
        );
    }

    #[test]
    fn the_info_carries_every_value_the_placeholders_need() {
        let info = info();
        assert_eq!(info.prefix, "&6[VIP] ");
        assert_eq!(info.suffix, " &7<3");
        assert_eq!(info.rank_display, "VIP");
        assert_eq!(info.rank, "vip");
        assert_eq!(info.weight.to_string(), "100");
        assert_eq!(info.groups.join(", "), "vip, default");
    }

    #[test]
    fn the_plugin_name_is_pumboperms() {
        assert_eq!(PERM_PLUGIN, "pumboperms");
    }

    #[test]
    fn every_pumboperms_placeholder_is_answered() {
        let info = info();
        let value = |key, arg| placeholder(&info, key, arg);
        assert_eq!(value("prefix", None).as_deref(), Some("&6[VIP] "));
        assert_eq!(value("suffix", None).as_deref(), Some(" &7<3"));
        assert_eq!(value("rank", None).as_deref(), Some("VIP"));
        assert_eq!(value("group", None).as_deref(), Some("vip"));
        assert_eq!(value("weight", None).as_deref(), Some("100"));
        assert_eq!(value("groups", None).as_deref(), Some("vip, default"));
        assert_eq!(value("meta", Some("color")).as_deref(), Some("gold"));
        assert_eq!(value("meta", Some("missing")), None);
        assert_eq!(value("meta", None), None);
        assert_eq!(value("nope", None), None);
    }

    #[test]
    fn both_spellings_and_only_known_keys_are_placeholders() {
        for name in [
            "pumboperms_prefix",
            "perm_prefix",
            "pumboperms_suffix",
            "perm_suffix",
            "pumboperms_rank",
            "perm_rank",
            "pumboperms_group",
            "perm_group",
            "pumboperms_weight",
            "perm_weight",
            "pumboperms_groups",
            "perm_groups",
            "pumboperms_meta:color",
            "perm_meta:color",
        ] {
            assert!(is_placeholder(name), "{name}");
        }
        for name in [
            "perm_balance",
            "pumboperms_nope",
            "prefix",
            "group",
            "eco_balance",
        ] {
            assert!(!is_placeholder(name), "{name}");
        }
    }

    #[test]
    fn cache_expires_info_and_backs_off_when_unreachable() {
        let mut cache = Cache::new();
        let start = Instant::now();
        assert!(!cache.is_backed_off(start));

        cache.mark_unreachable(start);
        assert!(cache.is_backed_off(start + Duration::from_secs(1)));
        assert!(!cache.is_backed_off(start + UNREACHABLE_BACKOFF));

        cache.mark_reachable();
        assert!(!cache.is_backed_off(start + Duration::from_secs(1)));

        cache.put_info("u1", "world", info(), start);
        assert!(cache.get_info("u1", "world", start).is_some());
        assert!(cache.get_info("u1", "nether", start).is_none());
        assert!(
            cache
                .get_info("u1", "world", start + INFO_CACHE_TTL)
                .is_none()
        );

        cache.put_info("u1", "world", info(), start);
        cache.forget_player("u1");
        assert!(cache.get_info("u1", "world", start).is_none());
    }
}

//! Which group a player is shown as.
//!
//! The rule is one sentence: **the first group, in descending `order`, that the
//! player qualifies for.** A player in no group gets the default group.
//!
//! ## How membership is decided
//!
//! With PumboPerms loaded, a player's groups come from its `info` answer, the
//! same message that carries their prefix and rank. The first group in this
//! config's list that PumboPerms reports is the one shown. `default` is skipped
//! there, because PumboPerms gives it to every parentless player and it must not
//! hide `op-level-groups`; it is still the final fallback.
//!
//! Without PumboPerms, `has-permission-set` answers with three states, not two,
//! and all three are used. Collapsing them into a boolean is how a group
//! silently stops working:
//!
//! | Answer | Meaning | This plugin |
//! |:--|:--|:--|
//! | `Some(true)` | explicitly granted | in the group |
//! | `Some(false)` | explicitly denied | not in it, keep looking |
//! | `None` | never set, so it would inherit | not a member; see below |
//!
//! The `None` case is where `op-level-groups` comes in: an op level that maps to
//! a group qualifies the player for it. That is the only way to be in a group
//! without being granted its node. The same fallback runs after PumboPerms when
//! no group above `default` matched; there the node is checked through
//! PumboPerms' `check` so an explicit denial still skips a group.
//!
//! ## The node name
//!
//! PumboPerms names an inherited group `group.<name>`, and its host integration
//! publishes exactly that node to Pumpkin. The same string is what PumboPerms'
//! `check` operation expects. Nothing here depends on PumboPerms being loaded:
//! without it, another plugin or an admin may still grant that node.

use pumpkin_plugin_api::permission::PermissionLevel;
use pumpkin_plugin_api::player::Player;

use crate::config::{Config, MinOpLevel};

/// The host's op-level enum for a configured level.
pub fn level_of(level: MinOpLevel) -> PermissionLevel {
    match level {
        MinOpLevel::Zero => PermissionLevel::Zero,
        MinOpLevel::One => PermissionLevel::One,
        MinOpLevel::Two => PermissionLevel::Two,
        MinOpLevel::Three => PermissionLevel::Three,
        MinOpLevel::Four => PermissionLevel::Four,
    }
}

/// The number PumboPerms' `check` request takes for `level`.
fn level_number(level: PermissionLevel) -> u8 {
    match level {
        PermissionLevel::Zero => 0,
        PermissionLevel::One => 1,
        PermissionLevel::Two => 2,
        PermissionLevel::Three => 3,
        PermissionLevel::Four => 4,
    }
}

/// Why a player is in a group, for a log line and for `/tab check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The group's node is granted to them on the host.
    Granted,
    /// PumboPerms lists the group among the player's inherited groups.
    Member,
    /// They hold at least the op level mapped to this group.
    OpLevel,
}

impl Reason {
    /// The wording `/tab check` prints.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Granted => "granted",
            Self::Member => "PumboPerms group",
            Self::OpLevel => "op level",
        }
    }
}

/// The group a player is shown as, its position in the list, and why.
///
/// The position is the sort order: the first configured group is the highest.
/// [`None`] for the reason means the player is in no group and has the default.
pub struct Resolved<'a> {
    /// The group's name, or the default group's.
    pub name: &'a str,
    /// Index into [`Config::groups`], or [`None`] for the default group.
    pub index: Option<usize>,
    /// Why they are in it, or [`None`] for the default group.
    pub reason: Option<Reason>,
}

/// Which group a player is shown as without PumboPerms.
///
/// The first group in the configured order whose node they hold, then the
/// default group. The order is the whole rule, and it is the config's list order.
pub fn resolve<'a>(config: &'a Config, player: &Player) -> Resolved<'a> {
    let level = player.get_permission_level();
    resolve_with(config, level, |node| player.has_permission_set(node))
}

fn resolve_with<'a>(
    config: &'a Config,
    level: PermissionLevel,
    permission: impl Fn(&str) -> Option<bool>,
) -> Resolved<'a> {
    for (index, name) in config.groups_by_order().iter().enumerate() {
        let Some(node) = config.node_for(name) else {
            // Reported by `Config::problems`; here it just cannot match, so one
            // unusable name does not stop the rest of the ladder.
            continue;
        };
        if permission(&node) == Some(true) {
            return Resolved {
                name,
                index: Some(index),
                reason: Some(Reason::Granted),
            };
        }
    }

    // No node granted. An op level can still put them somewhere, which is how an
    // operator shows as an admin without anyone having granted a group node. Of
    // the groups their level reaches, the one highest in `groups:` wins, the same
    // rule as above; a group whose node they are explicitly denied is skipped.
    for name in op_level_candidates(config, level) {
        let denied = config
            .node_for(name)
            .is_some_and(|node| permission(&node) == Some(false));
        if !denied {
            let index = config
                .groups_by_order()
                .iter()
                .position(|listed| listed == name);
            return Resolved {
                name,
                index,
                reason: Some(Reason::OpLevel),
            };
        }
    }

    fallback(config)
}

/// The configured groups `op-level-groups` reaches at `level`, highest first.
fn op_level_candidates(config: &Config, level: PermissionLevel) -> Vec<&str> {
    let mut reachable: Vec<usize> = Vec::new();
    for (configured, name) in &config.op_level_groups {
        if level < level_of(*configured) {
            continue;
        }
        let Some(index) = config
            .groups_by_order()
            .iter()
            .position(|listed| listed == name)
        else {
            continue;
        };
        if !reachable.contains(&index) {
            reachable.push(index);
        }
    }
    reachable.sort_unstable();
    reachable
        .into_iter()
        .map(|index| config.groups_by_order()[index].as_str())
        .collect()
}

fn fallback<'a>(config: &'a Config) -> Resolved<'a> {
    Resolved {
        name: crate::config::DEFAULT_GROUP,
        index: config
            .groups_by_order()
            .iter()
            .position(|listed| listed.eq_ignore_ascii_case(crate::config::DEFAULT_GROUP)),
        reason: None,
    }
}

/// The first configured group, highest first, that PumboPerms lists for the
/// player. `default` is skipped; see the module header.
pub fn member<'a>(config: &'a Config, groups: &[String]) -> Option<Resolved<'a>> {
    config
        .groups_by_order()
        .iter()
        .enumerate()
        .find_map(|(index, name)| {
            if name.eq_ignore_ascii_case(crate::config::DEFAULT_GROUP) {
                return None;
            }
            groups
                .iter()
                .any(|group| group.eq_ignore_ascii_case(name))
                .then_some(Resolved {
                    name,
                    index: Some(index),
                    reason: Some(Reason::Member),
                })
        })
}

/// Which group a player is shown as, with PumboPerms answering.
///
/// PumboPerms' groups decide first. When none above `default` matches, the op
/// level fallback asks PumboPerms about the candidate's node so an explicit
/// denial is still respected; an undecided node is left to the op level.
pub async fn resolve_pumboperms<'a>(
    config: &'a Config,
    uuid: &str,
    world: &str,
    info: &crate::perms::Info,
    level: PermissionLevel,
) -> Resolved<'a> {
    if let Some(found) = member(config, &info.groups) {
        return found;
    }
    for name in op_level_candidates(config, level) {
        let denied = match config.node_for(name) {
            Some(node) => {
                crate::perms::check(uuid, &node, world, level_number(level)).await == Some(false)
            }
            None => false,
        };
        if !denied {
            let index = config
                .groups_by_order()
                .iter()
                .position(|listed| listed == name);
            return Resolved {
                name,
                index,
                reason: Some(Reason::OpLevel),
            };
        }
    }
    fallback(config)
}

/// The sort value to push for a player.
///
/// Descending from the group count, so the first configured group is the largest
/// value and lands at the top.
pub fn sort_value(config: &Config, resolved: &Resolved<'_>) -> i32 {
    match resolved.index {
        Some(index) => config.sort_value(index),
        // No `default` in the list at all, which `Config::problems` reports. Sit
        // below everything rather than colliding with the bottom group.
        None => 0,
    }
}

/// Whether a group name is usable.
///
/// A group name goes into a permission node and into log lines, so the character
/// set is restricted to what is safe and readable in both.
pub fn name_problem(name: &str) -> Option<String> {
    if name.trim().is_empty() {
        return Some("the name is empty".to_string());
    }
    if name.len() > 64 {
        return Some(format!(
            "the name is {} characters, the limit is 64",
            name.len()
        ));
    }
    if let Some(bad) = name
        .bytes()
        .find(|b| !(b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_' || *b == b'.'))
    {
        return Some(format!(
            "the name contains {:?}, which cannot appear in a permission node; use letters, \
             digits, '-', '_' and '.'",
            bad as char
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config::parse(
            "groups: [owner, admin, vip, default]\n\
             op-level-groups:\n  four: owner\n  two: admin\n",
        )
        .expect("valid")
    }

    #[test]
    fn operator_fallback_follows_the_list_order() {
        // The level map is the other way round from the list here: a level-four op
        // reaches both groups and gets the one listed first, not the higher level.
        let config = Config::parse(
            "groups: [owner, admin, vip, default]\n\
             op-level-groups:\n  two: owner\n  four: admin\n",
        )
        .expect("valid");
        let name = |level| resolve_with(&config, level, |_| None).name.to_string();
        assert_eq!(name(PermissionLevel::Four), "owner");
        assert_eq!(name(PermissionLevel::Two), "owner");
        assert_eq!(name(PermissionLevel::One), "default");

        // A name that cannot form a node has no node to deny, so op level still
        // reaches it.
        let config = Config::parse(
            "groups: ['head admin', default]\nop-level-groups:\n  four: 'head admin'\n",
        )
        .expect("valid");
        assert_eq!(
            resolve_with(&config, PermissionLevel::Four, |_| None).name,
            "head admin"
        );
    }

    #[test]
    fn operator_fallback_respects_denials() {
        let config = config();
        let resolve = |denied: Option<&str>| {
            resolve_with(&config, PermissionLevel::Four, |node| {
                (Some(node) == denied).then_some(false)
            })
            .name
            .to_string()
        };
        assert_eq!(resolve(None), "owner");
        assert_eq!(resolve(Some("group.owner")), "admin");
        assert_eq!(
            resolve_with(&config, PermissionLevel::Four, |node| {
                (node == "group.vip").then_some(true)
            })
            .name,
            "vip"
        );
    }

    #[test]
    fn the_list_order_is_the_order() {
        assert_eq!(
            config().groups_by_order(),
            ["owner", "admin", "vip", "default"]
        );
    }

    #[test]
    fn a_group_is_detected_by_pumboperms_group_node() {
        assert_eq!(config().node_for("owner").as_deref(), Some("group.owner"));
    }

    /// A name with a space or a colon could never be part of a node, so building
    /// one would ask about something nobody can be granted.
    #[test]
    fn an_unusable_group_name_has_no_node() {
        assert_eq!(config().node_for("has space"), None);
        assert_eq!(config().node_for("has:colon"), None);
    }

    /// PumboPerms orders groups by their own weights; the config's list order is
    /// what decides here, and a group PumboPerms reports that the config does not
    /// list is ignored.
    #[test]
    fn a_pumboperms_member_takes_the_first_group_in_the_config() {
        let config = config();
        let groups = [
            "vip".to_string(),
            "owner".to_string(),
            "builder".to_string(),
        ];
        let found = member(&config, &groups).expect("a group");
        assert_eq!(found.name, "owner");
        assert_eq!(found.index, Some(0));
        assert_eq!(found.reason, Some(Reason::Member));
        assert!(member(&config, &["builder".to_string()]).is_none());
    }

    /// PumboPerms gives `default` to every parentless player. That must not stop
    /// `op-level-groups` from reaching an operator.
    #[test]
    fn the_pumboperms_default_group_does_not_hide_op_level_groups() {
        let config = config();
        let groups = ["default".to_string()];
        assert!(member(&config, &groups).is_none());
        assert_eq!(
            sresolve_pumboperms_sync(&config, &groups, PermissionLevel::Four),
            "owner"
        );
        assert_eq!(
            sresolve_pumboperms_sync(&config, &groups, PermissionLevel::Zero),
            "default"
        );
    }

    /// The pure half of [`resolve_pumboperms`] before any `check`: membership,
    /// then the highest op-level candidate not explicitly denied.
    fn sresolve_pumboperms_sync<'a>(
        config: &'a Config,
        groups: &[String],
        level: PermissionLevel,
    ) -> &'a str {
        if let Some(found) = member(config, groups) {
            return found.name;
        }
        op_level_candidates(config, level)
            .first()
            .copied()
            .unwrap_or(crate::config::DEFAULT_GROUP)
    }

    #[test]
    fn pumboperms_group_names_match_regardless_of_case() {
        let config = config();
        let found = member(&config, &["VIP".to_string()]).expect("a group");
        assert_eq!(found.name, "vip");
    }

    #[test]
    fn the_first_group_sorts_highest() {
        let config = config();
        assert_eq!(config.sort_value(0), 4);
        assert_eq!(config.sort_value(1), 3);
        assert_eq!(config.sort_value(3), 1);
    }

    #[test]
    fn an_empty_list_does_not_produce_a_negative_sort_value() {
        let config = Config::parse("groups: []\n").expect("valid");
        assert_eq!(config.sort_value(0), 1);
    }

    #[test]
    fn a_group_listed_twice_is_reported() {
        let config = Config::parse("groups: [vip, vip]\n").expect("valid");
        assert!(
            config
                .problems()
                .iter()
                .any(|problem| problem.contains("twice")),
            "{:?}",
            config.problems()
        );
    }

    /// The mapping is a trap if the group is not in the list: nothing would ever
    /// qualify, and the section would look like it worked.
    #[test]
    fn an_op_level_pointing_at_an_unlisted_group_is_reported() {
        let config =
            Config::parse("groups: [vip]\nop-level-groups:\n  four: owner\n").expect("valid");
        assert!(
            config
                .problems()
                .iter()
                .any(|problem| problem.contains("not in `groups`")),
            "{:?}",
            config.problems()
        );
    }

    /// With no `default` anywhere, a player in no group has nothing to fall back to.
    #[test]
    fn a_missing_default_group_is_reported() {
        let config = Config::parse("groups: [vip, admin]\n").expect("valid");
        assert!(
            config
                .problems()
                .iter()
                .any(|problem| problem.contains("no 'default'")),
            "{:?}",
            config.problems()
        );
    }

    /// PumboPerms uses `default` for its bottom group as well, so anything else
    /// would be a second group that never matches the fallback's name.
    #[test]
    fn a_misspelled_default_group_is_reported() {
        let config = Config::parse("groups: [vip, Default]\n").expect("valid");
        assert!(
            config
                .problems()
                .iter()
                .any(|problem| problem.contains("should be written 'default'")),
            "{:?}",
            config.problems()
        );
    }

    #[test]
    fn op_levels_map_onto_the_host_enum() {
        assert_eq!(level_of(MinOpLevel::Zero), PermissionLevel::Zero);
        assert_eq!(level_of(MinOpLevel::One), PermissionLevel::One);
        assert_eq!(level_of(MinOpLevel::Two), PermissionLevel::Two);
        assert_eq!(level_of(MinOpLevel::Three), PermissionLevel::Three);
        assert_eq!(level_of(MinOpLevel::Four), PermissionLevel::Four);
        assert_eq!(level_number(PermissionLevel::Four), 4);
    }

    #[test]
    fn a_reason_has_readable_wording() {
        assert_eq!(Reason::Granted.as_str(), "granted");
        assert_eq!(Reason::Member.as_str(), "PumboPerms group");
        assert_eq!(Reason::OpLevel.as_str(), "op level");
    }

    #[test]
    fn names_are_checked_against_what_a_node_can_hold() {
        assert_eq!(name_problem("admin"), None);
        assert_eq!(name_problem("junior-mod_2"), None);
        assert!(name_problem("").is_some());
        assert!(name_problem("   ").is_some());
        assert!(name_problem("has space").is_some());
        assert!(name_problem("has:colon").is_some());
        assert!(name_problem(&"x".repeat(65)).is_some());
    }

    #[test]
    fn the_name_problem_message_names_the_offending_character() {
        let problem = name_problem("bad name").expect("a problem");
        assert!(problem.contains(' '), "{problem}");
    }
}

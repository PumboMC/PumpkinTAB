//! What each Java client's private scoreboard holds, and sending only what changed.
//!
//! The sidebar, the name tags and the two number objectives all live on the board
//! `java-player.get-scoreboard` returns. A refresh describes that board as a
//! [`Layer`], [`diff`] compares it with the one sent before, and [`apply`] makes the
//! host calls. Comparing here matters because the host does not: `update-team` always
//! sends a packet, and `add-player-to-team` sends two even for a member it has
//! (`world/scoreboard/mod.rs`, `add_player_to_team`).
//!
//! ## Two layers
//!
//! Name tags and scores are the same for every viewer, so they are one shared layer
//! behind an [`Arc`]. A viewer who was sent that very layer is skipped without
//! comparing it, which keeps a quiet refresh from costing players times players.
//!
//! ## Teams other people made
//!
//! A private board replaces the server's own on that client, so teams made with
//! `/team` would vanish. The refresh copies those of online players in, under
//! their own names. That also matters on the server: the host reads friendly fire
//! and collision from the private board first (`entity/player.rs`, `get_team`).

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use pumpkin_plugin_api::{
    common::NamedColor,
    player::Player,
    scoreboard::{
        CollisionRule, DisplaySlot, NametagVisibility, NumberFormat, RenderType, Scoreboard,
        TeamSettings,
    },
    text::TextComponent,
    world::World,
};

use crate::{
    config::Config,
    text::{self, Colour},
};

/// What every objective and team this plugin makes is named after.
pub const OURS: &str = "pumpkintab";
/// The objective under name tags.
pub const BELOW_NAME: &str = "pumpkintab_below";
/// The objective beside tab-list names.
pub const PLAYER_LIST: &str = "pumpkintab_list";

/// Text as it is compared: a rendered template, or a component copied off the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Text {
    Template(String),
    Json(String),
}

impl Text {
    fn component(&self) -> TextComponent {
        match self {
            Self::Template(template) => text::component(template),
            Self::Json(json) => {
                TextComponent::from_json(json).unwrap_or_else(|_| TextComponent::text(""))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Team {
    pub members: BTreeSet<String>,
    pub prefix: Text,
    pub suffix: Text,
    pub color: NamedColor,
    pub visibility: NametagVisibility,
    pub collision: CollisionRule,
    pub friendly_fire: bool,
    pub see_invisibles: bool,
    /// Leave a member alone if another plugin put them in a team on this board.
    pub yields: bool,
}

impl Team {
    fn settings(&self) -> TeamSettings {
        TeamSettings {
            display_name: TextComponent::text("PumpkinTAB"),
            friendly_fire: self.friendly_fire,
            see_friendly_invisibles: self.see_invisibles,
            nametag_visibility: self.visibility,
            collision_rule: self.collision,
            color: self.color,
            prefix: self.prefix.component(),
            suffix: self.suffix.component(),
        }
    }

    fn same_settings(&self, other: &Self) -> bool {
        self.prefix == other.prefix
            && self.suffix == other.suffix
            && self.color == other.color
            && self.visibility == other.visibility
            && self.collision == other.collision
            && self.friendly_fire == other.friendly_fire
            && self.see_invisibles == other.see_invisibles
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Objective {
    pub title: String,
    pub hearts: bool,
    /// Hide the number of a score that has no text of its own.
    pub blank: bool,
}

/// What stands where a score's number would.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Right {
    Number,
    Blank,
    Fixed(String),
}

impl Right {
    fn format(&self) -> Option<NumberFormat> {
        match self {
            Self::Number => None,
            Self::Blank => Some(NumberFormat::Blank),
            Self::Fixed(text) => Some(NumberFormat::Fixed(text::component(text))),
        }
    }
}

/// The slots this plugin fills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    Sidebar,
    BelowName,
    PlayerList,
}

impl Slot {
    fn host(self) -> DisplaySlot {
        match self {
            Self::Sidebar => DisplaySlot::Sidebar,
            Self::BelowName => DisplaySlot::BelowName,
            Self::PlayerList => DisplaySlot::PlayerList,
        }
    }
}

/// Part of a board, as plain data.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layer {
    pub objectives: BTreeMap<String, Objective>,
    /// By objective, then by entry.
    pub scores: BTreeMap<(String, String), (i32, Right)>,
    pub teams: BTreeMap<String, Team>,
    pub slots: BTreeMap<Slot, String>,
}

impl Layer {
    pub fn is_empty(&self) -> bool {
        self.objectives.is_empty() && self.teams.is_empty() && self.slots.is_empty()
    }

    /// Whether anything in it is this plugin's, rather than a copy of somebody's team.
    fn has_ours(&self) -> bool {
        !self.objectives.is_empty() || self.teams.keys().any(|name| name.starts_with(OURS))
    }
}

/// One host call.
#[derive(Debug, PartialEq, Eq)]
pub enum Op<'a> {
    RemoveScore(&'a str, &'a str),
    RemoveObjective(&'a str),
    RemoveTeam(&'a str),
    RemoveMember(&'a str, &'a str),
    AddObjective(&'a str, &'a Objective),
    UpdateObjective(&'a str, &'a Objective),
    CreateTeam(&'a str, &'a Team),
    UpdateTeam(&'a str, &'a Team),
    AddMember(&'a str, &'a str, bool),
    Score(&'a str, &'a str, i32, &'a Right),
    Show(Slot, &'a str),
    Clear(Slot),
}

/// The calls that turn `old` into `new`, and none when they are equal.
///
/// Removals come first, so a member is out of the old team before joining the new one.
/// A slot is filled last, so a client never draws a half built sidebar.
pub fn diff<'a>(old: &'a Layer, new: &'a Layer) -> Vec<Op<'a>> {
    let mut ops = Vec::new();

    for (objective, entry) in old.scores.keys() {
        // Removing an objective takes its scores with it.
        if new.objectives.contains_key(objective)
            && !new.scores.contains_key(&(objective.clone(), entry.clone()))
        {
            ops.push(Op::RemoveScore(objective, entry));
        }
    }
    for slot in old.slots.keys() {
        if !new.slots.contains_key(slot) {
            ops.push(Op::Clear(*slot));
        }
    }
    for name in old.objectives.keys() {
        if !new.objectives.contains_key(name) {
            ops.push(Op::RemoveObjective(name));
        }
    }
    for (name, team) in &old.teams {
        match new.teams.get(name) {
            None => ops.push(Op::RemoveTeam(name)),
            Some(kept) => ops.extend(
                team.members
                    .difference(&kept.members)
                    .map(|member| Op::RemoveMember(name, member)),
            ),
        }
    }

    for (name, objective) in &new.objectives {
        match old.objectives.get(name) {
            None => ops.push(Op::AddObjective(name, objective)),
            Some(sent) if sent != objective => ops.push(Op::UpdateObjective(name, objective)),
            Some(_) => {}
        }
    }
    for (name, team) in &new.teams {
        let sent = old.teams.get(name);
        match sent {
            None => ops.push(Op::CreateTeam(name, team)),
            Some(sent) if !sent.same_settings(team) => ops.push(Op::UpdateTeam(name, team)),
            Some(_) => {}
        }
        for member in &team.members {
            if sent.is_none_or(|sent| !sent.members.contains(member)) {
                ops.push(Op::AddMember(name, member, team.yields));
            }
        }
    }
    for (key, score) in &new.scores {
        if old.scores.get(key) != Some(score) {
            ops.push(Op::Score(&key.0, &key.1, score.0, &score.1));
        }
    }
    for (slot, objective) in &new.slots {
        if old.slots.get(slot) != Some(objective) {
            ops.push(Op::Show(*slot, objective));
        }
    }
    ops
}

fn apply(board: &Scoreboard, ops: Vec<Op<'_>>) {
    let render = |hearts: bool| {
        if hearts {
            RenderType::Hearts
        } else {
            RenderType::Integer
        }
    };
    let blank = |objective: &Objective| objective.blank.then_some(NumberFormat::Blank);
    for op in ops {
        match op {
            Op::RemoveScore(objective, entry) => board.remove_score(entry, objective),
            Op::RemoveObjective(name) => board.remove_objective(name),
            Op::RemoveTeam(name) => board.remove_team(name),
            Op::RemoveMember(team, member) => board.remove_player_from_team(team, member),
            Op::AddObjective(name, objective) => board.add_objective(
                name,
                text::component(&objective.title),
                render(objective.hearts),
                blank(objective),
            ),
            Op::UpdateObjective(name, objective) => board.update_objective(
                name,
                text::component(&objective.title),
                render(objective.hearts),
                blank(objective),
            ),
            Op::CreateTeam(name, team) => board.create_team(name, team.settings()),
            Op::UpdateTeam(name, team) => {
                board.update_team(name, team.settings());
                // A 0.3.0 host drops the members along with the old settings.
                for member in &team.members {
                    if board.get_player_team(member).is_none() {
                        board.add_player_to_team(name, member);
                    }
                }
            }
            Op::AddMember(team, member, yields) => {
                let taken = yields
                    && board
                        .get_player_team(member)
                        .is_some_and(|other| !other.starts_with(OURS));
                if !taken {
                    board.add_player_to_team(team, member);
                }
            }
            Op::Score(objective, entry, value, right) => {
                board.update_score(entry, objective, value, right.format());
            }
            Op::Show(slot, objective) => board.set_display_slot(slot.host(), objective),
            Op::Clear(slot) => board.clear_display_slot(slot.host()),
        }
    }
}

/// One viewer's board handle and what it was last sent.
#[derive(Default)]
pub struct Board {
    handle: Option<Scoreboard>,
    own: Layer,
    shared: Arc<Layer>,
}

impl Board {
    pub fn is_live(&self) -> bool {
        self.handle.is_some()
    }

    /// Brings the viewer's board up to date.
    ///
    /// `shared` is [`None`] when only this viewer is being refreshed and it is not known.
    /// With nothing to show the private board is given up, so the server's own
    /// scoreboard comes back.
    pub fn show(&mut self, player: &Player, own: Layer, shared: Option<&Arc<Layer>>) {
        let shared_has_ours = shared.unwrap_or(&self.shared).has_ours();
        if own.is_empty() && !shared_has_ours {
            if shared.is_some() || self.is_live() {
                self.release(player);
            }
            return;
        }
        if self.handle.is_none() {
            let Some(java) = player.as_java() else { return };
            let handle = java.get_scoreboard();
            purge(&handle);
            self.handle = Some(handle);
        } else if !self.own.objectives.is_empty()
            && let Some(handle) = &self.handle
            && !handle.has_objective(crate::scoreboard::OBJECTIVE)
        {
            // Something reset the player's board, so none of it is there any more.
            purge(handle);
            self.own = Layer::default();
            self.shared = Arc::default();
        }
        let Some(handle) = &self.handle else { return };
        if let Some(shared) = shared
            && !Arc::ptr_eq(&self.shared, shared)
        {
            apply(handle, diff(&self.shared, shared));
            self.shared = shared.clone();
        }
        apply(handle, diff(&self.own, &own));
        self.own = own;
    }

    /// Takes everything of ours off, and the private board too if nobody else uses it.
    pub fn release(&mut self, player: &Player) {
        let Some(handle) = self.handle.take() else {
            return;
        };
        apply(&handle, diff(&self.own, &Layer::default()));
        apply(&handle, diff(&self.shared, &Layer::default()));
        self.own = Layer::default();
        self.shared = Arc::default();
        if handle.get_objectives().is_empty()
            && handle.get_teams().is_empty()
            && let Some(java) = player.as_java()
        {
            java.reset_scoreboard();
        }
    }
}

/// How many teams are copied from one world, so that a plugin making them without end
/// cannot stall a refresh.
const MAX_COPIED_TEAMS: usize = 256;

/// The teams on a world's own scoreboard, as they have to appear on a private one.
pub fn world_teams(world: &World) -> BTreeMap<String, Team> {
    let board = world.get_scoreboard();
    board
        .get_teams()
        .into_iter()
        .filter(|name| !name.starts_with(OURS))
        .take(MAX_COPIED_TEAMS)
        .filter_map(|name| {
            let settings = board.get_team(&name)?;
            let team = Team {
                members: board.get_team_players(&name).into_iter().collect(),
                prefix: Text::Json(settings.prefix.to_json()),
                suffix: Text::Json(settings.suffix.to_json()),
                color: settings.color,
                visibility: settings.nametag_visibility,
                collision: settings.collision_rule,
                friendly_fire: settings.friendly_fire,
                see_invisibles: settings.see_friendly_invisibles,
                yields: true,
            };
            Some((name, team))
        })
        .collect()
}

/// One player's name tag, rendered.
#[derive(Debug, Clone)]
pub struct Tag {
    pub prefix: String,
    pub suffix: String,
    pub color: String,
    pub visibility: String,
    pub collision: String,
}

/// What everybody is shown about one player.
#[derive(Debug, Clone, Default)]
pub struct Tagged {
    pub name: String,
    pub tag: Option<Tag>,
    pub below_name: Option<(i32, Right)>,
    pub player_list: Option<(i32, Right)>,
}

/// Precomputed name-tag team data so multi-world refreshes avoid recomputing
/// colours, rules, and team names for every world.
pub struct PreparedTag<'a> {
    player: &'a str,
    team_name: String,
    team: Team,
}

/// Builds each tagged player's team entry once before per-world layering.
pub fn prepare_tags(players: &[Tagged]) -> Vec<PreparedTag<'_>> {
    players
        .iter()
        .filter_map(|player| {
            let tag = player.tag.as_ref()?;
            Some(PreparedTag {
                player: &player.name,
                team_name: tag_team(&player.name),
                team: Team {
                    members: BTreeSet::from([player.name.clone()]),
                    prefix: Text::Template(tag.prefix.clone()),
                    suffix: Text::Template(tag.suffix.clone()),
                    color: name_colour(&tag.color, &tag.prefix),
                    visibility: visibility(&tag.visibility),
                    collision: collision(&tag.collision),
                    // A team of one, but the host still asks it about damage.
                    friendly_fire: true,
                    see_invisibles: false,
                    yields: true,
                },
            })
        })
        .collect()
}

/// The layer for viewers in a world whose own teams are `teams`.
pub fn shared(config: &Config, players: &[Tagged], teams: &BTreeMap<String, Team>) -> Layer {
    let prepared = prepare_tags(players);
    shared_prepared(config, players, &prepared, teams)
}

/// As [`shared`], reusing precomputed name-tag teams across worlds.
pub fn shared_prepared(
    config: &Config,
    players: &[Tagged],
    prepared: &[PreparedTag<'_>],
    teams: &BTreeMap<String, Team>,
) -> Layer {
    let mut layer = Layer {
        teams: teams.clone(),
        ..Layer::default()
    };
    if !prepared.is_empty() {
        if teams.is_empty() {
            for tag in prepared {
                layer.teams.insert(tag.team_name.clone(), tag.team.clone());
            }
        } else if config.name_tags.override_teams {
            let overridden: BTreeSet<&str> = prepared.iter().map(|tag| tag.player).collect();
            for team in layer.teams.values_mut() {
                team.members
                    .retain(|member| !overridden.contains(member.as_str()));
            }
            for tag in prepared {
                layer.teams.insert(tag.team_name.clone(), tag.team.clone());
            }
        } else {
            let taken: BTreeSet<&str> = teams
                .values()
                .flat_map(|team| team.members.iter().map(String::as_str))
                .collect();
            for tag in prepared {
                if !taken.contains(tag.player) {
                    layer.teams.insert(tag.team_name.clone(), tag.team.clone());
                }
            }
        }
    }
    for (settings, slot, name, value) in [
        (
            &config.belowname,
            Slot::BelowName,
            BELOW_NAME,
            (|player| player.below_name.clone()) as fn(&Tagged) -> _,
        ),
        (
            &config.playerlist_objective,
            Slot::PlayerList,
            PLAYER_LIST,
            |player| player.player_list.clone(),
        ),
    ] {
        if !settings.enabled {
            continue;
        }
        layer.objectives.insert(
            name.to_string(),
            Objective {
                title: settings.title.clone(),
                hearts: settings.render_type == "hearts",
                blank: false,
            },
        );
        layer.slots.insert(slot, name.to_string());
        for player in players {
            if let Some(score) = value(player) {
                layer
                    .scores
                    .insert((name.to_string(), player.name.clone()), score);
            }
        }
    }
    layer
}

/// A rendered value as a score: rounded, and 0 when it is not a number.
pub fn score(text: &str) -> i32 {
    text.trim()
        .replace(',', "")
        .parse::<f64>()
        .map_or(0, |number| number.round() as i32)
}

/// Removes what an earlier session left on a board this one has no record of.
fn purge(board: &Scoreboard) {
    for name in board.get_objectives() {
        if name.starts_with(OURS) {
            board.remove_objective(&name);
        }
    }
    for name in board.get_teams() {
        if name.starts_with(OURS) {
            board.remove_team(&name);
        }
    }
}

/// The host's visibility for a configured name.
pub fn visibility(name: &str) -> NametagVisibility {
    match name.trim() {
        "never" => NametagVisibility::Never,
        "hide-for-other-teams" => NametagVisibility::HideForOtherTeams,
        "hide-for-own-team" => NametagVisibility::HideForOwnTeam,
        _ => NametagVisibility::Always,
    }
}

/// The host's collision rule for a configured name.
pub fn collision(name: &str) -> CollisionRule {
    match name.trim() {
        "never" => CollisionRule::Never,
        "push-other-teams" => CollisionRule::PushOtherTeams,
        "push-own-team" => CollisionRule::PushOwnTeam,
        _ => CollisionRule::Always,
    }
}

/// The colour of a tagged name: `color` if it says one, else what `prefix` ends in.
///
/// A client only takes one of the sixteen named colours here, so a hex colour becomes
/// the nearest of them.
pub fn name_colour(color: &str, prefix: &str) -> NamedColor {
    text::named_colour(color.trim())
        .or_else(|| text::hex_colour(color.trim()))
        .or_else(|| text::trailing_colour(color))
        .or_else(|| text::trailing_colour(prefix))
        .unwrap_or(Colour::White)
        .nearest_named()
}

/// The team that carries `player`'s name tag.
///
/// Lower case because a client breaks a tie in the tab list by team name before
/// player name, and this keeps that alphabetical.
pub fn tag_team(player: &str) -> String {
    format!("{OURS}_tag_{}", player.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn team(prefix: &str, members: &[&str]) -> Team {
        Team {
            members: members.iter().map(|name| (*name).to_string()).collect(),
            prefix: Text::Template(prefix.to_string()),
            suffix: Text::Template(String::new()),
            color: NamedColor::White,
            visibility: NametagVisibility::Always,
            collision: CollisionRule::Always,
            friendly_fire: true,
            see_invisibles: false,
            yields: false,
        }
    }

    fn sidebar(title: &str, lines: &[(&str, i32)]) -> Layer {
        let mut layer = Layer::default();
        layer.objectives.insert(
            "side".to_string(),
            Objective {
                title: title.to_string(),
                hearts: false,
                blank: true,
            },
        );
        layer.slots.insert(Slot::Sidebar, "side".to_string());
        for (text, score) in lines {
            layer.scores.insert(
                ("side".to_string(), (*text).to_string()),
                (*score, Right::Blank),
            );
        }
        layer
    }

    /// What a host does with the calls, so a test can look at the result.
    fn play(old: &Layer, ops: Vec<Op<'_>>) -> Layer {
        let mut board = old.clone();
        for op in ops {
            match op {
                Op::RemoveScore(objective, entry) => {
                    board
                        .scores
                        .remove(&(objective.to_string(), entry.to_string()));
                }
                Op::RemoveObjective(name) => {
                    board.objectives.remove(name);
                    board.scores.retain(|(objective, _), _| objective != name);
                    board.slots.retain(|_, objective| objective != name);
                }
                Op::RemoveTeam(name) => {
                    board.teams.remove(name);
                }
                Op::RemoveMember(team, member) => {
                    board.teams.get_mut(team).unwrap().members.remove(member);
                }
                Op::AddObjective(name, objective) | Op::UpdateObjective(name, objective) => {
                    board.objectives.insert(name.to_string(), objective.clone());
                }
                Op::CreateTeam(name, team) => {
                    let mut team = team.clone();
                    team.members.clear();
                    board.teams.insert(name.to_string(), team);
                }
                Op::UpdateTeam(name, team) => {
                    let sent = board.teams.get_mut(name).unwrap();
                    let members = std::mem::take(&mut sent.members);
                    *sent = Team {
                        members,
                        ..team.clone()
                    };
                }
                Op::AddMember(team, member, _) => {
                    for team in board.teams.values_mut() {
                        team.members.remove(member);
                    }
                    let team = board.teams.get_mut(team).unwrap();
                    team.members.insert(member.to_string());
                }
                Op::Score(objective, entry, value, right) => {
                    assert!(board.objectives.contains_key(objective));
                    board.scores.insert(
                        (objective.to_string(), entry.to_string()),
                        (value, right.clone()),
                    );
                }
                Op::Show(slot, objective) => {
                    board.slots.insert(slot, objective.to_string());
                }
                Op::Clear(slot) => {
                    board.slots.remove(&slot);
                }
            }
        }
        board
    }

    #[test]
    fn any_board_turns_into_any_other() {
        let mut tagged = sidebar("A", &[("one", 2), ("two", 1)]);
        tagged
            .teams
            .insert("red".into(), team("r", &["Alice", "Bob"]));
        let mut moved = sidebar("B", &[("one", 3)]);
        moved.teams.insert("blue".into(), team("b", &["Alice"]));
        moved
            .teams
            .insert("red".into(), team("new", &["Bob", "Carol"]));
        let mut other = Layer::default();
        other.teams.insert("blue".into(), team("b", &["Bob"]));

        let boards = [Layer::default(), tagged, moved, other];
        for old in &boards {
            for new in &boards {
                assert_eq!(&play(old, diff(old, new)), new, "{old:?}\n{new:?}");
            }
        }
    }

    #[test]
    fn an_unchanged_board_sends_nothing() {
        let mut layer = sidebar("A", &[("one", 1)]);
        layer.teams.insert("red".into(), team("r", &["Alice"]));
        assert!(diff(&layer, &layer.clone()).is_empty());
    }

    #[test]
    fn a_changed_line_is_one_call() {
        let mut old = sidebar("A", &[("one", 1), ("two", 2)]);
        old.teams.insert("line".into(), team("Online: 1", &["one"]));
        let mut new = old.clone();
        new.teams.insert("line".into(), team("Online: 2", &["one"]));
        assert_eq!(
            diff(&old, &new),
            [Op::UpdateTeam("line", &new.teams["line"])]
        );
    }

    #[test]
    fn a_sidebar_is_shown_only_once_it_is_built() {
        let new = sidebar("A", &[("one", 1)]);
        let empty = Layer::default();
        assert_eq!(
            diff(&empty, &new).last(),
            Some(&Op::Show(Slot::Sidebar, "side"))
        );
    }

    #[test]
    fn a_tag_gives_way_to_a_team_unless_told_not_to() {
        let players = ["Alice", "Bob"].map(|name| Tagged {
            name: name.to_string(),
            tag: Some(Tag {
                prefix: "&a[A] ".to_string(),
                suffix: String::new(),
                color: String::new(),
                visibility: "never".to_string(),
                collision: "always".to_string(),
            }),
            below_name: Some((7, Right::Number)),
            ..Tagged::default()
        });
        let teams = BTreeMap::from([("red".to_string(), team("r", &["Alice", "Pig"]))]);

        let config = Config::parse("belowname:\n  enabled: true\n").expect("valid");
        let layer = shared(&config, &players, &teams);
        assert_eq!(layer.teams["red"], teams["red"]);
        assert!(!layer.teams.contains_key(&tag_team("Alice")));
        let bob = &layer.teams[&tag_team("Bob")];
        assert_eq!(bob.color, NamedColor::Green);
        assert_eq!(bob.visibility, NametagVisibility::Never);
        assert!(bob.friendly_fire);
        assert_eq!(layer.slots.len(), 1);
        assert_eq!(layer.scores.len(), 2);

        let config = Config::parse("name-tags:\n  override-teams: true\n").expect("valid");
        let layer = shared(&config, &players, &teams);
        assert!(layer.teams.contains_key(&tag_team("Alice")));
        assert_eq!(
            layer.teams["red"].members,
            BTreeSet::from(["Pig".to_string()])
        );
        assert!(layer.has_ours());
        assert!(!shared(&config, &[], &teams).has_ours());
    }

    #[test]
    fn a_score_is_a_rounded_number_or_zero() {
        assert_eq!(score(" 1,234.6 "), 1235);
        assert_eq!(score("%kills%"), 0);
    }

    #[test]
    fn a_name_takes_its_own_colour_or_the_one_the_prefix_ends_in() {
        for (color, prefix, expected) in [
            ("red", "&a[A] ", NamedColor::Red),
            ("&9", "", NamedColor::Blue),
            ("#ff5050", "", NamedColor::Red),
            ("", "&7[&cOwner&7] &6", NamedColor::Gold),
            ("", "<gold>[A] ", NamedColor::Gold),
            ("", "plain ", NamedColor::White),
        ] {
            assert_eq!(name_colour(color, prefix), expected, "{color:?} {prefix:?}");
        }
    }
}

//! The sidebar.
//!
//! ## Every viewer has their own board
//!
//! The board comes from `java-player.get-scoreboard`, which belongs to one player. So
//! the title and the `lines:` are resolved **once per player, with that player as the
//! viewer**, and `%player%`, `%ping%` and `%group%` answer with the reader's own values.
//!
//! ## How a free-form line is built
//!
//! A sidebar row is `<team prefix><entry name><team suffix><number>`. The prefix and the
//! number format are `text-component`s, so they can be anything; the entry name is a
//! plain string that the host stores and echoes without looking up any player.
//!
//! That is what makes `lines:` expressible: one team per line, the rendered line as the
//! team prefix, and an invisible key as the entry name. The key is two `§` codes
//! carrying the line number plus a reset, which the client consumes rather than draws.
//! See [`line_key`] for why it is codes and not characters.
//!
//! What is here only describes the rows. [`crate::board`] sends them.

use std::collections::BTreeSet;

use pumpkin_plugin_api::{
    common::NamedColor,
    scoreboard::{CollisionRule, NametagVisibility, RenderType},
};

use crate::board::{Layer, Objective, Right, Slot, Team, Text};

/// The objective's name, as the host stores it.
///
/// Short because it is a protocol identifier the client sees, and because a long
/// name shows up in every vanilla `/scoreboard objectives` listing.
pub const OBJECTIVE: &str = "pumpkintab";

/// The host render type for a configured name, defaulting to `integer`.
pub fn render_type(name: &str) -> RenderType {
    match name.trim().to_ascii_lowercase().as_str() {
        "hearts" => RenderType::Hearts,
        _ => RenderType::Integer,
    }
}

/// The team name for line `index`.
///
/// Namespaced so a `/tab reload` that shortens `lines:` can find and remove the
/// teams the previous config left behind, without touching a group team.
pub fn line_team(index: usize) -> String {
    format!("pumpkintab_line_{index}")
}

/// The entry name that carries line `index`.
///
/// The row is `<team prefix><entry name>`, and the text goes in the prefix, so
/// the entry name has to render as nothing. This is TAB's scheme, taken from
/// `ScoreboardLineHolder`:
///
/// ```java
/// forcedPlayerNameStart = String.format("§%d§%d§r", (lineNumber / 10) % 10, lineNumber % 10);
/// ```
///
/// **Formatting codes, not characters.** The client parses and consumes them, so
/// nothing is drawn - unlike a zero-width space, which is a real glyph the client
/// has to render and may draw as a missing-character box.
///
/// Two properties fall out of the encoding, which is why TAB uses it:
///
/// - the digits make every key **unique**, so two lines that rendered identical
///   text stay two rows rather than collapsing into one;
/// - the digits also carry the **line number**, and the client sorts equal scores
///   by name, so the key pins each row to its configured position.
///
/// Note the two `§` are separate: `§01` would be the colour black followed by a
/// literal `1` on screen, which is not the same thing at all.
pub fn line_key(index: usize) -> String {
    let number = index + 1;
    format!("\u{a7}{}\u{a7}{}\u{a7}r", number / 10 % 10, number % 10)
}

/// One entry of `lines:`, parsed from TAB's syntax.
///
/// TAB writes a line as `<text>||<number format>||<score>` and splits on `||`,
/// so the three parts are independent and any of them may be absent:
///
/// ```yaml
/// lines:
///   - '* &eOnline&7:||%online%'      # text, and something on the right
///   - '||%ping%&8ms'                 # no text, just the right-hand value
///   - 'Plain text'                   # just text
///   - 'Left||||15'                   # text and a score, no number format
/// ```
pub struct Line<'a> {
    /// The left-hand text, which becomes the team prefix.
    pub text: &'a str,
    /// The right-hand text, which becomes the score's `number-format`.
    pub number_format: &'a str,
    /// An explicit score, overriding the positional default.
    pub score: Option<i32>,
    /// Configured as nothing at all, so it stays a blank row.
    ///
    /// TAB distinguishes this from a line whose placeholders happen to render
    /// empty: a line written `""` is a **spacer** and always shows, while a line
    /// that merely *resolves* to empty is hidden. Without that distinction a
    /// sidebar could not be spaced out at all.
    pub spacer: bool,
}

/// Parses one `lines:` entry.
///
/// A leading `Long|` is TAB's marker for putting the text in the entry name rather
/// than the prefix, to dodge the old 16-character holder limit. That limit is gone
/// in 1.13 and later, so the two paths are identical here and the marker is only
/// stripped, which means a TAB config pastes in unchanged.
pub fn parse_line(raw: &str) -> Line<'_> {
    let raw = raw.strip_prefix("Long|").unwrap_or(raw);
    let mut parts = raw.split("||");
    let text = parts.next().unwrap_or("");
    let number_format = parts.next().unwrap_or("");
    Line {
        text,
        number_format,
        // A score that is not a number is dropped rather than failing the whole
        // config: a typo in one line should not cost the admin every other line.
        score: parts.next().and_then(|part| part.trim().parse().ok()),
        spacer: text.is_empty() && number_format.is_empty(),
    }
}

/// The score for line `index`, unless the line set one itself.
///
/// `total` is every row on the board, lines and players together, so a line and a
/// player can never land on the same value.
pub fn line_score(line: &Line<'_>, index: usize, total: usize) -> i32 {
    line.score
        .unwrap_or_else(|| total.saturating_sub(index) as i32)
}

/// Whether a line should be on the board at all this refresh.
///
/// Hidden when it resolved to nothing and was not written as a spacer. TAB does the
/// same, so a conditional line can drop out and take its row with it.
pub fn is_visible(spacer: bool, rendered_text: &str, rendered_right: &str) -> bool {
    spacer || !rendered_text.is_empty() || !rendered_right.is_empty()
}

/// One line that is on the board this refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// Its position in `lines:`, which its row's key is made from.
    pub index: usize,
    pub text: String,
    pub right: String,
    pub score: i32,
}

/// One viewer's sidebar, as the part of their board it is.
///
/// `entry` is the row with the viewer's own name and the text beside it.
pub fn layer(
    title: String,
    hearts: bool,
    lines: Vec<Shown>,
    entry: Option<(&str, String)>,
) -> Layer {
    let mut layer = Layer::default();
    layer.objectives.insert(
        OBJECTIVE.to_string(),
        Objective {
            title,
            hearts,
            blank: true,
        },
    );
    layer.slots.insert(Slot::Sidebar, OBJECTIVE.to_string());
    for line in lines {
        let key = line_key(line.index);
        let right = if line.right.trim().is_empty() {
            Right::Blank
        } else {
            Right::Fixed(line.right)
        };
        layer
            .scores
            .insert((OBJECTIVE.to_string(), key.clone()), (line.score, right));
        layer.teams.insert(
            line_team(line.index),
            Team {
                members: BTreeSet::from([key]),
                prefix: Text::Template(line.text),
                suffix: Text::Template(String::new()),
                color: NamedColor::White,
                // As TAB does: nobody is ever in this team, so nothing about it may
                // touch a real player.
                visibility: NametagVisibility::Never,
                collision: CollisionRule::Never,
                friendly_fire: false,
                see_invisibles: false,
                yields: false,
            },
        );
    }
    // No row at all without a value: a row draws its entry name, which here is the
    // player's own.
    if let Some((name, right)) = entry.filter(|(_, right)| !right.trim().is_empty()) {
        layer.scores.insert(
            (OBJECTIVE.to_string(), name.to_string()),
            (player_value(0, 0, 1), Right::Fixed(right)),
        );
    }
    layer
}

/// The descending score for row `index` of `total`.
///
/// Highest first, because that is how a Java client sorts a sidebar. Ties are
/// broken by name by the client, so the values only have to be distinct.
///
/// A client with both `lines:` and players on it needs every value distinct
/// across *both* sets, so the two are numbered from one shared range rather than
/// each starting at its own count: lines take the top, players follow.
pub fn row_value(index: usize, total: usize) -> i32 {
    (total.saturating_sub(index)) as i32
}

/// The score for line `index`, given how many lines and players share the board.
///
/// The two sets are numbered from **one** range, lines taking the top, or they
/// both count from their own size and overlap.
pub fn line_value(index: usize, lines: usize, players: usize) -> i32 {
    row_value(index, lines + players)
}

/// The score for a player row, below every line.
pub fn player_value(index: usize, lines: usize, players: usize) -> i32 {
    row_value(lines + index, lines + players)
}

/// Whether every row on the board has a distinct score.
///
/// Two rows sharing a score are sorted by name by the client, which reorders the
/// sidebar for no reason the admin asked for.
pub fn scores_are_distinct(lines: usize, players: usize) -> bool {
    let mut values: Vec<i32> = (0..lines)
        .map(|index| line_value(index, lines, players))
        .chain((0..players).map(|index| player_value(index, lines, players)))
        .collect();
    let before = values.len();
    values.sort_unstable();
    values.dedup();
    values.len() == before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_highest_first() {
        assert_eq!(row_value(0, 4), 4);
        assert_eq!(row_value(3, 4), 1);
    }

    /// Two rows sharing a score are ordered by name by the client, which reshuffles
    /// the sidebar for no reason. The two row sets are numbered separately, so this
    /// is exactly where an off-by-one would hide.
    #[test]
    fn no_two_rows_share_a_score() {
        for lines in 0..6 {
            for players in 0..6 {
                assert!(
                    scores_are_distinct(lines, players),
                    "{lines} line(s) and {players} player(s) collide"
                );
            }
        }
    }

    #[test]
    fn a_line_parses_into_its_three_parts() {
        let line = parse_line("* &eOnline&7:||%online%||15");
        assert_eq!(line.text, "* &eOnline&7:");
        assert_eq!(line.number_format, "%online%");
        assert_eq!(line.score, Some(15));
        assert!(!line.spacer);
    }

    /// `||` is matched non-overlapping, so `||||` is two separators and leaves an
    /// empty middle. Same as TAB, which splits with a limit of -1.
    #[test]
    fn an_empty_middle_is_left_empty() {
        let line = parse_line("Left||||7");
        assert_eq!(line.text, "Left");
        assert_eq!(line.number_format, "");
        assert_eq!(line.score, Some(7));
    }

    #[test]
    fn every_part_is_optional() {
        let only_text = parse_line("Plain");
        assert_eq!(only_text.text, "Plain");
        assert_eq!(only_text.number_format, "");
        assert_eq!(only_text.score, None);

        let only_right = parse_line("||%ping%ms");
        assert_eq!(only_right.text, "");
        assert_eq!(only_right.number_format, "%ping%ms");

        let spacer = parse_line("");
        assert!(spacer.spacer);
    }

    #[test]
    fn an_unparseable_score_is_dropped_rather_than_failing_the_line() {
        let line = parse_line("Left||right||not-a-number");
        assert_eq!(line.text, "Left");
        assert_eq!(line.number_format, "right");
        assert_eq!(line.score, None);
    }

    /// TAB's marker exists to dodge a 16-character limit that 1.13 removed, so here
    /// it only has to come off. A TAB config has to paste in unchanged.
    #[test]
    fn the_long_marker_is_stripped() {
        let line = parse_line("Long|Some quite long text||%ping%");
        assert_eq!(line.text, "Some quite long text");
        assert_eq!(line.number_format, "%ping%");
    }

    /// The whole point of the distinction: a line written `""` is a spacer that must
    /// show, while a line that merely *resolves* to empty must disappear.
    #[test]
    fn a_configured_blank_line_survives_but_an_empty_result_does_not() {
        let spacer = parse_line("");
        assert!(is_visible(spacer.spacer, "", ""));

        let conditional = parse_line("%some_placeholder_that_is_off%");
        assert!(!is_visible(conditional.spacer, "", ""));

        assert!(is_visible(conditional.spacer, "&7Offline", ""));
        assert!(is_visible(conditional.spacer, "", "0"));
    }

    /// The key is two separate colour codes plus a reset, not the digits as text:
    /// `§01` would draw a literal `1`. Line numbers are 1-based, as in TAB.
    #[test]
    fn a_line_key_is_codes_not_text() {
        assert_eq!(line_key(0), "\u{a7}0\u{a7}1\u{a7}r");
        assert_eq!(line_key(8), "\u{a7}0\u{a7}9\u{a7}r");
        assert_eq!(line_key(9), "\u{a7}1\u{a7}0\u{a7}r");
        assert_eq!(line_key(10), "\u{a7}1\u{a7}1\u{a7}r");
        assert_eq!(line_key(14), "\u{a7}1\u{a7}5\u{a7}r");
    }

    /// Two lines rendering identical text must stay two rows, so every key differs.
    #[test]
    fn line_keys_are_distinct() {
        let keys: Vec<String> = (0..99).map(line_key).collect();
        let mut sorted = keys.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), keys.len(), "two lines share a key");
    }

    /// A key must never collide with a real player name, or a player would be pulled
    /// out of their group team and onto a line. A username is `[A-Za-z0-9_]`, and
    /// every key contains `§`, which is not in that set.
    #[test]
    fn a_line_key_could_not_be_a_player_name() {
        for index in 0..99 {
            let key = line_key(index);
            assert!(key.contains('\u{a7}'), "{key:?} carries no colour code");
            assert!(
                !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                "{key:?} is a legal player name"
            );
        }
    }

    /// Above 99 the two-digit encoding repeats, which is why TAB refuses to go there
    /// and so must the config check.
    #[test]
    fn line_keys_are_unique_only_up_to_tab_s_limit() {
        assert_eq!(line_key(0), line_key(100));
    }

    #[test]
    fn an_explicit_score_beats_the_positional_default() {
        let line = parse_line("Left||||7");
        assert_eq!(line_score(&line, 0, 5), 7);
    }

    #[test]
    fn without_one_a_line_scores_from_the_top_down() {
        let line = parse_line("Left");
        assert_eq!(line_score(&line, 0, 4), 4);
        assert_eq!(line_score(&line, 3, 4), 1);
    }

    #[test]
    fn render_types_map_onto_the_host_enum() {
        assert_eq!(render_type("integer"), RenderType::Integer);
        assert_eq!(render_type("hearts"), RenderType::Hearts);
        assert_eq!(render_type("HEARTS"), RenderType::Hearts);
    }

    #[test]
    fn an_unknown_render_type_falls_back_rather_than_failing() {
        assert_eq!(render_type("pixels"), RenderType::Integer);
    }

    #[test]
    fn a_sidebar_has_a_row_per_line_and_none_for_an_empty_entry() {
        let line = |index, text: &str, right: &str| Shown {
            index,
            text: text.to_string(),
            right: right.to_string(),
            score: 9 - index as i32,
        };
        let lines = vec![
            line(0, "Online", "5"),
            line(2, "same", ""),
            line(3, "same", ""),
        ];
        let build = |entry| layer("T".to_string(), false, lines.clone(), entry);

        let board = build(Some(("Steve", " ".to_string())));
        assert_eq!(board.scores.len(), 3);
        assert_eq!(board.teams.len(), 3);
        let score = |index| board.scores[&(OBJECTIVE.to_string(), line_key(index))].clone();
        assert_eq!(score(0), (9, Right::Fixed("5".to_string())));
        assert_eq!(score(2), (7, Right::Blank));

        let board = build(Some(("Steve", "20ms".to_string())));
        let own = &board.scores[&(OBJECTIVE.to_string(), "Steve".to_string())];
        assert!(board.scores.values().all(|row| row == own || row.0 > own.0));
        // The viewer is in no team of the sidebar's, which would decide who they can hurt.
        assert!(
            board
                .teams
                .values()
                .all(|team| !team.members.contains("Steve"))
        );
    }

    #[test]
    fn the_objective_name_is_short_and_protocol_safe() {
        assert!(OBJECTIVE.len() <= 16);
        assert!(
            OBJECTIVE
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        );
    }
}

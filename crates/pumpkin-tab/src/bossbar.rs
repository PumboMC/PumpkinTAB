//! The boss bar, or one per design and per player.
//!
//! By default everybody shares one bar per design, whose text has no player in it. With
//! `per-player: true` each player has their own, so `%player%` and `%ping%` work there.
//!
//! ## A bar is kept while anybody should see it
//!
//! `BossBar::new` pushes a new entry into the plugin's resource table, so a bar is made
//! once and then changed in place, and only when something about it changed. It goes away
//! when its last player does.
//!
//! ## The colour is a template, which is the point
//!
//! `color` goes through the same resolution as everything else, so an animation whose
//! frames are the bare words `RED`, `BLUE`, `GREEN` cycles the bar's colour. That is why
//! the result is matched against the colour names instead of being trusted.

use std::collections::{BTreeMap, BTreeSet};

use pumpkin_plugin_api::{
    Server,
    boss_bar::{BossBar, BossBarColor, BossBarDivision},
};
use tracing::warn;

use crate::text;

/// Every colour the host accepts, lower case, for matching and for the error
/// message.
///
/// The host's enum has exactly these seven (`boss-bar.wit:9`). There is no black
/// bossbar in the protocol, so a name that is not in this list can never be
/// reached, whatever the config asks for.
pub const COLOURS: [&str; 7] = ["pink", "blue", "red", "green", "yellow", "purple", "white"];

/// The host colour for a name, or [`None`] if the name is not one.
pub fn colour(name: &str) -> Option<BossBarColor> {
    // Trimmed and case-folded, because the value arrives from a template that may
    // have resolved an animation frame, and an animation's frames are written by
    // hand.
    match name.trim().to_ascii_lowercase().as_str() {
        "pink" => Some(BossBarColor::Pink),
        "blue" => Some(BossBarColor::Blue),
        "red" => Some(BossBarColor::Red),
        "green" => Some(BossBarColor::Green),
        "yellow" => Some(BossBarColor::Yellow),
        "purple" => Some(BossBarColor::Purple),
        "white" => Some(BossBarColor::White),
        _ => None,
    }
}

/// The host division for a configured name, defaulting to no division.
pub fn division(name: &str) -> BossBarDivision {
    match name.trim().to_ascii_lowercase().as_str() {
        "notches6" => BossBarDivision::Notches6,
        "notches10" => BossBarDivision::Notches10,
        "notches12" => BossBarDivision::Notches12,
        "notches20" => BossBarDivision::Notches20,
        _ => BossBarDivision::NoDivision,
    }
}

/// How full a bar is, from `40` for a percentage or `7/20` for a share.
pub fn progress(text: &str) -> Option<f32> {
    let number = |text: &str| {
        text.trim()
            .trim_end_matches('%')
            .replace(',', "")
            .parse::<f32>()
            .ok()
            .filter(|number| number.is_finite())
    };
    let share = match text.split_once('/') {
        Some((part, whole)) => {
            let whole = number(whole)?;
            if whole <= 0.0 {
                return None;
            }
            number(part)? / whole
        }
        None => number(text)? / 100.0,
    };
    Some(share.clamp(0.0, 1.0))
}

/// Which bar: the design's position, the main one being 0, and whose it is.
pub type Key = (usize, Option<String>);

/// Everything about a bar but who sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub title: String,
    /// The colour as resolved. One that is not a colour leaves the bar as it was.
    pub colour: String,
    pub health: f32,
    pub division: BossBarDivision,
}

/// A bar that exists, and what the host was last told about it.
pub struct Bar {
    pub handle: BossBar,
    look: Look,
    members: BTreeSet<String>,
}

/// Bars that should be up, and who should see each.
pub type Wanted = BTreeMap<Key, (Look, BTreeSet<String>)>;

/// Makes `bars` match `wanted`, calling the host only for what differs.
pub async fn show(bars: &mut BTreeMap<Key, Bar>, server: &Server, wanted: Wanted) {
    let stale: Vec<Key> = bars
        .keys()
        .filter(|key| !wanted.contains_key(key))
        .cloned()
        .collect();
    for key in stale {
        if let Some(bar) = bars.remove(&key) {
            bar.handle.remove_all().await;
        }
    }

    for (key, (look, viewers)) in wanted {
        let bar = match bars.entry(key) {
            std::collections::btree_map::Entry::Occupied(bar) => {
                let bar = bar.into_mut();
                bar.update(look).await;
                bar
            }
            std::collections::btree_map::Entry::Vacant(slot) => {
                let handle = BossBar::new(
                    text::component(&look.title),
                    known_colour(&look.colour).unwrap_or(BossBarColor::Pink),
                    look.division,
                );
                handle.set_health(look.health).await;
                slot.insert(Bar {
                    handle,
                    look,
                    members: BTreeSet::new(),
                })
            }
        };
        // Both calls take the player by value, so each needs a handle of its own.
        for name in bar.members.difference(&viewers) {
            if let Some(player) = server.get_player_by_name(name) {
                bar.handle.remove_player(player).await;
            }
        }
        for name in viewers.difference(&bar.members) {
            if let Some(player) = server.get_player_by_name(name) {
                bar.handle.add_player(player).await;
            }
        }
        bar.members = viewers;
    }
}

impl Bar {
    async fn update(&mut self, look: Look) {
        if self.look.title != look.title {
            self.handle.set_title(text::component(&look.title)).await;
        }
        if self.look.colour != look.colour
            && let Some(colour) = known_colour(&look.colour)
        {
            self.handle.set_color(colour).await;
        }
        if self.look.health != look.health {
            self.handle.set_health(look.health).await;
        }
        if self.look.division != look.division {
            self.handle.set_division(look.division).await;
        }
        self.look = look;
    }

    /// Forgets a player who left, or who is back and has to be added again.
    pub fn forget(&mut self, player: &str) {
        self.members.remove(player);
    }
}

fn known_colour(resolved: &str) -> Option<BossBarColor> {
    let found = colour(resolved);
    if found.is_none() {
        // Once, not once a second: a bad colour template is a config mistake and
        // repeating it every refresh would bury everything else in the log.
        static ONCE: std::sync::atomic::AtomicBool =
            const { std::sync::atomic::AtomicBool::new(false) };
        if !ONCE.swap(true, std::sync::atomic::Ordering::Relaxed) {
            warn!(
                "bossbar colour template resolved to '{resolved}', which is not a bossbar \
                 colour; expected one of {}. The bar keeps its last colour.",
                COLOURS.join(", ")
            );
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_host_colour_has_a_name() {
        // A name the host accepts but this list does not would be a colour an
        // animation could never reach.
        assert_eq!(COLOURS.len(), 7);
        for name in COLOURS {
            assert!(colour(name).is_some(), "{name} is listed but not matched");
        }
    }

    #[test]
    fn colour_names_are_matched_without_regard_to_case_or_space() {
        // The value arrives from a template, which may have resolved an
        // animation frame written by hand.
        assert_eq!(colour("RED"), Some(BossBarColor::Red));
        assert_eq!(colour("  blue  "), Some(BossBarColor::Blue));
        assert_eq!(colour("Light_Purple"), None);
    }

    #[test]
    fn an_unknown_colour_is_refused() {
        // A config mistake, and the bossbar feature says so rather than guessing.
        assert_eq!(colour("&cred"), None);
        assert_eq!(colour(""), None);
        assert_eq!(colour("orange"), None);
    }

    #[test]
    fn progress_is_a_percentage_or_a_share() {
        assert_eq!(progress("50"), Some(0.5));
        assert_eq!(progress(" 25% "), Some(0.25));
        assert_eq!(progress("5/20"), Some(0.25));
        assert_eq!(progress("250"), Some(1.0));
        assert_eq!(progress("-1"), Some(0.0));
        assert_eq!(progress("5/0"), None);
        assert_eq!(progress("%health%"), None);
        assert_eq!(progress(""), None);
    }

    #[test]
    fn divisions_map_onto_the_host_enum() {
        assert_eq!(division("no-division"), BossBarDivision::NoDivision);
        assert_eq!(division("notches6"), BossBarDivision::Notches6);
        assert_eq!(division("notches20"), BossBarDivision::Notches20);
        assert_eq!(division("NOTCHES10"), BossBarDivision::Notches10);
    }

    #[test]
    fn an_unknown_division_falls_back_rather_than_failing() {
        // `Config::problems` already reports a bad division; the feature must not
        // also refuse to build a bar over it.
        assert_eq!(division("notches7"), BossBarDivision::NoDivision);
    }
}

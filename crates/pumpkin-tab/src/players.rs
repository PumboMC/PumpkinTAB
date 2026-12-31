//! What each player chose with `/tab scoreboard`, `/tab bossbar` and `/tab actionbar`.
//!
//! Kept in `players.yml` beside the config, by UUID, and written only when somebody
//! changes something. A player who never did has no entry.

use std::{collections::BTreeMap, path::Path, sync::Mutex};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::state::recover;

pub const PLAYERS_FILE: &str = "players.yml";

static CHOICES: Mutex<BTreeMap<String, Choice>> = Mutex::new(BTreeMap::new());

fn shown() -> bool {
    true
}

fn is_shown(value: &bool) -> bool {
    *value
}

/// One player's choices. The default is to see everything the config gives them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    #[serde(default = "shown", skip_serializing_if = "is_shown")]
    pub scoreboard: bool,
    #[serde(default = "shown", skip_serializing_if = "is_shown")]
    pub bossbar: bool,
    #[serde(default = "shown", skip_serializing_if = "is_shown")]
    pub actionbar: bool,
    /// The scoreboard design picked by name, whatever its condition says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design: Option<String>,
}

impl Default for Choice {
    fn default() -> Self {
        Self {
            scoreboard: true,
            bossbar: true,
            actionbar: true,
            design: None,
        }
    }
}

/// Something a player can hide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    Scoreboard,
    BossBar,
    ActionBar,
}

impl Feature {
    pub fn name(self) -> &'static str {
        match self {
            Self::Scoreboard => "scoreboard",
            Self::BossBar => "bossbar",
            Self::ActionBar => "actionbar",
        }
    }
}

impl Choice {
    /// Sets `feature`, or flips it for [`None`], and returns what it is now.
    pub fn set(&mut self, feature: Feature, wanted: Option<bool>) -> bool {
        let slot = match feature {
            Feature::Scoreboard => &mut self.scoreboard,
            Feature::BossBar => &mut self.bossbar,
            Feature::ActionBar => &mut self.actionbar,
        };
        *slot = wanted.unwrap_or(!*slot);
        let now = *slot;
        if feature == Feature::Scoreboard {
            self.design = None;
        }
        now
    }
}

pub fn get(uuid: &str) -> Choice {
    recover(CHOICES.lock())
        .get(uuid)
        .cloned()
        .unwrap_or_default()
}

/// Reads the file, or starts empty. A file that does not parse is moved aside, so the
/// next change does not overwrite something that could be repaired.
pub fn load(folder: &str) {
    let path = Path::new(folder).join(PLAYERS_FILE);
    let choices = match std::fs::read_to_string(&path) {
        Ok(text) => read(&text).unwrap_or_else(|error| {
            let aside = path.with_extension("yml.broken");
            warn!(
                "{PLAYERS_FILE} is not valid ({error}); it is kept as {}, and every player is \
                 back to seeing everything",
                aside.display()
            );
            let _ = std::fs::rename(&path, aside);
            BTreeMap::new()
        }),
        Err(_) => BTreeMap::new(),
    };
    *recover(CHOICES.lock()) = choices;
}

fn read(text: &str) -> Result<BTreeMap<String, Choice>, String> {
    serde_norway::from_str::<Option<BTreeMap<String, Choice>>>(text)
        .map(Option::unwrap_or_default)
        .map_err(|error| error.to_string())
}

/// Changes one player's choices and saves the file.
///
/// # Errors
/// If the file could not be written. The change still holds until a restart.
pub fn change<R>(
    folder: &str,
    uuid: &str,
    change: impl FnOnce(&mut Choice) -> R,
) -> Result<R, (R, String)> {
    let (result, snapshot) = {
        let mut choices = recover(CHOICES.lock());
        let choice = choices.entry(uuid.to_string()).or_default();
        let before = choice.clone();
        let result = change(choice);
        if *choice == before && before != Choice::default() {
            return Ok(result);
        }
        if *choice == Choice::default() {
            choices.remove(uuid);
            if before == Choice::default() {
                return Ok(result);
            }
        }
        (result, choices.clone())
    };
    match save(folder, &snapshot) {
        Ok(()) => Ok(result),
        Err(error) => Err((result, error)),
    }
}

/// Written to a second file and renamed, so a crash half way leaves the old one.
fn save(folder: &str, choices: &BTreeMap<String, Choice>) -> Result<(), String> {
    let path = Path::new(folder).join(PLAYERS_FILE);
    let next = path.with_extension("yml.tmp");
    let text = serde_norway::to_string(choices).map_err(|error| error.to_string())?;
    std::fs::write(&next, text)
        .and_then(|()| std::fs::rename(&next, &path))
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_survives_a_restart_and_a_default_is_not_written() {
        let folder =
            std::env::temp_dir().join(format!("pumpkintab-players-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("the temp folder can be created");
        let folder = folder.to_str().expect("a path");
        let written = || std::fs::read_to_string(Path::new(folder).join(PLAYERS_FILE));

        assert_eq!(
            change(folder, "a", |choice| choice
                .set(Feature::BossBar, Some(true))),
            Ok(true)
        );
        assert!(written().is_err(), "nothing changed, so nothing is written");

        assert_eq!(
            change(folder, "a", |choice| choice.set(Feature::Scoreboard, None)),
            Ok(false)
        );
        *recover(CHOICES.lock()) = BTreeMap::new();
        load(folder);
        assert!(!get("a").scoreboard);
        assert!(get("a").bossbar);
        assert_eq!(get("b"), Choice::default());

        assert_eq!(
            change(folder, "a", |choice| choice.set(Feature::Scoreboard, None)),
            Ok(true)
        );
        assert_eq!(read(&written().expect("written")), Ok(BTreeMap::new()));

        std::fs::write(Path::new(folder).join(PLAYERS_FILE), "a: [").expect("writes");
        load(folder);
        assert_eq!(get("a"), Choice::default());
        assert!(Path::new(folder).join("players.yml.broken").exists());

        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn switching_the_scoreboard_forgets_a_picked_design() {
        let mut choice = Choice {
            design: Some("staff".to_string()),
            ..Choice::default()
        };
        assert!(!choice.set(Feature::BossBar, None));
        assert!(choice.design.is_some());
        assert!(choice.set(Feature::Scoreboard, Some(true)));
        assert_eq!(choice.design, None);
    }
}

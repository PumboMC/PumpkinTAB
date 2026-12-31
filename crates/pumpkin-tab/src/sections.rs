//! The optional parts of `config.yml`: designs, name tags, objectives, the action bar.
//!
//! These read leniently. The older sections refuse an unknown key, and a refused
//! config stops the plugin from starting, which is too much to lose over a typo in a
//! feature that is off by default. Here a section or a list entry that does not
//! parse is left out, and [`crate::config::Config::problems`] says so by name.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};
use serde_norway::Value;

/// A setting that falls back to its default when it does not parse.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lenient<T> {
    pub value: T,
    /// The parser's message, when the value was replaced by the default.
    pub problem: Option<String>,
}

impl<T> std::ops::Deref for Lenient<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T: Serialize> Serialize for Lenient<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.value.serialize(serializer)
    }
}

impl<'de, T: DeserializeOwned + Default> Deserialize<'de> for Lenient<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        if value.is_null() {
            return Ok(Self::default());
        }
        Ok(match serde_norway::from_value(value) {
            Ok(value) => Self {
                value,
                problem: None,
            },
            Err(error) => Self {
                value: T::default(),
                problem: Some(error.to_string()),
            },
        })
    }
}

/// A list where an entry that does not parse is left out on its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Entries<T> {
    pub items: Vec<T>,
    pub problems: Vec<String>,
}

impl<T> Default for Entries<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            problems: Vec::new(),
        }
    }
}

impl<T> std::ops::Deref for Entries<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.items
    }
}

impl<T: Serialize> Serialize for Entries<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.items.serialize(serializer)
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for Entries<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut entries = Self::default();
        match Value::deserialize(deserializer)? {
            Value::Null => {}
            Value::Sequence(list) => {
                for (index, value) in list.into_iter().enumerate() {
                    match serde_norway::from_value(value) {
                        Ok(item) => entries.items.push(item),
                        Err(error) => entries
                            .problems
                            .push(format!("entry {} is ignored: {error}", index + 1)),
                    }
                }
            }
            _ => entries.problems.push("expected a list".to_string()),
        }
        Ok(entries)
    }
}

/// When a design applies: every listed test has to hold. Empty always holds.
///
/// Written as one string, with `;` between tests, or as a list. See
/// [`crate::condition`] for what a test can be.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct When(pub Vec<String>);

impl When {
    pub fn new(text: &str) -> Self {
        Self(
            text.split(';')
                .map(str::trim)
                .filter(|test| !test.is_empty())
                .map(str::to_string)
                .collect(),
        )
    }
}

impl<'de> Deserialize<'de> for When {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            One(String),
            Many(Vec<String>),
        }
        Ok(match Option::<Written>::deserialize(deserializer)? {
            None => Self::default(),
            Some(Written::One(text)) => Self::new(&text),
            Some(Written::Many(list)) => {
                Self(list.iter().flat_map(|text| Self::new(text).0).collect())
            }
        })
    }
}

/// A header and footer for some players. A part left out comes from the main one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct HeaderFooterDesign {
    pub name: String,
    pub condition: When,
    pub header: Option<Vec<String>>,
    pub footer: Option<Vec<String>>,
}

/// A tab-list name format for some players.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct FormatDesign {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub condition: When,
    pub format: String,
}

/// A sidebar for some players. A part left out comes from the main one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct ScoreboardDesign {
    /// What `/tab scoreboard show <name>` calls it.
    pub name: String,
    pub condition: When,
    pub title: Option<String>,
    pub lines: Option<Vec<String>>,
    pub entry: Option<String>,
}

/// A boss bar for some players. A part left out comes from the main one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct BossBarDesign {
    pub name: String,
    pub condition: When,
    pub title: Option<String>,
    pub color: Option<String>,
    pub health: Option<f32>,
    pub progress: Option<String>,
    pub division: Option<String>,
}

/// An action bar text for some players.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct ActionBarDesign {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub condition: When,
    pub text: String,
}

/// The line above the hotbar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct ActionBar {
    pub enabled: bool,
    /// How often the text is worked out again. See [`Self::ticks`].
    pub interval_ticks: u64,
    pub text: String,
    pub disabled_worlds: Vec<String>,
    pub designs: Entries<ActionBarDesign>,
}

impl Default for ActionBar {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_ticks: 20,
            text: String::new(),
            disabled_worlds: Vec::new(),
            designs: Entries::default(),
        }
    }
}

/// The longest action bar interval. A client starts to fade the text 40 ticks after it
/// arrives, so a slower loop could not keep it up.
pub const MAX_ACTION_BAR_TICKS: u64 = 30;

impl ActionBar {
    pub fn ticks(&self) -> u64 {
        self.interval_ticks.clamp(1, MAX_ACTION_BAR_TICKS)
    }

    pub fn applies_in(&self, world: &str) -> bool {
        self.enabled && !listed(&self.disabled_worlds, world)
    }
}

/// How chat is written, when this plugin sends it instead of the server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct Chat {
    pub enabled: bool,
    pub format: String,
    /// Shown over the sender's name, one entry per line. Empty shows nothing.
    pub name_hover: Vec<String>,
    /// `action:value` for a click on the sender's name. Empty does nothing.
    pub name_click: String,
    /// Whether a message only reaches the sender's world.
    pub per_world: bool,
    /// Told to a sender whose local or per-world message reached nobody.
    pub nobody_heard: String,
    pub local: LocalChat,
    pub links: Links,
    pub mentions: Mentions,
    pub designs: Entries<ChatDesign>,
}

impl Default for Chat {
    fn default() -> Self {
        Self {
            enabled: false,
            format: "%perm_prefix%%player%&7: &f%message%".to_string(),
            name_hover: Vec::new(),
            name_click: String::new(),
            per_world: false,
            nobody_heard: "&7Nobody heard you.".to_string(),
            local: LocalChat::default(),
            links: Links::default(),
            mentions: Mentions::default(),
            designs: Entries::default(),
        }
    }
}

/// What a click on a name can do, as `name-click` spells it.
pub const CLICK_ACTIONS: [&str; 4] = [
    "suggest_command",
    "run_command",
    "open_url",
    "copy_to_clipboard",
];

/// Chat that only reaches players nearby.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct LocalChat {
    /// In blocks. 0 is off.
    pub radius: f64,
    /// What a message starts with to reach everybody anyway.
    pub global_prefix: String,
    /// What `%scope%` shows for each kind of message.
    pub local_tag: String,
    pub global_tag: String,
}

impl Default for LocalChat {
    fn default() -> Self {
        Self {
            radius: 0.0,
            global_prefix: "!".to_string(),
            local_tag: String::new(),
            global_tag: String::new(),
        }
    }
}

/// Clickable web addresses in chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct Links {
    pub enabled: bool,
    pub format: String,
}

impl Default for Links {
    fn default() -> Self {
        Self {
            enabled: true,
            format: "<underlined>%link%".to_string(),
        }
    }
}

/// Highlighting a player's own name for them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct Mentions {
    pub enabled: bool,
    pub format: String,
    /// Empty plays nothing.
    pub sound: String,
}

impl Default for Mentions {
    fn default() -> Self {
        Self {
            enabled: true,
            format: "<yellow>%mention%".to_string(),
            sound: "minecraft:entity.experience_orb.pickup".to_string(),
        }
    }
}

/// A chat format for some players. A part left out comes from the main one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct ChatDesign {
    pub name: String,
    pub condition: When,
    pub format: Option<String>,
    pub name_hover: Option<Vec<String>>,
    pub name_click: Option<String>,
}

/// The messages for joining and leaving. An empty one stays the server's own.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct JoinQuit {
    pub join: String,
    pub quit: String,
}

/// Whether `world` is in a `disabled-worlds` list.
pub fn listed(worlds: &[String], world: &str) -> bool {
    worlds.iter().any(|name| name.eq_ignore_ascii_case(world))
}

/// The text around a player's name above their head.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct NameTags {
    pub enabled: bool,
    pub prefix: String,
    pub suffix: String,
    /// The colour of the name itself. Empty takes the colour the prefix ends in.
    pub color: String,
    pub visibility: String,
    pub collision: String,
    /// Whether a player in a team made with `/team` gets the tag anyway.
    pub override_teams: bool,
    pub disabled_worlds: Vec<String>,
    pub designs: Entries<NameTagDesign>,
}

impl Default for NameTags {
    fn default() -> Self {
        Self {
            enabled: false,
            prefix: "%perm_prefix%".to_string(),
            suffix: String::new(),
            color: String::new(),
            visibility: "always".to_string(),
            collision: "always".to_string(),
            override_teams: false,
            disabled_worlds: Vec::new(),
            designs: Entries::default(),
        }
    }
}

impl NameTags {
    pub fn applies_in(&self, world: &str) -> bool {
        self.enabled && !listed(&self.disabled_worlds, world)
    }
}

/// A name tag for some players. A part left out comes from the main one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct NameTagDesign {
    pub name: String,
    pub condition: When,
    pub prefix: Option<String>,
    pub suffix: Option<String>,
    pub color: Option<String>,
    pub visibility: Option<String>,
    pub collision: Option<String>,
}

pub const VISIBILITIES: [&str; 4] = [
    "always",
    "never",
    "hide-for-other-teams",
    "hide-for-own-team",
];
pub const COLLISIONS: [&str; 4] = ["always", "never", "push-other-teams", "push-own-team"];

/// A number per player: under the name tag, or beside the name in the tab list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct Objective {
    pub enabled: bool,
    /// Drawn after the number under a name tag. The tab list does not show it.
    pub title: String,
    pub value: String,
    /// Text drawn instead of the number, for a client on 1.20.3 or newer.
    pub display: String,
    pub render_type: String,
    pub disabled_worlds: Vec<String>,
}

impl Default for Objective {
    fn default() -> Self {
        Self {
            enabled: false,
            title: String::new(),
            value: "0".to_string(),
            display: String::new(),
            render_type: "integer".to_string(),
            disabled_worlds: Vec::new(),
        }
    }
}

impl Objective {
    pub fn applies_in(&self, world: &str) -> bool {
        self.enabled && !listed(&self.disabled_worlds, world)
    }
}

/// The colours behind `%pingcolor%` and `%coloredping%`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct PingColors {
    /// The colour for a ping up to and including each limit.
    pub up_to: BTreeMap<u32, String>,
    pub above: String,
}

impl Default for PingColors {
    fn default() -> Self {
        Self {
            up_to: [(80, "&a"), (160, "&e"), (300, "&6")]
                .map(|(limit, colour)| (limit, colour.to_string()))
                .into(),
            above: "&c".to_string(),
        }
    }
}

impl PingColors {
    pub fn colour(&self, ping: u32) -> &str {
        self.up_to
            .range(ping..)
            .next()
            .map_or(&self.above, |(_, colour)| colour)
    }
}

/// How `%time%` and `%date%` are written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct Time {
    /// `+07:00`, `-5`. Empty uses `utc-offset-hours`.
    pub offset: String,
    pub time_format: String,
    pub date_format: String,
}

impl Default for Time {
    fn default() -> Self {
        Self {
            offset: String::new(),
            time_format: "HH:mm:ss".to_string(),
            date_format: "yyyy-MM-dd".to_string(),
        }
    }
}

impl Time {
    /// The offset in minutes, or [`None`] if it cannot be read.
    pub fn offset_minutes(&self) -> Option<i64> {
        let text = self.offset.trim();
        let (sign, digits) = match text.strip_prefix('-') {
            Some(rest) => (-1, rest),
            None => (1, text.strip_prefix('+').unwrap_or(text)),
        };
        let (hours, minutes) = digits.split_once(':').unwrap_or((digits, "0"));
        let (hours, minutes): (u8, u8) = (hours.parse().ok()?, minutes.parse().ok()?);
        (hours <= 18 && minutes < 60).then(|| sign * (i64::from(hours) * 60 + i64::from(minutes)))
    }
}

/// What a placeholder's value is swapped for, by placeholder and then by value.
///
/// A key can be a value, a range such as `0-50`, or `else`. YAML reads a bare `true`
/// or `5` as something other than text, so both sides accept any scalar.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Replacements(pub BTreeMap<String, BTreeMap<String, String>>);

impl<'de> Deserialize<'de> for Replacements {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;

        fn scalar(value: &Value) -> Option<String> {
            match value {
                Value::Null => Some(String::new()),
                Value::Bool(value) => Some(value.to_string()),
                Value::Number(value) => Some(value.to_string()),
                Value::String(value) => Some(value.clone()),
                _ => None,
            }
        }

        let mut all = BTreeMap::new();
        for (name, values) in BTreeMap::<String, serde_norway::Mapping>::deserialize(deserializer)
            .map_err(|_| {
            Error::custom("expected a placeholder with a `value: text` list under it")
        })? {
            let mut map = BTreeMap::new();
            for (from, to) in values {
                let (Some(from), Some(to)) = (scalar(&from), scalar(&to)) else {
                    return Err(Error::custom(format!(
                        "{name} has an entry that is not text"
                    )));
                };
                map.insert(from, to);
            }
            all.insert(name.trim_matches('%').to_string(), map);
        }
        Ok(Self(all))
    }
}

impl Replacements {
    /// The text shown for `value` of `name`, which is `value` itself when nothing matches.
    pub fn apply(&self, name: &str, value: String) -> String {
        let Some(map) = self.0.get(name) else {
            return value;
        };
        let found = map.get(&value).or_else(|| {
            value
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(|number| {
                    map.iter().find(|(key, _)| {
                        key.split_once('-')
                            .and_then(|(low, high)| {
                                Some((low.trim().parse().ok()?, high.trim().parse().ok()?))
                            })
                            .is_some_and(|(low, high): (f64, f64)| (low..=high).contains(&number))
                    })
                })
                .map(|(_, text)| text)
                .or_else(|| map.get("else"))
        });
        match found {
            Some(text) if text.contains("%value%") => text.replace("%value%", &value),
            Some(text) => text.clone(),
            None => value,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn a_broken_new_section_is_left_out_and_named() {
        let config = Config::parse(
            "groups: [default]\nname-tags:\n  enabled: true\n  prefx: 'x'\naction-bar: 5\n\
             tab-list:\n  format: '%player%'\n",
        )
        .expect("a typo in a new section must not cost the whole config");
        assert!(!config.name_tags.enabled);
        let problems = config.problems().join("\n");
        assert!(
            problems.contains("name-tags") && problems.contains("prefx"),
            "{problems}"
        );
        assert!(problems.contains("action-bar"), "{problems}");
    }

    #[test]
    fn one_broken_design_does_not_cost_the_others() {
        let config = Config::parse(
            "groups: [default]\nheader-footer:\n  designs:\n    - condtion: x\n    \
             - condition: 'world:lobby'\n      header: ['a']\n",
        )
        .expect("valid");
        assert_eq!(config.header_footer.designs.len(), 1);
        assert!(
            config
                .problems()
                .iter()
                .any(|problem| problem.contains("header-footer.designs")
                    && problem.contains("entry 1")),
            "{:?}",
            config.problems()
        );
    }

    #[test]
    fn a_condition_is_a_string_or_a_list() {
        let read = |text: &str| serde_norway::from_str::<When>(text).expect("valid").0;
        assert_eq!(read("'world:a; group:b'"), ["world:a", "group:b"]);
        assert_eq!(read("['world:a', 'group:b']"), ["world:a", "group:b"]);
        assert!(read("''").is_empty());
    }

    #[test]
    fn replacements_match_a_value_a_range_and_else() {
        let map: Replacements = serde_norway::from_str(
            "'%world%':\n  world: '&aOverworld'\nbedrock:\n  true: BE\n  false: ''\n\
             ping:\n  0-50: 'good %value%'\n  else: bad\n",
        )
        .expect("valid");
        let apply = |name: &str, value: &str| map.apply(name, value.to_string());
        assert_eq!(apply("world", "world"), "&aOverworld");
        assert_eq!(apply("world", "nether"), "nether");
        assert_eq!(apply("bedrock", "true"), "BE");
        assert_eq!(apply("bedrock", "false"), "");
        assert_eq!(apply("ping", "50"), "good 50");
        assert_eq!(apply("ping", "51"), "bad");
        assert_eq!(apply("other", "x"), "x");
    }

    #[test]
    fn ping_colours_follow_the_limits() {
        let colours = PingColors::default();
        assert_eq!(colours.colour(80), "&a");
        assert_eq!(colours.colour(81), "&e");
        assert_eq!(colours.colour(1000), "&c");
    }

    #[test]
    fn offsets_are_read_with_and_without_minutes() {
        let minutes = |offset: &str| {
            Time {
                offset: offset.to_string(),
                ..Time::default()
            }
            .offset_minutes()
        };
        assert_eq!(minutes("+07:00"), Some(420));
        assert_eq!(minutes("-3:30"), Some(-210));
        assert_eq!(minutes("5"), Some(300));
        assert_eq!(minutes("Berlin"), None);
        assert_eq!(minutes("+99"), None);
    }

    #[test]
    fn an_action_bar_interval_stays_inside_the_fade() {
        let ticks = |interval_ticks| {
            ActionBar {
                interval_ticks,
                ..ActionBar::default()
            }
            .ticks()
        };
        assert_eq!((ticks(0), ticks(10), ticks(500)), (1, 10, 30));
    }
}

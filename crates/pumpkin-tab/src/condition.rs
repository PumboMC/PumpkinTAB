//! Choosing a design: which of a section's `designs:` a player gets.
//!
//! A design's `condition:` is one or more tests, and each is one of:
//!
//! - `world:lobby,arena*` or `!world:lobby` - a world name, `*` matching any ending;
//! - `group:owner,admin` or `!group:default` - the group the player is shown as;
//! - the name of an entry in `conditions:`, or `!name`;
//! - any expression an entry in `conditions:` takes, such as `%ping%<100` or
//!   `permission:my.node`.
//!
//! The first design whose tests all hold wins. A test that cannot be decided does
//! not hold.

use std::collections::BTreeSet;

use crate::{
    config::Config,
    render::{Expression, View, is_local, placeholder_names},
    sections::When,
    sorting,
};

enum Test<'a> {
    World(&'a str),
    Group(&'a str),
    Named(&'a str),
    Expression(Expression),
}

/// The test `text` spells, and whether it has to hold.
fn read<'a>(config: &Config, text: &'a str) -> (Test<'a>, bool) {
    let (rest, wanted) = match text.strip_prefix('!') {
        Some(rest) => (rest.trim_start(), false),
        None => (text, true),
    };
    if let Some(names) = rest.strip_prefix("world:") {
        return (Test::World(names), wanted);
    }
    if let Some(names) = rest.strip_prefix("group:") {
        return (Test::Group(names), wanted);
    }
    if config.conditions.contains_key(rest) {
        return (Test::Named(rest), wanted);
    }
    // `!permission:` is spelled with the mark, so an expression keeps the whole text.
    (Test::Expression(Expression::new(text)), true)
}

/// Whether `name` is in a comma separated list, where a trailing `*` matches any ending.
fn in_list(list: &str, name: &str) -> bool {
    list.split(',').any(|entry| {
        let entry = entry.trim();
        match entry.strip_suffix('*') {
            Some(start) => name
                .get(..start.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(start)),
            None => name.eq_ignore_ascii_case(entry),
        }
    })
}

/// Whether every test holds for the viewer.
pub fn holds(when: &When, view: &View<'_>) -> bool {
    when.0.iter().all(|text| {
        let (test, wanted) = read(view.config, text);
        let held = match test {
            Test::World(names) => view.raw("world").map(|world| in_list(names, &world)),
            Test::Group(names) => view.group.map(|group| in_list(names, group)),
            Test::Named(name) => view.config.conditions[name].test(view),
            Test::Expression(expression) => expression.test(view),
        };
        held == Some(wanted)
    })
}

/// The first design that applies.
pub fn first<'a, T>(
    designs: &'a [T],
    condition: impl Fn(&T) -> &When,
    view: &View<'_>,
) -> Option<(usize, &'a T)> {
    designs
        .iter()
        .enumerate()
        .find(|(_, design)| holds(condition(design), view))
}

/// What is wrong with a design's condition.
pub fn problems(config: &Config, when: &When) -> Vec<String> {
    when.0
        .iter()
        .filter_map(|text| match read(config, text).0 {
            Test::Group(names) => names
                .split(',')
                .map(str::trim)
                .find(|name| {
                    !name.ends_with('*')
                        && *name != crate::config::DEFAULT_GROUP
                        && !config.groups.iter().any(|group| group == name)
                })
                .map(|name| format!("group '{name}' is not in `groups`")),
            Test::Expression(expression) => expression.problem(),
            _ => None,
        })
        .collect()
}

/// What a refresh has to ask for before anything can be rendered, worked out once per
/// load instead of once per player.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// Every permission node a condition or a sorting rule checks.
    pub nodes: BTreeSet<String>,
    /// Placeholders this plugin does not answer but has to know the value of, for a
    /// design's condition, a sorting rule, a fallback or a replacement.
    pub foreign: BTreeSet<String>,
    pub sorting: Vec<sorting::Rule>,
}

impl Plan {
    /// For a refresh.
    pub fn new(config: &Config) -> Self {
        let mut wanted = Vec::new();
        for (_, template) in config.templates() {
            for name in placeholder_names(template) {
                if name.contains('|') {
                    wanted.push(name);
                }
            }
        }
        let rules = sorting::rules(&config.sorting_rules).0;
        Self::build(config, config.whens(), rules, wanted)
    }

    /// For chat and the join and quit messages, whose values are all asked for by name so
    /// that each can be checked before it goes into the line.
    pub fn chat(config: &Config) -> Self {
        let wanted = config
            .chat_templates()
            .into_iter()
            .flat_map(|(_, template)| placeholder_names(template))
            .filter(|name| !matches!(name.as_str(), "message" | "scope"))
            .collect();
        Self::build(config, config.chat_whens(), Vec::new(), wanted)
    }

    fn build(
        config: &Config,
        whens: Vec<(String, &When)>,
        sorting: Vec<sorting::Rule>,
        mut wanted: Vec<String>,
    ) -> Self {
        let mut plan = Self {
            sorting,
            ..Self::default()
        };
        for condition in config.conditions.values() {
            for expression in &condition.conditions {
                plan.nodes.extend(expression.node());
                if *config.conditions_use_pie {
                    wanted.extend(placeholder_names(expression.as_str()));
                }
            }
        }
        for (_, when) in whens {
            for text in &when.0 {
                match read(config, text).0 {
                    Test::Expression(expression) => {
                        plan.nodes.extend(expression.node());
                        wanted.extend(placeholder_names(text));
                    }
                    Test::Named(name) => wanted.push(format!("condition:{name}")),
                    _ => {}
                }
            }
        }
        for rule in &plan.sorting {
            plan.nodes.extend(rule.nodes().iter().cloned());
            wanted.extend(rule.placeholder().map(str::to_string));
        }
        wanted.extend(config.placeholder_replacements.0.keys().cloned());

        // A named condition brings in what its own expressions read, however deep.
        let mut seen = BTreeSet::new();
        while let Some(name) = wanted.pop() {
            let name = name.split_once('|').map_or(name.as_str(), |(name, _)| name);
            if !seen.insert(name.to_string()) {
                continue;
            }
            if let Some(condition) = name.strip_prefix("condition:") {
                for expression in config
                    .conditions
                    .get(condition)
                    .into_iter()
                    .flat_map(|condition| &condition.conditions)
                {
                    wanted.extend(placeholder_names(expression.as_str()));
                }
            } else if !is_local(name) {
                plan.foreign.insert(name.to_string());
            }
        }
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(config: &Config) -> View<'_> {
        View {
            group: Some("admin"),
            ..View::shared(config, crate::render::Clock::start(), None)
        }
    }

    fn check(config: &Config, text: &str) -> bool {
        holds(&When::new(text), &view(config))
    }

    #[test]
    fn groups_names_and_expressions_are_told_apart() {
        let config = Config::parse(
            "groups: [admin, default]\nconditions:\n  yes:\n    conditions: ['1=1']\n  \
             no:\n    conditions: ['1=2']\n",
        )
        .expect("valid");
        for (text, expected) in [
            ("", true),
            ("group:owner,admin", true),
            ("group:Adm*", true),
            ("!group:admin", false),
            ("group:default", false),
            ("yes", true),
            ("!yes", false),
            ("no", false),
            ("yes; group:admin", true),
            ("yes; group:default", false),
            ("%group%=admin", true),
            ("5>3", true),
            // Nobody to ask, so neither spelling holds.
            ("world:lobby", false),
            ("!world:lobby", false),
            ("permission:a.b", false),
            ("nonsense", false),
        ] {
            assert_eq!(check(&config, text), expected, "{text}");
        }
    }

    #[test]
    fn the_first_design_that_applies_wins() {
        let config = Config::parse("groups: [admin]\n").expect("valid");
        let designs = ["group:other", "group:admin", ""].map(When::new);
        assert_eq!(
            first(&designs, |when| when, &view(&config)).map(|(index, _)| index),
            Some(1)
        );
        assert!(first(&designs[..1], |when| when, &view(&config)).is_none());
    }

    #[test]
    fn a_condition_that_cannot_work_is_reported() {
        let config = Config::parse("groups: [admin, default]\n").expect("valid");
        let count = |text: &str| problems(&config, &When::new(text)).len();
        assert_eq!(count("group:admin; world:x; %ping%<5; permission:a"), 0);
        assert_eq!(count("group:admni"), 1);
        assert_eq!(count("misspelt-condition"), 1);
    }

    #[test]
    fn in_list_matches_case_insensitively_and_wildcards_without_utf8_panics() {
        assert!(in_list("lobby, arena*", "LOBBY"));
        assert!(in_list("lobby, arena*", "Arena_01"));
        assert!(!in_list("lobby, arena*", "world"));
        assert!(in_list("*", "anything"));
        assert!(in_list("é*", "élan"));
        assert!(!in_list("a*", "é"));
        assert!(in_list("A*", "aé"));
        assert!(in_list("a, , b", ""));
    }

    #[test]
    fn the_plan_asks_only_for_what_new_settings_need() {
        // A config with none of the new settings must not cost a second message, and
        // its conditions must go on comparing exactly what they did.
        let old = Config::parse(
            "conditions:\n  a:\n    conditions: ['%perm_group%=admin', 'permission:x.y']\n\
             tab-list:\n  format: '%perm_prefix%%condition:a%'\n",
        )
        .expect("valid");
        let plan = Plan::new(&old);
        assert!(plan.foreign.is_empty(), "{plan:?}");
        assert_eq!(plan.nodes, BTreeSet::from(["x.y".to_string()]));

        let new = Config::parse(
            "conditions:\n  a:\n    conditions: ['%perm_group%=admin']\n  b:\n    \
             conditions: ['%condition:a%=true']\n\
             tab-list:\n  format: '%eco_balance|0%%online|0%'\n  designs:\n    - condition: b\n      \
             format: x\nsorting-rules: ['PERMISSIONS:s.t', 'PLACEHOLDER_HIGH_TO_LOW:%job_level%']\n",
        )
        .expect("valid");
        let plan = Plan::new(&new);
        assert_eq!(
            plan.foreign,
            ["eco_balance", "job_level"].map(str::to_string).into()
        );
        assert!(plan.nodes.contains("s.t"));
    }
}

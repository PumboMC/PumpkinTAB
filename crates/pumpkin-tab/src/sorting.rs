//! `sorting-rules:`, for a tab list that is not simply in group order.
//!
//! The rules are tried in order and the first that tells two players apart decides.
//! Players no rule tells apart share a position, and the client sorts those by name.
//! With no rules the position in `groups:` decides, as it always has.

use std::cmp::Ordering;

/// One entry of `sorting-rules:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    /// `GROUPS:owner,admin|mod,default`
    Groups(Vec<Vec<String>>),
    /// `PERMISSIONS:first.node,second.node`
    Permissions(Vec<Vec<String>>, Vec<String>),
    /// `PLACEHOLDER:%world%:lobby,world`
    Listed(String, Vec<Vec<String>>),
    /// `PLACEHOLDER_A_TO_Z:%player%`, or `Z_TO_A` when reversed.
    Text(String, bool),
    /// `PLACEHOLDER_LOW_TO_HIGH:%ping%`, or `HIGH_TO_LOW` when reversed.
    Number(String, bool),
}

/// What a rule makes of one player.
#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    Rank(usize),
    Text(String),
    /// [`None`] is a value that is not a number, which sorts last either way.
    Number(Option<f64>),
}

/// `a,b|c` as positions, where `|` puts two names in the same one.
fn positions(text: &str) -> Vec<Vec<String>> {
    text.split(',')
        .map(|place| {
            place
                .split('|')
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|place| !place.is_empty())
        .collect()
}

impl Rule {
    /// # Errors
    /// Says what is wrong with the rule.
    pub fn parse(text: &str) -> Result<Self, String> {
        let (kind, rest) = text
            .split_once(':')
            .ok_or_else(|| format!("'{text}' has no ':' after the rule name"))?;
        let rest = rest.trim();
        let list = |text: &str| {
            let list = positions(text);
            if list.is_empty() {
                Err(format!("'{kind}' needs a list after the ':'"))
            } else {
                Ok(list)
            }
        };
        let placeholder = || {
            let (name, after) = rest
                .strip_prefix('%')
                .and_then(|rest| rest.split_once('%'))
                .filter(|(name, _)| crate::text::is_placeholder_name(name))
                .ok_or_else(|| format!("'{kind}' needs a %placeholder% after the ':'"))?;
            Ok::<_, String>((name.to_string(), after.trim()))
        };
        let alone = || match placeholder()? {
            (name, "") => Ok(name),
            (_, extra) => Err(format!("'{kind}' does not take '{extra}'")),
        };
        Ok(match kind.trim().to_ascii_uppercase().as_str() {
            "GROUPS" => Self::Groups(list(rest)?),
            "PERMISSIONS" => {
                let list = list(rest)?;
                let nodes = list.iter().flatten().cloned().collect();
                Self::Permissions(list, nodes)
            }
            "PLACEHOLDER" => {
                let (name, after) = placeholder()?;
                let values = after
                    .strip_prefix(':')
                    .ok_or_else(|| "'PLACEHOLDER' needs ':' and a list of values".to_string())?;
                Self::Listed(name, list(values)?)
            }
            "PLACEHOLDER_A_TO_Z" => Self::Text(alone()?, false),
            "PLACEHOLDER_Z_TO_A" => Self::Text(alone()?, true),
            "PLACEHOLDER_LOW_TO_HIGH" => Self::Number(alone()?, false),
            "PLACEHOLDER_HIGH_TO_LOW" => Self::Number(alone()?, true),
            other => {
                return Err(format!(
                    "'{other}' is not a sorting rule; expected GROUPS, PERMISSIONS, PLACEHOLDER, \
                     PLACEHOLDER_A_TO_Z, PLACEHOLDER_Z_TO_A, PLACEHOLDER_LOW_TO_HIGH or \
                     PLACEHOLDER_HIGH_TO_LOW"
                ));
            }
        })
    }

    /// The nodes a refresh has to check for this rule.
    pub fn nodes(&self) -> &[String] {
        match self {
            Self::Permissions(_, nodes) => nodes,
            _ => &[],
        }
    }

    /// The placeholder this rule reads.
    pub fn placeholder(&self) -> Option<&str> {
        match self {
            Self::Listed(name, _) | Self::Text(name, _) | Self::Number(name, _) => Some(name),
            _ => None,
        }
    }

    /// Where one player stands. Something not listed comes after everything listed.
    pub fn key(
        &self,
        group: &str,
        held: impl Fn(&str) -> bool,
        value: impl Fn(&str) -> Option<String>,
    ) -> Key {
        let rank = |list: &[Vec<String>], matches: &dyn Fn(&str) -> bool| {
            Key::Rank(
                list.iter()
                    .position(|place| place.iter().any(|name| matches(name)))
                    .unwrap_or(list.len()),
            )
        };
        match self {
            Self::Groups(list) => rank(list, &|name| name.eq_ignore_ascii_case(group)),
            Self::Permissions(list, _) => rank(list, &held),
            Self::Listed(name, list) => {
                let value = value(name).unwrap_or_default();
                rank(list, &|listed| listed.eq_ignore_ascii_case(value.trim()))
            }
            Self::Text(name, _) => Key::Text(value(name).unwrap_or_default().to_lowercase()),
            Self::Number(name, _) => Key::Number(
                value(name)
                    .and_then(|value| value.trim().replace(',', "").parse::<f64>().ok())
                    .filter(|number| number.is_finite()),
            ),
        }
    }

    fn compare(&self, a: &Key, b: &Key) -> Ordering {
        let reversed = matches!(self, Self::Text(_, true) | Self::Number(_, true));
        let turn = |order: Ordering| if reversed { order.reverse() } else { order };
        match (a, b) {
            (Key::Rank(a), Key::Rank(b)) => a.cmp(b),
            (Key::Text(a), Key::Text(b)) => turn(a.cmp(b)),
            (Key::Number(Some(a)), Key::Number(Some(b))) => turn(a.total_cmp(b)),
            (Key::Number(a), Key::Number(b)) => a.is_none().cmp(&b.is_none()),
            _ => Ordering::Equal,
        }
    }
}

/// The rules that parse, and what is wrong with the rest.
pub fn rules(written: &[String]) -> (Vec<Rule>, Vec<String>) {
    let mut rules = Vec::new();
    let mut problems = Vec::new();
    for text in written {
        match Rule::parse(text) {
            Ok(rule) => rules.push(rule),
            Err(problem) => problems.push(format!("{problem}; the rule is skipped")),
        }
    }
    (rules, problems)
}

/// The list order for each player, highest first, from their key for every rule.
pub fn orders(rules: &[Rule], keys: &[Vec<Key>]) -> Vec<i32> {
    let compare = |a: usize, b: usize| {
        rules
            .iter()
            .zip(keys[a].iter().zip(&keys[b]))
            .map(|(rule, (a, b))| rule.compare(a, b))
            .find(|order| order.is_ne())
            .unwrap_or(Ordering::Equal)
    };
    let mut sorted: Vec<usize> = (0..keys.len()).collect();
    sorted.sort_by(|a, b| compare(*a, *b));

    let mut orders = vec![0; keys.len()];
    let mut order = 1;
    for (index, player) in sorted.iter().enumerate().rev() {
        if let Some(below) = sorted.get(index + 1)
            && compare(*player, *below).is_ne()
        {
            order += 1;
        }
        orders[*player] = order;
    }
    orders
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Player {
        group: &'static str,
        nodes: &'static [&'static str],
        world: &'static str,
        kills: &'static str,
    }

    const PLAYERS: [Player; 4] = [
        Player {
            group: "default",
            nodes: &["b"],
            world: "lobby",
            kills: "1,200",
        },
        Player {
            group: "owner",
            nodes: &[],
            world: "world",
            kills: "7",
        },
        Player {
            group: "admin",
            nodes: &["a", "b"],
            world: "lobby",
            kills: "none",
        },
        Player {
            group: "vip",
            nodes: &["b"],
            world: "arena",
            kills: "7",
        },
    ];

    fn sort(written: &[&str]) -> Vec<i32> {
        let rules: Vec<Rule> = written
            .iter()
            .map(|rule| Rule::parse(rule).expect("a valid rule"))
            .collect();
        let keys: Vec<Vec<Key>> = PLAYERS
            .iter()
            .map(|player| {
                rules
                    .iter()
                    .map(|rule| {
                        rule.key(
                            player.group,
                            |node| player.nodes.contains(&node),
                            |name| {
                                Some(
                                    match name {
                                        "world" => player.world,
                                        "kills" => player.kills,
                                        _ => return None,
                                    }
                                    .to_string(),
                                )
                            },
                        )
                    })
                    .collect()
            })
            .collect();
        orders(&rules, &keys)
    }

    #[test]
    fn every_kind_of_rule_orders_players() {
        for (rule, expected) in [
            ("GROUPS:owner,admin,vip,default", [1, 4, 3, 2]),
            // `|` is a tie, and a group that is not listed comes last.
            ("GROUPS:owner|admin,vip", [1, 3, 3, 2]),
            ("PERMISSIONS:a,b", [2, 1, 3, 2]),
            ("PLACEHOLDER:%world%:lobby,world", [3, 2, 3, 1]),
            ("PLACEHOLDER_A_TO_Z:%world%", [2, 1, 2, 3]),
            ("PLACEHOLDER_Z_TO_A:%world%", [2, 3, 2, 1]),
            ("PLACEHOLDER_LOW_TO_HIGH:%kills%", [2, 3, 1, 3]),
            ("PLACEHOLDER_HIGH_TO_LOW:%kills%", [3, 2, 1, 2]),
        ] {
            assert_eq!(sort(&[rule]), expected, "{rule}");
        }
    }

    #[test]
    fn a_tie_falls_through_to_the_next_rule() {
        assert_eq!(
            sort(&[
                "PLACEHOLDER:%world%:lobby",
                "GROUPS:owner,admin,vip,default"
            ]),
            [3, 2, 4, 1]
        );
    }

    #[test]
    fn a_bad_rule_is_skipped_with_a_reason() {
        let written = [
            "GROUPS",
            "GROUPS:",
            "SIDEWAYS:x",
            "PLACEHOLDER:%world%",
            "PLACEHOLDER_A_TO_Z:player",
            "PLACEHOLDER_A_TO_Z:%player%:x",
            "groups:a",
        ]
        .map(str::to_string);
        let (rules, problems) = rules(&written);
        assert_eq!(rules, [Rule::Groups(vec![vec!["a".to_string()]])]);
        assert_eq!(problems.len(), 6, "{problems:?}");
    }

    #[test]
    fn nobody_online_is_not_a_problem() {
        assert!(orders(&[], &[]).is_empty());
    }
}

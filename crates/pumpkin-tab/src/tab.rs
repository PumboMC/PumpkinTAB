//! The refresh: everything this plugin pushes, once per interval.
//!
//! ## The shape of a refresh
//!
//! 1. **Look.** Each player's PumboPerms info (when loaded), their group, permission
//!    checks and, only when the config needs them early, the values PumpkinPIE has for
//!    them.
//! 2. **Resolve locally.** For every player, pick the design of each section that applies
//!    to them and substitute the built-ins and animations into its text.
//! 3. **Resolve in one batch.** Every line that may still hold a placeholder goes to
//!    PumpkinPIE in a single message.
//! 4. **Push** what is different from last time.
//!
//! Splitting it that way is what keeps the cost at one message per refresh rather
//! than one per placeholder, which is why [`pie::Batcher`] takes a whole
//! refresh's worth of lines at once.
//!
//! ## What is world-wide and what is not
//!
//! Read out of the host, not assumed:
//!
//! - `set-tab-list-name`, `set-tab-list-order` and `set-tab-list-latency` look
//!   per-player and are not: every Java player on the server is sent every one
//!   (`broadcast_player_info`, `entity/player.rs`), so there is no per-viewer tab-list
//!   name on this WIT.
//! - `set-tab-list-header-footer` sends to one client and is Java-only.
//! - A scoreboard from `java-player.get-scoreboard` is one viewer's own.
//! - `set-tab-list-listed` is the only way to actually hide an entry. `hide-player`
//!   emits no packet at all.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use pumpkin_plugin_api::{Server, player::Player, text::TextComponent};

use crate::{
    board::{self, Layer, Right, Tag, Tagged},
    bossbar::{self, Look, Wanted},
    condition, groups, perms, pie,
    players::{self, Choice},
    render::{self, View},
    scoreboard::{self, Shown},
    sections::Objective,
    sorting,
    state::{self, Snapshot, changed},
    text,
};

/// One player, and everything their templates are resolved against.
pub struct Viewer<'a> {
    pub player: &'a Player,
    pub name: String,
    pub world: String,
    pub choice: Choice,
    /// The sort value of their group.
    pub order: i32,
    /// Why they are in that group; [`None`] for the fallback.
    pub reason: Option<groups::Reason>,
    pub view: View<'a>,
}

/// One player's work, as the batcher slots its texts occupy.
struct Row {
    header_footer: Option<[usize; 2]>,
    format: Option<usize>,
    sidebar: Option<Sidebar>,
    /// The prefix, the suffix and the colour, then the two settings that are not text.
    tag: Option<([usize; 3], [String; 2])>,
    below_name: Option<[usize; 2]>,
    player_list: Option<[usize; 2]>,
    /// The design, and the title, colour and progress if the bar is the player's own.
    bar: Option<(usize, Option<[usize; 3]>)>,
}

struct Sidebar {
    title: usize,
    lines: Vec<SidebarLine>,
    entry: Option<usize>,
}

struct SidebarLine {
    text: usize,
    right: usize,
    score: i32,
    spacer: bool,
}

/// Queues templates for one viewer.
struct Queue<'a> {
    batcher: &'a mut pie::Batcher,
    viewer: &'a Viewer<'a>,
}

impl Queue<'_> {
    fn line(&mut self, template: &str) -> usize {
        let text = render::render_locally(&self.viewer.view, template);
        self.batcher.add(&self.viewer.name, text)
    }

    fn block(&mut self, lines: &[String]) -> usize {
        let rendered: Vec<String> = lines
            .iter()
            .map(|line| render::render_locally(&self.viewer.view, line))
            .collect();
        let text = text::join_lines(&rendered.iter().map(String::as_str).collect::<Vec<_>>());
        self.batcher.add(&self.viewer.name, text)
    }
}

/// Refreshes everybody.
pub async fn refresh_all(server: &Server, snapshot: &Snapshot) {
    let players = server.get_all_players();
    let players: Vec<&Player> = players.iter().collect();
    refresh(server, snapshot, &players, true).await;
}

/// Refreshes one player immediately without forgetting what was already sent.
///
/// Used when a player changes their own scoreboard choice so other players are not
/// refreshed unnecessarily.
pub async fn refresh_player(server: &Server, snapshot: &Snapshot, player: &Player) {
    refresh(server, snapshot, &[player], false).await;
}

/// Refreshes one player who has just connected, so that they do not look at a default
/// tab list until the next refresh.
///
/// Name tags, sorting rules and boss bars need everybody, and wait for that refresh.
/// What is sent here is not remembered as sent: a client still loading may miss it.
pub async fn apply_player(server: &Server, snapshot: &Snapshot, player: &Player) {
    refresh(server, snapshot, &[player], false).await;
    state::forget_sent(&player.get_name());
}

async fn refresh(server: &Server, snapshot: &Snapshot, players: &[&Player], everybody: bool) {
    let config = &snapshot.config;
    let viewers = look(server, snapshot, players).await;

    let mut batcher = pie::Batcher::new();
    let rows: Vec<Row> = viewers
        .iter()
        .map(|viewer| queue(&mut batcher, viewer))
        .collect();
    let resolved = batcher.resolve(&config.tab_list.autohide).await;

    let sorted = everybody && !snapshot.plan.sorting.is_empty();
    let orders = sorted.then(|| {
        let keys: Vec<Vec<sorting::Key>> = viewers
            .iter()
            .map(|viewer| sort_keys(&snapshot.plan.sorting, &viewer.view))
            .collect();
        sorting::orders(&snapshot.plan.sorting, &keys)
    });

    let shared = everybody.then(|| shared_layers(config, &viewers, &rows, &resolved));
    for (index, (viewer, row)) in viewers.iter().zip(&rows).enumerate() {
        let order = match &orders {
            Some(orders) => Some(orders[index]),
            None => snapshot.plan.sorting.is_empty().then_some(viewer.order),
        };
        push_entry(viewer, row, &resolved, order);
        let sidebar = row
            .sidebar
            .as_ref()
            .map(|sidebar| (sidebar, visible_lines(sidebar, &resolved)));
        if viewer.player.as_bedrock().is_some() {
            push_bedrock(viewer, sidebar, &resolved);
        } else {
            let own = sidebar.map_or_else(Layer::default, |(sidebar, lines)| {
                scoreboard::layer(
                    at(&resolved, sidebar.title),
                    config
                        .scoreboard
                        .render_type
                        .trim()
                        .eq_ignore_ascii_case("hearts"),
                    lines,
                    sidebar
                        .entry
                        .map(|slot| (viewer.name.as_str(), at(&resolved, slot))),
                )
            });
            let shared = shared.as_ref().map(|layers| &layers[&viewer.world]);
            state::with_board(&viewer.name, |board| board.show(viewer.player, own, shared));
        }
    }

    if everybody {
        let wanted = wanted_bars(server, snapshot, &viewers, &rows, &resolved);
        let mut bars = state::take_bars();
        bossbar::show(&mut bars, server, wanted).await;
        state::put_bars(bars);
    }
}

/// Step one: who is here, and what their conditions can read.
pub async fn look<'a>(
    server: &'a Server,
    snapshot: &'a Snapshot,
    players: &[&'a Player],
) -> Vec<Viewer<'a>> {
    if players.is_empty() {
        return Vec::new();
    }
    let mut viewers = Vec::with_capacity(players.len());
    for player in players {
        let uuid = pumpkin_plugin_api::uuid::to_string(player.get_id());
        let world = player.get_world().get_name();
        let info = perms::info(&uuid, &world).await;
        let group = match &info {
            Some(info) => {
                groups::resolve_pumboperms(
                    &snapshot.config,
                    &uuid,
                    &world,
                    info,
                    player.get_permission_level(),
                )
                .await
            }
            None => groups::resolve(&snapshot.config, player),
        };
        let mut view = View {
            player: Some(player),
            group: Some(group.name),
            perms: info,
            ..View::shared(&snapshot.config, snapshot.clock, Some(server))
        };
        view.read_permissions(&snapshot.plan.nodes).await;
        viewers.push(Viewer {
            player,
            name: player.get_name(),
            world,
            choice: players::get(&uuid),
            order: groups::sort_value(&snapshot.config, &group),
            reason: group.reason,
            view,
        });
    }

    if !snapshot.plan.foreign.is_empty() && !viewers.is_empty() {
        let foreign: Vec<&String> = snapshot.plan.foreign.iter().collect();
        let mut batcher = pie::Batcher::new();
        let line = pie::ask(&foreign);
        for viewer in &viewers {
            batcher.add(&viewer.name, line.clone());
        }
        let answers = batcher.resolve_quietly().await;
        for (viewer, answer) in viewers.iter_mut().zip(answers) {
            viewer.view.foreign = pie::answers(&foreign, &answer);
        }
    }
    viewers
}

fn sort_keys(rules: &[sorting::Rule], view: &View<'_>) -> Vec<sorting::Key> {
    rules
        .iter()
        .map(|rule| {
            rule.key(
                view.group.unwrap_or_default(),
                |node| view.permissions.get(node) == Some(&true),
                |name| view.raw(name),
            )
        })
        .collect()
}

/// Which sidebar a player gets: the one they picked by name, the first design whose
/// condition holds, or the main one.
///
/// [`None`] is no sidebar. `Some(None)` is the main one, which counts as a sidebar when
/// it has anything in it or there is no other.
pub fn sidebar_choice(viewer: &Viewer<'_>) -> Option<Option<usize>> {
    let cfg = &viewer.view.config.scoreboard;
    if !viewer.choice.scoreboard || !cfg.applies_in(&viewer.world) {
        return None;
    }
    let picked = viewer.choice.design.as_ref().and_then(|wanted| {
        cfg.designs
            .iter()
            .position(|design| design.name.eq_ignore_ascii_case(wanted))
    });
    let found = picked.or_else(|| {
        condition::first(&cfg.designs, |design| &design.condition, &viewer.view)
            .map(|(index, _)| index)
    });
    match found {
        Some(index) => Some(Some(index)),
        None => (cfg.designs.is_empty() || !cfg.lines.is_empty() || !cfg.title.is_empty())
            .then_some(None),
    }
}

/// Which boss bar a player gets, 0 being the main one.
pub fn bar_choice(viewer: &Viewer<'_>) -> Option<usize> {
    let cfg = &viewer.view.config.bossbar;
    if !viewer.choice.bossbar || !cfg.applies_in(&viewer.world) {
        return None;
    }
    condition::first(&cfg.designs, |design| &design.condition, &viewer.view)
        .map(|(index, _)| index + 1)
        .or_else(|| (cfg.designs.is_empty() || !cfg.title.is_empty()).then_some(0))
}

/// The title, colour, progress, health and division of the bar `bar_choice` named.
fn bar_parts(config: &crate::config::Config, choice: usize) -> ([&str; 3], f32, &str) {
    let main = &config.bossbar;
    let design = choice
        .checked_sub(1)
        .and_then(|index| main.designs.get(index));
    fn part(own: Option<&Option<String>>) -> Option<&str> {
        own.and_then(Option::as_deref)
    }
    let progress = match design {
        // A design's own fixed health beats the main bar's progress.
        Some(design) if design.health.is_some() || design.progress.is_some() => {
            design.progress.as_deref()
        }
        _ => main.progress.as_deref(),
    };
    (
        [
            part(design.map(|design| &design.title)).unwrap_or(&main.title),
            part(design.map(|design| &design.color)).unwrap_or(&main.color),
            progress.unwrap_or_default(),
        ],
        design
            .and_then(|design| design.health)
            .unwrap_or(main.health),
        part(design.map(|design| &design.division)).unwrap_or(&main.division),
    )
}

/// Step two, for one player.
fn queue(batcher: &mut pie::Batcher, viewer: &Viewer<'_>) -> Row {
    let config = viewer.view.config;
    let view = &viewer.view;
    let mut queue = Queue { batcher, viewer };

    let cfg = &config.header_footer;
    let header_footer = cfg.applies_in(&viewer.world).then(|| {
        let design = condition::first(&cfg.designs, |design| &design.condition, view);
        let design = design.map(|(_, design)| design);
        [
            queue.block(
                design
                    .and_then(|design| design.header.as_ref())
                    .unwrap_or(&cfg.header),
            ),
            queue.block(
                design
                    .and_then(|design| design.footer.as_ref())
                    .unwrap_or(&cfg.footer),
            ),
        ]
    });

    let cfg = &config.tab_list;
    let format = cfg.applies_in(&viewer.world).then(|| {
        let design = condition::first(&cfg.designs, |design| &design.condition, view);
        queue.line(design.map_or(&cfg.format, |(_, design)| &design.format))
    });

    let cfg = &config.scoreboard;
    let sidebar = sidebar_choice(viewer).map(|choice| {
        let design = choice.and_then(|index| cfg.designs.get(index));
        let lines = design
            .and_then(|design| design.lines.as_ref())
            .unwrap_or(&cfg.lines);
        let entry = design
            .and_then(|design| design.entry.as_ref())
            .or(cfg.entry.as_ref());
        Sidebar {
            title: queue.line(
                design
                    .and_then(|design| design.title.as_ref())
                    .unwrap_or(&cfg.title),
            ),
            lines: lines
                .iter()
                .enumerate()
                .map(|(index, raw)| {
                    let line = scoreboard::parse_line(raw);
                    SidebarLine {
                        text: queue.line(line.text),
                        right: queue.line(line.number_format),
                        // One more than the lines, for the viewer's own row below them.
                        score: scoreboard::line_score(&line, index, lines.len() + 1),
                        spacer: line.spacer,
                    }
                })
                .collect(),
            entry: entry
                .filter(|entry| !entry.trim().is_empty())
                .map(|entry| queue.line(entry)),
        }
    });

    let cfg = &config.name_tags;
    let tag = cfg.applies_in(&viewer.world).then(|| {
        let design = condition::first(&cfg.designs, |design| &design.condition, view);
        let design = design.map(|(_, design)| design);
        let part = |own: Option<&'_ Option<String>>, main: &String| {
            own.and_then(Clone::clone).unwrap_or_else(|| main.clone())
        };
        (
            [
                queue.line(&part(design.map(|design| &design.prefix), &cfg.prefix)),
                queue.line(&part(design.map(|design| &design.suffix), &cfg.suffix)),
                queue.line(&part(design.map(|design| &design.color), &cfg.color)),
            ],
            [
                part(design.map(|design| &design.visibility), &cfg.visibility),
                part(design.map(|design| &design.collision), &cfg.collision),
            ],
        )
    });

    let mut objective = |cfg: &Objective| {
        cfg.applies_in(&viewer.world)
            .then(|| [queue.line(&cfg.value), queue.line(&cfg.display)])
    };
    let below_name = objective(&config.belowname);
    let player_list = objective(&config.playerlist_objective);

    let bar = bar_choice(viewer).map(|choice| {
        let own = config
            .bossbar
            .per_player
            .then(|| bar_parts(config, choice).0.map(|text| queue.line(text)));
        (choice, own)
    });

    Row {
        header_footer,
        format,
        sidebar,
        tag,
        below_name,
        player_list,
        bar,
    }
}

/// The lines that are on the board this refresh.
fn visible_lines(sidebar: &Sidebar, resolved: &[String]) -> Vec<Shown> {
    sidebar
        .lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| {
            let (text, right) = (at(resolved, line.text), at(resolved, line.right));
            scoreboard::is_visible(line.spacer, &text, &right).then_some(Shown {
                index,
                text,
                right,
                score: line.score,
            })
        })
        .collect()
}

fn push_bedrock(viewer: &Viewer<'_>, sidebar: Option<(&Sidebar, Vec<Shown>)>, resolved: &[String]) {
    let Some((sidebar, lines)) = sidebar else {
        crate::bedrock::clear(viewer.player);
        return;
    };
    let mut rows: Vec<(usize, String, i32)> = lines
        .into_iter()
        .map(|line| {
            let text = if line.right.is_empty() {
                line.text
            } else if line.text.is_empty() {
                line.right
            } else {
                format!("{} {}", line.text, line.right)
            };
            (line.index, text, line.score)
        })
        .collect();
    if let Some(slot) = sidebar.entry {
        let right = at(resolved, slot);
        if !right.trim().is_empty() {
            rows.push((sidebar.lines.len(), format!("{} {right}", viewer.name), 1));
        }
    }
    crate::bedrock::render(viewer.player, &at(resolved, sidebar.title), rows);
}

/// The part of the boards that is the same for everybody in a world, by world.
///
/// The layer from the last refresh is used again when nothing in it changed, which is
/// what lets [`crate::board::Board::show`] skip it without comparing.
fn shared_layers(
    config: &crate::config::Config,
    viewers: &[Viewer<'_>],
    rows: &[Row],
    resolved: &[String],
) -> BTreeMap<String, Arc<Layer>> {
    static LAST: std::sync::Mutex<BTreeMap<String, Arc<Layer>>> =
        std::sync::Mutex::new(BTreeMap::new());

    let autohide = &config.tab_list.autohide;
    let score = |slots: [usize; 2]| {
        let display = render::hide_unresolved(&at(resolved, slots[1]), autohide);
        let right = if display.is_empty() {
            Right::Number
        } else {
            Right::Fixed(display)
        };
        (board::score(&at(resolved, slots[0])), right)
    };
    let players: Vec<Tagged> = viewers
        .iter()
        .zip(rows)
        .map(|(viewer, row)| Tagged {
            name: viewer.name.clone(),
            tag: row.tag.as_ref().map(|(slots, settings)| {
                let [prefix, suffix, color] =
                    slots.map(|slot| render::hide_unresolved(&at(resolved, slot), autohide));
                let [visibility, collision] = settings.clone();
                Tag {
                    prefix,
                    suffix,
                    color,
                    visibility,
                    collision,
                }
            }),
            below_name: row.below_name.map(score),
            player_list: row.player_list.map(score),
        })
        .collect();

    let prepared = board::prepare_tags(&players);
    // Nobody needs a private board, so the worlds' own teams are on screen already.
    let private = config.scoreboard.enabled
        || config.name_tags.enabled
        || config.belowname.enabled
        || config.playerlist_objective.enabled;
    let last = std::mem::take(&mut *state::recover(LAST.lock()));
    let mut layers: BTreeMap<String, Arc<Layer>> = BTreeMap::new();
    for viewer in viewers {
        if layers.contains_key(&viewer.world) {
            continue;
        }
        let teams = if private {
            board::world_teams(&viewer.player.get_world())
        } else {
            BTreeMap::new()
        };
        let layer = board::shared_prepared(config, &players, &prepared, &teams);
        let layer = match last.get(&viewer.world) {
            Some(sent) if **sent == layer => sent.clone(),
            _ => Arc::new(layer),
        };
        layers.insert(viewer.world.clone(), layer);
    }
    *state::recover(LAST.lock()) = layers.clone();
    layers
}

/// The bars that should be up, and who sees which.
fn wanted_bars(
    server: &Server,
    snapshot: &Snapshot,
    viewers: &[Viewer<'_>],
    rows: &[Row],
    resolved: &[String],
) -> Wanted {
    let config = &snapshot.config;
    let mut wanted = Wanted::new();
    for (viewer, row) in viewers.iter().zip(rows) {
        let Some((choice, own)) = row.bar else {
            continue;
        };
        let key = (choice, own.is_some().then(|| viewer.name.clone()));
        let (_, members) = wanted.entry(key).or_insert_with(|| {
            let (texts, health, division) = bar_parts(config, choice);
            let [title, colour, progress] = match own {
                Some(slots) => slots.map(|slot| at(resolved, slot)),
                // One text for everybody, so there is no player to resolve it against
                // and PumpkinPIE, which wants one, is not asked.
                None => {
                    let view = View::shared(config, snapshot.clock, Some(server));
                    texts.map(|text| render::render_locally(&view, text))
                }
            };
            let look = Look {
                title: if own.is_some() {
                    render::hide_unresolved(&title, &config.tab_list.autohide)
                } else {
                    title
                },
                colour,
                health: bossbar::progress(&progress).unwrap_or(health),
                division: bossbar::division(division),
            };
            (look, BTreeSet::new())
        });
        members.insert(viewer.name.clone());
    }
    wanted
}

/// The header, the footer and the player's own entry in the list.
///
/// A disabled world is **cleared**, not merely skipped. All three are state the *client*
/// keeps, so not pushing them would leave whatever the last world had on screen.
fn push_entry(viewer: &Viewer<'_>, row: &Row, resolved: &[String], order: Option<i32>) {
    let player = viewer.player;
    // Autohide is applied here as well as to the tab entry: an unresolved
    // `%perm_prefix%` in a header is the same literal garbage as one in a name.
    let autohide = &viewer.view.config.tab_list.autohide;
    let text = |slot: usize| render::hide_unresolved(&at(resolved, slot), autohide);

    state::with_sent(&viewer.name, |sent| {
        if player.as_java().is_some() {
            let [header, footer] = row
                .header_footer
                .map_or_else(Default::default, |slots| slots.map(text));
            if changed(&mut sent.header_footer, (header.clone(), footer.clone())) {
                player.set_tab_list_header_footer(component(&header), component(&footer));
            }
        }

        let name = row.format.map(text);
        if changed(&mut sent.name, name.clone()) {
            player.set_tab_list_name(name.map(|name| component(&name)));
        }
        if row.format.is_none() {
            // Sort order and latency keep their last values: they affect where the entry
            // sits and the bars beside it, which are not this section's to reset.
            return;
        }
        if let Some(order) = order
            && changed(&mut sent.order, order)
        {
            player.set_tab_list_order(order);
        }
        // 0 for anybody whose keep-alive has not been seen, and for every Bedrock
        // client. Pushed anyway: the host keeps a separate `tab_list_latency` that
        // starts at 0 and nothing else moves it.
        let latency = player.get_ping() as i32;
        if changed(&mut sent.latency, latency) {
            player.set_tab_list_latency(latency);
        }
    });
}

/// The text a player's action bar shows, by section or design.
pub fn action_bar_choice<'a>(viewer: &Viewer<'a>) -> Option<&'a str> {
    let cfg = &viewer.view.config.action_bar;
    if !viewer.choice.actionbar || !cfg.applies_in(&viewer.world) {
        return None;
    }
    let design = condition::first(&cfg.designs, |design| &design.condition, &viewer.view);
    let text = design.map_or(cfg.text.as_str(), |(_, design)| design.text.as_str());
    (!text.is_empty()).then_some(text)
}

/// Sends every action bar, changed or not: a client fades the text out by itself.
pub async fn action_bars(server: &Server, snapshot: &Snapshot) {
    let cfg = &snapshot.config.action_bar;
    if !cfg.enabled || (cfg.text.is_empty() && cfg.designs.is_empty()) {
        return;
    }
    let players = server.get_all_players();
    let players: Vec<&Player> = players
        .iter()
        .filter(|player| {
            cfg.applies_in(&player.get_world().get_name())
                && players::get(&pumpkin_plugin_api::uuid::to_string(player.get_id())).actionbar
        })
        .collect();
    if players.is_empty() {
        return;
    }
    let viewers = look(server, snapshot, &players).await;

    let mut batcher = pie::Batcher::new();
    let shown: Vec<&Viewer<'_>> = viewers
        .iter()
        .filter(|viewer| {
            let Some(text) = action_bar_choice(viewer) else {
                return false;
            };
            Queue {
                batcher: &mut batcher,
                viewer,
            }
            .line(text);
            true
        })
        .collect();
    if shown.is_empty() {
        return;
    }
    let resolved = batcher.resolve(&snapshot.config.tab_list.autohide).await;
    for (viewer, text) in shown.into_iter().zip(resolved) {
        let text = render::hide_unresolved(&text, &snapshot.config.tab_list.autohide);
        if !text.trim().is_empty() {
            viewer.player.show_actionbar(component(&text));
        }
    }
}

/// Takes a joining player off every shared bar that still lists them.
///
/// The host keeps bar members by UUID and nothing takes a player off when they
/// leave, so somebody who comes back is still listed. `add-player` skips a listed
/// UUID, and their client, which forgot the bar on disconnect, would never get it
/// again. Taking them off here lets the next refresh add them as new, which is
/// what sends the bar. `remove-player` takes the player by value, so it gets a
/// handle of its own.
pub async fn drop_stale_bar_member(server: &Server, player: &Player) {
    let name = player.get_name();
    let bars = state::take_bars();
    for bar in bars.values() {
        let listed = bar
            .handle
            .get_players()
            .await
            .iter()
            .any(|seen| seen.get_name() == name);
        if listed && let Some(handle) = server.get_player_by_name(&name) {
            bar.handle.remove_player(handle).await;
        }
    }
    state::put_bars(bars);
}

/// The text at `index`, or an empty string if the batch came back short.
fn at(resolved: &[String], index: usize) -> String {
    resolved.get(index).cloned().unwrap_or_default()
}

/// A component from a rendered, MiniMessage-flavoured string.
///
/// [`text::component`] rather than a legacy string: the host's `text-component` has
/// `gradient`, `rainbow`, `click-open-url` and `hover-show-text`, and none of them can
/// be written into a `&`-coded string.
pub fn component(rendered: &str) -> TextComponent {
    text::component(rendered)
}

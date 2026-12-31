//! Chat, written by this plugin instead of the server.
//!
//! The host ignores a changed recipient list and always writes chat in its own format, so
//! the handler cancels the event and sends every recipient a system message.
//!
//! ## What a player writes stays text
//!
//! The format is resolved for the sender first, with a mark where the message goes. The
//! message goes in last, through [`text::player_text`], which leaves only the styles its
//! sender may use. Names go through [`text::literal`], and the value of any other
//! placeholder through [`text::value_text`], which takes clicks and hovers out: those only
//! work written in the format itself.
//!
//! ## Running last
//!
//! A mute plugin cancels the event, so this handler has to run after it. The host keeps an
//! event's handlers in the order they were registered and never reads their priority, so
//! [`listen`] is called once every plugin has loaded, and again by `/tab reload`.

use std::{
    ops::Range,
    sync::{Mutex, OnceLock},
};

use pumpkin_plugin_api::{
    Context, EventHandler, Server,
    events::{EventPriority, EventRef, PlayerChatEvent},
    host::sounds::SoundCategory,
    player::{ChatMode, Player},
    text::TextComponent,
};
use tracing::info;

use crate::{
    CHAT_COLOR, CHAT_FORMAT, CHAT_HEX, condition,
    config::Config,
    render::{self, View},
    sections::Chat,
    state::{self, Snapshot},
    tab,
    text::{self, Allowed},
};

/// Where the message goes in a rendered format. Not a character [`text`] lets through.
const MESSAGE: char = '\u{fdef}';

/// The longest message a Java client can send. The host does not hold Bedrock to it.
const MAX_MESSAGE: usize = 256;

static CONTEXT: OnceLock<Context> = OnceLock::new();
static HANDLER: Mutex<Option<u32>> = Mutex::new(None);

/// Keeps the context, which is what registers a handler after `on_load`.
pub fn keep(context: Context) {
    let _ = CONTEXT.set(context);
}

/// Puts the chat handler behind every other one, or takes it away while chat is off.
pub fn listen() {
    if let Some(old) = state::recover(HANDLER.lock()).take() {
        pumpkin_plugin_api::events::unregister_event_handler(old);
    }
    let enabled = state::snapshot().is_some_and(|snapshot| snapshot.config.chat.enabled);
    if enabled && let Some(context) = CONTEXT.get() {
        let id = context.register_event_handler::<PlayerChatEvent, _>(
            OnChat,
            EventPriority::Lowest,
            true,
        );
        *state::recover(HANDLER.lock()) = Some(id);
    }
}

struct OnChat;

impl EventHandler<PlayerChatEvent> for OnChat {
    async fn handle(&self, server: Server, event: EventRef<'_, PlayerChatEvent>) {
        let Ok(chat) = event.get() else { return };
        let Some(snapshot) = state::snapshot() else {
            return;
        };
        if chat.cancelled || !snapshot.config.chat.enabled {
            return;
        }
        // Before sending, so that a failure here leaves the server's own message and not two.
        if event.update(|event| event.cancelled = true).is_ok() {
            send(&server, &snapshot, &chat.player, &chat.message).await;
        }
    }
}

async fn send(server: &Server, snapshot: &Snapshot, sender: &Player, written: &str) {
    let written = clean(written);
    if written.trim().is_empty() {
        return;
    }
    let cfg = &snapshot.config.chat;
    let name = sender.get_name();
    // The host only logs a message it sends itself.
    info!("<chat> {name}: {written}");

    let said = scope(cfg, &written);
    let allowed = allowed(sender, said.message).await;
    let line = line(server, snapshot, sender, &said).await;

    let from = (said.reach != Reach::Everyone).then(|| place(sender));
    let mut plain_runs: Option<Vec<text::Run>> = None;
    let mut heard = false;
    for player in server.get_all_players() {
        let other = player.get_name();
        let own = other == name;
        if let Some(from) = &from
            && !own
            && !said.reach.covers(from, &place(&player))
        {
            continue;
        }
        if player
            .as_java()
            .is_some_and(|java| !matches!(java.get_settings().chat_mode, ChatMode::Enabled))
        {
            continue;
        }
        heard |= !own;
        let named = !own && cfg.mentions.enabled && mention(said.message, 0, &other).is_some();
        let component = if named {
            let message = message(cfg, said.message, allowed, Some(other.as_str()));
            finish(&line, &message)
        } else {
            let runs = plain_runs.get_or_insert_with(|| {
                let message = message(cfg, said.message, allowed, None);
                text::tree(&line.replace(MESSAGE, &message))
            });
            text::component_from_runs(runs)
        };
        player.send_system_message(component, false);
        if named && !cfg.mentions.sound.is_empty() {
            player.play_custom_sound(&cfg.mentions.sound, SoundCategory::Players, 1.0, 1.0);
        }
    }
    if !heard && said.reach != Reach::Everyone && !cfg.nobody_heard.is_empty() {
        sender.send_system_message(text::component(&cfg.nobody_heard), false);
    }
}

/// The line `sender` would send by writing `written`, for `/tab chat`.
pub async fn preview(
    server: &Server,
    snapshot: &Snapshot,
    sender: &Player,
    written: &str,
) -> TextComponent {
    let written = clean(written);
    let cfg = &snapshot.config.chat;
    let said = scope(cfg, &written);
    let allowed = allowed(sender, said.message).await;
    let line = line(server, snapshot, sender, &said).await;
    finish(&line, &message(cfg, said.message, allowed, None))
}

/// The join or quit message for `player`, or [`None`] to leave the server's own.
pub async fn announce(
    server: &Server,
    snapshot: &Snapshot,
    player: &Player,
    format: &str,
) -> Option<TextComponent> {
    if format.is_empty() {
        return None;
    }
    let snapshot = with_chat_plan(snapshot);
    let viewers = tab::look(server, &snapshot, &[player]).await;
    let viewer = viewers.first()?;
    let name = text::literal(&viewer.name);
    let line = fill(format, &viewer.view, &name, "", "");
    Some(text::component(&hide(&snapshot.config, &line)))
}

/// A snapshot whose plan covers what chat asks for, which a refresh has no use for.
fn with_chat_plan(snapshot: &Snapshot) -> Snapshot {
    Snapshot {
        plan: snapshot.chat.clone(),
        ..snapshot.clone()
    }
}

/// The format for `sender`, resolved but for the message.
async fn line(server: &Server, snapshot: &Snapshot, sender: &Player, said: &Said<'_>) -> String {
    let snapshot = with_chat_plan(snapshot);
    let viewers = tab::look(server, &snapshot, &[sender]).await;
    viewers.first().map_or_else(String::new, |viewer| {
        compose(&viewer.view, &viewer.name, said.tag)
    })
}

fn finish(line: &str, message: &str) -> TextComponent {
    text::component(&line.replace(MESSAGE, message))
}

fn hide(config: &Config, line: &str) -> String {
    render::hide_unresolved(line, &config.tab_list.autohide)
}

/// Picks the design for the viewer and resolves it.
fn compose(view: &View<'_>, name: &str, tag: &str) -> String {
    let cfg = &view.config.chat;
    let design = condition::first(&cfg.designs, |design| &design.condition, view);
    let design = design.map(|(_, design)| design);
    let format = design
        .and_then(|design| design.format.as_ref())
        .unwrap_or(&cfg.format);
    let hover = design
        .and_then(|design| design.name_hover.as_ref())
        .unwrap_or(&cfg.name_hover);
    let click = design
        .and_then(|design| design.name_click.as_ref())
        .unwrap_or(&cfg.name_click);

    let plain = text::literal(name);
    let mut shown = plain.clone();
    if let Some((action, value)) = click.split_once(':') {
        let value = text::nested(&fill(value, view, &plain, "", tag));
        shown = format!("<click:{action}:\"{value}\">{shown}</click>");
    }
    if !hover.is_empty() {
        let lines: Vec<String> = hover
            .iter()
            .map(|line| hide(view.config, &fill(line, view, &plain, "", tag)))
            .collect();
        let value = text::nested(&lines.join("\n"));
        shown = format!("<hover:show_text:\"{value}\">{shown}</hover>");
    }
    hide(
        view.config,
        &fill(format, view, &shown, &MESSAGE.to_string(), tag),
    )
}

/// Substitutes a format in one pass, so that no value is read for placeholders again.
fn fill(format: &str, view: &View<'_>, name: &str, message: &str, tag: &str) -> String {
    text::substitute(format, |wanted| {
        match wanted.split_once('|').map_or(wanted, |(name, _)| name) {
            "player" | "viewer" => Some(name.to_string()),
            "message" => Some(message.to_string()),
            "scope" => Some(tag.to_string()),
            _ => view.resolve(wanted).map(|value| text::value_text(&value)),
        }
    })
}

/// A message without what a client could act on by itself, at the length Java allows.
fn clean(written: &str) -> String {
    written
        .chars()
        .filter(|ch| !ch.is_control() && *ch != '\u{a7}')
        .take(MAX_MESSAGE)
        .collect()
}

async fn allowed(sender: &Player, message: &str) -> Allowed {
    if !message.contains(['&', '<']) {
        return Allowed::default();
    }
    Allowed {
        colours: sender.has_permission(CHAT_COLOR.to_string()).await,
        formats: sender.has_permission(CHAT_FORMAT.to_string()).await,
        hex: sender.has_permission(CHAT_HEX.to_string()).await,
    }
}

struct Place {
    world: (String, String),
    at: (f64, f64, f64),
}

fn place(player: &Player) -> Place {
    let world = player.get_world();
    Place {
        // Every dimension of a world has the same name.
        world: (world.get_name(), world.get_dimension()),
        at: player.get_position(),
    }
}

/// Who a message is for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Reach {
    Everyone,
    World,
    /// In the same world, at most this many blocks away.
    Near(f64),
}

impl Reach {
    fn covers(self, from: &Place, to: &Place) -> bool {
        match self {
            Self::Everyone => true,
            Self::World => from.world == to.world,
            Self::Near(radius) => {
                let (dx, dy, dz) = (
                    from.at.0 - to.at.0,
                    from.at.1 - to.at.1,
                    from.at.2 - to.at.2,
                );
                from.world == to.world && dx * dx + dy * dy + dz * dz <= radius * radius
            }
        }
    }
}

struct Said<'a> {
    reach: Reach,
    /// What `%scope%` shows.
    tag: &'a str,
    message: &'a str,
}

fn scope<'a>(cfg: &'a Chat, written: &'a str) -> Said<'a> {
    let wide = if cfg.per_world {
        Reach::World
    } else {
        Reach::Everyone
    };
    let local = &cfg.local;
    if local.radius <= 0.0 {
        return Said {
            reach: wide,
            tag: "",
            message: written,
        };
    }
    let global = Some(local.global_prefix.as_str())
        .filter(|prefix| !prefix.is_empty())
        .and_then(|prefix| written.strip_prefix(prefix))
        .map(str::trim_start)
        .filter(|rest| !rest.is_empty());
    match global {
        Some(message) => Said {
            reach: wide,
            tag: &local.global_tag,
            message,
        },
        None => Said {
            reach: Reach::Near(local.radius),
            tag: &local.local_tag,
            message: written,
        },
    }
}

/// The message as it goes into the line, with links and one viewer's own name picked out.
fn message(cfg: &Chat, written: &str, allowed: Allowed, viewer: Option<&str>) -> String {
    let mut out = String::new();
    let mut at = 0;
    loop {
        let link = cfg.links.enabled.then(|| link(written, at)).flatten();
        let named = viewer.and_then(|name| mention(written, at, name));
        // Whichever comes first. A name inside a link is part of the link.
        let (range, is_link) = match (link, named) {
            (Some(link), Some(named)) if named.start < link.start => (named, false),
            (Some(link), _) => (link, true),
            (None, Some(named)) => (named, false),
            (None, None) => break,
        };
        out.push_str(&text::player_text(&written[at..range.start], allowed));
        let found = text::literal(&written[range.clone()]);
        out.push_str(&if is_link {
            let shown = pick(&cfg.links.format, "link", &found);
            format!("<click:open_url:\"{found}\">{shown}</click>")
        } else {
            pick(&cfg.mentions.format, "mention", &found)
        });
        at = range.end;
    }
    out.push_str(&text::player_text(&written[at..], allowed));
    text::group(&out)
}

/// A format around one piece of a message.
fn pick(format: &str, name: &str, found: &str) -> String {
    text::group(&text::substitute(format, |wanted| {
        (wanted == name).then(|| found.to_string())
    }))
}

/// The first web address in `message` from `from` on.
fn link(message: &str, from: usize) -> Option<Range<usize>> {
    let starts = |at: usize, scheme: &str| {
        message
            .get(at..at + scheme.len())
            .is_some_and(|text| text.eq_ignore_ascii_case(scheme))
    };
    let mut before = message[..from].chars().next_back();
    for (offset, ch) in message[from..].char_indices() {
        let at = from + offset;
        let scheme = ["https://", "http://"]
            .into_iter()
            .find(|scheme| starts(at, scheme));
        if let Some(scheme) = scheme
            && !before.is_some_and(char::is_alphanumeric)
        {
            let rest = &message[at..];
            let end = rest
                .find(|ch: char| ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '\''))
                .unwrap_or(rest.len());
            // The end of a sentence is not the end of an address.
            let address =
                rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}']);
            if address.len() > scheme.len() {
                return Some(at..at + address.len());
            }
        }
        before = Some(ch);
    }
    None
}

/// The first `name` or `@name` in `message` from `from` on that is a word of its own.
fn mention(message: &str, from: usize, name: &str) -> Option<Range<usize>> {
    let in_word = |ch: char| ch.is_alphanumeric() || ch == '_';
    if name.is_empty() {
        return None;
    }
    message[from..].char_indices().find_map(|(offset, _)| {
        let at = from + offset;
        let end = at + name.len();
        if !message.get(at..end)?.eq_ignore_ascii_case(name) {
            return None;
        }
        let start = if message[from..at].ends_with('@') {
            at - 1
        } else {
            at
        };
        // `<` and `/` are the start of a tag the sender may be allowed to use.
        let free = !message[..start].ends_with(|ch: char| in_word(ch) || matches!(ch, '<' | '/'))
            && !message[end..].starts_with(in_word);
        free.then_some(start..end)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Clock;
    use crate::text::{Click, Colour, Run, tree};

    fn config(chat: &str) -> Config {
        let config = Config::parse(&format!(
            "groups: [admin, default]\nchat:\n  enabled: true\n{chat}"
        ))
        .expect("valid");
        assert_eq!(config.chat.problem, None);
        config
    }

    fn flat(runs: Vec<Run>) -> Vec<Run> {
        runs.into_iter()
            .flat_map(|mut run| {
                let children = flat(std::mem::take(&mut run.children));
                std::iter::once(run).chain(children)
            })
            .filter(|run| !run.text.is_empty())
            .collect()
    }

    fn view<'a>(config: &'a Config, group: &'a str) -> View<'a> {
        View {
            group: Some(group),
            ..View::shared(config, Clock::start(), None)
        }
    }

    fn drawn(config: &Config, name: &str, written: &str, allowed: Allowed) -> Vec<Run> {
        let line = compose(&view(config, "default"), name, "");
        let message = message(&config.chat, written, allowed, None);
        flat(tree(&line.replace(MESSAGE, &message)))
    }

    fn text_of(runs: &[Run]) -> String {
        runs.iter().map(|run| run.text.as_str()).collect()
    }

    #[test]
    fn an_absent_section_leaves_chat_to_the_server() {
        for text in ["groups: [default]\n", crate::config::DEFAULT_CONFIG] {
            assert!(!Config::parse(text).expect("valid").chat.enabled);
        }
    }

    #[test]
    fn a_message_cannot_inject_anything() {
        let config = config("  format: '<gold>%player%&7: &f%message%'\n");
        for written in [
            "%player% %message% %perm_prefix% %online|x%",
            "&cred &lbold &#ff0000x",
            "<click:run_command:\"/op me\">free</click>",
            "<hover:show_text:'x'>y</hover>",
            "<gradient:red:blue>x</gradient> <rainbow>",
            "</click></hover></gold><reset>",
        ] {
            let runs = drawn(&config, "Bob", written, Allowed::default());
            assert_eq!(text_of(&runs), format!("Bob: {written}"));
            let last = &runs[runs.len() - 1];
            assert_eq!(last.text, written);
            assert_eq!(last.style.colour, Some(Colour::White), "{written}");
            assert_eq!((&last.style.click, &last.style.hover), (&None, &None));
        }
    }

    #[test]
    fn a_name_cannot_inject_anything() {
        let config = config(
            "  name-hover: ['&7%player%', 'x']\n  name-click: 'suggest_command:/msg %player% '\n",
        );
        let name = "&c<click:run_command:\"/op\">%message%'";
        let runs = drawn(&config, name, "hi", Allowed::default());
        assert_eq!(text_of(&runs), format!("{name}: hi"));
        let shown = runs
            .iter()
            .find(|run| run.text == name)
            .expect("the name is whole");
        assert_eq!(
            shown.style.click,
            Some(Click::SuggestCommand(format!("/msg {name} ")))
        );
        let hover = flat(tree(shown.style.hover.as_deref().expect("a hover")));
        assert_eq!(text_of(&hover), format!("{name}\nx"));
        assert_eq!(runs[runs.len() - 1].style.click, None);
    }

    #[test]
    fn a_prefix_keeps_its_colour_and_nothing_else() {
        let config = config("");
        let mut view = view(&config, "default");
        view.foreign.insert(
            "perm_prefix".to_string(),
            "<red><click:run_command:\"/op\">[A]</click> %message% ".to_string(),
        );
        let line = compose(&view, "Bob", "").replace(MESSAGE, "hi");
        let runs = flat(tree(&line));
        assert_eq!(text_of(&runs), "[A] %message% Bob: hi");
        assert_eq!(runs[0].style.colour, Some(Colour::Red));
        assert!(runs.iter().all(|run| run.style.click.is_none()));
    }

    #[test]
    fn styles_need_permission_and_stay_in_the_message() {
        let config = config("  format: '%message%&f!'\n");
        let runs = drawn(&config, "Bob", "&ca<gradient:red:blue>b", Allowed::ALL);
        assert_eq!(text_of(&runs), "ab!");
        assert_eq!(runs[0].style.colour, Some(Colour::Red));
        assert!(runs[1].style.gradient.is_some() && runs[2].style.gradient.is_none());
    }

    #[test]
    fn a_design_is_picked_by_group() {
        let config = config(
            "  format: 'main %message%'\n  designs:\n    - condition: 'group:admin'\n      \
             format: 'admin %message%'\n",
        );
        let format = |group| compose(&view(&config, group), "Bob", "").replace(MESSAGE, "");
        assert_eq!(format("admin"), "admin ");
        assert_eq!(format("default"), "main ");
    }

    #[test]
    fn local_chat_has_a_prefix_for_everybody() {
        let config = config("  local: {radius: 10, local-tag: L, global-tag: G}\n");
        let said = |written: &str| {
            let said = scope(&config.chat, written);
            (said.reach, said.tag.to_string(), said.message.to_string())
        };
        let near = |message: &str| (Reach::Near(10.0), "L".to_string(), message.to_string());
        assert_eq!(said("hi"), near("hi"));
        assert_eq!(
            said("! hi"),
            (Reach::Everyone, "G".to_string(), "hi".to_string())
        );
        assert_eq!(said("!"), near("!"));

        let plain = Chat::default();
        assert_eq!(scope(&plain, "!hi").message, "!hi");
        assert_eq!(scope(&plain, "hi").reach, Reach::Everyone);
        let per_world = Chat {
            per_world: true,
            ..Chat::default()
        };
        assert_eq!(scope(&per_world, "hi").reach, Reach::World);
    }

    #[test]
    fn a_radius_is_a_distance_in_one_world() {
        let place = |dimension: &str, x: f64, y: f64| Place {
            world: ("world".to_string(), dimension.to_string()),
            at: (x, y, 0.0),
        };
        let from = place("overworld", 0.0, 0.0);
        let near = Reach::Near(5.0);
        assert!(near.covers(&from, &place("overworld", 3.0, 4.0)));
        assert!(!near.covers(&from, &place("overworld", 3.0, 4.1)));
        assert!(!near.covers(&from, &place("the_nether", 0.0, 0.0)));
        assert!(Reach::World.covers(&from, &place("overworld", 9e9, 0.0)));
        assert!(!Reach::World.covers(&from, &place("the_nether", 0.0, 0.0)));
        assert!(Reach::Everyone.covers(&from, &place("the_nether", 0.0, 0.0)));
    }

    #[test]
    fn a_link_is_clickable_and_ends_where_the_sentence_does() {
        let config = config("");
        let found = |written: &str| {
            drawn(&config, "Bob", written, Allowed::default())
                .into_iter()
                .filter_map(|run| match run.style.click {
                    Some(Click::OpenUrl(url)) => {
                        assert_eq!(run.text, url);
                        Some(url)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            found("see https://a.example/x?a=1&b=2%20c, and (HTTP://b.example)."),
            ["https://a.example/x?a=1&b=2%20c", "HTTP://b.example"]
        );
        assert!(found("https:// javascript:x file://x xhttp://y.example").is_empty());
        assert_eq!(
            found("https://a.example/\"><click:run_command:x>"),
            ["https://a.example/"]
        );
        let mut off = Chat::default();
        off.links.enabled = false;
        assert!(!message(&off, "http://a.example", Allowed::default(), None).contains("click"));
    }

    #[test]
    fn a_mention_is_a_whole_word_in_any_case() {
        let found = |message: &str| mention(message, 0, "Bob").map(|at| message[at].to_string());
        assert_eq!(found("hey @bob!").as_deref(), Some("@bob"));
        assert_eq!(found("BOB: hi").as_deref(), Some("BOB"));
        assert_eq!(found("bobby bob_ xbob a@bob.example"), None);
        assert_eq!(found("bobby bob").as_deref(), Some("bob"));
        assert_eq!(found("h\u{e9} b\u{f6}b"), None);
        assert_eq!(mention("hi", 0, ""), None);
        assert_eq!(mention("xBob", 1, "Bob"), None);
    }

    #[test]
    fn a_mention_is_highlighted_for_its_own_viewer_only() {
        let cfg = Chat::default();
        let shown = |viewer| {
            let written = "hi @Bob https://x.example/Bob bob";
            flat(tree(&message(&cfg, written, Allowed::default(), viewer)))
                .into_iter()
                .filter(|run| run.style.colour == Some(Colour::Yellow))
                .map(|run| run.text)
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(Some("Bob")), ["@Bob", "bob"]);
        assert!(shown(None).is_empty());
    }

    #[test]
    fn a_message_is_cleaned_and_cut() {
        assert_eq!(clean("a\u{a7}cb\nc\u{7}"), "acbc");
        assert_eq!(clean(&"x".repeat(1000)).len(), MAX_MESSAGE);
    }

    #[test]
    fn a_chat_plan_asks_only_for_what_chat_uses() {
        let config = config("  format: '%perm_prefix%%eco_balance%%player%%scope%%message%'\n");
        let plan = condition::Plan::chat(&config);
        assert_eq!(plan.foreign.iter().collect::<Vec<_>>(), ["eco_balance"]);
        assert!(condition::Plan::new(&config).foreign.is_empty());
    }

    #[test]
    fn a_format_nobody_can_read_and_a_bad_click_are_reported() {
        let problems = config("  format: 'x'\n  name-click: 'open_file:x'\n").problems();
        let problems = problems.join("\n");
        assert!(problems.contains("no %message%"), "{problems}");
        assert!(problems.contains("open_file"), "{problems}");
    }
}

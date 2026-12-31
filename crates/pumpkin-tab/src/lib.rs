//! `PumpkinTAB`, a tab list plugin for Pumpkin.
//!
//! Header, footer, per-player names, group prefixes, sorting, animations, a
//! shared bossbar and a sidebar - driven from one YAML file, resolved through
//! [PumpkinPIE](https://github.com/Rennex07/PumpkinPIE) when it is there and
//! without it when it is not.
//!
//! ## Groups, and where they come from
//!
//! `groups:` is a plain list of names, **highest first**, and the position in the
//! list *is* the sort order - there is no `order` number to keep in step with
//! anything. A player is shown as the **first group in the list that they
//! qualify for**, and as `default` if none match. See [`config::Config::groups`]
//! and [`groups`].
//!
//! With [PumboPerms](https://github.com/PumboMC/PumboPerms) loaded, a player
//! qualifies for the first listed group that PumboPerms reports among their
//! inherited groups; see [`perms`]. `default` is skipped there so
//! `op-level-groups` still reaches an operator PumboPerms puts in `default`; it
//! remains the final fallback. Without PumboPerms, a player qualifies for a group
//! whose node `group.<name>` is granted on the host.
//!
//! A group entry carries a name and nothing else: no `prefix`, no `suffix`, no
//! `order`, no `permission`. A prefix would then be defined twice - here and in
//! PumboPerms - and the two copies would eventually disagree. It belongs to
//! PumboPerms and reaches the tab list as `%pumboperms_prefix%` or its
//! `%perm_prefix%` alias.
//!
//! There is no per-group `permission` field either. The node is **derived from
//! the name**, as `group.<name>` ([`config::Config::node_for`]). PumboPerms gives
//! an inherited group the same node and publishes it to the host too, so the same
//! string works when PumboPerms is absent or cannot answer.
//!
//! `op-level-groups:` is the other way in: an op level mapped to a group
//! qualifies for it without anybody having been granted its node. With PumboPerms
//! that fallback asks `check` about the candidate's node, so an explicit denial
//! still skips the group.
//!
//! PumboPerms is optional and absent from the metadata's `dependencies`, like
//! PumpkinPIE. It is asked through the host's inter-plugin call; when it is not
//! loaded or has no data for a player yet, PumboPerms placeholders stay written
//! and groups fall back to the host's permission nodes.
//!
//! ## Who owns the refresh loop
//!
//! [`restart_refresh`] and nothing else. It cancels whatever task is live and
//! arms a new one, and it is called from exactly two places: `on_load` and the
//! *success* path of [`reload`]. The action bar has a loop of its own there, because
//! a client fades the text out on a fixed schedule the refresh knows nothing about.
//!
//! It used to be split in half. `state::install` cancelled the loop - sensibly,
//! because a changed `refresh-interval-ticks` has to be rescheduled - and only
//! `on_load` ever armed a replacement, so the first `/tab reload` left the plugin
//! with no loop at all: the tab list froze at whatever the command's one-shot
//! refresh had pushed, and placeholders, latency and animations only moved again
//! after a restart. Both halves now live in one function, which is why a failed
//! reload is still free to keep the old loop on the old interval: it never
//! reaches the arming call.
//!
//! ## What the host will not let a plugin do
//!
//! All read out of the host's source, all of them shaping the design:
//!
//! - **No per-viewer tab-list name.** `set-tab-list-name`, `set-tab-list-order`
//!   and `set-tab-list-latency` all call `world.broadcast_packet_all`
//!   (`entity/player.rs:1006`, `:1022`, `:1034`). They look per-player and are
//!   not. The header and footer *are* per-viewer
//!   (`entity/player.rs:925`, `try_send_client_packet` and not a broadcast), and
//!   are Java-only.
//! - **`hide-player` does nothing to a client.** `hide_player` only inserts into
//!   `hidden_players` and emits no packet at all
//!   (`entity/player.rs:3848`), so nothing reaches the tab list. The set *is*
//!   read, by `can_see` (`entity/player.rs:3862`), but that only answers a
//!   plugin's own question; it is not what the client draws.
//!   `set-tab-list-listed` (`entity/player.rs:1046`) is the only real way to
//!   hide an entry.
//! - **`get-ping` is 0 for every Bedrock client**, because the Java keep-alive
//!   handler holds the only two writers of `player.ping`
//!   (`net/java/play/keep_alive.rs:17` and `:24`) and a Bedrock connection never
//!   reaches it. It is pushed anyway; the host keeps a separate
//!   `tab_list_latency` field that otherwise stays 0 and leaves every client
//!   showing no bars.
//! - **No fake or offline players.** `CPlayerInfoUpdate` has no arm in the
//!   packet serializer and `send-packet` discards that silently, returning `Ok(())`
//!   (`wasm_host/wit/v0_1/player.rs:3577-3581`).
//! - **A team can hold any string, not just a player.** `add-player-to-team` is
//!   called `player` throughout the WIT, but the host does `team.players.push(name)`
//!   with no lookup of any entity, so a free-form sidebar line is built as a team
//!   with an invisible entry name. See [`scoreboard`].
//!
//! ## Compatibility
//!
//! A component only loads on a server built from a commit with the same
//! `pumpkin-plugin-api` WIT, and **the version number cannot be used to check**:
//! Pumpkin kept `0.2.0+26.3-26.51` across a WIT change. A mismatch shows as
//! `type-checking export func 'handle-event'` and nothing else. This build is
//! pinned to Pumpkin `0.3.0+26.4-26.70`, commit
//! `6f6321a824462476d958f854b29c11bf005e6993`, plugin WIT
//! `41421d83fdd0ca4de91eac0672f0cb1e9eb460be`.

use std::sync::OnceLock;

use pumpkin_plugin_api::{
    Context, Plugin, PluginMetadata, Result, Server,
    events::{EventPriority, EventRef, PlayerJoinEvent, PlayerLeaveEvent, ServerLoadEvent},
    permission::PermissionDefault,
};
use tracing::{debug, error, info, warn};

use state::Loop;

#[cfg(target_arch = "wasm32")]
use pumpkin_plugin_api::register_plugin;

mod bedrock;
/// Each Java client's private scoreboard, and sending only what changed.
pub mod board;
/// The boss bars.
pub mod bossbar;
/// Chat formats, and the join and quit messages.
pub mod chat;
/// Command registration and the handlers behind it.
pub mod commands;
/// Which design a player gets.
pub mod condition;
/// The configuration and its models.
pub mod config;
/// Which group a player is shown as.
pub mod groups;
/// PumboPerms: groups, rank text and permission checks through its inter-plugin call.
pub mod perms;
/// Asking PumpkinPIE for whatever the built-ins could not answer.
pub mod pie;
/// What each player switched off.
pub mod players;
/// Placeholder resolution.
pub mod render;
/// The sidebar.
pub mod scoreboard;
/// The optional sections of the configuration.
pub mod sections;
/// Tab-list order by rules.
pub mod sorting;
/// The plugin's state.
pub mod state;
mod storage;
/// The refresh, and everything it pushes.
pub mod tab;
/// Tags, the component builder, legacy codes and `%placeholder%` scanning.
pub mod text;
/// The clock and how it is written.
pub mod time;

/// The plugin name, and therefore the only permission namespace it may register.
pub const PLUGIN: &str = "PumpkinTAB";

/// The `/tab` command itself, for everybody, because the node on a command covers its
/// whole tree and a player needs to reach the parts that are theirs.
pub const COMMAND: &str = "PumpkinTAB:command";

/// Every part of `/tab` that is for staff.
pub const USE: &str = "PumpkinTAB:use";

/// Hiding or showing one's own scoreboard, boss bar and action bar.
pub const TOGGLE: &str = "PumpkinTAB:toggle";

/// Picking a scoreboard design by name.
pub const SHOW: &str = "PumpkinTAB:scoreboard.show";

/// `&c` and `<red>` in one's own chat messages.
pub const CHAT_COLOR: &str = "PumpkinTAB:chat.color";

/// Bold, italic and the other styles in one's own chat messages.
pub const CHAT_FORMAT: &str = "PumpkinTAB:chat.format";

/// Hex colours, gradients and rainbows in one's own chat messages.
pub const CHAT_HEX: &str = "PumpkinTAB:chat.hex";

/// Every node this plugin registers.
///
/// Spelled as a literal because `concat!` needs a literal rather than a const, so
/// it cannot be derived from [`PLUGIN`]. The test below is what ties the two
/// together, and it is why renaming the plugin cannot leave a node stranded in
/// the old namespace.
pub const COMMAND_NODES: [&str; 7] = [
    COMMAND,
    USE,
    TOGGLE,
    SHOW,
    CHAT_COLOR,
    CHAT_FORMAT,
    CHAT_HEX,
];

/// The provider's plugin name, and so its IPC address.
///
/// Named nowhere in the plugin metadata's `dependencies`: PIE is a soft
/// dependency, and a hard one would make this plugin refuse to load without it.
const PROVIDER: &str = "PumpkinPIE";

/// The plugin's data folder as seen from inside the WASI sandbox.
///
/// The host returns the guest path of its preopen, which is always `data`
/// (`wasm_host/wit/v0_1/context.rs:1731` hardcodes it); the real directory is
/// `plugins/data/PumpkinTAB` on the host side.
static DATA_FOLDER: OnceLock<String> = OnceLock::new();

/// Re-reads `config.yml`, keeping the previous one if it is broken.
///
/// Returns whether the reload was clean, along with anything that went wrong.
///
/// On the clean path the refresh is re-armed at the new interval, so a changed
/// `refresh-interval-ticks` takes effect without a restart. On the broken path
/// nothing is touched at all - not the configuration, not the sidebar handles,
/// not the bar, and not the running loop, which keeps ticking on the old interval
/// with the old configuration until a reload succeeds.
pub async fn reload() -> Option<(bool, Vec<String>)> {
    let folder = DATA_FOLDER.get()?.clone();
    let loaded = storage::load(&folder);

    // A broken config is not swapped in. Reverting to defaults would silently
    // flatten every group and every animation, which is worse than not reloading.
    let Some(problem) = loaded.error else {
        let (refresh, action_bar) = loop_ticks(&loaded.config);
        state::install(loaded.config).await;
        restart_refresh(refresh, action_bar);
        chat::listen();
        return Some((true, Vec::new()));
    };
    Some((false, vec![format!("{}: {problem}", config::CONFIG_FILE)]))
}

/// How often each loop runs, and [`None`] for an action bar that is off.
fn loop_ticks(config: &config::Config) -> (u64, Option<u64>) {
    let action_bar = &config.action_bar;
    (
        config.refresh_ticks(),
        action_bar.enabled.then(|| action_bar.ticks()),
    )
}

/// The folder `players.yml` lives in, once the plugin has loaded.
pub fn data_folder() -> Option<&'static str> {
    DATA_FOLDER.get().map(String::as_str)
}

/// Cancels the live refresh and arms a new one every `ticks` ticks.
///
/// The only place a refresh task is created, and the reason a `/tab reload` leaves
/// the plugin still updating. See the module header for how the two halves of
/// this used to be split across `state::install` and `on_load`.
///
/// Cancel-then-schedule rather than the other way round: `schedule_repeating_task`
/// sets the first run one whole period out (`server/scheduler.rs:112`), so
/// cancelling afterwards would also be safe, but taking the old id out first means
/// the window in which *no* loop is armed is the length of two host calls rather
/// than a full interval, and nothing else in the plugin has to reason about the
/// order.
pub fn restart_refresh(ticks: u64, action_bar: Option<u64>) {
    use pumpkin_plugin_api::scheduler::{cancel_task, schedule_repeating_task};

    for stale in [Loop::Refresh.take(), Loop::ActionBar.take()]
        .into_iter()
        .flatten()
    {
        cancel_task(stale);
    }
    // Displacing nothing is the point: the `take` above is what makes it so. If
    // this ever returns a task, something armed a loop without going through here.
    Loop::Refresh.arm(schedule_repeating_task(ticks, ticks, tick));
    if let Some(ticks) = action_bar {
        Loop::ActionBar.arm(schedule_repeating_task(ticks, ticks, action_bar_tick));
    }
    debug!("the refresh is armed again, every {ticks} tick(s)");
}

/// Runs the refresh once. The body of the loop armed by [`restart_refresh`].
///
/// Returns without touching anything before the plugin has installed a
/// configuration, which is the state a scheduled task can be in if `on_load`
/// failed after arming: the host does not unwind a failed load, so the task can
/// outlive the error. Doing nothing is the right answer there, and it does not
/// stop the loop from being cancelled by `on_unload`.
async fn tick(server: Server) {
    let Some(_update) = state::UPDATE.try_lock() else {
        return;
    };
    if let Some(snapshot) = state::snapshot() {
        tab::refresh_all(&server, &snapshot).await;
    }
}

/// Sends the action bars once.
///
/// Guarded by a lock of its own rather than [`state::UPDATE`]: it shares nothing with a
/// refresh, and two loops due on the same tick would otherwise starve one another.
async fn action_bar_tick(server: Server) {
    static RUNNING: async_lock::Mutex<()> = async_lock::Mutex::new(());
    let Some(_running) = RUNNING.try_lock() else {
        return;
    };
    if let Some(snapshot) = state::snapshot() {
        tab::action_bars(&server, &snapshot).await;
    }
}

/// The expansion plugin. Holds no state of its own; the globals it would keep are
/// in [`state`].
pub struct PumpkinTAB;

impl Plugin for PumpkinTAB {
    fn new() -> Self {
        Self
    }

    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            name: PLUGIN.to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            authors: vec!["Rennex07".to_string()],
            description: "A tab list for Pumpkin: groups, sorting, animations, a header and \
                          footer, a bossbar and a sidebar."
                .to_string(),
            // PumpkinPIE is deliberately absent. It is a soft dependency, and
            // naming it here would make this plugin refuse to load without it.
            dependencies: Vec::new(),
            permissions: vec![
                // The data folder is how the configuration survives a restart.
                // Without these the host does not preopen it and every `std::fs`
                // call fails.
                //
                // Note the host asks for these interactively on first load, and
                // skips the plugin when it cannot ask. See the README.
                pumpkin_plugin_api::permissions::FS_READ_DATA.to_string(),
                pumpkin_plugin_api::permissions::FS_WRITE_DATA.to_string(),
            ],
        }
    }

    async fn on_load(&self, context: Context) -> Result<()> {
        let folder = context.get_data_folder();
        // `set` rather than `get_or_init`: on_load runs once, and a second
        // `get_or_init` would be silently wrong if it ever did not.
        let _ = DATA_FOLDER.set(folder.clone());

        let loaded = storage::load(&folder);

        // A tab list that could not read its own configuration must not start.
        // Falling back to defaults would quietly flatten every group.
        if let Some(problem) = &loaded.error {
            return Err(format!(
                "{} in {folder} could not be read ({problem}); the shipped default was NOT used, \
                 because guessing at a tab list is worse than not starting",
                config::CONFIG_FILE
            ));
        }
        if loaded.created {
            info!("wrote the default {} to {folder}", config::CONFIG_FILE);
        }

        for problem in loaded.config.problems() {
            warn!("config.yml: {problem}");
        }

        let group_count = loaded.config.groups_by_order().len();
        let animation_count = loaded.config.animations.len();
        let (refresh, action_bar) = loop_ticks(&loaded.config);
        state::install(loaded.config).await;
        players::load(&folder);

        // Just the command node. Groups are *not* registered here: the node that
        // names a group belongs to the permission plugin that owns it
        // (PumboPerms, see `config::PERM_PLUGIN`), and registering
        // `group.<name>` under this plugin's own name would be a second,
        // conflicting answer.
        let node_count = register_nodes(&context);

        // `COMMAND` already contains a colon, so the host does not prefix it again.
        // It would otherwise become `PumpkinTAB:PumpkinTAB:command` and never resolve.
        context
            .register_command(commands::command(), COMMAND.to_owned())
            .await;

        // Join is blocking so the tab list is right before the player sees it;
        // leave is not, because nothing needs to be in place afterwards.
        context.register_event_handler::<PlayerJoinEvent, _>(OnJoin, EventPriority::Normal, true);
        context.register_event_handler::<PlayerLeaveEvent, _>(OnLeave, EventPriority::Low, false);
        context.register_event_handler::<PlayerLeaveEvent, _>(OnQuit, EventPriority::Normal, true);

        // The refresh loop. Twenty ticks is one second and is the floor the config
        // can ask for; every setter here broadcasts to the world, so a faster
        // loop spends bandwidth the client cannot use.
        restart_refresh(refresh, action_bar);

        info!(
            "{PLUGIN} {} ready: {group_count} group(s), {animation_count} animation(s), \
             {node_count} permission node(s), refreshing every {refresh} tick(s). \
             PumboPerms and {PROVIDER} are optional; PumboPerms placeholders stay as written \
             without it, and anything {PROVIDER} does not answer is left in the text as written.",
            env!("CARGO_PKG_VERSION")
        );

        // Ticks can start while other plugins are still loading, so at startup this waits for
        // the server to be done. The task covers a load while the server is already running.
        // See `chat` for why it has to be last.
        context.register_event_handler::<ServerLoadEvent, _>(
            OnServerLoad,
            EventPriority::Normal,
            false,
        );
        chat::keep(context);
        pumpkin_plugin_api::scheduler::schedule_delayed_task(1, |_| async { chat::listen() });
        Ok(())
    }

    async fn on_unload(&self, context: Context) -> Result<()> {
        // Cancels the refresh and empties the bar. Deliberately does not message
        // PumpkinPIE: plugins unload in load order, so the provider's store is
        // already gone and messaging it traps the guest.
        let _update = state::UPDATE.lock().await;
        for player in context.get_server().get_all_players() {
            bedrock::clear(&player);
            state::with_board(&player.get_name(), |board| board.release(&player));
        }
        state::unload().await;
        info!("{PLUGIN} unloaded");
        Ok(())
    }
}

/// Registers the command nodes.
///
/// Returns how many ended up registered, so the startup line can say so rather than
/// leaving the admin to infer it from silence.
fn register_nodes(context: &Context) -> usize {
    [
        (
            COMMAND,
            "Allows reaching /tab at all.",
            PermissionDefault::Allow,
        ),
        (USE, "Allows the staff parts of /tab.", operator_default()),
        (
            TOGGLE,
            "Allows hiding and showing one's own scoreboard, boss bar and action bar.",
            PermissionDefault::Allow,
        ),
        (
            SHOW,
            "Allows picking a scoreboard design with /tab scoreboard show.",
            operator_default(),
        ),
        (
            CHAT_COLOR,
            "Allows the sixteen colours in one's own chat messages.",
            operator_default(),
        ),
        (
            CHAT_FORMAT,
            "Allows bold, italic and other styles in one's own chat messages.",
            operator_default(),
        ),
        (
            CHAT_HEX,
            "Allows hex colours and gradients in one's own chat messages.",
            operator_default(),
        ),
    ]
    .into_iter()
    .filter(|(node, description, default)| register(context, node, description, *default))
    .count()
}

/// Registers one node, logging a real failure and ignoring a repeat.
///
/// Returns whether the node is registered, so a count can be reported.
///
/// Registration is not idempotent on the host: a second call for the same node
/// returns `Err("Permission … is already registered")`. That is not fatal, so it
/// is logged and dropped, which is what makes a `/tab reload` safe.
fn register(context: &Context, node: &str, description: &str, default: PermissionDefault) -> bool {
    use pumpkin_plugin_api::permission::Permission;

    match context.register_permission(&Permission {
        node: node.to_string(),
        description: description.to_string(),
        default,
        // Always empty on purpose. The host only reads a permission's `children`
        // when walking a player's *attachment* parents
        // (`pumpkin-util/src/permission.rs:363`); the registry-default path reads
        // `default` and nothing else, so declaring children would have no effect
        // on any default and would read as if it did.
        children: Vec::new(),
    }) {
        Ok(()) => {
            tracing::debug!("registered permission {node}");
            true
        }
        Err(message) if message.contains("already registered") => {
            tracing::debug!("permission {node} was already registered");
            true
        }
        Err(message) => {
            // A namespace mistake lands here, and every command behind the node
            // becomes invisible to everybody, operators included.
            error!("could not register {node}: {message}");
            false
        }
    }
}

fn operator_default() -> PermissionDefault {
    pumpkin_plugin_api::permission::PermissionDefault::Op(
        pumpkin_plugin_api::permission::PermissionLevel::Two,
    )
}

/// Puts one freshly-joined player's tab list in place immediately.
struct OnJoin;

impl pumpkin_plugin_api::EventHandler<PlayerJoinEvent> for OnJoin {
    async fn handle(&self, server: Server, joining: EventRef<'_, PlayerJoinEvent>) {
        let Ok(event) = joining.get() else { return };
        let _update = state::UPDATE.lock().await;
        perms::forget_player(&pumpkin_plugin_api::uuid::to_string(event.player.get_id()));
        state::forget_player(&event.player.get_name());
        tab::drop_stale_bar_member(&server, &event.player).await;
        if let Some(snapshot) = state::snapshot() {
            tab::apply_player(&server, &snapshot, &event.player).await;
            let format = &snapshot.config.join_quit.join;
            if let Some(message) = chat::announce(&server, &snapshot, &event.player, format).await {
                let _ = joining.update(|event| event.join_message = message);
            }
        }
        // Everybody else has to see the newcomer's name tag and place in the list, and
        // the newcomer everybody's. Soon rather than now: they are not in the player
        // list yet.
        pumpkin_plugin_api::scheduler::schedule_delayed_task(2, tick);
    }
}

/// Moves the chat handler behind those of every plugin that loaded.
struct OnServerLoad;

impl pumpkin_plugin_api::EventHandler<ServerLoadEvent> for OnServerLoad {
    async fn handle(&self, _server: Server, _event: EventRef<'_, ServerLoadEvent>) {
        chat::listen();
    }
}

/// Forgets a departing player.
struct OnLeave;

impl pumpkin_plugin_api::EventHandler<PlayerLeaveEvent> for OnLeave {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerLeaveEvent>) {
        let Ok(event) = event.get() else { return };
        let _update = state::UPDATE.lock().await;
        bedrock::clear(&event.player);
        perms::forget_player(&pumpkin_plugin_api::uuid::to_string(event.player.get_id()));
        state::forget_player(&event.player.get_name());
    }
}

/// Writes the quit message, which only a blocking handler can.
struct OnQuit;

impl pumpkin_plugin_api::EventHandler<PlayerLeaveEvent> for OnQuit {
    async fn handle(&self, server: Server, leaving: EventRef<'_, PlayerLeaveEvent>) {
        let Some(snapshot) = state::snapshot() else {
            return;
        };
        let format = &snapshot.config.join_quit.quit;
        if format.is_empty() {
            return;
        }
        let Ok(event) = leaving.get() else { return };
        if let Some(message) = chat::announce(&server, &snapshot, &event.player, format).await {
            let _ = leaving.update(|event| event.leave_message = message);
        }
    }
}

// The `init-plugin` export a component needs, and nothing on a host build wants.
// Gating to `wasm32` keeps `pumpkin-pie`'s own copy of the symbol from colliding
// with this one when the test harness links; dropping it entirely would fail the
// link outright with "failed to find export of function `init-plugin`".
#[cfg(target_arch = "wasm32")]
register_plugin!(PumpkinTAB);

#[cfg(test)]
mod tests {
    use super::*;
    use pumpkin_plugin_api::Plugin;

    #[test]
    fn every_node_this_plugin_registers_is_in_its_own_namespace() {
        // The host enforces this with an error, and the consequence is invisible:
        // the command reports "Unknown command" for everybody, operators included.
        for node in COMMAND_NODES {
            assert!(
                node.starts_with(&format!("{PLUGIN}:")),
                "{node} is outside the {PLUGIN}: namespace"
            );
        }
    }

    #[test]
    fn the_metadata_name_is_the_namespace() {
        // The host matches against `metadata.name`, not against a constant.
        assert_eq!(PumpkinTAB::new().metadata().name, PLUGIN);
    }

    #[test]
    fn pie_is_a_soft_dependency() {
        // Named nowhere in `dependencies`, which is what makes "loaded without
        // PumpkinPIE" a supported configuration rather than a failure.
        assert_eq!(PROVIDER, "PumpkinPIE");
        assert!(PumpkinTAB::new().metadata().dependencies.is_empty());
    }

    #[test]
    fn the_data_folder_falls_back_rather_than_panicking() {
        // Callable before `on_load`, from a test. Must not panic.
        assert_eq!(DATA_FOLDER.get().map(String::as_str), None);
    }

    #[test]
    fn a_reload_before_the_plugin_has_loaded_is_refused_rather_than_guessed() {
        // The `None` arm is what makes `/tab reload` answer "has no state to
        // reload" instead of reading a folder that was never opened. Reachable
        // from a test because the `OnceLock` is still empty here and the early
        // return happens before any host call.
        let mut reload = std::pin::pin!(crate::reload());
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert_eq!(
            std::future::Future::poll(reload.as_mut(), &mut context),
            std::task::Poll::Ready(None)
        );
    }

    /// Deliberately absent: a test that calls [`restart_refresh`] itself.
    ///
    /// `schedule_repeating_task` and `cancel_task` reach the host through
    /// wit-bindgen imports, and on a host build those are `unreachable!()` stubs,
    /// so the call panics rather than returning an error - the same trap
    /// `pie.rs` documents for the provider. The bookkeeping the reschedule
    /// performs is in [`state::Refresh`], where it is tested with dummy ids; the
    /// scheduling itself is verified on the server, by running `/tab reload` twice
    /// and then leaving a player connected and watching the tab list keep moving
    /// with no further command.
    #[test]
    fn a_restarted_refresh_is_never_armed_at_zero() {
        // `restart_refresh` hands this straight to `schedule_repeating_task` as
        // both the delay and the period. The host sets the first run one whole
        // period out (`server/scheduler.rs:112`), so a zero would be a task that
        // never fires at all, and the clamp is what keeps a `refresh-interval-ticks`
        // of 0 in config.yml from silently stopping the tab list.
        for asked in [0, 1, 20] {
            let config = crate::config::Config {
                refresh_interval_ticks: asked,
                ..Default::default()
            };
            assert_eq!(config.refresh_ticks(), asked.max(1));
            assert!(config.refresh_ticks() > 0);
        }
        // `Config::default()` is what a config that failed to parse falls back to,
        // so it has to be a usable interval rather than the `0` a derived
        // `Default` would leave in the field. Only `refresh_ticks` would otherwise
        // save it, which means a reload that passed the raw field would arm a task
        // with a zero period.
        assert_eq!(crate::config::DEFAULT_REFRESH_TICKS, 20);
        assert_eq!(crate::config::Config::default().refresh_interval_ticks, 20);
    }
}

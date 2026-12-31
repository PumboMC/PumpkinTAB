//! The `/tab` command tree.
//!
//! ## Where the permission checks live
//!
//! `context.register_command` attaches one permission node to the whole tree. The
//! per-node alternative, `command-node.require-with-handler-id`, is a stub on this
//! version of the host, and calling it traps the command. So the tree has a node that
//! everybody holds, and each handler checks its own: [`crate::USE`] for the staff parts
//! and [`crate::TOGGLE`] for what a player may do to their own screen.
//!
//! ## Why every subcommand is reachable from the console
//!
//! The console sender always passes permission checks on the host
//! (`CommandSender::has_permission` returns `true` for `Console` and `Rcon`
//! before any registry lookup), and that is the whole test harness: Minecraft
//! cannot be played here, so the console is how these commands are exercised.
//! It is also why `/tab preview` exists at all - it renders a template and prints
//! the result, which is the only way to see what a placeholder resolves to
//! without a client.

use pumpkin_plugin_api::{
    Server,
    command::{Command, CommandError, CommandNode, CommandSender, ConsumedArgs},
    commands::CommandHandler,
    text::TextComponent,
};

use crate::{
    SHOW, TOGGLE, USE, chat, condition, groups, perms, pie,
    players::{self, Feature},
    render::{self, View},
    state, tab, text,
};

/// What `/tab info` and `/tab check` print for PumboPerms.
fn describe_pumboperms(hello: Option<&perms::Hello>) -> String {
    match hello {
        Some(hello) => {
            let version = if hello.version.is_empty() {
                "an unknown version"
            } else {
                hello.version.as_str()
            };
            if hello.passive {
                format!("{version} (passive; PumboProx rules permissions)")
            } else {
                version.to_string()
            }
        }
        None => "not loaded".to_string(),
    }
}

/// `/tab`.
pub fn command() -> Command {
    Command::new(
        &["tab".to_string()],
        "Inspect and reload the PumpkinTAB tab list",
    )
    .then(CommandNode::literal("reload").execute(Reload))
    .then(CommandNode::literal("groups").execute(Groups))
    .then(CommandNode::literal("placeholders").execute(Placeholders))
    .then(
        CommandNode::literal("preview")
            .then(CommandNode::argument("template", greedy()).execute(Preview)),
    )
    .then(
        CommandNode::literal("check")
            .then(CommandNode::argument("player", single_word()).execute(Check)),
    )
    .then(
        CommandNode::literal("debug")
            .then(CommandNode::argument("player", single_word()).execute(Check)),
    )
    .then(CommandNode::literal("info").execute(Info))
    .then(
        CommandNode::literal("parse").then(
            CommandNode::argument("player", single_word())
                .then(CommandNode::argument("text", greedy()).execute(Parse)),
        ),
    )
    .then(
        CommandNode::literal("chat").then(
            CommandNode::argument("player", single_word())
                .then(CommandNode::argument("message", greedy()).execute(ChatPreview)),
        ),
    )
    .then(
        toggles(Feature::Scoreboard).then(
            CommandNode::literal("show")
                .then(CommandNode::argument("name", single_word()).execute(Show)),
        ),
    )
    .then(toggles(Feature::BossBar))
    .then(toggles(Feature::ActionBar))
}

/// `on`, `off` and `toggle` under a feature's name, each for oneself or a named player.
/// The name on its own is `toggle`.
fn toggles(feature: Feature) -> CommandNode {
    let mut node = CommandNode::literal(feature.name()).execute(Toggle(feature, None));
    for (word, wanted) in [("on", Some(true)), ("off", Some(false)), ("toggle", None)] {
        node = node.then(
            CommandNode::literal(word)
                .execute(Toggle(feature, wanted))
                .then(
                    CommandNode::argument("player", single_word())
                        .execute(ToggleOther(feature, wanted)),
                ),
        );
    }
    node
}

fn single_word() -> &'static pumpkin_plugin_api::command::ArgumentType {
    use pumpkin_plugin_api::command::{ArgumentType, StringType};
    static TYPE: std::sync::OnceLock<ArgumentType> = std::sync::OnceLock::new();
    TYPE.get_or_init(|| ArgumentType::String(StringType::SingleWord))
}

fn greedy() -> &'static pumpkin_plugin_api::command::ArgumentType {
    use pumpkin_plugin_api::command::{ArgumentType, StringType};
    static TYPE: std::sync::OnceLock<ArgumentType> = std::sync::OnceLock::new();
    TYPE.get_or_init(|| ArgumentType::String(StringType::Greedy))
}

fn reply(sender: &CommandSender, message: &str) {
    sender.send_message(TextComponent::text(message));
}

/// Reports a problem and yields a non-zero exit code.
///
/// Every user-facing failure goes through here rather than through
/// `CommandError::CommandFailed`. The host maps that variant onto
/// `DISPATCHER_PARSE_EXCEPTION`, which renders as
/// `Syntax error: Unexpected "<the whole message>"` with the text repeated and
/// quote marks around it (`wasm_host/wit/v0_1/commands/executor.rs:44`).
fn soft_error(sender: &CommandSender, message: impl Into<String>) -> Result<i32, CommandError> {
    sender.send_error(TextComponent::text(&message.into()));
    Ok(1)
}

/// Whether the sender holds `node`, telling them if not.
async fn allowed(sender: &CommandSender, node: &str) -> bool {
    let held = sender.has_permission(node.to_string()).await;
    if !held {
        sender.send_error(TextComponent::text(&format!(
            "You need the permission {node} for that."
        )));
    }
    held
}

fn word(args: &ConsumedArgs, name: &str) -> Option<String> {
    match args.get_value(name) {
        pumpkin_plugin_api::command::Arg::Simple(value) if !value.is_empty() => Some(value),
        _ => None,
    }
}

/// `/tab reload`
struct Reload;

impl CommandHandler for Reload {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        _args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !allowed(&sender, USE).await {
            return Ok(1);
        }
        let _update = state::UPDATE.lock().await;
        let Some((clean, problems)) = crate::reload().await else {
            return soft_error(&sender, "PumpkinTAB has no state to reload.");
        };
        if !clean {
            return soft_error(
                &sender,
                format!(
                    "config.yml could not be reloaded: {}. The previous configuration and the \
                     previous refresh interval are still in effect.",
                    problems.join("; ")
                ),
            );
        }

        let Some(snapshot) = state::snapshot() else {
            return soft_error(&sender, "PumpkinTAB has no state after reloading.");
        };
        // `reload` has already re-armed the loop at the new interval, so this is
        // only so the admin sees the edit on their own client without waiting out
        // a tick. Everything from here on is the loop's job.
        tab::refresh_all(&server, &snapshot).await;

        let warnings = snapshot.config.problems();
        let mut message = format!(
            "PumpkinTAB reloaded: {} group(s), {} animation(s), refreshing every {} tick(s).",
            snapshot.config.groups_by_order().len(),
            snapshot.config.animations.len(),
            snapshot.config.refresh_ticks()
        );
        for warning in warnings.iter().chain(problems.iter()) {
            message.push_str(&format!("\n! {warning}"));
        }
        reply(&sender, &message);
        Ok(if warnings.is_empty() { 0 } else { 1 })
    }
}

/// `/tab groups`
struct Groups;

impl CommandHandler for Groups {
    async fn handle(
        &self,
        sender: CommandSender,
        _server: Server,
        _args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !allowed(&sender, USE).await {
            return Ok(1);
        }
        let Some(snapshot) = state::snapshot() else {
            return soft_error(
                &sender,
                "PumpkinTAB has no state; it did not finish loading.",
            );
        };
        let config = &snapshot.config;

        if config.groups_by_order().is_empty() {
            reply(
                &sender,
                "No groups are configured; everyone is in the default group.",
            );
            return Ok(0);
        }

        let mut message = format!(
            "PumpkinTAB groups ({}), highest first:",
            config.groups_by_order().len()
        );
        for (index, name) in config.groups_by_order().iter().enumerate() {
            let node = config
                .node_for(name)
                .unwrap_or_else(|| "<unusable name>".to_string());
            let op_levels: Vec<String> = config
                .op_level_groups
                .iter()
                .filter(|(_, group)| group.as_str() == name.as_str())
                .map(|(level, _)| level.as_str().to_string())
                .collect();
            let via = if op_levels.is_empty() {
                String::new()
            } else {
                format!(", or op level {}", op_levels.join("/"))
            };
            message.push_str(&format!(
                "\n{:>4}. {:<12} sort {:>4}  via '{node}'{via}",
                index + 1,
                name,
                config.sort_value(index)
            ));
        }
        message.push_str(&format!("\nfallback: {}", crate::config::DEFAULT_GROUP));
        reply(&sender, &message);
        Ok(0)
    }
}

/// `/tab placeholders`
struct Placeholders;

impl CommandHandler for Placeholders {
    async fn handle(
        &self,
        sender: CommandSender,
        _server: Server,
        _args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !allowed(&sender, USE).await {
            return Ok(1);
        }
        let Some(snapshot) = state::snapshot() else {
            return soft_error(
                &sender,
                "PumpkinTAB has no state; it did not finish loading.",
            );
        };

        let mut message = format!(
            "PumpkinTAB answers {} built-in placeholder(s):",
            render::BUILT_INS.len() + 2
        );
        for name in render::BUILT_INS {
            message.push_str(&format!("\n  %{name}%"));
        }
        message.push_str(
            "\n  %pumboperms_meta:<key>%\n  %perm_meta:<key>%\n\
             \nThe pumboperms_* placeholders and their perm_* aliases are answered by PumboPerms.\n\
             Without PumboPerms they stay as written; those in `autohide` are removed.",
        );
        if snapshot.config.animations.is_empty() {
            message.push_str("\n\nNo animations are configured.");
        } else {
            message.push_str(&format!(
                "\n\n{} animation(s), by %animation:<name>%:",
                snapshot.config.animations.len()
            ));
            for (name, animation) in &snapshot.config.animations {
                message.push_str(&format!(
                    "\n  {name}: every {}ms, {} frame(s)",
                    animation.interval_ms(),
                    animation.texts.len()
                ));
            }
        }
        message.push_str(
            "\n\nAnything else is passed to PumpkinPIE. Whatever neither answers is left in the \
             text as written.",
        );
        reply(&sender, &message);
        Ok(0)
    }
}

/// `/tab preview <template>`
///
/// Renders a template with no player in view, which is what a shared header or
/// the bossbar title looks like, and prints the result **after** the colour
/// conversion, so the legacy codes that will actually be sent are visible.
struct Preview;

impl CommandHandler for Preview {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !allowed(&sender, USE).await {
            return Ok(1);
        }
        let Some(snapshot) = state::snapshot() else {
            return soft_error(
                &sender,
                "PumpkinTAB has no state; it did not finish loading.",
            );
        };
        let template = match args.get_value("template") {
            pumpkin_plugin_api::command::Arg::Simple(value) if !value.is_empty() => value,
            _ => {
                return soft_error(
                    &sender,
                    "give a template to preview, in quotes if it has spaces",
                );
            }
        };

        let view = View::shared(&snapshot.config, snapshot.clock, Some(&server));
        let rendered = render::render_locally(&view, &template);
        let legacy = text::to_legacy(&rendered);
        let left = render::count_placeholders(&rendered);

        let mut message = format!("template: {template}");
        message.push_str(&format!("\nrendered: {rendered}"));
        message.push_str(&format!("\nlegacy:   {legacy}"));
        if left == 0 {
            message.push_str("\nevery placeholder was answered locally.");
        } else {
            message.push_str(&format!(
                "\n{left} placeholder(s) are still in the text. This preview has no player in \
                 view, so %player%, %ping%, %group% and PumboPerms placeholders have nothing to \
                 resolve against and a foreign placeholder needs PumpkinPIE. Both are expected \
                 here and are answered during a real refresh."
            ));
        }
        reply(&sender, &message);
        Ok(0)
    }
}

/// `/tab check <player>`
struct Check;

impl CommandHandler for Check {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !allowed(&sender, USE).await {
            return Ok(1);
        }
        let Some(snapshot) = state::snapshot() else {
            return soft_error(
                &sender,
                "PumpkinTAB has no state; it did not finish loading.",
            );
        };
        let name = match args.get_value("player") {
            pumpkin_plugin_api::command::Arg::Simple(value) if !value.is_empty() => value,
            _ => return soft_error(&sender, "name a player"),
        };

        let Some(handle) = server.get_player_by_name(&name) else {
            return soft_error(
                &sender,
                format!(
                    "{name} is not online. Group resolution is per connected player, because \
                     PumboPerms and the permission manager are asked about that player, so there \
                     is nothing to show."
                ),
            );
        };

        let world = handle.get_world().get_name();
        let viewers = tab::look(&server, &snapshot, &[&handle]).await;
        let Some(viewer) = viewers.first() else {
            return soft_error(&sender, "PumpkinTAB has no state.");
        };
        let view = &viewer.view;
        let config = &snapshot.config;
        let group = view.group.unwrap_or(crate::config::DEFAULT_GROUP);
        let sort = viewer.order;

        let mut message = format!("{name} is shown as '{group}'");
        message.push_str(match viewer.reason {
            Some(groups::Reason::Granted) => " because its group node is granted.",
            Some(groups::Reason::Member) => " because PumboPerms lists it in that group.",
            Some(groups::Reason::OpLevel) => {
                " because no group node is granted but its op level qualifies."
            }
            None => " because no group matched, so this is the fallback.",
        });
        if snapshot.plan.sorting.is_empty() {
            message.push_str(&format!("\nsort order: {sort}"));
        } else {
            message.push_str("\nsort order: by sorting-rules");
        }
        message.push_str(&format!("\nworld: {world}"));
        message.push_str(&format!("\nping: {}", describe_ping(handle.get_ping())));
        let hello = perms::hello().await;
        message.push_str(&format!(
            "\nPumboPerms: {}",
            describe_pumboperms(hello.as_ref())
        ));
        if let Some(info) = &view.perms {
            message.push_str(&format!(
                "\nPumboPerms rank: '{}' ({}), weight {}, prefix '{}', suffix '{}'",
                info.rank, info.rank_display, info.weight, info.prefix, info.suffix
            ));
            message.push_str(&format!(
                "\nPumboPerms groups: {}",
                if info.groups.is_empty() {
                    "(none)".to_string()
                } else {
                    info.groups.join(", ")
                }
            ));
        } else if hello.as_ref().is_some_and(|hello| hello.passive) {
            message.push_str("\nPumboPerms has no data for this player yet (passive mode).");
        }
        message.push_str(&format!(
            "\nheader/footer here: {}",
            yes_no(config.header_footer.applies_in(&world))
        ));
        message.push_str(&format!(
            "\ntab name here: {}",
            yes_no(config.tab_list.applies_in(&world))
        ));
        let named = |found: Option<(usize, &str)>| match found {
            Some((_, name)) if !name.is_empty() => format!("design '{name}'"),
            Some((index, _)) => format!("design {}", index + 1),
            None => "the main one".to_string(),
        };
        let header = condition::first(&config.header_footer.designs, |d| &d.condition, view);
        let format = condition::first(&config.tab_list.designs, |d| &d.condition, view);
        let tag = condition::first(&config.name_tags.designs, |d| &d.condition, view);
        message.push_str(&format!(
            "\nheader/footer: {}",
            named(header.map(|(index, d)| (index, d.name.as_str())))
        ));
        message.push_str(&format!(
            "\ntab name: {}",
            named(format.map(|(index, d)| (index, d.name.as_str())))
        ));
        message.push_str(&format!(
            "\nname tag: {}",
            if config.name_tags.applies_in(&world) {
                named(tag.map(|(index, d)| (index, d.name.as_str())))
            } else {
                "off".to_string()
            }
        ));
        let designs = &config.scoreboard.designs;
        message.push_str(&format!(
            "\nscoreboard: {}",
            tab::sidebar_choice(viewer).map_or_else(
                || off(viewer.choice.scoreboard),
                |choice| named(choice.map(|index| (index, designs[index].name.as_str())))
            )
        ));
        let designs = &config.bossbar.designs;
        message.push_str(&format!(
            "\nboss bar: {}",
            tab::bar_choice(viewer).map_or_else(
                || off(viewer.choice.bossbar),
                |choice| named(
                    choice
                        .checked_sub(1)
                        .map(|index| (index, designs[index].name.as_str()))
                )
            )
        ));
        message.push_str(&format!(
            "\naction bar: {}",
            tab::action_bar_choice(viewer)
                .map_or_else(|| off(viewer.choice.actionbar), str::to_string)
        ));
        let format = format.map_or(&config.tab_list.format, |(_, design)| &design.format);
        let rendered = render::hide_unresolved(
            &render::render_locally(view, format),
            &config.tab_list.autohide,
        );
        message.push_str(&format!(
            "\ntab name renders as: {}",
            tab::component(&rendered).to_pretty_console()
        ));
        reply(&sender, &message);
        Ok(0)
    }
}

/// `/tab parse <player> <text>`
///
/// The text as that player would be shown it, PumpkinPIE included.
struct Parse;

impl CommandHandler for Parse {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !allowed(&sender, USE).await {
            return Ok(1);
        }
        let Some(snapshot) = state::snapshot() else {
            return soft_error(&sender, "PumpkinTAB has no state.");
        };
        let (Some(name), Some(template)) = (word(&args, "player"), word(&args, "text")) else {
            return soft_error(&sender, "name a player and give a text");
        };
        let Some(player) = server.get_player_by_name(&name) else {
            return soft_error(&sender, format!("{name} is not online."));
        };
        // The plan covers what the config asks for early, not what this text does.
        let mut plan = (*snapshot.plan).clone();
        plan.foreign.extend(
            render::placeholder_names(&template)
                .iter()
                .filter_map(|name| name.split_once('|'))
                .map(|(name, _)| name.to_string())
                .filter(|name| !render::is_local(name)),
        );
        let snapshot = state::Snapshot {
            plan: std::sync::Arc::new(plan),
            ..snapshot
        };
        let viewers = tab::look(&server, &snapshot, &[&player]).await;
        let mut batcher = pie::Batcher::new();
        for viewer in &viewers {
            batcher.add(
                &viewer.name,
                render::render_locally(&viewer.view, &template),
            );
        }
        let rendered = batcher.resolve_quietly().await.pop().unwrap_or(template);
        reply(&sender, &format!("text: {rendered}"));
        sender.send_message(tab::component(&rendered));
        for name in render::placeholder_names(&rendered) {
            reply(&sender, &format!("! nothing answers %{name}%"));
        }
        Ok(0)
    }
}

/// `/tab chat <player> <message>`
///
/// The line that player would send, shown only to whoever runs the command.
struct ChatPreview;

impl CommandHandler for ChatPreview {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !allowed(&sender, USE).await {
            return Ok(1);
        }
        let Some(snapshot) = state::snapshot() else {
            return soft_error(&sender, "PumpkinTAB has no state.");
        };
        let (Some(name), Some(message)) = (word(&args, "player"), word(&args, "message")) else {
            return soft_error(&sender, "name a player and give a message");
        };
        let Some(player) = server.get_player_by_name(&name) else {
            return soft_error(&sender, format!("{name} is not online."));
        };
        if !snapshot.config.chat.enabled {
            return soft_error(
                &sender,
                "chat.enabled is false, so the server writes chat itself.",
            );
        }
        sender.send_message(chat::preview(&server, &snapshot, &player, &message).await);
        Ok(0)
    }
}

/// `/tab info`
struct Info;

impl CommandHandler for Info {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        _args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !allowed(&sender, USE).await {
            return Ok(1);
        }
        let Some(snapshot) = state::snapshot() else {
            return soft_error(&sender, "PumpkinTAB has no state.");
        };
        let config = &snapshot.config;
        let section = |name: &str, enabled: bool, designs: usize| {
            let state = if enabled { "on" } else { "off" };
            match designs {
                0 => format!("\n  {name}: {state}"),
                1 => format!("\n  {name}: {state}, 1 design"),
                count => format!("\n  {name}: {state}, {count} designs"),
            }
        };
        let mut message = format!(
            "PumpkinTAB {}, refreshing every {} tick(s), {} player(s), {} private scoreboard(s)",
            env!("CARGO_PKG_VERSION"),
            config.refresh_ticks(),
            server.get_player_count(),
            state::board_count()
        );
        for (name, enabled, designs) in [
            (
                "header-footer",
                config.header_footer.enabled,
                config.header_footer.designs.len(),
            ),
            (
                "tab-list",
                config.tab_list.enabled,
                config.tab_list.designs.len(),
            ),
            (
                "scoreboard",
                config.scoreboard.enabled,
                config.scoreboard.designs.len(),
            ),
            (
                "bossbar",
                config.bossbar.enabled,
                config.bossbar.designs.len(),
            ),
            (
                "name-tags",
                config.name_tags.enabled,
                config.name_tags.designs.len(),
            ),
            (
                "action-bar",
                config.action_bar.enabled,
                config.action_bar.designs.len(),
            ),
            ("chat", config.chat.enabled, config.chat.designs.len()),
            ("belowname", config.belowname.enabled, 0),
            (
                "playerlist-objective",
                config.playerlist_objective.enabled,
                0,
            ),
        ] {
            message.push_str(&section(name, enabled, designs));
        }
        if snapshot.plan.sorting.is_empty() {
            message.push_str("\n  sorting: by group");
        } else {
            message.push_str(&format!(
                "\n  sorting: {} rule(s)",
                snapshot.plan.sorting.len()
            ));
        }
        let hello = perms::hello().await;
        message.push_str(&format!(
            "\n  PumboPerms: {}",
            describe_pumboperms(hello.as_ref())
        ));
        for problem in config.problems() {
            message.push_str(&format!("\n! {problem}"));
        }
        reply(&sender, &message);
        Ok(0)
    }
}

/// `/tab scoreboard|bossbar|actionbar [on|off|toggle]`
struct Toggle(Feature, Option<bool>);

impl CommandHandler for Toggle {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        _args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !allowed(&sender, TOGGLE).await {
            return Ok(1);
        }
        let Some(player) = sender.as_player() else {
            return soft_error(
                &sender,
                "name a player: the console has no screen of its own",
            );
        };
        choose(&sender, &server, &player, after_toggle(self.0), |choice| {
            switch(choice, self.0, self.1)
        })
        .await
    }
}

/// `/tab scoreboard|bossbar|actionbar on|off|toggle <player>`
struct ToggleOther(Feature, Option<bool>);

impl CommandHandler for ToggleOther {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !allowed(&sender, USE).await {
            return Ok(1);
        }
        let Some(name) = word(&args, "player") else {
            return soft_error(&sender, "name a player");
        };
        let Some(player) = server.get_player_by_name(&name) else {
            return soft_error(&sender, format!("{name} is not online."));
        };
        choose(&sender, &server, &player, after_toggle(self.0), |choice| {
            format!("{name}: {}", switch(choice, self.0, self.1))
        })
        .await
    }
}

/// `/tab scoreboard show <name>`
struct Show;

impl CommandHandler for Show {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !allowed(&sender, SHOW).await {
            return Ok(1);
        }
        let Some(player) = sender.as_player() else {
            return soft_error(&sender, "the console has no screen of its own");
        };
        let (Some(name), Some(snapshot)) = (word(&args, "name"), state::snapshot()) else {
            return soft_error(&sender, "name a scoreboard");
        };
        let designs = &snapshot.config.scoreboard.designs;
        let Some(design) = designs
            .iter()
            .find(|design| design.name.eq_ignore_ascii_case(&name))
        else {
            let names: Vec<&str> = designs
                .iter()
                .map(|design| design.name.as_str())
                .filter(|name| !name.is_empty())
                .collect();
            return soft_error(
                &sender,
                if names.is_empty() {
                    "No scoreboard in config.yml has a name.".to_string()
                } else {
                    format!(
                        "No scoreboard is called '{name}'. There is: {}.",
                        names.join(", ")
                    )
                },
            );
        };
        choose(&sender, &server, &player, After::Sidebar, |choice| {
            choice.scoreboard = true;
            choice.design = Some(design.name.clone());
            format!(
                "Showing the scoreboard '{}'. /tab scoreboard on goes back to the usual one.",
                design.name
            )
        })
        .await
    }
}

fn switch(choice: &mut players::Choice, feature: Feature, wanted: Option<bool>) -> String {
    let now = choice.set(feature, wanted);
    format!("{} {}", feature.name(), if now { "on" } else { "off" })
}

enum After {
    Sidebar,
    BossBar,
    ActionBar,
}

fn after_toggle(feature: Feature) -> After {
    match feature {
        Feature::Scoreboard => After::Sidebar,
        Feature::BossBar => After::BossBar,
        Feature::ActionBar => After::ActionBar,
    }
}

/// Changes a player's choices, saves them, and shows the result at once.
async fn choose(
    sender: &CommandSender,
    server: &Server,
    player: &pumpkin_plugin_api::player::Player,
    after: After,
    change: impl FnOnce(&mut players::Choice) -> String,
) -> Result<i32, CommandError> {
    let (Some(folder), Some(snapshot)) = (crate::data_folder(), state::snapshot()) else {
        return soft_error(sender, "PumpkinTAB has no state.");
    };
    let uuid = pumpkin_plugin_api::uuid::to_string(player.get_id());
    match players::change(folder, &uuid, change) {
        Ok(message) => reply(sender, &message),
        Err((message, error)) => {
            tracing::warn!("could not save {}: {error}", players::PLAYERS_FILE);
            reply(sender, &format!("{message}, until the server restarts"));
        }
    }
    match after {
        After::Sidebar => {
            let _update = state::UPDATE.lock().await;
            tab::refresh_player(server, &snapshot, player).await;
        }
        After::BossBar => {
            let _update = state::UPDATE.lock().await;
            tab::refresh_all(server, &snapshot).await;
        }
        After::ActionBar => {}
    }
    Ok(0)
}

/// Why something is not shown.
fn off(wanted: bool) -> String {
    if wanted {
        "off".to_string()
    } else {
        "off, by the player's own choice".to_string()
    }
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn describe_ping(millis: u32) -> String {
    if millis == 0 {
        // The host never writes a value for a Bedrock connection, and starts at
        // zero before the first Java keep-alive, so zero means "unknown" rather
        // than "instant".
        "unknown (0 is also what a client with no keep-alive yet reports)".to_string()
    } else {
        format!("{millis}ms")
    }
}

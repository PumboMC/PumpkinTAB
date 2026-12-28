//! The plugin's state.
//!
//! ## Handles are taken out while they are used
//!
//! The WIT resource handles - `BossBar`, `Scoreboard`, `Player`, `TextComponent` - are
//! neither `Copy` nor `Clone`. The boards and the bars are taken out of their slot for
//! the duration of a call and put back afterwards, rather than being held behind a lock
//! while the host is called: a host call may deliver an event back into this plugin
//! before it returns, and a lock held across it would be a deadlock.
//!
//! ## What was sent is remembered, what was resolved is not
//!
//! Every setter behind the tab list sends a packet whether or not anything changed, most
//! of them to every client. So the last text sent is kept here and an unchanged one is
//! not sent again. Nothing is resolved from it, so a refresh still starts from scratch,
//! and [`install`] forgets it so that a `/tab reload` sends everything once.
//!
//! ## What [`install`] deliberately does not own
//!
//! The repeating tasks belong to [`crate::restart_refresh`], which arms them from
//! `on_load` and from a *successful* reload. This module only remembers which are live,
//! each in a [`Refresh`], so that they can be cancelled exactly once.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, OnceLock},
};

use pumpkin_plugin_api::{player::Player, scheduler::cancel_task};

use crate::{
    board::Board,
    bossbar::{Bar, Key},
    condition::Plan,
    config::Config,
    groups,
    render::Clock,
};

/// The configuration and what was worked out from it, shared and never mutated in place.
static CONFIG: Mutex<Option<Snapshot>> = Mutex::new(None);
/// The repeating refresh, so it can be cancelled.
static REFRESH: Mutex<Refresh> = Mutex::new(Refresh::IDLE);
/// The action bar's own loop.
static ACTION_BAR: Mutex<Refresh> = Mutex::new(Refresh::IDLE);
/// The boss bars that are up, taken out for the duration of each use.
static BARS: Mutex<BTreeMap<Key, Bar>> = Mutex::new(BTreeMap::new());
/// Each Java player's scoreboard, by name.
static BOARDS: Mutex<BTreeMap<String, Board>> = Mutex::new(BTreeMap::new());
/// What each player's tab entry, header and footer were last set to, by name.
static SENT: Mutex<BTreeMap<String, Sent>> = Mutex::new(BTreeMap::new());

// Serializes refreshes, join/leave handlers, and configuration replacement across host calls.
pub static UPDATE: async_lock::Mutex<()> = async_lock::Mutex::new(());

/// The tab-list values last sent for one player. [`None`] is never sent.
#[derive(Debug, Default)]
pub struct Sent {
    pub header_footer: Option<(String, String)>,
    pub name: Option<Option<String>>,
    pub order: Option<i32>,
    pub latency: Option<i32>,
}

/// Stores `new` and says whether it has to be sent.
pub fn changed<T: PartialEq>(sent: &mut Option<T>, new: T) -> bool {
    if sent.as_ref() == Some(&new) {
        return false;
    }
    *sent = Some(new);
    true
}

/// A guard on a poisoned lock, rather than the panic `lock()` would raise.
///
/// A poisoned lock means a previous holder panicked. Everything behind one here
/// is plain data with no invariant a panic could have half-broken, so recovering
/// beats turning one panic into a permanently dead plugin - and it is the
/// reason this plugin has no `catch_unwind` anywhere.
///
/// `pub(crate)` so the same reasoning is written once rather than twice that drift.
pub(crate) fn recover<T>(result: std::sync::LockResult<MutexGuard<'_, T>>) -> MutexGuard<'_, T> {
    match result {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Everything a refresh needs, all of it `Clone`.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// The configuration.
    pub config: Arc<Config>,
    /// What has to be asked for before anything is rendered.
    pub plan: Arc<Plan>,
    /// The same for chat, which happens between refreshes.
    pub chat: Arc<Plan>,
    /// The clock animations read, so a reload does not restart them.
    pub clock: Clock,
}

/// The clock, which outlives every reload.
static CLOCK: OnceLock<Clock> = OnceLock::new();

/// The animation clock.
pub fn clock() -> Clock {
    *CLOCK.get_or_init(Clock::start)
}

/// Installs a freshly loaded configuration.
///
/// The old bars are emptied first, or they would stay on screen with no way to remove
/// them. The clock is *kept*, so a `/tab reload` does not restart every animation from
/// frame zero, and so are the boards, which the next refresh brings up to date.
///
/// The refresh task is left alone on purpose; see the module header.
pub async fn install(config: Config) {
    remove_bars().await;
    recover(SENT.lock()).clear();
    *recover(CONFIG.lock()) = Some(Snapshot {
        plan: Arc::new(Plan::new(&config)),
        chat: Arc::new(Plan::chat(&config)),
        config: Arc::new(config),
        clock: clock(),
    });
}

async fn remove_bars() {
    for bar in take_bars().into_values() {
        bar.handle.remove_all().await;
    }
}

/// A copy of the configuration, or [`None`] before the plugin has loaded.
pub fn snapshot() -> Option<Snapshot> {
    recover(CONFIG.lock()).clone()
}

/// Which refresh task is live, and the bookkeeping that keeps it that way.
///
/// At most one loop may run at a time. Two would push every packet twice a second
/// for an identical result, and - the part that actually hurts - `cancel_task`
/// takes exactly one id, so a loop that outlived its replacement could never be
/// taken back. [`Refresh::arm`] therefore hands back the task it displaced rather
/// than silently overwriting it, and the displaced id is a value rather than
/// something to log, so a caller that forgets it is caught by a test instead of
/// by a server that quietly stops updating.
///
/// A named type rather than a bare `Option<u32>` because the swap is then one
/// method instead of three lines repeated at each call site, and because the
/// bookkeeping is testable with dummy ids on the host: `schedule_repeating_task`
/// and `cancel_task` reach the host through wit-bindgen imports, which are
/// `unreachable!()` on a host build and trap rather than return an error. Same
/// precedent as the `pie.rs` note about calling the provider.
#[derive(Debug, PartialEq, Eq)]
pub struct Refresh {
    task: Option<u32>,
}

impl Refresh {
    /// No loop armed.
    pub const IDLE: Self = Self { task: None };

    /// Records `task` as the live loop and returns the one it displaced.
    pub fn arm(&mut self, task: u32) -> Option<u32> {
        self.task.replace(task)
    }

    /// Forgets the live loop, returning its id so the caller can cancel it.
    ///
    /// [`None`] means nothing was running, which is the normal case for a second
    /// [`Self::take`] and must not be an error.
    pub fn take(&mut self) -> Option<u32> {
        self.task.take()
    }

    /// The live task's id.
    pub fn armed(&self) -> Option<u32> {
        self.task
    }
}

/// One of the two repeating tasks.
#[derive(Debug, Clone, Copy)]
pub enum Loop {
    Refresh,
    ActionBar,
}

impl Loop {
    fn slot(self) -> MutexGuard<'static, Refresh> {
        recover(match self {
            Self::Refresh => REFRESH.lock(),
            Self::ActionBar => ACTION_BAR.lock(),
        })
    }

    /// Records the live task, returning the one it displaced.
    ///
    /// The displaced id is returned rather than logged because overwriting it is the bug
    /// [`Refresh`] exists to prevent. [`crate::restart_refresh`] takes the old one out
    /// first, so it always sees [`None`] here.
    pub fn arm(self, task: u32) -> Option<u32> {
        self.slot().arm(task)
    }

    /// Takes the live task out, returning its id so it can be cancelled.
    pub fn take(self) -> Option<u32> {
        self.slot().take()
    }
}

/// Takes the boss bars out, to be handed back with [`put_bars`].
pub fn take_bars() -> BTreeMap<Key, Bar> {
    std::mem::take(&mut *recover(BARS.lock()))
}

pub fn put_bars(bars: BTreeMap<Key, Bar>) {
    *recover(BARS.lock()) = bars;
}

/// Uses `player`'s board, which is an empty one the first time.
pub fn with_board<R>(player: &str, body: impl FnOnce(&mut Board) -> R) -> R {
    let mut board = recover(BOARDS.lock()).remove(player).unwrap_or_default();
    let out = body(&mut board);
    if board.is_live() {
        recover(BOARDS.lock()).insert(player.to_string(), board);
    }
    out
}

/// How many players have a scoreboard of their own, for `/tab info`.
pub fn board_count() -> usize {
    recover(BOARDS.lock()).len()
}

/// Uses what `player` was last sent, taking it out for the duration.
pub fn with_sent(player: &str, body: impl FnOnce(&mut Sent)) {
    let mut sent = recover(SENT.lock()).remove(player).unwrap_or_default();
    body(&mut sent);
    recover(SENT.lock()).insert(player.to_string(), sent);
}

/// Forgets what `player` was sent, so the next refresh sends all of it.
pub fn forget_sent(player: &str) {
    recover(SENT.lock()).remove(player);
}

/// Drops everything held for a player who left, and with it the host's table entries.
///
/// Also done when somebody joins, so that nothing left from an earlier connection can
/// pass for something this one was sent.
pub fn forget_player(player: &str) {
    recover(BOARDS.lock()).remove(player);
    forget_sent(player);
    let mut bars = recover(BARS.lock());
    bars.retain(|(_, owner), _| owner.as_deref() != Some(player));
    for bar in bars.values_mut() {
        bar.forget(player);
    }
}

/// The group `player` is shown as, owned so it outlives the state lock.
///
/// Returned as a plain tuple rather than a [`groups::Resolved`], which borrows
/// from the configuration. `/tab check` needs to keep the answer after the
/// snapshot is dropped, and a `&str` into an `Arc<Config>` cannot be made to.
pub fn resolve_for(player: &Player) -> Option<(String, i32, Option<&'static str>)> {
    let config = snapshot()?.config;
    let resolved = groups::resolve(&config, player);
    Some((
        resolved.name.to_string(),
        groups::sort_value(&config, &resolved),
        resolved.reason.map(|reason| reason.as_str()),
    ))
}

/// Cancels both loops and empties the bars.
pub async fn unload() {
    for task in [Loop::Refresh.take(), Loop::ActionBar.take()]
        .into_iter()
        .flatten()
    {
        cancel_task(task);
    }
    remove_bars().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unchanged_value_is_not_sent_again() {
        let mut sent = Sent::default();
        assert!(changed(&mut sent.order, 3));
        assert!(!changed(&mut sent.order, 3));
        assert!(changed(&mut sent.order, 4));
        // Clearing a name is a value of its own, and is sent the first time too.
        assert!(changed(&mut sent.name, None));
        assert!(!changed(&mut sent.name, None));
        assert!(changed(&mut sent.name, Some("a".to_string())));
    }

    #[test]
    fn the_clock_is_shared_so_a_reload_does_not_restart_animations() {
        let first = clock();
        let second = clock();
        // Same instant, so elapsed time only ever moves forwards.
        assert!(second.elapsed_ms() >= first.elapsed_ms());
    }

    /// The reload bookkeeping, in miniature, and testable because none of it calls
    /// the host: a task id is just a `u32`, and the function that turns the swap
    /// into two host calls is [`crate::restart_refresh`], exercised on the server.
    #[test]
    fn arming_a_second_refresh_hands_back_the_one_it_displaced() {
        let mut refresh = Refresh::IDLE;
        assert_eq!(refresh.armed(), None);
        assert_eq!(refresh.arm(1), None);
        // Returning the old id is what keeps it cancellable. Overwriting the slot
        // instead would leave a live loop nothing holds, and `cancel_task` cannot
        // find a task whose id was thrown away.
        assert_eq!(refresh.arm(2), Some(1));
        assert_eq!(refresh.armed(), Some(2));
    }

    #[test]
    fn taking_the_refresh_hands_back_the_id_to_cancel() {
        let mut refresh = Refresh::IDLE;
        assert_eq!(refresh.take(), None, "nothing armed is not an error");
        refresh.arm(7);
        assert_eq!(refresh.take(), Some(7));
        // Empty again, which is what makes `unload` idempotent: a second unload
        // must not cancel an id that has already been re-used by a later load.
        assert_eq!(refresh.take(), None);
    }

    #[test]
    fn a_reload_that_repeats_leaves_exactly_one_task_live() {
        // The two operations `restart_refresh` performs, in the order it
        // performs them: take, cancel, schedule, arm. After any number of reloads
        // exactly one id is remembered, and it is the newest.
        let mut refresh = Refresh::IDLE;
        for round in 1..=5u32 {
            let stale = refresh.take();
            assert_eq!(stale, (round > 1).then_some(round - 1));
            assert_eq!(refresh.arm(round), None, "the slot was cleared first");
        }
        assert_eq!(refresh.armed(), Some(5));
        assert_eq!(refresh.take(), Some(5));
    }
}

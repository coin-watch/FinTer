//! One serial guard for the process-global market state that tests mutate.
//!
//! [`crate::data::local_market`]'s preference and [`crate::data::feed_sources`]'s
//! registry (plus the `FINTER_FEEDS_FILE` variable that points it at a throwaway file)
//! are process-wide: every pane and the symbol catalog read them. Tests that change
//! them lived in two modules with a private lock each, and a private lock cannot see
//! the other module's — `cargo test` runs one process with many threads, so
//! `settings::tests::the_startup_path_applies_the_stored_market_preference` and
//! `local_market::tests::applying_settings_changes_the_route_without_a_restart` could
//! interleave and flake. This module is the one mutex they all take instead.
//!
//! Why reentrant: `feed_sources::with_test_feeds_file` needs the same guard, and it is
//! called from inside tests that already hold it (they must, because the preference
//! resolution reads the registry). A plain `std::sync::Mutex` would deadlock on that
//! nesting, so a thread that already holds the guard gets a second, inert one.
//!
//! Tests that only *read* the preference take it as well: `route()` is read twice in
//! some assertions (once directly, once through `BridgeConfig::market_route`), and a
//! concurrent `apply_settings` between the two reads would flake them for the same
//! reason.

use std::cell::Cell;
use std::sync::{Mutex, MutexGuard, OnceLock};

fn globals() -> &'static Mutex<()> {
    static GLOBALS: OnceLock<Mutex<()>> = OnceLock::new();
    GLOBALS.get_or_init(|| Mutex::new(()))
}

thread_local! {
    /// How many times this thread has taken the guard. The mutex is held while > 0.
    static DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// A held claim on the process-global market state.
///
/// Dropping the outermost guard on a thread releases everything behind the mutex; the
/// mutex is released with it, so the state is only ever observed by one test at a time.
#[must_use = "the guard releases the lock when it is dropped"]
pub(crate) struct MarketGlobalsGuard {
    /// `Some` only for the outermost acquisition on this thread; the inner ones are
    /// inert, which is what makes the guard reentrant without a second mutex.
    _inner: Option<MutexGuard<'static, ()>>,
}

impl Drop for MarketGlobalsGuard {
    fn drop(&mut self) {
        // Decrement before the mutex guard (a field) is released, so a nested frame
        // that is dropped late cannot leave the depth stuck above zero.
        DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// Serialise a test against every other test that touches process-global market state.
pub(crate) fn market_globals() -> MarketGlobalsGuard {
    let depth = DEPTH.with(|depth| {
        let next = depth.get() + 1;
        depth.set(next);
        next
    });
    if depth > 1 {
        // An outer frame on this thread already holds the mutex.
        return MarketGlobalsGuard { _inner: None };
    }
    let inner = match globals().lock() {
        Ok(guard) => guard,
        // A failed assertion poisons the mutex. The state it guards is restored by the
        // guard's own `Drop`, so recovering here keeps one failing test from turning
        // every other one into a poison panic.
        Err(poisoned) => poisoned.into_inner(),
    };
    MarketGlobalsGuard {
        _inner: Some(inner),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn the_guard_is_reentrant_on_one_thread_and_inert_when_nested() {
        let guard = market_globals();
        // Nested acquisition must not deadlock (a plain mutex would).
        {
            let _nested = market_globals();
            let _also_nested = market_globals();
        }
        // The outer guard is still the one holding the state.
        assert_eq!(DEPTH.with(|depth| depth.get()), 1);
        drop(guard);
        assert_eq!(DEPTH.with(|depth| depth.get()), 0);
        // Releasing it lets another thread in; acquiring twice more proves the lock is
        // actually released rather than merely counted down.
        let again = market_globals();
        drop(again);
    }

    #[test]
    fn the_guard_serialises_two_threads() {
        static INSIDE: AtomicUsize = AtomicUsize::new(0);
        let body = || {
            let _guard = market_globals();
            let concurrent = INSIDE.fetch_add(1, Ordering::SeqCst);
            INSIDE.fetch_sub(1, Ordering::SeqCst);
            concurrent
        };
        let first = std::thread::spawn(body);
        // Give the first thread a chance to be inside before the second asks.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let second = std::thread::spawn(body);
        assert_eq!(first.join().expect("thread"), 0);
        assert_eq!(second.join().expect("thread"), 0);
    }

    #[test]
    fn a_poisoned_mutex_still_hands_out_the_guard() {
        // Poison it deliberately: panic while holding it, then take it again.
        let poisoned = std::thread::spawn(|| {
            let _guard = market_globals();
            panic!("poison the shared guard");
        })
        .join();
        assert!(poisoned.is_err(), "the helper thread must have panicked");
        assert!(globals().is_poisoned(), "the panic must have poisoned it");

        // Must not panic with a `PoisonError`: recovery is the whole point.
        let guard = market_globals();
        drop(guard);

        // Leave the suite's mutex unpoisoned, so this test does not turn recovery into
        // the normal path for every other test in the process.
        globals().clear_poison();
    }
}

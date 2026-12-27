//! No callback runs, or can start, once a callback cell is closed.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use tonewood_kernel::session::CallbackCell;

struct State {
    alive: Arc<AtomicBool>,
    calls: usize,
}

impl Drop for State {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
    }
}

#[test]
fn closing_waits_for_the_callback_and_refuses_later_ones() {
    let alive = Arc::new(AtomicBool::new(true));
    let cell = CallbackCell::leak(State {
        alive: Arc::clone(&alive),
        calls: 0,
    });
    let stop = Arc::new(AtomicBool::new(false));
    let inside = Arc::new(AtomicUsize::new(0));
    let callers: Vec<_> = (0..3)
        .map(|_| {
            let (stop, inside) = (Arc::clone(&stop), Arc::clone(&inside));
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    cell.with(|state| {
                        assert_eq!(inside.fetch_add(1, Ordering::SeqCst), 0, "exclusive");
                        assert!(state.alive.load(Ordering::SeqCst), "used after free");
                        state.calls += 1;
                        std::thread::yield_now();
                        assert!(state.alive.load(Ordering::SeqCst), "freed while running");
                        inside.fetch_sub(1, Ordering::SeqCst);
                    });
                }
            })
        })
        .collect();
    while cell.with(|s| s.calls).map_or(true, |n| n < 100) {
        std::thread::yield_now();
    }
    let state = cell.close().expect("first close");
    assert!(cell.close().is_none());
    assert!(cell.with(|_| ()).is_none());
    drop(state);
    std::thread::sleep(std::time::Duration::from_millis(1));
    stop.store(true, Ordering::Relaxed);
    for caller in callers {
        caller.join().expect("no caller saw freed state");
    }
}

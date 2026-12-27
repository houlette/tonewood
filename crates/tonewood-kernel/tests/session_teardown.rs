//! No callback runs, or can start, once a callback cell is closed.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tonewood_kernel::session::CallbackCell;

/// Far longer than anything here needs: reaching it means something is stuck.
const DEADLINE: Duration = Duration::from_secs(30);

struct State {
    alive: Arc<AtomicBool>,
    calls: usize,
}

impl Drop for State {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
    }
}

/// `done` must not need the cell: a waiter competing with callers that retake
/// it at once can starve.
fn wait_for(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < DEADLINE, "gave up waiting for {what}");
        std::thread::yield_now();
    }
}

fn receive<T>(from: &Receiver<T>, what: &str) -> T {
    from.recv_timeout(DEADLINE)
        .unwrap_or_else(|e| panic!("gave up waiting for {what}: {e}"))
}

#[test]
fn closing_under_load_frees_nothing_in_use() {
    let alive = Arc::new(AtomicBool::new(true));
    let cell = CallbackCell::leak(State {
        alive: Arc::clone(&alive),
        calls: 0,
    });
    let stop = Arc::new(AtomicBool::new(false));
    let inside = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let attempts = Arc::new(AtomicUsize::new(0));
    let callers: Vec<_> = (0..3)
        .map(|_| {
            let (stop, inside) = (Arc::clone(&stop), Arc::clone(&inside));
            let (calls, attempts) = (Arc::clone(&calls), Arc::clone(&attempts));
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    cell.with(|state| {
                        assert_eq!(inside.fetch_add(1, Ordering::SeqCst), 0, "exclusive");
                        assert!(state.alive.load(Ordering::SeqCst), "used after free");
                        state.calls += 1;
                        calls.fetch_add(1, Ordering::SeqCst);
                        std::thread::yield_now();
                        assert!(state.alive.load(Ordering::SeqCst), "freed while running");
                        inside.fetch_sub(1, Ordering::SeqCst);
                    });
                    attempts.fetch_add(1, Ordering::SeqCst);
                }
            })
        })
        .collect();
    wait_for("100 calls", || calls.load(Ordering::SeqCst) >= 100);

    // On its own thread, so that a close that never returns fails the test.
    let (closed_tx, closed) = channel();
    std::thread::spawn(move || closed_tx.send(cell.close()));
    let state = receive(&closed, "close").expect("first close");
    assert_eq!(state.calls, calls.load(Ordering::SeqCst));
    assert!(cell.close().is_none());
    assert!(cell.with(|_| ()).is_none());
    drop(state);

    // Callers keep knocking on the closed cell after its state is gone.
    let seen = attempts.load(Ordering::SeqCst);
    wait_for("later calls", || {
        attempts.load(Ordering::SeqCst) >= seen + 100
    });
    stop.store(true, Ordering::Relaxed);
    for caller in callers {
        caller.join().expect("no caller saw freed state");
    }
}

#[test]
fn closing_waits_for_the_call_in_progress() {
    let cell = CallbackCell::leak(0_u32);
    let (entered_tx, entered) = channel();
    let (release, held) = channel();
    let caller = std::thread::spawn(move || {
        cell.with(|n| {
            entered_tx.send(()).expect("test is listening");
            receive(&held, "release");
            *n += 1;
        })
    });
    receive(&entered, "the call");

    // Of two closers one is refused at once, which shows that the other has
    // closed the cell and, with the call still inside, must not return.
    let (closed_tx, closed) = channel();
    for _ in 0..2 {
        let closed_tx = closed_tx.clone();
        std::thread::spawn(move || closed_tx.send(cell.close()));
    }
    assert!(
        receive(&closed, "a second close").is_none(),
        "close returned during a call"
    );
    assert_eq!(
        closed.recv_timeout(Duration::from_millis(100)),
        Err(RecvTimeoutError::Timeout),
        "close returned during a call"
    );

    release.send(()).expect("caller is waiting");
    let state = receive(&closed, "close");
    assert_eq!(state.as_deref(), Some(&1));
    assert!(cell.with(|_| ()).is_none());
    assert_eq!(caller.join().expect("caller"), Some(()));
}

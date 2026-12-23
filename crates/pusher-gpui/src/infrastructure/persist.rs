//! Writes that must never run on the UI thread.
//!
//! `Saver` keeps only the newest value it was given, waits until no new value
//! has arrived for `delay` (but never longer than `max_wait` since the first
//! unsaved one), then hands it to the writer on its own thread. Dropping the
//! saver writes whatever is still pending, so quitting does not lose it.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

struct State<T> {
    pending: Option<T>,
    /// When the oldest unsaved value arrived.
    since: Option<Instant>,
    /// When the newest value arrived.
    last: Option<Instant>,
    /// A write is running right now.
    writing: bool,
    closed: bool,
    /// `flush` asked for the pending value to be written now.
    force: bool,
}

struct Shared<T> {
    state: Mutex<State<T>>,
    wake: Condvar,
    idle: Condvar,
}

pub struct Saver<T: Send + 'static> {
    shared: Arc<Shared<T>>,
    worker: Option<JoinHandle<()>>,
}

impl<T: Send + 'static> Saver<T> {
    pub fn new(delay: Duration, max_wait: Duration, write: impl Fn(T) + Send + 'static) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State { pending: None, since: None, last: None, writing: false, closed: false, force: false }),
            wake: Condvar::new(),
            idle: Condvar::new(),
        });
        let theirs = shared.clone();
        let worker = std::thread::Builder::new()
            .name("pusher-saver".into())
            .spawn(move || Self::run(&theirs, delay, max_wait, write))
            .ok();
        Self { shared, worker }
    }

    fn run(shared: &Shared<T>, delay: Duration, max_wait: Duration, write: impl Fn(T)) {
        let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let (Some(since), Some(last)) = (state.since, state.last) else {
                if state.closed {
                    return;
                }
                state = shared.wake.wait(state).unwrap_or_else(|e| e.into_inner());
                continue;
            };
            let due = (last + delay).min(since + max_wait);
            let now = Instant::now();
            if !state.closed && !state.force && now < due {
                state = shared.wake.wait_timeout(state, due - now).unwrap_or_else(|e| e.into_inner()).0;
                continue;
            }
            let value = state.pending.take();
            state.since = None;
            state.last = None;
            state.force = false;
            state.writing = true;
            drop(state);
            if let Some(value) = value {
                write(value);
            }
            state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            state.writing = false;
            shared.idle.notify_all();
        }
    }

    /// Replace the pending value; returns at once.
    pub fn submit(&self, value: T) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        state.since.get_or_insert(now);
        state.last = Some(now);
        state.pending = Some(value);
        self.shared.wake.notify_all();
    }

    /// Block until everything submitted so far is written. For tests and exit;
    /// never call it from a render or an event handler.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn flush(&self) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.worker.is_none() {
            return;
        }
        state.force = state.pending.is_some();
        self.shared.wake.notify_all();
        while state.pending.is_some() || state.writing {
            state = self.shared.idle.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl<T: Send + 'static> Drop for Saver<T> {
    fn drop(&mut self) {
        {
            let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            state.closed = true;
            self.shared.wake.notify_all();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn recording() -> (Arc<Mutex<Vec<u32>>>, impl Fn(u32) + Send + 'static) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        (seen, move |v| sink.lock().unwrap().push(v))
    }

    #[test]
    fn a_burst_of_submits_is_one_write_of_the_newest_value() {
        let (seen, write) = recording();
        let saver = Saver::new(Duration::from_millis(60), Duration::from_secs(5), write);
        let started = Instant::now();
        for v in 1..=50 {
            saver.submit(v);
        }
        assert!(started.elapsed() < Duration::from_millis(50), "submit never waits for the disk");
        assert!(seen.lock().unwrap().is_empty(), "nothing is written before the quiet period");
        saver.flush();
        assert_eq!(*seen.lock().unwrap(), vec![50]);
    }

    #[test]
    fn a_value_is_written_after_the_quiet_period_without_a_flush() {
        let (seen, write) = recording();
        let saver = Saver::new(Duration::from_millis(30), Duration::from_secs(5), write);
        saver.submit(7);
        let deadline = Instant::now() + Duration::from_secs(5);
        while seen.lock().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(*seen.lock().unwrap(), vec![7]);
        drop(saver);
        assert_eq!(*seen.lock().unwrap(), vec![7], "nothing is written twice");
    }

    #[test]
    fn a_steady_stream_cannot_postpone_the_write_past_max_wait() {
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let saver = Saver::new(Duration::from_millis(80), Duration::from_millis(150), move |_: u32| {
            c.fetch_add(1, Ordering::SeqCst);
        });
        let end = Instant::now() + Duration::from_millis(500);
        while Instant::now() < end {
            saver.submit(1);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(count.load(Ordering::SeqCst) >= 2, "writes landed while submits kept coming");
    }

    #[test]
    fn dropping_writes_what_is_still_pending() {
        let (seen, write) = recording();
        let saver = Saver::new(Duration::from_secs(30), Duration::from_secs(60), write);
        saver.submit(1);
        saver.submit(2);
        drop(saver);
        assert_eq!(*seen.lock().unwrap(), vec![2]);
    }

    #[test]
    fn a_slow_write_does_not_block_submit_and_flush_waits_for_it() {
        let done = Arc::new(AtomicUsize::new(0));
        let d = done.clone();
        let saver = Saver::new(Duration::from_millis(1), Duration::from_secs(1), move |_: u32| {
            std::thread::sleep(Duration::from_millis(150));
            d.fetch_add(1, Ordering::SeqCst);
        });
        saver.submit(1);
        std::thread::sleep(Duration::from_millis(40)); // the write is now running
        let started = Instant::now();
        saver.submit(2);
        assert!(started.elapsed() < Duration::from_millis(50));
        saver.flush();
        assert_eq!(done.load(Ordering::SeqCst), 2);
    }
}

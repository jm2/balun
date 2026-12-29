//! Coalescing for rapid channel steps.
//!
//! Stepping through the lineup moves the highlight at once, but tuning every
//! channel passed on the way would open and close one stream per step. A
//! device frees a tuner only on its own idle timer after the stream closes, so
//! a burst of steps can exhaust its tuners and earn HTTP 503. A
//! [`ChannelStepper`] keeps only the latest step and releases it once steps
//! pause for the settle window, so a burst tunes only the channel the user
//! stops on. Timers are the caller's: GLib's on the GTK main context, Tokio's
//! paused clock in tests.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long channel steps must pause before the channel stepped to is tuned.
///
/// Longer than the gap between presses in a quick burst, so ten presses
/// within a second tune once; short enough that one step still tunes soon.
pub const CHANNEL_STEP_SETTLE: Duration = Duration::from_millis(500);

/// The latest step and when it falls due: `window` after the step, so every
/// later step supersedes it and restarts the window.
#[derive(Debug)]
pub struct SettleWindow<T> {
    window: Duration,
    pending: Option<(T, Instant)>,
}

impl<T> SettleWindow<T> {
    #[must_use]
    pub const fn new(window: Duration) -> Self {
        Self {
            window,
            pending: None,
        }
    }

    #[must_use]
    pub const fn window(&self) -> Duration {
        self.window
    }

    /// Hold `value`, superseding any pending step, and return when it falls
    /// due.
    pub fn step(&mut self, value: T, now: Instant) -> Instant {
        let due = now.checked_add(self.window).unwrap_or(now);
        self.pending = Some((value, due));
        due
    }

    /// When the pending step falls due, if one is pending.
    #[must_use]
    pub fn due_at(&self) -> Option<Instant> {
        self.pending.as_ref().map(|(_, due)| *due)
    }

    /// Take the pending step once its window has passed at `now`.
    pub fn take_due(&mut self, now: Instant) -> Option<T> {
        if self.due_at().is_some_and(|due| now >= due) {
            self.pending.take().map(|(value, _)| value)
        } else {
            None
        }
    }

    /// Drop the pending step without releasing it.
    pub fn cancel(&mut self) -> Option<T> {
        self.pending.take().map(|(value, _)| value)
    }
}

/// A [`SettleWindow`] with the one wait that releases its steps.
///
/// The first step of a burst returns that wait for the caller to run on its
/// executor; later steps only move its deadline. The wait resolves to the
/// step still pending once the window passes, or to `None` once the step is
/// cancelled. Cancelling, or dropping the wait unfinished by aborting its
/// task, lets the next step start another.
#[derive(Debug)]
pub struct ChannelStepper<T> {
    window: Rc<RefCell<SettleWindow<T>>>,
    /// The running wait, by the number it was started with.
    running: Rc<Cell<Option<u64>>>,
    started: Cell<u64>,
}

impl<T: 'static> ChannelStepper<T> {
    #[must_use]
    pub fn new(window: Duration) -> Self {
        Self {
            window: Rc::new(RefCell::new(SettleWindow::new(window))),
            running: Rc::new(Cell::new(None)),
            started: Cell::new(0),
        }
    }

    /// Queue `value` as the latest step, measured by `now` and waited for
    /// with `sleep`. Returns the wait to run when none is running yet.
    pub fn step<N, S, F>(
        &self,
        value: T,
        now: N,
        sleep: S,
    ) -> Option<impl Future<Output = Option<T>> + 'static>
    where
        N: Fn() -> Instant + 'static,
        S: Fn(Duration) -> F + 'static,
        F: Future<Output = ()> + 'static,
    {
        self.window.borrow_mut().step(value, now());
        if self.running.get().is_some() {
            return None;
        }
        let wait = self.started.get().wrapping_add(1);
        self.started.set(wait);
        self.running.set(Some(wait));
        let window = Rc::clone(&self.window);
        let running = RunningGuard {
            running: Rc::clone(&self.running),
            wait,
        };
        Some(async move {
            loop {
                let remaining = {
                    if !running.is_current() {
                        return None;
                    }
                    let mut window = window.borrow_mut();
                    let at = now();
                    if let Some(value) = window.take_due(at) {
                        return Some(value);
                    }
                    window.due_at()?.saturating_duration_since(at)
                };
                sleep(remaining).await;
            }
        })
    }

    /// Drop the pending step: a Stop, a direct activation, or a new lineup
    /// supersedes it. A running wait then resolves to `None`, even if a
    /// later step starts another before it is next polled.
    pub fn cancel(&self) -> Option<T> {
        self.running.set(None);
        self.window.borrow_mut().cancel()
    }

    /// Whether a step is waiting for its window to pass.
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.window.borrow().due_at().is_some()
    }
}

/// Marks the stepper idle when its wait finishes or is dropped, unless a
/// cancel has already let a newer wait start.
#[derive(Debug)]
struct RunningGuard {
    running: Rc<Cell<Option<u64>>>,
    wait: u64,
}

impl RunningGuard {
    fn is_current(&self) -> bool {
        self.running.get() == Some(self.wait)
    }
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        if self.is_current() {
            self.running.set(None);
        }
    }
}

#[cfg(all(test, feature = "desktop"))]
mod fake_device_tests;

#[cfg(test)]
mod tests {
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use super::*;

    fn tokio_now() -> Instant {
        tokio::time::Instant::now().into_std()
    }

    #[test]
    fn a_settle_window_releases_only_the_latest_step_after_the_window() {
        let start = Instant::now();
        let window_length = Duration::from_millis(500);
        let mut window = SettleWindow::new(window_length);
        assert_eq!(window.window(), window_length);
        assert_eq!(window.due_at(), None);
        assert_eq!(window.take_due(start), None);

        assert_eq!(window.step(1, start), start + window_length);
        let later = start + Duration::from_millis(300);
        assert_eq!(window.step(2, later), later + window_length);
        assert_eq!(
            window.take_due(start + window_length),
            None,
            "a later step restarts the window"
        );
        assert_eq!(window.take_due(later + window_length), Some(2));
        assert_eq!(window.take_due(later + window_length * 2), None);

        window.step(3, later);
        assert_eq!(window.cancel(), Some(3));
        assert_eq!(window.take_due(later + window_length * 2), None);
        assert_eq!(window.cancel(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn ten_steps_within_a_second_release_one_step_after_the_last() {
        let stepper = ChannelStepper::new(CHANNEL_STEP_SETTLE);
        let start = tokio::time::Instant::now();
        let wait = stepper
            .step(0, tokio_now, tokio::time::sleep)
            .expect("the first step of a burst starts the wait");
        let steps = async {
            for step in 1..10 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                assert!(
                    stepper.step(step, tokio_now, tokio::time::sleep).is_none(),
                    "later steps reuse the running wait"
                );
            }
            tokio::time::Instant::now()
        };
        let (last_step, released) = tokio::join!(steps, wait);
        assert_eq!(
            released,
            Some(9),
            "only the channel stepped to last is tuned"
        );
        assert_eq!(last_step - start, Duration::from_millis(900));
        assert_eq!(
            tokio::time::Instant::now() - start,
            Duration::from_millis(900) + CHANNEL_STEP_SETTLE,
            "it is released once the steps pause for the window"
        );
        assert!(!stepper.is_pending());
    }

    #[tokio::test(start_paused = true)]
    async fn a_step_inside_the_window_supersedes_and_the_next_burst_waits_again() {
        let stepper = ChannelStepper::new(CHANNEL_STEP_SETTLE);
        let first = stepper.step("a", tokio_now, tokio::time::sleep).unwrap();
        tokio::time::sleep(CHANNEL_STEP_SETTLE - Duration::from_millis(1)).await;
        assert!(stepper.step("b", tokio_now, tokio::time::sleep).is_none());
        assert_eq!(first.await, Some("b"));

        // The finished wait lets the next burst start its own.
        let second = stepper.step("c", tokio_now, tokio::time::sleep).unwrap();
        assert_eq!(second.await, Some("c"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancelled_step_is_never_released() {
        let stepper = ChannelStepper::new(CHANNEL_STEP_SETTLE);
        let wait = stepper.step(7, tokio_now, tokio::time::sleep).unwrap();
        let start = tokio::time::Instant::now();
        let stop = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            stepper.cancel()
        };
        let (cancelled, released) = tokio::join!(stop, wait);
        assert_eq!(cancelled, Some(7));
        assert_eq!(released, None);
        assert_eq!(tokio::time::Instant::now() - start, CHANNEL_STEP_SETTLE);

        // A later step starts a new wait.
        let wait = stepper.step(8, tokio_now, tokio::time::sleep).unwrap();
        assert_eq!(wait.await, Some(8));
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancelled_wait_never_releases_the_next_bursts_step() {
        let stepper = ChannelStepper::new(CHANNEL_STEP_SETTLE);
        let stale = stepper.step(1, tokio_now, tokio::time::sleep).unwrap();
        assert_eq!(stepper.cancel(), Some(1));
        let wait = stepper
            .step(2, tokio_now, tokio::time::sleep)
            .expect("a cancel lets the next step start its own wait");
        assert_eq!(stale.await, None, "the cancelled wait ends");
        assert!(
            stepper.step(3, tokio_now, tokio::time::sleep).is_none(),
            "the ended wait leaves the newer one running"
        );
        assert_eq!(wait.await, Some(3));
    }

    #[test]
    fn dropping_an_unfinished_wait_lets_the_next_step_start_another() {
        let stepper = ChannelStepper::new(Duration::from_secs(3_600));
        {
            let mut wait = pin!(
                stepper
                    .step(1, Instant::now, |_| std::future::pending::<()>())
                    .unwrap()
            );
            let mut context = Context::from_waker(Waker::noop());
            assert_eq!(wait.as_mut().poll(&mut context), Poll::Pending);
            assert!(
                stepper
                    .step(2, Instant::now, |_| std::future::pending::<()>())
                    .is_none()
            );
        }
        assert!(stepper.is_pending(), "an aborted wait keeps the step");
        assert!(
            stepper
                .step(3, Instant::now, |_| std::future::pending::<()>())
                .is_some()
        );
    }
}

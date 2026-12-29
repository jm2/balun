//! Android network-change observation by polling the interface inventory.
//!
//! Android does not let an app bind a `NETLINK_ROUTE` socket (API 30 and
//! later), so it cannot subscribe to the kernel's link, address, and route
//! notifications as the Linux watcher does. The inventory itself stays
//! readable: `getifaddrs` lists every interface that has an address. This
//! watcher reads it once for its baseline and then every [`POLL_INTERVAL`],
//! and a read that differs from the last inventory either the poller or
//! the delivery read is reported as a notification to the same
//! [`deliver_bursts`] every platform uses, so baselines, losses, debouncing,
//! failures, and readiness behave alike.
//!
//! Polling sees only what the inventory shows, and only when it looks: a
//! change is detected up to one interval late, one undone between two polls
//! is never seen, and neither is a route change that leaves every address in
//! place, such as Android moving its default network from Wi-Fi to mobile
//! data. Nothing here sends a packet or names an interface.
//!
//! The poller is platform-neutral, so every test lane runs it against
//! scripted inventories on a paused clock.

use std::io;
use std::panic::catch_unwind;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior};
use tokio_util::task::AbortOnDropHandle;

use super::observation::ObservationGate;
use super::watch::{
    ChangeKind, EventKinds, NetworkChangeWatchError, deliver_bursts, read_off_runtime,
};
use super::{InterfaceInventory, NetworkChange};

/// How long after its baseline, and after each later poll, the inventory is
/// read again. A change is detected, and readiness revoked, at most this
/// long after it happens; the debounce then delivers it as on every other
/// platform.
const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Debounced Android network-change observation by polling `getifaddrs`.
///
/// The baseline is read first and the poller compares every later read with
/// the last inventory read, by a poll or by the delivery, so a change made
/// after the baseline was read is found at the next poll unless it was
/// undone before then. Every burst is coalesced,
/// the inventory is diffed, and one [`NetworkChange`] naming what each
/// interface lost is sent.
pub struct AndroidNetworkChangeWatcher;

impl AndroidNetworkChangeWatcher {
    /// Observe until `changes` closes (`Ok`) or the observation ends.
    ///
    /// `inventory` carries the last known interfaces across attempts: when
    /// it is `Some`, the previous attempt ended and changes may have been
    /// missed, so one change is sent as soon as the new baseline exists.
    /// On return it holds the latest baseline this attempt established.
    /// `gate` is ready only while this attempt observes from a reconciled
    /// baseline; a poll that finds the inventory changed revokes it at once,
    /// and one that cannot read it ends the attempt.
    pub async fn observe(
        changes: &mpsc::Sender<NetworkChange>,
        inventory: &mut Option<InterfaceInventory>,
        gate: &ObservationGate,
    ) -> Result<(), NetworkChangeWatchError> {
        observe_by_polling(
            changes,
            inventory,
            gate,
            InterfaceInventory::current,
            POLL_INTERVAL,
        )
        .await
    }
}

/// [`AndroidNetworkChangeWatcher::observe`] with its inventory reader and
/// poll interval supplied.
async fn observe_by_polling<R>(
    changes: &mpsc::Sender<NetworkChange>,
    inventory: &mut Option<InterfaceInventory>,
    gate: &ObservationGate,
    read_inventory: R,
    interval: Duration,
) -> Result<(), NetworkChangeWatchError>
where
    R: Fn() -> io::Result<InterfaceInventory> + Clone + Send + Sync + 'static,
{
    let runtime = Handle::try_current().map_err(|_| NetworkChangeWatchError::RuntimeUnavailable)?;
    if !timers_enabled() {
        return Err(NetworkChangeWatchError::RuntimeUnavailable);
    }
    let current = read_off_runtime(&read_inventory)
        .await
        .ok_or(NetworkChangeWatchError::InventoryUnavailable)?;
    let kinds = Arc::new(EventKinds::revoking(gate.clone()));
    let (signal, mut events) = mpsc::channel(1);
    // The delivery reads the inventory too, when a burst closes. A burst
    // whose change was undone leaves the delivery's baseline where it began,
    // so the poller compares with that read, not only its own: otherwise a
    // loss that recurs before the next poll looks like no change at all.
    let last_read = Arc::new(Mutex::new(current.clone()));
    let poller = AbortOnDropHandle::new(runtime.spawn(poll_inventory(
        read_inventory.clone(),
        Arc::clone(&kinds),
        signal,
        Arc::clone(&last_read),
        interval,
    )));
    let delivery_read = move || {
        let latest = read_inventory()?;
        *lock(&last_read) = latest.clone();
        Ok(latest)
    };
    let outcome = deliver_bursts(
        changes,
        inventory,
        current,
        &kinds,
        &mut events,
        delivery_read,
        gate,
    )
    .await;
    if outcome.is_err() {
        let _ = poller.await;
    }
    outcome
}

/// Whether the runtime has a timer, which polling needs. Tokio panics when a
/// sleep is created without one; keep that from escaping, and fail closed.
fn timers_enabled() -> bool {
    catch_unwind(|| drop(tokio::time::sleep(Duration::ZERO))).is_ok()
}

/// The last inventory read, by the poller or the delivery. A poisoned lock
/// still holds a whole inventory, because each holder only replaces it.
fn lock(last_read: &Mutex<InterfaceInventory>) -> std::sync::MutexGuard<'_, InterfaceInventory> {
    last_read
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Read the inventory every `interval` and wake the watcher whenever a read
/// differs from `last_read`, the last inventory either side read.
///
/// Returns, dropping `signal` and so ending the observation, when a read
/// fails or once the watcher is gone. Readiness is revoked the moment
/// polling stops, before the watcher notices.
async fn poll_inventory<R>(
    read: R,
    kinds: Arc<EventKinds>,
    signal: mpsc::Sender<()>,
    last_read: Arc<Mutex<InterfaceInventory>>,
    interval: Duration,
) where
    R: Fn() -> io::Result<InterfaceInventory> + Clone + Send + Sync + 'static,
{
    poll_until_stopped(&read, &kinds, &signal, &last_read, interval).await;
    kinds.revoke();
}

async fn poll_until_stopped<R>(
    read: &R,
    kinds: &EventKinds,
    signal: &mpsc::Sender<()>,
    last_read: &Mutex<InterfaceInventory>,
    interval: Duration,
) where
    R: Fn() -> io::Result<InterfaceInventory> + Clone + Send + Sync + 'static,
{
    let mut polls = tokio::time::interval_at(Instant::now() + interval, interval);
    // A poll that ran late is followed by a full interval, not catch-up polls.
    polls.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            () = signal.closed() => return,
            _ = polls.tick() => {}
        }
        let Some(latest) = read_off_runtime(read).await else {
            return;
        };
        {
            let mut last = lock(last_read);
            if *last == latest {
                continue;
            }
            *last = latest;
        }
        kinds.record(ChangeKind::Inventory);
        // A full channel already holds a wake-up.
        if let Err(mpsc::error::TrySendError::Closed(())) = signal.try_send(()) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::pin::pin;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::runtime::Builder;

    use super::super::observation::{ObservationGeneration, ObservationState};
    use super::super::{NETWORK_CHANGE_MAX_DELAY, NETWORK_CHANGE_QUIET_PERIOD};
    use super::*;

    fn inventory(entries: &[(&str, &str)]) -> InterfaceInventory {
        InterfaceInventory::from_addresses(
            entries
                .iter()
                .map(|(name, ip)| ((*name).to_owned(), ip.parse().unwrap())),
        )
    }

    /// The system's interfaces as a test sets them; `None` cannot be read.
    type LiveInventory = Arc<Mutex<Option<InterfaceInventory>>>;

    fn system(initial: &InterfaceInventory) -> LiveInventory {
        Arc::new(Mutex::new(Some(initial.clone())))
    }

    fn set(system: &LiveInventory, inventory: Option<InterfaceInventory>) {
        *system.lock().unwrap() = inventory;
    }

    /// A reader of `system` that counts its reads.
    fn reader(
        system: &LiveInventory,
        reads: &Arc<AtomicUsize>,
    ) -> impl Fn() -> io::Result<InterfaceInventory> + Clone + Send + 'static {
        let system = Arc::clone(system);
        let reads = Arc::clone(reads);
        move || {
            reads.fetch_add(1, Ordering::SeqCst);
            system
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| io::Error::other("unreadable"))
        }
    }

    fn generation(value: u64) -> ObservationState {
        ObservationState::Ready(ObservationGeneration::new(value).unwrap())
    }

    /// Sleep until `offset` after `start` on the paused clock.
    async fn at(start: Instant, offset: Duration) {
        tokio::time::sleep_until(start + offset).await;
    }

    const MILLISECOND: Duration = Duration::from_millis(1);

    #[test]
    fn the_poll_interval_detects_a_change_before_the_debounce_cap() {
        assert_eq!(POLL_INTERVAL, Duration::from_secs(1));
        assert!(POLL_INTERVAL > NETWORK_CHANGE_QUIET_PERIOD);
        assert!(POLL_INTERVAL < NETWORK_CHANGE_MAX_DELAY);
    }

    #[tokio::test(start_paused = true)]
    async fn an_unchanged_inventory_stays_ready_until_its_receiver_closes() {
        let (changes, mut delivered) = mpsc::channel(4);
        let baseline = inventory(&[("eth0", "192.0.2.10"), ("eth0", "fe80::10")]);
        let system = system(&baseline);
        let reads = Arc::new(AtomicUsize::new(0));
        let gate = ObservationGate::new();
        let start = Instant::now();
        let checks = {
            let gate = gate.clone();
            tokio::spawn(async move {
                at(start, MILLISECOND).await;
                let first = gate.state();
                at(start, POLL_INTERVAL * 10 + MILLISECOND).await;
                let later = (gate.state(), delivered.try_recv().is_err());
                drop(delivered);
                (first, later)
            })
        };
        let mut known = None;

        let outcome = observe_by_polling(
            &changes,
            &mut known,
            &gate,
            reader(&system, &reads),
            POLL_INTERVAL,
        )
        .await;

        assert_eq!(outcome, Ok(()));
        assert_eq!(
            checks.await.unwrap(),
            (generation(1), (generation(1), true))
        );
        // The baseline, then one read per poll.
        assert_eq!(reads.load(Ordering::SeqCst), 11);
        assert_eq!(known, Some(baseline));
        assert_eq!(gate.state(), ObservationState::Unavailable);
    }

    #[tokio::test(start_paused = true)]
    async fn a_polled_change_revokes_at_the_next_poll_and_is_delivered_after_the_debounce() {
        let (changes, mut delivered) = mpsc::channel(4);
        let baseline = inventory(&[("eth0", "192.0.2.10"), ("wlan0", "198.51.100.20")]);
        let without_wlan0 = inventory(&[("eth0", "192.0.2.10")]);
        let system = system(&baseline);
        let reads = Arc::new(AtomicUsize::new(0));
        let gate = ObservationGate::new();
        let start = Instant::now();
        let checks = {
            let gate = gate.clone();
            let system = Arc::clone(&system);
            let without_wlan0 = without_wlan0.clone();
            tokio::spawn(async move {
                let mut seen = Vec::new();
                at(start, MILLISECOND).await;
                seen.push(gate.state());
                // Between the first and second polls.
                at(start, POLL_INTERVAL * 3 / 2).await;
                set(&system, Some(without_wlan0));
                at(start, POLL_INTERVAL * 2 - MILLISECOND).await;
                seen.push(gate.state());
                at(start, POLL_INTERVAL * 2 + MILLISECOND).await;
                seen.push(gate.state());
                let early = delivered.try_recv().is_err();
                at(
                    start,
                    POLL_INTERVAL * 2 + NETWORK_CHANGE_QUIET_PERIOD + MILLISECOND,
                )
                .await;
                seen.push(gate.state());
                let change = delivered.try_recv();
                drop(delivered);
                (seen, early, change)
            })
        };
        let mut known = None;

        let outcome = observe_by_polling(
            &changes,
            &mut known,
            &gate,
            reader(&system, &reads),
            POLL_INTERVAL,
        )
        .await;
        let (seen, early, change) = checks.await.unwrap();

        assert_eq!(outcome, Ok(()));
        assert_eq!(
            seen,
            [
                generation(1),
                // Not seen until the next poll.
                generation(1),
                // Revoked at detection, before the debounce delivers it.
                ObservationState::Unavailable,
                generation(2),
            ]
        );
        assert!(early, "the change waits for its quiet period");
        let change = change.expect("the polled change is delivered");
        assert_eq!(change.coalesced_count(), 1);
        assert!(!change.is_unattributed());
        assert_eq!(
            change
                .lost_interfaces()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["wlan0"]
        );
        assert!(change.loss("wlan0").ipv4());
        assert_eq!(known, Some(without_wlan0));
    }

    #[tokio::test(start_paused = true)]
    async fn an_address_gained_is_delivered_without_a_loss() {
        let (changes, mut delivered) = mpsc::channel(4);
        let baseline = inventory(&[("wlan0", "198.51.100.20")]);
        let with_tunnel = inventory(&[("wlan0", "198.51.100.20"), ("tun0", "10.250.0.2")]);
        let system = system(&baseline);
        let gate = ObservationGate::new();
        let start = Instant::now();
        let checks = {
            let system = Arc::clone(&system);
            tokio::spawn(async move {
                at(start, POLL_INTERVAL / 2).await;
                set(&system, Some(with_tunnel));
                at(start, POLL_INTERVAL * 2).await;
                let change = delivered.try_recv();
                drop(delivered);
                change
            })
        };

        let outcome = observe_by_polling(
            &changes,
            &mut None,
            &gate,
            reader(&system, &Arc::default()),
            POLL_INTERVAL,
        )
        .await;

        assert_eq!(outcome, Ok(()));
        let change = checks.await.unwrap().expect("a new interface is a change");
        assert!(change.lost_interfaces().is_empty());
        assert!(!change.is_unattributed());
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_undone_before_its_burst_closes_delivers_nothing_but_ends_the_generation() {
        let (changes, mut delivered) = mpsc::channel(4);
        let baseline = inventory(&[("wlan0", "198.51.100.20")]);
        let system = system(&baseline);
        let gate = ObservationGate::new();
        let start = Instant::now();
        let checks = {
            let gate = gate.clone();
            let system = Arc::clone(&system);
            let baseline = baseline.clone();
            tokio::spawn(async move {
                let mut seen = Vec::new();
                at(start, POLL_INTERVAL / 2).await;
                set(&system, Some(inventory(&[])));
                at(start, POLL_INTERVAL + MILLISECOND).await;
                seen.push(gate.state());
                // Restored inside the burst the first poll opened.
                set(&system, Some(baseline));
                at(
                    start,
                    POLL_INTERVAL + NETWORK_CHANGE_QUIET_PERIOD + MILLISECOND,
                )
                .await;
                seen.push(gate.state());
                // The burst's own read saw the restoration, so the next
                // poll finds nothing new and readiness holds.
                at(start, POLL_INTERVAL * 2 + MILLISECOND).await;
                seen.push(gate.state());
                at(start, POLL_INTERVAL * 3).await;
                seen.push(gate.state());
                let nothing = delivered.try_recv().is_err();
                drop(delivered);
                (seen, nothing)
            })
        };
        let mut known = None;

        let outcome = observe_by_polling(
            &changes,
            &mut known,
            &gate,
            reader(&system, &Arc::default()),
            POLL_INTERVAL,
        )
        .await;

        assert_eq!(outcome, Ok(()));
        assert_eq!(
            checks.await.unwrap(),
            (
                vec![
                    ObservationState::Unavailable,
                    generation(2),
                    generation(2),
                    generation(2),
                ],
                true
            ),
            "the inventory ended where it began, so nothing was delivered"
        );
        assert_eq!(known, Some(baseline));
    }

    /// A burst dropped because its change was undone leaves the delivery
    /// baseline where it began. A loss that recurs before the next poll must
    /// still be reported, although that poll reads what the previous one did.
    #[tokio::test(start_paused = true)]
    async fn a_loss_repeated_after_an_undone_burst_is_still_delivered() {
        let (changes, mut delivered) = mpsc::channel(4);
        let baseline = inventory(&[("wlan0", "198.51.100.20")]);
        let system = system(&baseline);
        let gate = ObservationGate::new();
        let start = Instant::now();
        let checks = {
            let gate = gate.clone();
            let system = Arc::clone(&system);
            let baseline = baseline.clone();
            tokio::spawn(async move {
                let mut seen = Vec::new();
                at(start, POLL_INTERVAL / 2).await;
                set(&system, Some(inventory(&[])));
                at(start, POLL_INTERVAL + MILLISECOND).await;
                // Restored inside the burst the first poll opened.
                set(&system, Some(baseline));
                at(
                    start,
                    POLL_INTERVAL + NETWORK_CHANGE_QUIET_PERIOD + MILLISECOND,
                )
                .await;
                seen.push(gate.state());
                // Lost again before the next poll, which reads what the
                // first one did.
                set(&system, Some(inventory(&[])));
                at(start, POLL_INTERVAL * 2 + MILLISECOND).await;
                seen.push(gate.state());
                at(
                    start,
                    POLL_INTERVAL * 2 + NETWORK_CHANGE_QUIET_PERIOD + MILLISECOND,
                )
                .await;
                seen.push(gate.state());
                let change = delivered.try_recv();
                drop(delivered);
                (seen, change)
            })
        };
        let mut known = None;

        let outcome = observe_by_polling(
            &changes,
            &mut known,
            &gate,
            reader(&system, &Arc::default()),
            POLL_INTERVAL,
        )
        .await;
        let (seen, change) = checks.await.unwrap();

        assert_eq!(outcome, Ok(()));
        assert_eq!(
            seen,
            [
                // The undone burst ended the first generation.
                generation(2),
                ObservationState::Unavailable,
                generation(3),
            ]
        );
        let change = change.expect("the repeated loss is delivered");
        assert_eq!(
            change
                .lost_interfaces()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["wlan0"]
        );
        assert_eq!(known, Some(inventory(&[])));
    }

    /// Polling's limit: a change undone between two polls is never seen.
    #[tokio::test(start_paused = true)]
    async fn a_change_undone_between_two_polls_is_not_seen() {
        let (changes, mut delivered) = mpsc::channel(4);
        let baseline = inventory(&[("wlan0", "198.51.100.20")]);
        let system = system(&baseline);
        let gate = ObservationGate::new();
        let start = Instant::now();
        let checks = {
            let gate = gate.clone();
            let system = Arc::clone(&system);
            tokio::spawn(async move {
                at(start, POLL_INTERVAL + POLL_INTERVAL / 4).await;
                set(&system, Some(inventory(&[])));
                at(start, POLL_INTERVAL + POLL_INTERVAL * 3 / 4).await;
                set(&system, Some(baseline));
                at(start, POLL_INTERVAL * 3).await;
                let state = gate.state();
                let nothing = delivered.try_recv().is_err();
                drop(delivered);
                (state, nothing)
            })
        };

        let outcome = observe_by_polling(
            &changes,
            &mut None,
            &gate,
            reader(&system, &Arc::default()),
            POLL_INTERVAL,
        )
        .await;

        assert_eq!(outcome, Ok(()));
        assert_eq!(checks.await.unwrap(), (generation(1), true));
    }

    #[tokio::test(start_paused = true)]
    async fn an_unreadable_poll_revokes_at_once_and_ends_the_observation() {
        let (changes, mut delivered) = mpsc::channel(4);
        let baseline = inventory(&[("wlan0", "198.51.100.20")]);
        let system = system(&baseline);
        let gate = ObservationGate::new();
        let mut watch = gate.watch();
        let start = Instant::now();
        let feeder = {
            let system = Arc::clone(&system);
            tokio::spawn(async move {
                at(start, POLL_INTERVAL * 3 / 2).await;
                set(&system, None);
            })
        };
        let states = tokio::spawn(async move {
            let ready = watch.changed().await;
            let lost = watch.changed().await;
            (ready, lost, start.elapsed())
        });
        let mut known = None;

        let outcome = observe_by_polling(
            &changes,
            &mut known,
            &gate,
            reader(&system, &Arc::default()),
            POLL_INTERVAL,
        )
        .await;
        feeder.await.unwrap();

        assert_eq!(outcome, Err(NetworkChangeWatchError::MonitorStopped));
        assert_eq!(
            states.await.unwrap(),
            (
                generation(1),
                ObservationState::Unavailable,
                POLL_INTERVAL * 2
            ),
            "revoked by the poll that could not read the inventory"
        );
        assert_eq!(start.elapsed(), POLL_INTERVAL * 2);
        assert!(delivered.try_recv().is_err(), "nothing can be attributed");
        assert_eq!(known, Some(baseline), "the last good baseline is kept");
    }

    #[tokio::test(start_paused = true)]
    async fn an_unreadable_baseline_fails_closed_before_readiness() {
        let (changes, mut delivered) = mpsc::channel(4);
        let system: LiveInventory = Arc::new(Mutex::new(None));
        let reads = Arc::new(AtomicUsize::new(0));
        let gate = ObservationGate::new();
        let mut known = None;

        let outcome = observe_by_polling(
            &changes,
            &mut known,
            &gate,
            reader(&system, &reads),
            POLL_INTERVAL,
        )
        .await;

        assert_eq!(outcome, Err(NetworkChangeWatchError::InventoryUnavailable));
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        assert!(known.is_none());
        assert!(delivered.try_recv().is_err());
        // No generation was ever published.
        gate.establish();
        assert_eq!(gate.state(), generation(1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_resumed_observation_reports_what_was_lost_while_it_was_down() {
        let (changes, mut delivered) = mpsc::channel(4);
        let before = inventory(&[("eth0", "192.0.2.10"), ("wg0", "10.250.0.2")]);
        let after = inventory(&[("eth0", "192.0.2.10")]);
        let system = system(&after);
        let gate = ObservationGate::new();
        let start = Instant::now();
        let checks = tokio::spawn(async move {
            at(start, MILLISECOND).await;
            let change = delivered.try_recv();
            drop(delivered);
            change
        });
        let mut known = Some(before);

        let outcome = observe_by_polling(
            &changes,
            &mut known,
            &gate,
            reader(&system, &Arc::default()),
            POLL_INTERVAL,
        )
        .await;

        assert_eq!(outcome, Ok(()));
        let change = checks
            .await
            .unwrap()
            .expect("sent as soon as the baseline exists");
        assert_eq!(change.coalesced_count(), 1);
        assert_eq!(
            change
                .lost_interfaces()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["wg0"]
        );
        assert_eq!(known, Some(after));
    }

    #[test]
    fn observation_without_a_timer_fails_closed_before_any_read() {
        let runtime = Builder::new_current_thread().build().unwrap();
        let (changes, _receiver) = mpsc::channel(1);
        let baseline = inventory(&[("eth0", "192.0.2.10")]);
        let reads = Arc::new(AtomicUsize::new(0));
        let mut known = None;
        let gate = ObservationGate::new();

        let outcome = runtime.block_on(observe_by_polling(
            &changes,
            &mut known,
            &gate,
            reader(&system(&baseline), &reads),
            POLL_INTERVAL,
        ));

        assert_eq!(outcome, Err(NetworkChangeWatchError::RuntimeUnavailable));
        assert_eq!(reads.load(Ordering::SeqCst), 0);
        assert!(known.is_none());
        assert_eq!(gate.state(), ObservationState::Unavailable);
    }

    /// The production watcher over this host's real interfaces.
    #[tokio::test(start_paused = true)]
    async fn the_watcher_polls_the_real_inventory_until_cancelled() {
        let (changes, _receiver) = mpsc::channel(16);
        let mut known = None;
        let gate = ObservationGate::new();
        let mut watch = gate.watch();
        {
            let mut observation = pin!(AndroidNetworkChangeWatcher::observe(
                &changes, &mut known, &gate
            ));
            let ready = tokio::select! {
                outcome = &mut observation => match outcome {
                    // A sandbox whose interfaces cannot be read fails closed.
                    Err(NetworkChangeWatchError::InventoryUnavailable) => return,
                    other => panic!("unexpected end of observation {other:?}"),
                },
                state = watch.changed() => state,
            };
            assert!(ready.generation().is_some(), "a baseline makes it ready");
            let outcome = tokio::time::timeout(POLL_INTERVAL * 3, observation).await;
            assert!(
                outcome.is_err(),
                "polling continues until cancelled: {outcome:?}"
            );
        }
        assert!(known.is_some(), "the baseline exists while observing");
        assert_eq!(
            watch.current(),
            ObservationState::Unavailable,
            "a cancelled observation is no longer ready"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_watcher_stops_with_its_receiver() {
        let (changes, receiver) = mpsc::channel(1);
        drop(receiver);
        let mut known = None;
        let gate = ObservationGate::new();
        let outcome = tokio::time::timeout(
            Duration::from_secs(10),
            AndroidNetworkChangeWatcher::observe(&changes, &mut known, &gate),
        )
        .await
        .expect("observation must notice its closed receiver promptly");
        match outcome {
            Ok(()) => assert!(known.is_some(), "a clean observation leaves its baseline"),
            Err(NetworkChangeWatchError::InventoryUnavailable) => assert!(known.is_none()),
            Err(error) => panic!("unexpected observation failure {error:?}"),
        }
        assert_eq!(gate.state(), ObservationState::Unavailable);
    }
}

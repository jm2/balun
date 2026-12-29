//! Settled channel steps against the real controller and a loopback fake
//! HDHomeRun device with one tuner.
//!
//! The stream side plays one channel at a time the way the playback session
//! does: the predecessor's connection is closed and its handler has finished
//! before the successor's request is sent. Like a real one-tuner device, the
//! fake answers 503 to a request while its tuner serves another stream, so the
//! proof is both that no two stream requests are ever open at once and that the
//! device never refused one.

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::{CHANNEL_STEP_SETTLE, ChannelStepper};
use crate::controller::{
    ApplicationSnapshot, ControllerCommand, ControllerHandle, ControllerRuntime, DiscoveryFailure,
    DiscoveryFuture, DiscoveryService, DiscoveryStatus, OperationGeneration, SelectedLineupStatus,
    StreamHandoff, StreamSelection,
};
use crate::discovery::{DiscoveryClient, DiscoveryError, ExactDiscoveryTarget, ProbeConfig};
use crate::domain::{ChannelKey, DeviceId, GuideNumber};
use crate::hdhr::fake_device::{
    FakeChannelSpec, FakeHdhrDevice, FakeStreamBody, StreamEvent, StreamEventKind,
};

const WAIT: Duration = Duration::from_secs(5);
const CHANNELS: [&str; 5] = ["2.1", "3.1", "4.1", "5.1", "6.1"];

struct FakeDeviceDiscovery {
    target: SocketAddr,
}

fn probe_config() -> ProbeConfig {
    ProbeConfig::new(1, Duration::from_millis(200), 16, 4)
        .expect("fixed fake-device probe budget must be valid")
}

fn discovery_failure(error: DiscoveryError) -> DiscoveryFailure {
    match error {
        DiscoveryError::Interfaces(_) => DiscoveryFailure::InterfaceEnumeration,
        DiscoveryError::Io { .. } | DiscoveryError::ShortSend { .. } => DiscoveryFailure::Network,
        DiscoveryError::InvalidEndpoint { .. }
        | DiscoveryError::Task(_)
        | DiscoveryError::Cancelled
        | DiscoveryError::Protocol(_) => DiscoveryFailure::Internal,
    }
}

impl DiscoveryService for FakeDeviceDiscovery {
    fn discover_local(&self, cancellation: CancellationToken) -> DiscoveryFuture {
        let client = DiscoveryClient::new(probe_config());
        let target = self.target;
        Box::pin(async move {
            client
                .discover_target(target, None, &cancellation)
                .await
                .map_err(discovery_failure)
        })
    }

    fn discover_exact(
        &self,
        target: ExactDiscoveryTarget,
        expected_device: Option<DeviceId>,
        cancellation: CancellationToken,
    ) -> DiscoveryFuture {
        let client = DiscoveryClient::new(probe_config());
        Box::pin(async move {
            client
                .discover_target(target.socket_addr(), expected_device, &cancellation)
                .await
                .map_err(discovery_failure)
        })
    }

    fn discover_subnet(
        &self,
        _permit: crate::discovery::SubnetScanPermit,
        _cancellation: CancellationToken,
    ) -> crate::controller::SubnetDiscoveryFuture {
        Box::pin(std::future::ready(Err(DiscoveryFailure::SubnetUnavailable)))
    }
}

async fn wait_for_snapshot(
    receiver: &mut watch::Receiver<Arc<ApplicationSnapshot>>,
    predicate: impl Fn(&ApplicationSnapshot) -> bool,
) -> Arc<ApplicationSnapshot> {
    tokio::time::timeout(WAIT, async {
        loop {
            let snapshot = Arc::clone(&receiver.borrow_and_update());
            if predicate(&snapshot) {
                return snapshot;
            }
            receiver
                .changed()
                .await
                .expect("controller should remain alive while waiting");
        }
    })
    .await
    .expect("controller snapshot wait should remain bounded")
}

/// Plays at most one stream: each tune first closes the predecessor and
/// waits until the device has finished serving it.
struct OneStreamPlayer<'a> {
    device: &'a FakeHdhrDevice,
    stream: Option<TcpStream>,
}

impl OneStreamPlayer<'_> {
    fn tune(&mut self, handoff: StreamHandoff) {
        self.release();
        self.stream = Some(handoff.with_uri(open_stream));
    }

    fn release(&mut self) {
        let Some(stream) = self.stream.take() else {
            return;
        };
        let _ = stream.shutdown(Shutdown::Both);
        drop(stream);
        assert!(
            self.device.wait_for_stream_events(WAIT, |events| {
                count(events, StreamEventKind::Connected) == count(events, StreamEventKind::Closed)
            }),
            "the device finishes serving a released stream"
        );
    }
}

/// Send the stream request and read the response head, like the transport.
fn open_stream(uri: &str) -> TcpStream {
    let rest = uri
        .strip_prefix("http://")
        .expect("the controller authorizes plain HTTP");
    let (authority, path) = rest.split_at(rest.find('/').expect("the URI has a path"));
    let address: SocketAddr = authority.parse().expect("the URI has a numeric authority");
    let mut stream =
        TcpStream::connect_timeout(&address, WAIT).expect("connect to the fake stream server");
    stream
        .set_read_timeout(Some(WAIT))
        .expect("bound the response wait");
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n"
    )
    .expect("send the stream request");
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        assert!(head.len() < 4_096, "the response head is bounded");
        stream
            .read_exact(&mut byte)
            .expect("read the response head");
        head.push(byte[0]);
    }
    assert!(
        head.starts_with(b"HTTP/1.1 200 "),
        "the one tuner accepts the stream"
    );
    stream
}

fn count(events: &[StreamEvent], kind: StreamEventKind) -> usize {
    events.iter().filter(|event| event.kind == kind).count()
}

/// The most stream requests the device was serving at any one time.
fn most_open(events: &[StreamEvent]) -> usize {
    let mut open = 0_usize;
    let mut most = 0;
    for event in events {
        match event.kind {
            StreamEventKind::Connected => open += 1,
            StreamEventKind::Busy => {}
            StreamEventKind::Closed => open = open.saturating_sub(1),
        }
        most = most.max(open);
    }
    most
}

fn connected_paths(events: &[StreamEvent]) -> Vec<String> {
    events
        .iter()
        .filter(|event| event.kind == StreamEventKind::Connected)
        .map(|event| event.path.clone())
        .collect()
}

fn selection(device: DeviceId, generation: OperationGeneration, index: usize) -> StreamSelection {
    StreamSelection::new(
        ChannelKey::new(device, GuideNumber::new(CHANNELS[index]).unwrap()),
        generation,
    )
}

fn tokio_now() -> Instant {
    tokio::time::Instant::now().into_std()
}

async fn request(handle: &ControllerHandle, selection: StreamSelection) -> StreamHandoff {
    handle
        .try_request_stream(selection)
        .expect("admit the stream request")
        .receive()
        .await
        .expect("the controller authorizes the stream")
}

#[tokio::test]
async fn ten_channel_steps_within_a_second_tune_the_one_tuner_once() {
    let device = FakeHdhrDevice::start(
        1,
        &CHANNELS.map(|guide_number| FakeChannelSpec {
            guide_number,
            guide_name: "Synthetic",
            drm: false,
            body: FakeStreamBody::FixtureRepeat,
        }),
    );
    let device_id = device.device_id();
    let runtime = ControllerRuntime::start(FakeDeviceDiscovery {
        target: device.discovery_target(),
    })
    .expect("start the controller against the loopback fake device");
    let handle = runtime.handle();
    let mut snapshots = handle.subscribe();
    handle
        .try_send(ControllerCommand::RefreshLocalDiscovery)
        .expect("admit the local refresh");
    wait_for_snapshot(&mut snapshots, |snapshot| {
        snapshot.devices().len() == 1 && snapshot.discovery().status() == DiscoveryStatus::Ready
    })
    .await;
    handle
        .try_send(ControllerCommand::SelectDevice(device_id))
        .expect("admit the device selection");
    let ready = wait_for_snapshot(&mut snapshots, |snapshot| {
        snapshot.selected_lineup().status() == SelectedLineupStatus::Ready
    })
    .await;
    let generation = ready.selected_lineup().generation();
    assert_eq!(ready.selected_lineup().channels().len(), CHANNELS.len());

    // Watch the first channel, then step ten times within one second.
    let mut player = OneStreamPlayer {
        device: &device,
        stream: None,
    };
    player.tune(request(&handle, selection(device_id, generation, 0)).await);

    tokio::time::pause();
    let stepper = ChannelStepper::new(CHANNEL_STEP_SETTLE);
    let start = tokio::time::Instant::now();
    // Seven steps down the lineup and three back up, wrapping at the end.
    let path = [1, 2, 3, 4, 0, 1, 2, 1, 0, 4];
    let wait = stepper
        .step(
            selection(device_id, generation, path[0]),
            tokio_now,
            tokio::time::sleep,
        )
        .expect("the first step starts the settle wait");
    let steps = async {
        for index in &path[1..] {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let none = stepper.step(
                selection(device_id, generation, *index),
                tokio_now,
                tokio::time::sleep,
            );
            assert!(none.is_none());
            assert_eq!(
                connected_paths(&device.stream_events()),
                ["/auto/v2.1"],
                "no step tunes while the user keeps stepping"
            );
        }
    };
    let ((), settled) = tokio::join!(steps, wait);
    assert!(tokio::time::Instant::now() - start < Duration::from_secs(2));
    tokio::time::resume();

    let settled = settled.expect("the channel the user stopped on is released");
    assert_eq!(settled, selection(device_id, generation, 4));
    player.tune(request(&handle, settled).await);
    assert!(device.wait_for_stream_events(WAIT, |events| {
        count(events, StreamEventKind::Connected) == 2
    }));

    // A second burst that ends in Stop tunes nothing, and Stop releases.
    let wait = stepper
        .step(
            selection(device_id, generation, 2),
            Instant::now,
            tokio::time::sleep,
        )
        .expect("a new burst starts a new wait");
    stepper.cancel();
    assert_eq!(wait.await, None);
    player.release();

    let events = device.stream_events();
    assert_eq!(
        connected_paths(&events),
        ["/auto/v2.1", "/auto/v6.1"],
        "exactly one tune request for the ten steps"
    );
    assert_eq!(
        most_open(&events),
        1,
        "the one tuner never serves two streams, so it never answers 503"
    );
    assert_eq!(
        count(&events, StreamEventKind::Busy),
        0,
        "the device never refused a stream as busy"
    );
    assert_eq!(
        count(&events, StreamEventKind::Closed),
        2,
        "both streams are released"
    );
    drop(snapshots);
    runtime.shutdown().expect("join the controller");
}

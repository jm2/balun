//! Loopback HTTP fixtures, factory requirements, and decoder-selection guards
//! for playback tests.
//!
//! Every server binds `127.0.0.1:0`, serves exactly one client connection, and
//! records the raw request plus the instant the client disconnected. Nothing
//! here contacts an external network, resolves a name, or opens a tuner.

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gst::prelude::*;
use gstreamer as gst;

/// Set to `1` where the complete plugin set is installed, as CI does, so a
/// test whose GStreamer factories are missing fails instead of skipping.
pub(super) const REQUIRE_GST_FACTORIES_ENV: &str = "BALUN_REQUIRE_GST_FACTORIES";

/// Software MPEG-2 decoders that decode the checked-in fixture; one suffices.
pub(super) const SOFTWARE_MPEG2_DECODERS: &[&str] = &["avdec_mpeg2video", "mpeg2dec"];

/// Initialize GStreamer and check that every factory in `factories` is
/// registered. Returns whether the calling test can go on; see
/// [`skip_or_fail`] for what happens when it cannot.
#[must_use]
pub(super) fn require_gst_factories(factories: &[&str]) -> bool {
    if gst::init().is_err() {
        return skip_or_fail("GStreamer did not initialize");
    }
    let missing = factories
        .iter()
        .copied()
        .filter(|name| gst::ElementFactory::find(name).is_none())
        .collect::<Vec<_>>();
    missing.is_empty()
        || skip_or_fail(&format!(
            "GStreamer factory {} is not registered",
            missing.join(", ")
        ))
}

/// Initialize GStreamer and check that at least one factory in
/// `alternatives` is registered, as for [`require_gst_factories`].
#[must_use]
pub(super) fn require_any_gst_factory(alternatives: &[&str]) -> bool {
    if gst::init().is_err() {
        return skip_or_fail("GStreamer did not initialize");
    }
    alternatives
        .iter()
        .any(|name| gst::ElementFactory::find(name).is_some())
        || skip_or_fail(&format!(
            "none of the GStreamer factories {} is registered",
            alternatives.join(", ")
        ))
}

/// Fail the calling test when [`REQUIRE_GST_FACTORIES_ENV`] is `1`.
/// Otherwise write a skip line naming the test and `reason` straight to the
/// process's standard error, which the test harness does not capture, so a
/// skipped test is visible in an ordinary run, and return `false`.
fn skip_or_fail(reason: &str) -> bool {
    let current = thread::current();
    let test = current.name().unwrap_or("<unnamed test>");
    assert!(
        std::env::var_os(REQUIRE_GST_FACTORIES_ENV).is_none_or(|value| value != "1"),
        "{test}: {reason}, and {REQUIRE_GST_FACTORIES_ENV}=1 requires it"
    );
    let _ = writeln!(
        std::io::stderr().lock(),
        "SKIPPED {test}: {reason}; set {REQUIRE_GST_FACTORIES_ENV}=1 to fail instead"
    );
    false
}

/// Serializes every test that decodes through `playbin3` autoplugging with
/// every test that overrides registry decoder ranks, so a temporary rank
/// demotion can never be observed by another pipeline in the same process.
static DECODER_SELECTION: Mutex<()> = Mutex::new(());

/// Hold the decoder-selection lock for the caller's lifetime. A test that
/// panicked while holding it has already restored any rank override, so a
/// poisoned lock carries no stale state.
pub(super) fn hold_decoder_selection() -> MutexGuard<'static, ()> {
    DECODER_SELECTION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whether a software MPEG-2 decoder can decode the checked-in fixture.
pub(super) fn mpeg2_decoder_available() -> bool {
    SOFTWARE_MPEG2_DECODERS
        .iter()
        .any(|factory| gst::ElementFactory::find(factory).is_some())
}

/// Holds the shared decoder-selection lock and restores the original rank
/// of every demoted decoder factory when dropped, on every exit path
/// including a panicking assertion, so a later pipeline in the same
/// process autoplugs from the registry it started with.
pub(super) struct DecoderRankGuard {
    original: Vec<(gst::PluginFeature, gst::Rank)>,
    _lock: MutexGuard<'static, ()>,
}

impl DecoderRankGuard {
    /// Demote every registered factory in `names` until the guard drops.
    pub(super) fn demote(&mut self, names: &[&str]) {
        let registry = gst::Registry::get();
        for name in names {
            if let Some(feature) = registry.lookup_feature(name) {
                self.original.push((feature.clone(), feature.rank()));
                feature.set_rank(gst::Rank::NONE);
            }
        }
    }
}

impl Drop for DecoderRankGuard {
    /// Restore the recorded ranks before releasing the override lock.
    fn drop(&mut self) {
        for (feature, rank) in self.original.drain(..) {
            feature.set_rank(rank);
        }
    }
}

/// Hardware MPEG-2 decoders that hosted CI virtual machines register (Apple
/// VideoToolbox, Direct3D, NVIDIA, Intel, AMD, VA-API, V4L2) but that cannot
/// open a decoding session without a GPU.
const HARDWARE_MPEG2_DECODERS: &[&str] = &[
    "vtdec_hw",
    "vtdec",
    "d3d11mpeg2dec",
    "d3d12mpeg2dec",
    "nvmpeg2videodec",
    "nvmpeg2dec",
    "qsvmpeg2dec",
    "msdkmpeg2dec",
    "amfmpeg2dec",
    "vampeg2dec",
    "vaapimpeg2dec",
    "v4l2slmpeg2dec",
];

/// Tests that prove the `appsrc` feed and demux contract, not hardware
/// decoding, demote the [`HARDWARE_MPEG2_DECODERS`] for the duration of the
/// returned guard and let `decodebin3` choose the software decoders.
pub(super) fn prefer_software_mpeg2_decoders() -> DecoderRankGuard {
    let mut guard = DecoderRankGuard {
        original: Vec::new(),
        _lock: hold_decoder_selection(),
    };
    guard.demote(HARDWARE_MPEG2_DECODERS);
    guard
}

/// Endpoint-free diagnostics for a failed pipeline run: the native error
/// domain and code plus the factory name of the reporting element. No error
/// or debug text is rendered, because either can carry the stream URL.
pub(super) fn native_error_summary(message: &gst::MessageRef) -> String {
    let gst::MessageView::Error(error) = message.view() else {
        return String::from("non-error message");
    };
    let native = error.error();
    let factory = message
        .src()
        .and_then(|source| source.downcast_ref::<gst::Element>().cloned())
        .and_then(|element| element.factory())
        .map_or_else(
            || String::from("<none>"),
            |factory| factory.name().to_string(),
        );
    format!(
        "domain={} code={} source_factory={factory}",
        native.domain().as_str(),
        native.code()
    )
}

/// Buffers a base sink has rendered so far, from its `stats` structure.
pub(super) fn rendered_buffers(sink: &gst::Element) -> u64 {
    sink.property::<gst::Structure>("stats")
        .get::<u64>("rendered")
        .unwrap_or(0)
}

/// The checked-in, video-only synthetic MPEG-2 transport stream.
pub(super) const FIXTURE_BYTES: &[u8] = include_bytes!("../../tests/fixtures/synthetic-mpeg2.ts");

const ACCEPT_DEADLINE: Duration = Duration::from_secs(10);
const REQUEST_DEADLINE: Duration = Duration::from_secs(3);
const POLL_INTERVAL: Duration = Duration::from_millis(5);
const SOCKET_TIMEOUT: Duration = Duration::from_millis(20);
const MAX_REQUEST_BYTES: usize = 16 * 1_024;

/// What the server does after writing its scripted response.
pub(super) enum StreamBehavior {
    /// Close the connection immediately, like a completed HTTP body.
    Close,
    /// Keep the connection open without sending more data until the client
    /// disconnects or the server stops.
    Hold,
    /// Keep writing the body until the client disconnects or the server stops.
    Repeat(Vec<u8>),
    /// Wait for the test's signal, write the rest of the body, then close
    /// like a completed body. Without the signal it closes, the body
    /// incomplete.
    TailOnSignal(Receiver<()>, Vec<u8>),
}

pub(super) struct FixtureStreamServer {
    address: SocketAddr,
    requests: Receiver<Vec<u8>>,
    disconnects: Receiver<Instant>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl FixtureStreamServer {
    pub(super) fn start(response: Vec<u8>, behavior: StreamBehavior) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback stream server");
        listener
            .set_nonblocking(true)
            .expect("make loopback stream listener nonblocking");
        let address = listener.local_addr().expect("loopback stream address");
        let (request_sender, requests) = mpsc::channel();
        let (disconnect_sender, disconnects) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);

        let worker = thread::spawn(move || {
            let Some(mut stream) = accept_one(&listener, &worker_stop) else {
                return;
            };
            let _ = stream.set_read_timeout(Some(SOCKET_TIMEOUT));
            let _ = stream.set_write_timeout(Some(SOCKET_TIMEOUT));
            let _ = request_sender.send(read_request(&mut stream, &worker_stop));
            if write_fully(&mut stream, &response, &worker_stop).is_err() {
                let _ = disconnect_sender.send(Instant::now());
                return;
            }
            match behavior {
                StreamBehavior::Close => {
                    let _ = stream.shutdown(Shutdown::Both);
                }
                StreamBehavior::Hold => {
                    let mut scratch = [0_u8; 256];
                    while !worker_stop.load(Ordering::Acquire) {
                        match stream.read(&mut scratch) {
                            Ok(0) => {
                                let _ = disconnect_sender.send(Instant::now());
                                return;
                            }
                            Ok(_) => {}
                            Err(error) if is_timeout(&error) => {}
                            Err(_) => {
                                let _ = disconnect_sender.send(Instant::now());
                                return;
                            }
                        }
                    }
                }
                StreamBehavior::TailOnSignal(signal, tail) => {
                    if !wait_for_signal(&signal, &worker_stop) {
                        let _ = stream.shutdown(Shutdown::Both);
                        return;
                    }
                    if write_fully(&mut stream, &tail, &worker_stop).is_err() {
                        let _ = disconnect_sender.send(Instant::now());
                        return;
                    }
                    let _ = stream.shutdown(Shutdown::Both);
                }
                StreamBehavior::Repeat(body) => {
                    while !worker_stop.load(Ordering::Acquire) {
                        if write_fully(&mut stream, &body, &worker_stop).is_err() {
                            let _ = disconnect_sender.send(Instant::now());
                            return;
                        }
                        thread::sleep(Duration::from_millis(1));
                    }
                }
            }
        });

        Self {
            address,
            requests,
            disconnects,
            stop,
            worker: Some(worker),
        }
    }

    /// A responder-shaped stream URL. The port is the loopback listener's, so
    /// this is only valid through the crate-private test handoff.
    pub(super) fn stream_url(&self) -> String {
        format!("http://{}/auto/v5.1", self.address)
    }

    pub(super) fn request(&self, timeout: Duration) -> Option<Vec<u8>> {
        self.requests.recv_timeout(timeout).ok()
    }

    pub(super) fn client_disconnected_within(&self, timeout: Duration) -> bool {
        self.disconnects.recv_timeout(timeout).is_ok()
    }
}

impl Drop for FixtureStreamServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Accepts every connection, counts it, and closes it without reading.
pub(super) struct ConnectionTrap {
    address: SocketAddr,
    connections: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ConnectionTrap {
    pub(super) fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback trap");
        listener
            .set_nonblocking(true)
            .expect("make loopback trap nonblocking");
        let address = listener.local_addr().expect("loopback trap address");
        let connections = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_connections = Arc::clone(&connections);
        let worker_stop = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            while !worker_stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        worker_connections.fetch_add(1, Ordering::AcqRel);
                        let _ = stream.shutdown(Shutdown::Both);
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(POLL_INTERVAL);
                    }
                    Err(_) => return,
                }
            }
        });
        Self {
            address,
            connections,
            stop,
            worker: Some(worker),
        }
    }

    pub(super) const fn address(&self) -> SocketAddr {
        self.address
    }

    pub(super) fn connections(&self) -> usize {
        self.connections.load(Ordering::Acquire)
    }
}

impl Drop for ConnectionTrap {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// A loopback address whose listener has already been closed.
pub(super) fn closed_port_address() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback placeholder");
    let address = listener.local_addr().expect("loopback placeholder address");
    drop(listener);
    address
}

pub(super) fn http_response(status: &str, headers: &[(&str, String)], body: &[u8]) -> Vec<u8> {
    let mut response = format!("HTTP/1.1 {status}\r\nConnection: close\r\n").into_bytes();
    for (name, value) in headers {
        response.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    response.extend_from_slice(b"\r\n");
    response.extend_from_slice(body);
    response
}

/// A complete `200 OK` response carrying the checked-in fixture.
pub(super) fn fixture_response() -> Vec<u8> {
    http_response(
        "200 OK",
        &[
            ("Content-Type", "video/mpeg".to_owned()),
            ("Content-Length", FIXTURE_BYTES.len().to_string()),
        ],
        FIXTURE_BYTES,
    )
}

/// A `200 OK` head without a declared length, so the body ends at close.
pub(super) fn open_ended_response_head() -> Vec<u8> {
    http_response("200 OK", &[("Content-Type", "video/mpeg".to_owned())], b"")
}

/// Accept one connection, polling for stop. Windows and macOS give the
/// accepted socket the listener's nonblocking mode, so it is made blocking and
/// the socket timeouts apply.
fn accept_one(listener: &TcpListener, stop: &AtomicBool) -> Option<TcpStream> {
    let deadline = Instant::now() + ACCEPT_DEADLINE;
    loop {
        match listener.accept() {
            Ok((stream, _)) => return stream.set_nonblocking(false).ok().map(|()| stream),
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
                    return None;
                }
                thread::sleep(POLL_INTERVAL);
            }
            Err(_) => return None,
        }
    }
}

fn read_request(stream: &mut TcpStream, stop: &AtomicBool) -> Vec<u8> {
    let deadline = Instant::now() + REQUEST_DEADLINE;
    let mut request = Vec::new();
    let mut buffer = [0_u8; 1_024];
    while request.len() <= MAX_REQUEST_BYTES
        && !stop.load(Ordering::Acquire)
        && Instant::now() < deadline
    {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                request.extend_from_slice(&buffer[..count]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(error) if is_timeout(&error) => {}
            Err(_) => break,
        }
    }
    request
}

/// Wait for one signal within [`ACCEPT_DEADLINE`]: `false` once the
/// sender is gone, the server stops, or the deadline passes.
fn wait_for_signal(signal: &Receiver<()>, stop: &AtomicBool) -> bool {
    let deadline = Instant::now() + ACCEPT_DEADLINE;
    while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
        match signal.recv_timeout(POLL_INTERVAL) {
            Ok(()) => return true,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return false,
        }
    }
    false
}

fn write_fully(stream: &mut TcpStream, bytes: &[u8], stop: &AtomicBool) -> std::io::Result<()> {
    let mut remaining = bytes;
    while !remaining.is_empty() {
        if stop.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                ErrorKind::Interrupted,
                "server stopped",
            ));
        }
        match stream.write(remaining) {
            Ok(0) => return Err(std::io::Error::new(ErrorKind::WriteZero, "socket closed")),
            Ok(count) => remaining = &remaining[count..],
            Err(error) if is_timeout(&error) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn is_timeout(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    const CHILD_ENV: &str = "BALUN_FACTORY_REQUIREMENT_CHILD";
    const CHILD_TEST: &str = "playback::test_support::tests::factory_requirement_child";
    const MISSING: &str = "balunmissingfactory";

    /// Runs only as the child of the test below, which sets [`CHILD_ENV`].
    #[test]
    fn factory_requirement_child() {
        if std::env::var_os(CHILD_ENV).is_none() {
            return;
        }
        assert!(!require_gst_factories(&["fakesink", MISSING]));
        assert!(!require_any_gst_factory(&[MISSING]));
        assert!(require_gst_factories(&["fakesink"]));
    }

    #[test]
    fn missing_factories_skip_visibly_unless_required() {
        if !require_gst_factories(&["fakesink"]) {
            return;
        }
        let run = |required: Option<&str>| {
            let mut child = Command::new(std::env::current_exe().unwrap());
            child
                .args(["--exact", CHILD_TEST, "--test-threads=1"])
                .env(CHILD_ENV, "1")
                .env_remove(REQUIRE_GST_FACTORIES_ENV);
            if let Some(value) = required {
                child.env(REQUIRE_GST_FACTORIES_ENV, value);
            }
            child.output().expect("run the factory requirement child")
        };

        for required in [None, Some("0")] {
            let skipped = run(required);
            let stderr = String::from_utf8_lossy(&skipped.stderr);
            assert!(skipped.status.success(), "{required:?}: {stderr}");
            // Written past the harness's capture, so visible without --nocapture.
            assert!(
                stderr.contains(&format!(
                    "SKIPPED {CHILD_TEST}: GStreamer factory {MISSING} is not registered"
                )),
                "{required:?}: {stderr}"
            );
            assert!(
                stderr.contains(&format!(
                    "SKIPPED {CHILD_TEST}: none of the GStreamer factories {MISSING} is registered"
                )),
                "{required:?}: {stderr}"
            );
        }

        let failed = run(Some("1"));
        let output = format!(
            "{}{}",
            String::from_utf8_lossy(&failed.stdout),
            String::from_utf8_lossy(&failed.stderr)
        );
        assert!(!failed.status.success(), "{output}");
        assert!(
            output.contains(&format!(
                "{CHILD_TEST}: GStreamer factory {MISSING} is not registered, \
                 and {REQUIRE_GST_FACTORIES_ENV}=1 requires it"
            )),
            "{output}"
        );
        assert!(!output.contains("SKIPPED"), "{output}");
    }
}

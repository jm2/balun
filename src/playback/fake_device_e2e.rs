//! End-to-end proofs that drive the real controller and the real playback
//! transport against a loopback fake HDHomeRun device.

mod tests {
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use gst::prelude::*;
    use gstreamer as gst;
    use tokio::sync::watch;
    use tokio_util::sync::CancellationToken;

    use crate::controller::{
        ApplicationSnapshot, ControllerCommand, ControllerHandle, ControllerRuntime,
        DiscoveryFailure, DiscoveryFuture, DiscoveryService, DiscoveryStatus, OperationGeneration,
        SelectedLineupStatus, StreamHandoffError, StreamSelection,
    };
    use crate::discovery::{DiscoveryClient, DiscoveryError, ExactDiscoveryTarget, ProbeConfig};
    use crate::domain::{ChannelKey, DeviceId, GuideNumber};
    use crate::hdhr::fake_device::{
        FakeChannelSpec, FakeHdhrDevice, FakeStreamBody, StreamEventKind,
    };
    use crate::playback::source_policy::SourcePolicy;
    use crate::playback::test_support::{
        SOFTWARE_MPEG2_DECODERS, hold_decoder_selection, native_error_summary,
        prefer_software_mpeg2_decoders, require_any_gst_factory, require_gst_factories,
    };
    use crate::playback::transport::{PIPELINE_URI, TransportConfig};
    use crate::playback::{
        PlaybackPipelineFailure, PlaybackRuntime, PlaybackSession, PlaybackSessionFailure,
        PlaybackSessionState, TuneCompletion, TuneGeneration, TuneRequest,
    };

    const WAIT: Duration = Duration::from_secs(5);
    const QUICK: TransportConfig = TransportConfig::new(
        Duration::from_millis(500),
        Duration::from_millis(1_500),
        Duration::from_millis(300),
    );

    struct FakeDeviceDiscovery {
        target: SocketAddr,
    }

    fn fake_probe_config() -> ProbeConfig {
        ProbeConfig::new(1, Duration::from_millis(200), 16, 4)
            .expect("fixed fake-device probe budget must be valid")
    }

    impl DiscoveryService for FakeDeviceDiscovery {
        fn discover_local(&self, cancellation: CancellationToken) -> DiscoveryFuture {
            let client = DiscoveryClient::new(fake_probe_config());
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
            let client = DiscoveryClient::new(fake_probe_config());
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

    fn discovery_failure(error: DiscoveryError) -> DiscoveryFailure {
        match error {
            DiscoveryError::Interfaces(_) => DiscoveryFailure::InterfaceEnumeration,
            DiscoveryError::Io { .. } | DiscoveryError::ShortSend { .. } => {
                DiscoveryFailure::Network
            }
            DiscoveryError::InvalidEndpoint { .. }
            | DiscoveryError::Task(_)
            | DiscoveryError::Cancelled
            | DiscoveryError::Protocol(_) => DiscoveryFailure::Internal,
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

    fn headless_pipeline_available() -> bool {
        require_gst_factories(&["playbin3", "appsrc", "tsdemux", "fakesink"])
            && require_any_gst_factory(SOFTWARE_MPEG2_DECODERS)
    }

    fn tune_through_controller(
        rt: &tokio::runtime::Runtime,
        handle: &ControllerHandle,
        session: &PlaybackSession,
        guide_number: &'static str,
        device_id: DeviceId,
        generation: OperationGeneration,
    ) -> TuneGeneration {
        let request = begin_fake_tune(session, guide_number, device_id, generation);
        request_through_controller(rt, handle, session, request)
    }

    /// Begin a tune, which retires the one before it, without requesting
    /// its stream yet.
    fn begin_fake_tune(
        session: &PlaybackSession,
        guide_number: &'static str,
        device_id: DeviceId,
        generation: OperationGeneration,
    ) -> TuneRequest {
        session
            .begin_tune(StreamSelection::new(
                ChannelKey::new(
                    device_id,
                    GuideNumber::new(guide_number).expect("valid fake-device guide number"),
                ),
                generation,
            ))
            .expect("begin the generation-owned fake-device tune")
    }

    /// Request a begun tune's stream through the controller and apply it.
    fn request_through_controller(
        rt: &tokio::runtime::Runtime,
        handle: &ControllerHandle,
        session: &PlaybackSession,
        request: TuneRequest,
    ) -> TuneGeneration {
        let receiver = handle
            .try_request_stream(request.selection().clone())
            .expect("admit the private fake-device stream request");
        let handoff = rt
            .block_on(receiver.receive())
            .expect("the controller authorizes the fake-device stream");
        let request_generation = request.generation();
        assert_eq!(
            session.complete_tune(request, Ok(handoff)),
            Ok(TuneCompletion::Applied)
        );
        request_generation
    }

    fn pump_context(main_context: &gst::glib::MainContext) {
        while main_context.pending() {
            main_context.iteration(false);
        }
    }

    fn pump_until_playing(
        main_context: &gst::glib::MainContext,
        states: &mut watch::Receiver<PlaybackSessionState>,
        wanted: TuneGeneration,
        timeout: Duration,
    ) {
        let deadline = Instant::now() + timeout;
        let mut seen = vec![states.borrow().clone()];
        loop {
            pump_context(main_context);
            if states.has_changed().unwrap_or(false) {
                let state = states.borrow_and_update().clone();
                match &state {
                    PlaybackSessionState::Playing { generation, .. } if *generation == wanted => {
                        return;
                    }
                    PlaybackSessionState::Failed { failure, .. } => {
                        panic!("the fake-device tune failed: {failure} after {seen:?}");
                    }
                    _ => {}
                }
                seen.push(state);
            }
            assert!(
                Instant::now() < deadline,
                "the fake-device tune must reach PLAYING within the bound; states seen: {seen:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn pump_until_failed(
        main_context: &gst::glib::MainContext,
        states: &mut watch::Receiver<PlaybackSessionState>,
        wanted: TuneGeneration,
        timeout: Duration,
    ) -> PlaybackSessionFailure {
        let deadline = Instant::now() + timeout;
        let mut seen = vec![states.borrow().clone()];
        loop {
            pump_context(main_context);
            if states.has_changed().unwrap_or(false) {
                let state = states.borrow_and_update().clone();
                match &state {
                    PlaybackSessionState::Failed {
                        generation,
                        failure,
                        ..
                    } if *generation == wanted => {
                        return *failure;
                    }
                    PlaybackSessionState::Stopped | PlaybackSessionState::ShutDown => {
                        panic!(
                            "the fake-device tune settled without failing: {state:?} after {seen:?}"
                        );
                    }
                    _ => {}
                }
                seen.push(state);
            }
            assert!(
                Instant::now() < deadline,
                "the fake-device tune must fail within the bound; states seen: {seen:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The usable-media deadline the deadline proofs inject in place of the
    /// production bound.
    const TEST_MEDIA_DEADLINE: Duration = Duration::from_secs(2);

    /// A trickling channel whose bytes never decode, and a normal channel.
    const DEADLINE_LINEUP: [FakeChannelSpec; 2] = [
        FakeChannelSpec {
            guide_number: "4.1",
            guide_name: "Trickle Four",
            drm: false,
            body: FakeStreamBody::NullTrickle,
        },
        FakeChannelSpec {
            guide_number: "5.1",
            guide_name: "Sample Five One",
            drm: false,
            body: FakeStreamBody::FixtureRepeat,
        },
    ];

    /// Start the real controller against `device`, discover it, and select
    /// its lineup.
    fn select_fake_lineup(
        rt: &tokio::runtime::Runtime,
        device: &FakeHdhrDevice,
    ) -> (ControllerRuntime, OperationGeneration) {
        let device_id = device.device_id();
        rt.block_on(async {
            let runtime = ControllerRuntime::start(FakeDeviceDiscovery {
                target: device.discovery_target(),
            })
            .expect("start the controller against the loopback fake device");
            let handle = runtime.handle();
            let mut snapshots = handle.subscribe();
            handle
                .try_send(ControllerCommand::RefreshLocalDiscovery)
                .expect("admit the local refresh command");
            wait_for_snapshot(&mut snapshots, |snapshot| {
                snapshot.devices().len() == 1
                    && snapshot.discovery().status() == DiscoveryStatus::Ready
            })
            .await;
            handle
                .try_send(ControllerCommand::SelectDevice(device_id))
                .expect("admit the select-device command");
            let selected = wait_for_snapshot(&mut snapshots, |snapshot| {
                snapshot.selected_lineup().status() == SelectedLineupStatus::Ready
            })
            .await;
            (runtime, selected.selected_lineup().generation())
        })
    }

    /// Iterate the main context until the active tune's first-bytes notice
    /// has armed its usable-media deadline.
    fn pump_until_deadline_armed(main_context: &gst::glib::MainContext, session: &PlaybackSession) {
        let deadline = Instant::now() + WAIT;
        while !session.media_deadline_armed() {
            assert!(
                Instant::now() < deadline,
                "the first bytes arm the usable-media deadline"
            );
            pump_context(main_context);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Iterate the main context for `duration` and return every session
    /// state published meanwhile.
    fn pump_for(
        main_context: &gst::glib::MainContext,
        states: &mut watch::Receiver<PlaybackSessionState>,
        duration: Duration,
    ) -> Vec<PlaybackSessionState> {
        let deadline = Instant::now() + duration;
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            pump_context(main_context);
            if states.has_changed().unwrap_or(false) {
                seen.push(states.borrow_and_update().clone());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        seen
    }

    fn served_and_closed(events: &[crate::hdhr::fake_device::StreamEvent], path: &str) -> bool {
        let connected = events
            .iter()
            .position(|event| event.path == path && event.kind == StreamEventKind::Connected);
        let closed = events
            .iter()
            .rposition(|event| event.path == path && event.kind == StreamEventKind::Closed);
        connected.is_some_and(|connected| closed.is_some_and(|closed| closed > connected))
    }

    fn all_released(events: &[crate::hdhr::fake_device::StreamEvent]) -> bool {
        let count =
            |kind: StreamEventKind| events.iter().filter(|event| event.kind == kind).count();
        count(StreamEventKind::Connected) == count(StreamEventKind::Closed)
    }

    /// A one-tuner fake device accepts a channel and keeps sending bytes
    /// that never decode. The real headless session must fail it with the
    /// no-usable-media category once the deadline after the first bytes has
    /// passed, release the tuner, and then play a normal channel on the same
    /// tuner past that deadline without failing it.
    #[test]
    fn fake_device_trickle_without_media_fails_by_the_deadline_and_releases_the_tuner() {
        if !headless_pipeline_available() {
            return;
        }
        // Lock order: fake-device ports, decoder selection, default context.
        let device = FakeHdhrDevice::start(1, &DEADLINE_LINEUP);
        let device_id = device.device_id();
        let _software_decoders = prefer_software_mpeg2_decoders();
        let main_context = gst::glib::MainContext::default();
        let _owner = main_context
            .acquire()
            .expect("the decoder-selection lock serializes default-context owners");
        let session = PlaybackSession::headless(
            PlaybackRuntime::initialize().expect("initialize the playback runtime"),
            "fakesink",
            Some("fakesink"),
        );
        session.set_usable_media_deadline(TEST_MEDIA_DEADLINE);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build the controller-await runtime");
        let (controller, generation) = select_fake_lineup(&rt, &device);
        let handle = controller.handle();
        let mut states = session
            .subscribe_state()
            .expect("subscribe to the URL-free session state");

        let requested = Instant::now();
        let trickle = tune_through_controller(&rt, &handle, &session, "4.1", device_id, generation);
        let failure = pump_until_failed(
            &main_context,
            &mut states,
            trickle,
            TEST_MEDIA_DEADLINE + WAIT,
        );
        let elapsed = requested.elapsed();
        assert_eq!(
            failure,
            PlaybackSessionFailure::Pipeline(PlaybackPipelineFailure::NoUsableMedia)
        );
        // GLib rounds the armed delay down to whole milliseconds.
        assert!(
            elapsed + Duration::from_millis(2) >= TEST_MEDIA_DEADLINE,
            "the deadline counts from the first bytes, after the request: {elapsed:?}"
        );
        assert!(
            elapsed < TEST_MEDIA_DEADLINE + Duration::from_secs(3),
            "the failure follows the deadline promptly: {elapsed:?}"
        );
        assert!(
            session.active_pipeline().is_none(),
            "the failure retires the pipeline"
        );
        assert!(
            device.wait_for_stream_events(WAIT, |events| served_and_closed(events, "/auto/v4.1")),
            "the failure closes the trickling stream and so releases the tuner"
        );

        let normal = tune_through_controller(&rt, &handle, &session, "5.1", device_id, generation);
        pump_until_playing(&main_context, &mut states, normal, WAIT);
        let seen = pump_for(
            &main_context,
            &mut states,
            TEST_MEDIA_DEADLINE + Duration::from_millis(500),
        );
        assert!(
            seen.iter()
                .all(|state| !matches!(state, PlaybackSessionState::Failed { .. })),
            "a decoding channel outlives the deadline: {seen:?}"
        );
        assert!(matches!(
            session.state(),
            Ok(PlaybackSessionState::Playing { generation, .. }) if generation == normal
        ));

        session.stop().expect("stop the normal channel");
        assert_eq!(session.state(), Ok(PlaybackSessionState::Stopped));
        assert!(
            device.wait_for_stream_events(WAIT, |events| served_and_closed(events, "/auto/v5.1")
                && all_released(events)),
            "Stop releases the normal channel's tuner"
        );
        let paths: Vec<_> = device
            .stream_events()
            .into_iter()
            .filter(|event| event.kind == StreamEventKind::Connected)
            .map(|event| event.path)
            .collect();
        assert_eq!(paths, ["/auto/v4.1", "/auto/v5.1"]);
        assert!(
            device
                .stream_events()
                .iter()
                .all(|event| event.kind != StreamEventKind::Busy),
            "the one tuner never refused a stream as busy"
        );

        session.shut_down().expect("shut the session down");
        drop(_owner);
        drop(rt);
        controller
            .shutdown()
            .expect("join the controller cleanly after the deadline proof");
    }

    /// A trickling tune that is superseded, or stopped, before its deadline
    /// never reports it: its successor keeps playing, and a stopped session
    /// stays stopped, well past the moment the deadline would have fired.
    #[test]
    fn fake_device_superseded_or_stopped_trickle_tunes_never_report_the_deadline() {
        if !headless_pipeline_available() {
            return;
        }
        // Lock order: fake-device ports, decoder selection, default context.
        let device = FakeHdhrDevice::start(1, &DEADLINE_LINEUP);
        let device_id = device.device_id();
        let _software_decoders = prefer_software_mpeg2_decoders();
        let main_context = gst::glib::MainContext::default();
        let _owner = main_context
            .acquire()
            .expect("the decoder-selection lock serializes default-context owners");
        let session = PlaybackSession::headless(
            PlaybackRuntime::initialize().expect("initialize the playback runtime"),
            "fakesink",
            Some("fakesink"),
        );
        session.set_usable_media_deadline(TEST_MEDIA_DEADLINE);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build the controller-await runtime");
        let (controller, generation) = select_fake_lineup(&rt, &device);
        let handle = controller.handle();
        let mut states = session
            .subscribe_state()
            .expect("subscribe to the URL-free session state");

        // Superseded: the trickling tune's deadline is armed, so it would
        // fire, before the successor replaces it.
        let first_requested = Instant::now();
        tune_through_controller(&rt, &handle, &session, "4.1", device_id, generation);
        pump_until_deadline_armed(&main_context, &session);
        // The fake has one tuner and frees it only when the retired stream's
        // handler sees the close, so the successor waits for that.
        let successor = begin_fake_tune(&session, "5.1", device_id, generation);
        assert!(
            device.wait_for_stream_events(WAIT, |events| served_and_closed(events, "/auto/v4.1")),
            "retiring the trickling tune closes its stream"
        );
        let second = request_through_controller(&rt, &handle, &session, successor);
        pump_until_playing(&main_context, &mut states, second, WAIT);
        let past_first_deadline = (first_requested + TEST_MEDIA_DEADLINE + Duration::from_secs(1))
            .saturating_duration_since(Instant::now());
        let seen = pump_for(&main_context, &mut states, past_first_deadline);
        assert!(
            seen.iter()
                .all(|state| !matches!(state, PlaybackSessionState::Failed { .. })),
            "a superseded tune's deadline cannot fail its successor: {seen:?}"
        );
        assert!(matches!(
            session.state(),
            Ok(PlaybackSessionState::Playing { generation, .. }) if generation == second
        ));

        // Stopped: Stop cancels the trickling tune's armed deadline.
        let trickle = begin_fake_tune(&session, "4.1", device_id, generation);
        assert!(
            device.wait_for_stream_events(WAIT, |events| served_and_closed(events, "/auto/v5.1")),
            "retiring the playing channel closes its stream"
        );
        request_through_controller(&rt, &handle, &session, trickle);
        pump_until_deadline_armed(&main_context, &session);
        session.stop().expect("stop the trickling channel");
        assert_eq!(session.state(), Ok(PlaybackSessionState::Stopped));
        let seen = pump_for(
            &main_context,
            &mut states,
            TEST_MEDIA_DEADLINE + Duration::from_secs(1),
        );
        assert!(
            seen.iter()
                .all(|state| *state == PlaybackSessionState::Stopped),
            "a stopped tune reports nothing more: {seen:?}"
        );
        assert_eq!(session.state(), Ok(PlaybackSessionState::Stopped));

        assert!(
            device.wait_for_stream_events(WAIT, all_released),
            "every stream was released"
        );
        let paths: Vec<_> = device
            .stream_events()
            .into_iter()
            .filter(|event| event.kind == StreamEventKind::Connected)
            .map(|event| event.path)
            .collect();
        assert_eq!(paths, ["/auto/v4.1", "/auto/v5.1", "/auto/v4.1"]);
        assert!(
            device
                .stream_events()
                .iter()
                .all(|event| event.kind != StreamEventKind::Busy),
            "each successor reached the one tuner after its predecessor released it"
        );

        session.shut_down().expect("shut the session down");
        drop(_owner);
        drop(rt);
        controller
            .shutdown()
            .expect("join the controller cleanly after the deadline proof");
    }

    #[tokio::test]
    async fn fake_device_end_to_end_reaches_the_controller_handoff_and_transport_eos() {
        if !headless_pipeline_available() {
            return;
        }

        let device = FakeHdhrDevice::start(
            2,
            &[
                FakeChannelSpec {
                    guide_number: "5.1",
                    guide_name: "Sample Five One",
                    drm: false,
                    body: FakeStreamBody::FixtureOnce,
                },
                FakeChannelSpec {
                    guide_number: "7.1",
                    guide_name: "Protected Seven",
                    drm: true,
                    body: FakeStreamBody::FixtureOnce,
                },
            ],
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
            .expect("admit the local refresh command");
        let discovered = wait_for_snapshot(&mut snapshots, |snapshot| {
            snapshot.devices().len() == 1 && snapshot.discovery().status() == DiscoveryStatus::Ready
        })
        .await;
        assert_eq!(discovered.devices()[0].device_id(), device_id);

        handle
            .try_send(ControllerCommand::SelectDevice(device_id))
            .expect("admit the select-device command");
        let ready = wait_for_snapshot(&mut snapshots, |snapshot| {
            snapshot.selected_lineup().status() == SelectedLineupStatus::Ready
        })
        .await;
        let generation = ready.selected_lineup().generation();
        assert_eq!(
            ready
                .selected_lineup()
                .channels()
                .iter()
                .map(|row| row.key().guide_number().as_str())
                .collect::<Vec<_>>(),
            ["5.1", "7.1"]
        );
        assert!(!ready.selected_lineup().channels()[0].is_drm());
        assert!(ready.selected_lineup().channels()[1].is_drm());

        let protected = handle
            .try_request_stream(StreamSelection::new(
                ChannelKey::new(
                    device_id,
                    GuideNumber::new("7.1").expect("valid guide number"),
                ),
                generation,
            ))
            .expect("admit the protected stream request");
        assert!(matches!(
            protected.receive().await,
            Err(StreamHandoffError::Protected)
        ));
        assert!(
            device.stream_events().is_empty(),
            "a refused protected channel must never contact a tuner"
        );

        let receiver = handle
            .try_request_stream(StreamSelection::new(
                ChannelKey::new(
                    device_id,
                    GuideNumber::new("5.1").expect("valid guide number"),
                ),
                generation,
            ))
            .expect("admit the unprotected stream request");
        let handoff = receiver
            .receive()
            .await
            .expect("the real controller authorizes the fake-device stream");
        let handoff_debug = format!("{handoff:?}");

        let playbin = gst::ElementFactory::make("playbin3")
            .build()
            .expect("the headless foundation provides playbin3")
            .downcast::<gst::Pipeline>()
            .expect("playbin3 is a pipeline");
        let video_sink = gst::ElementFactory::make("fakesink").build().unwrap();
        let audio_sink = gst::ElementFactory::make("fakesink").build().unwrap();
        playbin.set_property("video-sink", &video_sink);
        playbin.set_property("audio-sink", &audio_sink);
        let _software_decoders = prefer_software_mpeg2_decoders();
        let policy = SourcePolicy::install(&playbin, handoff, QUICK, None)
            .expect("install the appsrc policy with the real handoff");
        playbin.set_property("uri", PIPELINE_URI);
        assert_eq!(
            playbin.property::<Option<String>>("uri").as_deref(),
            Some(PIPELINE_URI)
        );
        let bus = playbin.bus().expect("playbin3 provides a bus");

        playbin
            .set_state(gst::State::Playing)
            .expect("request playback");

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut reached_playing = false;
        let mut terminal = None;
        let mut diagnostic = String::from("no terminal message within the deadline");
        while terminal.is_none() && Instant::now() < deadline {
            let Some(message) = bus.timed_pop(gst::ClockTime::from_mseconds(100)) else {
                continue;
            };
            match message.view() {
                gst::MessageView::Eos(_) => terminal = Some("eos"),
                gst::MessageView::Error(_) => {
                    diagnostic = native_error_summary(&message);
                    terminal = Some("error");
                }
                gst::MessageView::Application(application)
                    if application.structure().is_some_and(|structure| {
                        structure.name() == crate::playback::transport::STREAM_STARTED_MESSAGE
                    }) => {}
                gst::MessageView::Application(application) => {
                    diagnostic = format!(
                        "application marker {:?}",
                        application
                            .structure()
                            .map(|structure| structure.name().to_string())
                    );
                    terminal = Some("application");
                }
                gst::MessageView::StateChanged(changed)
                    if message.src() == Some(playbin.upcast_ref::<gst::Object>())
                        && changed.current() == gst::State::Playing =>
                {
                    reached_playing = true;
                }
                _ => {}
            }
        }
        assert_eq!(terminal, Some("eos"), "{diagnostic}");
        assert!(
            reached_playing,
            "playbin3 must reach PLAYING from the fake-device feed"
        );
        assert!(!policy.is_rejected());

        let mut transport = policy
            .retire()
            .expect("the played transport is returned once");
        playbin.set_state(gst::State::Null).unwrap();
        let (transition, current, _) = playbin.state(gst::ClockTime::from_seconds(5));
        assert!(transition.is_ok());
        assert_eq!(current, gst::State::Null);
        assert_eq!(
            transport.join(Instant::now() + Duration::from_secs(5)),
            Ok(())
        );

        assert_eq!(device.metadata_paths(), ["/discover.json", "/lineup.json"]);
        let released = device.wait_for_stream_events(Duration::from_secs(5), |events| {
            events.len() == 2
                && events[0].path == "/auto/v5.1"
                && matches!(events[0].kind, StreamEventKind::Connected)
                && events[1].path == "/auto/v5.1"
                && matches!(events[1].kind, StreamEventKind::Closed)
        });
        assert!(
            released,
            "the finite fake-device tune must connect once and be released by teardown"
        );

        let rendered_snapshot = format!("{:?}", snapshots.borrow_and_update());
        for secret in ["/auto/", "5004", "http://"] {
            assert!(!rendered_snapshot.contains(secret), "{rendered_snapshot}");
        }
        let discovery_port = format!(":{}", device.discovery_target().port());
        for secret in ["/auto/", "5004", &discovery_port, "127.0.0.1", "http://"] {
            assert!(!handoff_debug.contains(secret), "{handoff_debug}");
        }

        runtime
            .shutdown()
            .expect("join the controller cleanly after the fake-device tune");
    }

    /// Run through `scripts/test-desktop-lifecycle.sh`; ordinary unit jobs
    /// compile but skip this display- and tuner-dependent production proof.
    ///
    /// The fake loopback device supplies discovery, metadata, and stream
    /// endpoints, so the real controller, the real generation-owned session,
    /// and the real transport exercise tuning, synchronous channel switching
    /// with tuner release ordering, a finite stream's end reported as the
    /// stream becoming unavailable, and explicit Stop.
    #[test]
    #[ignore = "requires the isolated display and complete playback runtime supplied by scripts/test-desktop-lifecycle.sh"]
    fn fake_device_production_session_tunes_switches_and_releases_the_tuner() {
        // Lock order: fake-device ports, decoder selection, default context.
        let device = FakeHdhrDevice::start(
            2,
            &[
                FakeChannelSpec {
                    guide_number: "5.1",
                    guide_name: "Sample Five One",
                    drm: false,
                    body: FakeStreamBody::FixtureRepeat,
                },
                FakeChannelSpec {
                    guide_number: "5.2",
                    guide_name: "Sample Five Two",
                    drm: false,
                    body: FakeStreamBody::FixtureOnce,
                },
                FakeChannelSpec {
                    guide_number: "7.1",
                    guide_name: "Protected Seven",
                    drm: true,
                    body: FakeStreamBody::FixtureOnce,
                },
            ],
        );
        let _decoder_selection = hold_decoder_selection();
        adw::init().expect("initialize libadwaita for the fake-device production session");
        let main_context = gst::glib::MainContext::default();
        let _owner = main_context
            .acquire()
            .expect("acquire the default main context for the fake-device production session");
        let playback = PlaybackRuntime::initialize()
            .expect("initialize the complete production playback runtime");
        assert!(
            playback.capabilities().is_foundation_ready(),
            "the lifecycle harness must install Balun's complete playback foundation"
        );
        let session = PlaybackSession::new(playback);

        let device_id = device.device_id();

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build the controller-await runtime");
        let (controller, generation) = rt.block_on(async {
            let runtime = ControllerRuntime::start(FakeDeviceDiscovery {
                target: device.discovery_target(),
            })
            .expect("start the controller against the loopback fake device");
            let handle = runtime.handle();
            let mut snapshots = handle.subscribe();
            handle
                .try_send(ControllerCommand::RefreshLocalDiscovery)
                .expect("admit the local refresh command");
            let discovered = wait_for_snapshot(&mut snapshots, |snapshot| {
                snapshot.devices().len() == 1
                    && snapshot.discovery().status() == DiscoveryStatus::Ready
            })
            .await;
            assert_eq!(discovered.devices()[0].device_id(), device_id);
            handle
                .try_send(ControllerCommand::SelectDevice(device_id))
                .expect("admit the select-device command");
            let selected = wait_for_snapshot(&mut snapshots, |snapshot| {
                snapshot.selected_lineup().status() == SelectedLineupStatus::Ready
            })
            .await;
            assert_eq!(
                selected
                    .selected_lineup()
                    .channels()
                    .iter()
                    .map(|row| row.key().guide_number().as_str())
                    .collect::<Vec<_>>(),
                ["5.1", "5.2", "7.1"]
            );
            (runtime, selected.selected_lineup().generation())
        });
        let handle = controller.handle();
        let mut states = session
            .subscribe_state()
            .expect("subscribe to the URL-free session state");

        let first_generation =
            tune_through_controller(&rt, &handle, &session, "5.1", device_id, generation);
        pump_until_playing(
            &main_context,
            &mut states,
            first_generation,
            Duration::from_secs(10),
        );

        let second_request = session
            .begin_tune(StreamSelection::new(
                ChannelKey::new(
                    device_id,
                    GuideNumber::new("5.2").expect("valid fake-device guide number"),
                ),
                generation,
            ))
            .expect("begin the switching fake-device tune");
        let second_generation = second_request.generation();
        let second_receiver = handle
            .try_request_stream(second_request.selection().clone())
            .expect("admit the switching fake-device stream request");
        let predecessor_released =
            device.wait_for_stream_events(Duration::from_secs(5), |events| {
                events.iter().any(|event| {
                    event.path == "/auto/v5.1" && matches!(event.kind, StreamEventKind::Closed)
                })
            });
        assert!(
            predecessor_released,
            "the predecessor tuner must be released before the successor tune is completed"
        );
        let second_handoff = rt
            .block_on(second_receiver.receive())
            .expect("the controller authorizes the switching fake-device stream");
        assert_eq!(
            session.complete_tune(second_request, Ok(second_handoff)),
            Ok(TuneCompletion::Applied)
        );
        let successor_opened = device.wait_for_stream_events(Duration::from_secs(5), |events| {
            events.iter().any(|event| {
                event.path == "/auto/v5.2" && matches!(event.kind, StreamEventKind::Connected)
            })
        });
        assert!(
            successor_opened,
            "the successor fake-device stream must open after the predecessor release"
        );
        pump_until_playing(
            &main_context,
            &mut states,
            second_generation,
            Duration::from_secs(10),
        );
        // A live tuner stream never ends, so the finite channel's clean end
        // must fail as unavailable rather than look like Stop.
        let ended = pump_until_failed(
            &main_context,
            &mut states,
            second_generation,
            Duration::from_secs(10),
        );
        assert_eq!(
            ended,
            PlaybackSessionFailure::Pipeline(PlaybackPipelineFailure::Offline)
        );
        assert!(
            session
                .paintable()
                .expect("read the URI-opaque paintable")
                .is_none(),
            "EOS retirement settles the exact pipeline and its paintable"
        );
        let ended_stream_released =
            device.wait_for_stream_events(Duration::from_secs(5), |events| {
                events.iter().any(|event| {
                    event.path == "/auto/v5.2" && matches!(event.kind, StreamEventKind::Closed)
                })
            });
        assert!(
            ended_stream_released,
            "the ended stream's connection must be closed after the failure"
        );

        let third_generation =
            tune_through_controller(&rt, &handle, &session, "5.1", device_id, generation);
        pump_until_playing(
            &main_context,
            &mut states,
            third_generation,
            Duration::from_secs(10),
        );
        session.stop().expect("stop the active fake-device tune");
        let released_by_stop = device.wait_for_stream_events(Duration::from_secs(5), |events| {
            let mut connections = events.iter().filter(|event| {
                event.path == "/auto/v5.1" && matches!(event.kind, StreamEventKind::Connected)
            });
            connections.nth(1).is_some_and(|second_connection| {
                events.iter().any(|event| {
                    event.path == "/auto/v5.1"
                        && matches!(event.kind, StreamEventKind::Closed)
                        && event.at > second_connection.at
                })
            })
        });
        assert!(
            released_by_stop,
            "an explicit Stop must release the active tuner after its connection"
        );
        assert_eq!(
            session.state().expect("read the session state"),
            PlaybackSessionState::Stopped
        );

        session
            .shut_down()
            .expect("settle the production session after the fake-device lifecycle");
        assert_eq!(
            session.state().expect("read the session state"),
            PlaybackSessionState::ShutDown
        );
        drop(_owner);
        drop(rt);
        controller
            .shutdown()
            .expect("join the controller cleanly after the fake-device lifecycle");
    }

    /// Run through `scripts/test-desktop-lifecycle.sh`; ordinary unit jobs
    /// compile but skip this display- and tuner-dependent production proof.
    ///
    /// The channel-missing lane configures a present lineup row whose stream
    /// path answers `404 Not Found`. The complete production session must
    /// classify that failure exactly as the channel-missing category, and the
    /// 404 connection itself is the released tuner: the fake must observe
    /// `Connected` then `Closed` for the missing channel, proving a failed
    /// tune never strands a tuner, before the session and controller settle.
    #[test]
    #[ignore = "requires the isolated display and complete playback runtime supplied by scripts/test-desktop-lifecycle.sh"]
    fn fake_device_production_session_failure_releases_the_tuner() {
        // Lock order: fake-device ports, decoder selection, default context.
        let device = FakeHdhrDevice::start(
            2,
            &[FakeChannelSpec {
                guide_number: "9.1",
                guide_name: "Missing Nine",
                drm: false,
                body: FakeStreamBody::NotFound,
            }],
        );
        let _decoder_selection = hold_decoder_selection();
        adw::init().expect("initialize libadwaita for the fake-device failure session");
        let main_context = gst::glib::MainContext::default();
        let _owner = main_context
            .acquire()
            .expect("acquire the default main context for the fake-device failure session");
        let playback = PlaybackRuntime::initialize()
            .expect("initialize the complete production playback runtime");
        assert!(
            playback.capabilities().is_foundation_ready(),
            "the lifecycle harness must install Balun's complete playback foundation"
        );
        let session = PlaybackSession::new(playback);

        let device_id = device.device_id();

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build the controller-await runtime");
        let (controller, generation) = rt.block_on(async {
            let runtime = ControllerRuntime::start(FakeDeviceDiscovery {
                target: device.discovery_target(),
            })
            .expect("start the controller against the loopback fake device");
            let handle = runtime.handle();
            let mut snapshots = handle.subscribe();
            handle
                .try_send(ControllerCommand::RefreshLocalDiscovery)
                .expect("admit the local refresh command");
            let discovered = wait_for_snapshot(&mut snapshots, |snapshot| {
                snapshot.devices().len() == 1
                    && snapshot.discovery().status() == DiscoveryStatus::Ready
            })
            .await;
            assert_eq!(discovered.devices()[0].device_id(), device_id);
            handle
                .try_send(ControllerCommand::SelectDevice(device_id))
                .expect("admit the select-device command");
            let selected = wait_for_snapshot(&mut snapshots, |snapshot| {
                snapshot.selected_lineup().status() == SelectedLineupStatus::Ready
            })
            .await;
            assert_eq!(
                selected
                    .selected_lineup()
                    .channels()
                    .iter()
                    .map(|row| row.key().guide_number().as_str())
                    .collect::<Vec<_>>(),
                ["9.1"]
            );
            (runtime, selected.selected_lineup().generation())
        });
        let handle = controller.handle();
        let mut states = session
            .subscribe_state()
            .expect("subscribe to the URL-free session state");

        let failure_generation =
            tune_through_controller(&rt, &handle, &session, "9.1", device_id, generation);
        let failure = pump_until_failed(
            &main_context,
            &mut states,
            failure_generation,
            Duration::from_secs(10),
        );
        assert!(
            matches!(
                failure,
                PlaybackSessionFailure::Pipeline(PlaybackPipelineFailure::ChannelMissing)
            ),
            "the missing-channel lane must classify as the channel-missing category"
        );

        let released = device.wait_for_stream_events(Duration::from_secs(5), |events| {
            let connected = events.iter().position(|event| {
                event.path == "/auto/v9.1" && matches!(event.kind, StreamEventKind::Connected)
            });
            let closed = events.iter().position(|event| {
                event.path == "/auto/v9.1" && matches!(event.kind, StreamEventKind::Closed)
            });
            connected.is_some_and(|connected| closed.is_some_and(|closed| closed > connected))
        });
        assert!(
            released,
            "the 404 connection itself is the released tuner and must be closed after the failure"
        );

        session
            .shut_down()
            .expect("settle the production session after the failure lane");
        assert_eq!(
            session.state().expect("read the session state"),
            PlaybackSessionState::ShutDown
        );
        drop(_owner);
        drop(rt);
        controller
            .shutdown()
            .expect("join the controller cleanly after the failure lane");
    }
}

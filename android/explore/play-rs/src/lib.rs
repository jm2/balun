//! Playback toy: Balun's pipeline shape on GTK's Android backend.
//!
//! Like Balun, every tune builds a fresh `playbin3` with `uri=appsrc://`, a
//! Rust thread feeds the appsrc from a plain HTTP GET, playbin's `deinterlace`
//! flag inserts `deinterlace` (configured as Balun does: yadif, all fields),
//! and video goes to a fresh `gtk4paintablesink` shown in a `gtk::Picture`.
//!
//! Configuration comes from `<app>/env` (see the common crate):
//! * `PLAY_URIS`: space-separated `http://` URLs, or `test` for videotestsrc.
//! * `PLAY_CYCLE_SECS` / `PLAY_CYCLES`: switch channel automatically, to time
//!   channel changes without touching the device.
//! * `PLAY_DEINTERLACE=0`: leave out the deinterlacer, to measure its cost.
//!
//! Keys: Up/Page Up/+ next channel, Down/Page Down/- previous, F or F11
//! fullscreen, Escape leave fullscreen, Q quit. Double-click toggles
//! fullscreen; scrolling changes channel.

use std::cell::RefCell;
use std::ffi::{c_char, c_int};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app as gst_app;
use gtk::prelude::*;
use gtk::{gdk, glib};
use glib::translate::IntoGlib;

mod amc;

static STARTED: OnceLock<Instant> = OnceLock::new();

fn since_main() -> u128 {
    STARTED.get().map_or(0, |t| t.elapsed().as_millis())
}

#[unsafe(no_mangle)]
pub extern "C" fn main(_argc: c_int, _argv: *const *const c_char) -> c_int {
    STARTED.set(Instant::now()).ok();
    let prepared = explore_android_common::prepare("play-rs");
    println!(
        "main() reached; env file set {:?}",
        prepared.env_file_vars
    );
    let lib_dir = explore_android_common::native_lib_dir();
    println!("native lib dir: {lib_dir:?}");
    // SAFETY: GStreamer and our threads have not started yet.
    unsafe {
        if let Some(dir) = &lib_dir {
            std::env::set_var("GST_PLUGIN_SYSTEM_PATH_1_0", dir);
        }
        if let Some(app_dir) = &prepared.app_dir {
            std::env::set_var("GST_REGISTRY_1_0", app_dir.join("cache/gst-registry.bin"));
        }
        // There is no gst-plugin-scanner helper binary in an APK.
        std::env::set_var("GST_REGISTRY_FORK", "no");
        std::env::set_var("GST_DEBUG_NO_COLOR", "1");
    }
    println!("androidmedia hooks: {}", amc::install());
    if let Err(err) = gst::init() {
        println!("gst::init failed: {err}");
        return 1;
    }
    let init_ms = since_main();
    if let Err(err) = gstgtk4::plugin_register_static() {
        println!("gtk4paintablesink registration failed: {err}");
    }
    let registry = gst::Registry::get();
    println!(
        "gst::init done {init_ms} ms after main(); {} plugins, {} features",
        registry.plugins().len(),
        registry.features(gst::ElementFactory::static_type()).len()
    );
    report_factories();

    let app = gtk::Application::builder()
        .application_id("io.github.jm2.balun.PlayRs")
        .build();
    app.connect_activate(build_ui);
    app.connect_shutdown(|_| println!("application shutdown at {} ms", since_main()));
    let status = app.run_with_args::<&str>(&[]);
    println!("main() returning {status:?}");
    c_int::from(status)
}

fn report_factories() {
    let registry = gst::Registry::get();
    let required = [
        "playbin3", "uridecodebin3", "decodebin3", "appsrc", "tsdemux", "deinterlace",
        "gtk4paintablesink", "autoaudiosink", "openslessink",
    ];
    let missing: Vec<_> = required
        .iter()
        .filter(|name| registry.lookup_feature(name).is_none())
        .collect();
    println!("required factories missing: {missing:?}");
    let amc: Vec<String> = registry
        .features_by_plugin("androidmedia")
        .iter()
        .map(|f| format!("{}({})", f.name(), rank(f.rank())))
        .collect();
    println!("androidmedia features: {amc:?}");
    let decoders = gst::ElementFactory::factories_with_type(
        gst::ElementFactoryType::DECODER,
        gst::Rank::MARGINAL,
    );
    for caps in [
        "video/mpeg, mpegversion=(int)2, systemstream=(boolean)false",
        "video/x-h264, stream-format=(string)byte-stream, alignment=(string)au",
        "video/x-h265, stream-format=(string)byte-stream, alignment=(string)au",
        "audio/x-ac3",
        "audio/x-eac3",
        "audio/mpeg, mpegversion=(int)4, stream-format=(string)adts",
    ] {
        let caps: gst::Caps = caps.parse().expect("valid caps");
        let mut found: Vec<_> = decoders
            .iter()
            .filter(|f| f.can_sink_any_caps(&caps))
            .map(|f| (rank(f.rank()), f.name().to_string()))
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0));
        let list: Vec<_> = found.iter().map(|(r, n)| format!("{n}({r})")).collect();
        println!(
            "decoders by rank for {}: {}",
            caps.structure(0).map_or("?", |s| s.name().as_str()),
            list.join(", ")
        );
    }
}

fn rank(rank: gst::Rank) -> i32 {
    rank.into_glib()
}

/// Timestamps of one tune, in ms since the tune was requested.
#[derive(Default, Clone, Debug)]
struct TuneTimes {
    http_headers: Option<u128>,
    first_bytes: Option<u128>,
    playing: Option<u128>,
    sink_first_buffer: Option<u128>,
    first_frame: Option<u128>,
    first_paint: Option<u128>,
}

struct Tune {
    number: u32,
    started: Instant,
    pipeline: gst::Element,
    stop: Arc<AtomicBool>,
    times: Arc<Mutex<TuneTimes>>,
    _bus_watch: gst::bus::BusWatchGuard,
}

struct Player {
    uris: Vec<String>,
    index: usize,
    next_tune: u32,
    picture: gtk::Picture,
    status: gtk::Label,
    current: Option<Tune>,
    finished: Vec<(u32, TuneTimes)>,
}

fn build_ui(app: &gtk::Application) {
    let uris: Vec<String> = std::env::var("PLAY_URIS")
        .unwrap_or_else(|_| "test".into())
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Balun play toy")
        .default_width(1280)
        .default_height(720)
        .build();
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Contain)
        .hexpand(true)
        .vexpand(true)
        .build();
    let status = gtk::Label::builder()
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Start)
        .margin_start(12)
        .margin_top(12)
        .build();
    status.add_css_class("osd");
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&picture));
    overlay.add_overlay(&status);
    window.set_child(Some(&overlay));

    let player = Rc::new(RefCell::new(Player {
        uris,
        index: 0,
        next_tune: 1,
        picture,
        status,
        current: None,
        finished: Vec::new(),
    }));

    let keys = gtk::EventControllerKey::new();
    let (p, w) = (player.clone(), window.clone());
    keys.connect_key_pressed(move |_, key, _, _| {
        println!("key {:?} at {} ms", key.name(), since_main());
        match key {
            gdk::Key::Up | gdk::Key::Page_Up | gdk::Key::plus | gdk::Key::KP_Add => {
                step(&p, 1)
            }
            gdk::Key::Down | gdk::Key::Page_Down | gdk::Key::minus | gdk::Key::KP_Subtract => {
                step(&p, -1)
            }
            gdk::Key::f | gdk::Key::F | gdk::Key::F11 => toggle_fullscreen(&w),
            gdk::Key::Escape => w.unfullscreen(),
            gdk::Key::q | gdk::Key::Q => w.close(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    window.add_controller(keys);

    let click = gtk::GestureClick::new();
    let w = window.clone();
    click.connect_pressed(move |gesture, n, x, y| {
        println!(
            "click n={n} button={} at ({x:.0},{y:.0})",
            gesture.current_button()
        );
        if n == 2 {
            toggle_fullscreen(&w);
        }
    });
    window.add_controller(click);

    let scroll = gtk::EventControllerScroll::new(
        gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
    );
    let p = player.clone();
    scroll.connect_scroll(move |_, _, dy| {
        println!("scroll dy={dy}");
        step(&p, if dy < 0.0 { 1 } else { -1 });
        glib::Propagation::Stop
    });
    window.add_controller(scroll);

    log_window_lifecycle(&window);
    let p = player.clone();
    window.connect_close_request(move |_| {
        println!("close-request at {} ms", since_main());
        stop_current(&p);
        print_summary(&p.borrow().finished);
        glib::Propagation::Proceed
    });

    window.present();
    tune(&player);

    let cycle_secs: f64 = std::env::var("PLAY_CYCLE_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.0);
    if cycle_secs > 0.0 {
        let mut remaining: u32 = std::env::var("PLAY_CYCLES")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(10);
        let p = player.clone();
        glib::timeout_add_local(Duration::from_secs_f64(cycle_secs), move || {
            if remaining == 0 {
                print_summary(&p.borrow().finished);
                return glib::ControlFlow::Break;
            }
            remaining -= 1;
            step(&p, 1);
            glib::ControlFlow::Continue
        });
    }
}

fn toggle_fullscreen(window: &gtk::ApplicationWindow) {
    if window.is_fullscreen() {
        window.unfullscreen();
    } else {
        window.fullscreen();
    }
}

fn log_window_lifecycle(window: &gtk::ApplicationWindow) {
    window.connect_is_active_notify(|w| {
        println!("window is-active={} at {} ms", w.is_active(), since_main())
    });
    window.connect_fullscreened_notify(|w| println!("window fullscreened={}", w.is_fullscreen()));
    window.connect_maximized_notify(|w| println!("window maximized={}", w.is_maximized()));
    window.connect_map(|_| println!("window mapped at {} ms", since_main()));
    window.connect_unmap(|_| println!("window unmapped at {} ms", since_main()));
    window.connect_realize(|w| {
        let Some(surface) = w.surface() else { return };
        println!(
            "surface realized: scale {} (factor {})",
            surface.scale(),
            surface.scale_factor()
        );
        surface.connect_width_notify(|s| println!("surface size {}x{}", s.width(), s.height()));
        surface.connect_scale_notify(|s| println!("surface scale {}", s.scale()));
        if let Ok(toplevel) = surface.downcast::<gdk::Toplevel>() {
            toplevel.connect_state_notify(|t| {
                println!("toplevel state {:?} at {} ms", t.state(), since_main())
            });
        }
    });
}

fn step(player: &Rc<RefCell<Player>>, delta: isize) {
    {
        let mut p = player.borrow_mut();
        let len = p.uris.len() as isize;
        p.index = (p.index as isize + delta).rem_euclid(len) as usize;
    }
    tune(player);
}

fn stop_current(player: &Rc<RefCell<Player>>) {
    let Some(old) = player.borrow_mut().current.take() else { return };
    old.stop.store(true, Ordering::SeqCst);
    let t = Instant::now();
    let _ = old.pipeline.set_state(gst::State::Null);
    let times = old.times.lock().map(|t| t.clone()).unwrap_or_default();
    println!(
        "tune {}: torn down in {} ms after {} ms; {times:?}",
        old.number,
        t.elapsed().as_millis(),
        old.started.elapsed().as_millis()
    );
    player.borrow_mut().finished.push((old.number, times));
}

fn tune(player: &Rc<RefCell<Player>>) {
    stop_current(player);
    let (number, uri, picture, status) = {
        let mut p = player.borrow_mut();
        let number = p.next_tune;
        p.next_tune += 1;
        (number, p.uris[p.index].clone(), p.picture.clone(), p.status.clone())
    };
    let started = Instant::now();
    let label = format!("tune {number}: channel {}", player.borrow().index + 1);
    status.set_label(&label);
    println!("{label} requested at {} ms", since_main());
    let times = Arc::new(Mutex::new(TuneTimes::default()));
    let stop = Arc::new(AtomicBool::new(false));

    let sink = gst::ElementFactory::make("gtk4paintablesink")
        .build()
        .expect("gtk4paintablesink");
    let paintable = sink.property::<gdk::Paintable>("paintable");
    picture.set_paintable(Some(&paintable));

    let pipeline = if uri == "test" {
        let bin = gst::Pipeline::new();
        let src = gst::ElementFactory::make("videotestsrc")
            .property("is-live", true)
            .property_from_str("pattern", "ball")
            .build()
            .expect("videotestsrc");
        let caps = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("video/x-raw")
                    .field("width", 1920)
                    .field("height", 1080)
                    .field("framerate", gst::Fraction::new(30000, 1001))
                    .build(),
            )
            .build()
            .expect("capsfilter");
        bin.add_many([&src, &caps, &sink]).expect("add");
        gst::Element::link_many([&src, &caps, &sink]).expect("link");
        bin.upcast::<gst::Element>()
    } else {
        playbin_for(&uri, &sink, number, started, &times, &stop)
    };

    // First buffer to reach the sink, first frame handed to GTK, first paint.
    if let Some(pad) = sink.static_pad("sink") {
        let times = times.clone();
        pad.add_probe(gst::PadProbeType::BUFFER, move |_, _| {
            times.lock().unwrap().sink_first_buffer = Some(started.elapsed().as_millis());
            gst::PadProbeReturn::Remove
        });
    }
    {
        let times = times.clone();
        let picture = picture.clone();
        let handler = Rc::new(RefCell::new(None));
        let slot = handler.clone();
        let id = paintable.connect_invalidate_contents(move |paintable| {
            let at = started.elapsed().as_millis();
            times.lock().unwrap().first_frame = Some(at);
            println!(
                "tune {number}: first frame {}x{} at {at} ms",
                paintable.intrinsic_width(),
                paintable.intrinsic_height()
            );
            if let Some(clock) = picture.frame_clock() {
                let times = times.clone();
                let after = Rc::new(RefCell::new(None));
                let after_slot = after.clone();
                let id = clock.connect_after_paint(move |clock| {
                    let at = started.elapsed().as_millis();
                    times.lock().unwrap().first_paint = Some(at);
                    println!("tune {number}: first paint at {at} ms");
                    if let Some(id) = after_slot.borrow_mut().take() {
                        clock.disconnect(id);
                    }
                });
                *after.borrow_mut() = Some(id);
            }
            if let Some(id) = slot.borrow_mut().take() {
                paintable.disconnect(id);
            }
        });
        *handler.borrow_mut() = Some(id);
    }

    let bus = pipeline.bus().expect("bus");
    let watch_pipeline = pipeline.clone();
    let watch_times = times.clone();
    let bus_watch = bus
        .add_watch_local(move |_, message| {
            use gst::MessageView;
            match message.view() {
                MessageView::StateChanged(change)
                    if message.src() == Some(watch_pipeline.upcast_ref())
                        && change.current() == gst::State::Playing =>
                {
                    let at = started.elapsed().as_millis();
                    watch_times.lock().unwrap().playing = Some(at);
                    println!("tune {number}: PLAYING at {at} ms");
                    report_elements(number, &watch_pipeline);
                }
                MessageView::Error(err) => println!(
                    "tune {number}: error from {:?}: {} ({:?})",
                    err.src().map(|s| s.path_string()),
                    err.error(),
                    err.debug()
                ),
                MessageView::Warning(w) => println!(
                    "tune {number}: warning from {:?}: {}",
                    w.src().map(|s| s.path_string()),
                    w.error()
                ),
                MessageView::Eos(_) => println!("tune {number}: EOS"),
                MessageView::Latency(_) => {
                    if let Ok(bin) = watch_pipeline.clone().downcast::<gst::Bin>() {
                        let _ = bin.recalculate_latency();
                    }
                }
                _ => {}
            }
            glib::ControlFlow::Continue
        })
        .expect("bus watch");

    // Like Balun: hold at PAUSED until bytes arrive, then go to PLAYING.
    let t = Instant::now();
    let result = pipeline.set_state(if uri == "test" {
        gst::State::Playing
    } else {
        gst::State::Paused
    });
    println!(
        "tune {number}: set_state returned {result:?} in {} ms",
        t.elapsed().as_millis()
    );
    player.borrow_mut().current = Some(Tune {
        number,
        started,
        pipeline,
        stop,
        times,
        _bus_watch: bus_watch,
    });
}

fn playbin_for(
    uri: &str,
    sink: &gst::Element,
    number: u32,
    started: Instant,
    times: &Arc<Mutex<TuneTimes>>,
    stop: &Arc<AtomicBool>,
) -> gst::Element {
    let playbin = gst::ElementFactory::make("playbin3")
        .property("uri", "appsrc://")
        .property("video-sink", sink)
        .build()
        .expect("playbin3");
    let flags = playbin.property_value("flags");
    let class = glib::FlagsClass::with_type(flags.type_()).expect("flags type");
    let builder = class
        .builder_with_value(flags)
        .expect("flags builder")
        .unset_by_nick("text");
    // PLAY_DEINTERLACE=0 drops the deinterlace flag to measure what yadif costs.
    let builder = if std::env::var("PLAY_DEINTERLACE").as_deref() == Ok("0") {
        builder.unset_by_nick("deinterlace")
    } else {
        builder.set_by_nick("deinterlace")
    };
    let flags = builder.build().expect("flags");
    playbin.set_property_from_value("flags", &flags);
    playbin
        .downcast_ref::<gst::Bin>()
        .expect("bin")
        .connect_deep_element_added(|_, _, element| {
            let Some(factory) = element.factory() else { return };
            if factory.name() == "deinterlace" {
                for (property, nick) in [
                    ("method", "yadif"),
                    ("mode", "auto"),
                    ("fields", "all"),
                    ("tff", "auto"),
                    ("locking", "none"),
                ] {
                    element.set_property_from_str(property, nick);
                }
            }
        });
    let (uri, times, stop) = (uri.to_owned(), times.clone(), stop.clone());
    let weak = playbin.downgrade();
    playbin.connect("source-setup", false, move |args| {
        let source = args[1].get::<gst::Element>().expect("source");
        let Ok(appsrc) = source.downcast::<gst_app::AppSrc>() else {
            println!("tune {number}: source is not an appsrc");
            return None;
        };
        appsrc.set_format(gst::Format::Time);
        appsrc.set_stream_type(gst_app::AppStreamType::Stream);
        appsrc.set_is_live(true);
        appsrc.set_property("block", true);
        appsrc.set_property("emit-signals", false);
        appsrc.set_do_timestamp(true);
        appsrc.set_property("min-latency", 0_i64);
        appsrc.set_max_bytes(4 * 1024 * 1024);
        let (uri, times, stop, weak) = (uri.clone(), times.clone(), stop.clone(), weak.clone());
        std::thread::Builder::new()
            .name(format!("feed-{number}"))
            .spawn(move || feed(&uri, &appsrc, number, started, &times, &stop, weak))
            .ok();
        None
    });
    playbin
}

/// Read an HTTP/1.0 response body into the appsrc until stopped or EOF.
fn feed(
    url: &str,
    appsrc: &gst_app::AppSrc,
    number: u32,
    started: Instant,
    times: &Mutex<TuneTimes>,
    stop: &AtomicBool,
    pipeline: glib::WeakRef<gst::Element>,
) {
    let result = (|| -> Result<(), String> {
        let rest = url.strip_prefix("http://").ok_or("only http:// is supported")?;
        let (host, path) = match rest.split_once('/') {
            Some((host, path)) => (host, format!("/{path}")),
            None => (rest, "/".to_owned()),
        };
        let addr = if host.contains(':') { host.to_owned() } else { format!("{host}:80") };
        let addr = addr
            .to_socket_addrs()
            .map_err(|e| format!("resolve: {e}"))?
            .next()
            .ok_or("no address")?;
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
            .map_err(|e| format!("connect: {e}"))?;
        stream.set_read_timeout(Some(Duration::from_millis(250))).ok();
        write!(stream, "GET {path} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: balun-android-explore\r\n\r\n")
            .map_err(|e| format!("request: {e}"))?;
        let mut buf = vec![0_u8; 64 * 1024];
        let mut head = Vec::new();
        let body_start = loop {
            if stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            match stream.read(&mut buf) {
                Ok(0) => return Err("closed before headers".into()),
                Ok(n) => head.extend_from_slice(&buf[..n]),
                Err(e) if is_retryable(&e) => continue,
                Err(e) => return Err(format!("read: {e}")),
            }
            if let Some(end) = head.windows(4).position(|w| w == b"\r\n\r\n") {
                break end + 4;
            }
        };
        let status = String::from_utf8_lossy(&head[..head.iter().position(|&b| b == b'\r').unwrap_or(0)]).into_owned();
        times.lock().unwrap().http_headers = Some(started.elapsed().as_millis());
        if !status.contains(" 200") {
            return Err(format!("HTTP status {status:?}"));
        }
        let mut pending = head.split_off(body_start);
        let mut first = true;
        loop {
            if stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            if !pending.is_empty() {
                if first {
                    first = false;
                    times.lock().unwrap().first_bytes = Some(started.elapsed().as_millis());
                    // Balun's transport moves to PLAYING once bytes arrive.
                    if let Some(pipeline) = pipeline.upgrade() {
                        let _ = pipeline.set_state(gst::State::Playing);
                    }
                }
                if appsrc.push_buffer(gst::Buffer::from_slice(std::mem::take(&mut pending))).is_err() {
                    return Ok(()); // flushing: the tune is being torn down
                }
            }
            match stream.read(&mut buf) {
                Ok(0) => {
                    let _ = appsrc.end_of_stream();
                    return Ok(());
                }
                Ok(n) => pending = buf[..n].to_vec(),
                Err(e) if is_retryable(&e) => continue,
                Err(e) => return Err(format!("read: {e}")),
            }
        }
    })();
    if let Err(err) = result {
        println!("tune {number}: feed failed: {err}");
    }
}

fn is_retryable(err: &std::io::Error) -> bool {
    // Interrupted: Android delivers signals to this thread (seen on LineageOS 24).
    use std::io::ErrorKind::{Interrupted, TimedOut, WouldBlock};
    matches!(err.kind(), WouldBlock | TimedOut | Interrupted)
}

/// Print the decoders, deinterlacer and sinks playbin chose, and the caps
/// (including memory type) the video sink negotiated.
fn report_elements(number: u32, pipeline: &gst::Element) {
    let Ok(bin) = pipeline.clone().downcast::<gst::Bin>() else { return };
    let mut chosen = Vec::new();
    for element in bin.iterate_all_by_element_factory_name("deinterlace").into_iter().flatten() {
        chosen.push(format!(
            "deinterlace(method={:?}, fields={:?})",
            enum_nick(&element, "method"),
            enum_nick(&element, "fields")
        ));
    }
    let mut iter = bin.iterate_recurse();
    while let Ok(Some(element)) = iter.next() {
        let Some(factory) = element.factory() else { continue };
        let klass = factory.metadata(gst::ELEMENT_METADATA_KLASS).unwrap_or_default();
        if klass.contains("Decoder") || klass.contains("Sink") {
            chosen.push(factory.name().to_string());
        }
    }
    println!("tune {number}: elements {chosen:?}");
    for element in bin.iterate_all_by_element_factory_name("gtk4paintablesink").into_iter().flatten() {
        if let Some(caps) = element.static_pad("sink").and_then(|p| p.current_caps()) {
            println!("tune {number}: video sink caps {caps}");
        }
    }
}

fn enum_nick(element: &gst::Element, property: &str) -> Option<String> {
    element.find_property(property)?;
    let value = element.property_value(property);
    let (_, value) = glib::EnumValue::from_value(&value)?;
    Some(value.nick().to_owned())
}

fn print_summary(finished: &[(u32, TuneTimes)]) {
    let mut frames: Vec<u128> = finished.iter().filter_map(|(_, t)| t.first_frame).collect();
    frames.sort_unstable();
    if frames.is_empty() {
        println!("summary: no tune reached a first frame");
        return;
    }
    println!(
        "summary: {} tunes with a frame of {}; first frame ms min {} median {} max {}",
        frames.len(),
        finished.len(),
        frames[0],
        frames[frames.len() / 2],
        frames[frames.len() - 1]
    );
}

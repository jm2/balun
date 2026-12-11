//! Balun's desktop entry point (`src/main.rs`) as an Android app library.
//!
//! GTK's Android runtime `dlopen`s `libbalun.so` and calls its `main` on the
//! GTK thread. Balun's UI lives in the binary crate (`src/app.rs`,
//! `src/ui/`), so those files are compiled here unchanged with `#[path]`; the
//! library crate comes in as a normal dependency.

use std::ffi::{c_char, c_int};

use gstreamer as gst;

#[path = "../../../../src/app.rs"]
mod app;
#[path = "../../../../src/ui/mod.rs"]
mod ui;
#[path = "../../play-rs/src/amc.rs"]
mod amc;

#[unsafe(no_mangle)]
pub extern "C" fn main(_argc: c_int, _argv: *const *const c_char) -> c_int {
    let started = std::time::Instant::now();
    let prepared = explore_android_common::prepare("balun");
    println!("balun main() reached; env file set {:?}", prepared.env_file_vars);
    let lib_dir = explore_android_common::native_lib_dir();
    // SAFETY: no threads of ours exist yet.
    unsafe {
        if let Some(dir) = &lib_dir {
            std::env::set_var("GST_PLUGIN_SYSTEM_PATH_1_0", dir);
        }
        if let Some(app_dir) = &prepared.app_dir {
            std::env::set_var("GST_REGISTRY_1_0", app_dir.join("cache/gst-registry.bin"));
        }
        std::env::set_var("GST_REGISTRY_FORK", "no");
        std::env::set_var("GST_DEBUG_NO_COLOR", "1");
    }
    println!("androidmedia hooks: {}", amc::install());
    // Initialize GStreamer and register the statically linked GTK 4 sink
    // before Balun probes its required factories; Balun's own init is then a
    // no-op.
    if let Err(error) = gst::init() {
        println!("gst::init failed: {error}");
    } else if let Err(error) = gstgtk4::plugin_register_static() {
        println!("gtk4paintablesink registration failed: {error}");
    }
    println!("GStreamer ready {} ms after main()", started.elapsed().as_millis());

    // Icons GTK lacks; see prepare.sh.
    if let Err(error) = gtk::gio::resources_register_include!("balun-icons.gresource") {
        println!("registering the bundled icons failed: {error}");
    }

    balun::logging::init();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "Balun starting");
    let status = app::run();
    println!("balun main() returning {status:?}");
    c_int::from(status)
}

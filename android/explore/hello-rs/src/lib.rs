//! A gtk4-rs application packaged as the shared library GTK's Android runtime
//! loads: `libgtk-4.so` opens `lib<name>.so` and calls its exported `main` on
//! the "GTK Thread".

use std::ffi::{c_char, c_int};
use std::io::{BufRead, BufReader};
use std::os::fd::FromRawFd;

use gtk::glib;
use gtk::prelude::*;

unsafe extern "C" {
    fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

/// Send stdout and stderr to logcat: an Android app has no terminal.
fn redirect_stdio_to_logcat(tag: &'static str) {
    let mut fds = [0; 2];
    // SAFETY: plain pipe/dup2 on fds this function owns.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return;
        }
        libc::dup2(fds[1], 1);
        libc::dup2(fds[1], 2);
        libc::close(fds[1]);
    }
    let reader = unsafe { std::fs::File::from_raw_fd(fds[0]) };
    let tag = std::ffi::CString::new(tag).unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            if let Ok(text) = std::ffi::CString::new(line) {
                // 4 = ANDROID_LOG_INFO
                unsafe { __android_log_write(4, tag.as_ptr(), text.as_ptr()) };
            }
        }
    });
}

fn build_ui(app: &gtk::Application) {
    let label = gtk::Label::new(Some("Hello from gtk4-rs on Android"));
    let button = gtk::Button::with_label("Click");
    let clicks = std::cell::Cell::new(0);
    button.connect_clicked(glib::clone!(
        #[weak]
        label,
        move |_| {
            clicks.set(clicks.get() + 1);
            label.set_text(&format!("Clicked {} times", clicks.get()));
            println!("clicked {}", clicks.get());
        }
    ));
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_valign(gtk::Align::Center);
    content.append(&label);
    content.append(&button);
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Hello Rust")
        .default_width(480)
        .default_height(320)
        .child(&content)
        .build();
    window.present();
    // Log the first frame GTK paints, measured from main().
    if let Some(clock) = window.frame_clock() {
        log_first_paint(&clock);
    } else {
        window.connect_realize(|window| {
            if let Some(clock) = window.frame_clock() {
                log_first_paint(&clock);
            }
        });
    }
}

static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn log_first_paint(clock: &gtk::gdk::FrameClock) {
    let handler = std::rc::Rc::new(std::cell::Cell::new(None));
    let slot = handler.clone();
    let id = clock.connect_after_paint(move |clock| {
        if let Some(started) = STARTED.get() {
            println!("first paint {} ms after main()", started.elapsed().as_millis());
        }
        if let Some(id) = slot.take() {
            clock.disconnect(id);
        }
    });
    handler.set(Some(id));
}

/// The entry point GTK's Android runtime looks up with `g_module_symbol`.
#[unsafe(no_mangle)]
pub extern "C" fn main(_argc: c_int, _argv: *const *const c_char) -> c_int {
    let started = std::time::Instant::now();
    // GTK's Android runtime sets XDG_CONFIG_*/XDG_DATA_* but not HOME or
    // XDG_CACHE_HOME, so fontconfig has no writable cache and rescans every
    // font on each launch. Give it the app's cache directory (a sibling of
    // the files/share directory GTK puts in XDG_DATA_DIRS).
    let cache_note = if option_env!("HELLO_NO_CACHE_FIX").is_none()
        && std::env::var_os("XDG_CACHE_HOME").is_none()
    {
        // The runtime sets these with g_set_user_dirs, which changes GLib's
        // view but not the environment, so ask GLib. The first system data
        // dir is <app>/files/share; <app> is the private data directory.
        let app_dir = glib::system_data_dirs()
            .first()
            .and_then(|share| Some(share.parent()?.parent()?.to_path_buf()));
        match app_dir {
            Some(app_dir) => {
                let cache = app_dir.join("cache");
                // SAFETY: no other thread exists yet. fontconfig's built-in
                // fallback (no fonts.conf) uses ~/.cache/fontconfig.
                unsafe {
                    std::env::set_var("HOME", &app_dir);
                    std::env::set_var("XDG_CACHE_HOME", &cache);
                }
                format!("HOME={} XDG_CACHE_HOME={}", app_dir.display(), cache.display())
            }
            None => "no cache dir derived".into(),
        }
    } else {
        "cache fix disabled".into()
    };
    redirect_stdio_to_logcat("hello-rs");
    println!("hello-rs main() reached ({cache_note})");
    STARTED.set(started).ok();
    let app = gtk::Application::builder()
        .application_id("io.github.jm2.balun.HelloRs")
        .build();
    app.connect_activate(build_ui);
    let status = app.run_with_args::<&str>(&[]);
    println!("hello-rs main() returning {status:?}");
    c_int::from(status)
}

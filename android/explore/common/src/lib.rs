//! Process setup shared by the Android exploration toys.
//!
//! GTK's Android runtime calls the app library's `main` on its own thread. By
//! then it has pointed GLib at the app's private directories with
//! `g_set_user_dirs`, but nothing else about the process looks like a desktop
//! session: stdout and stderr go nowhere, `HOME` and `XDG_CACHE_HOME` are
//! unset, and there is no way to pass environment variables on launch.

use std::ffi::{CStr, CString, c_char, c_int};
use std::io::{BufRead, BufReader};
use std::os::fd::FromRawFd;
use std::path::{Path, PathBuf};

unsafe extern "C" {
    fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

/// What [`prepare`] found and changed, for the first log line.
pub struct Prepared {
    pub app_dir: Option<PathBuf>,
    pub env_file_vars: Vec<String>,
}

/// Set up the process before GTK or GStreamer starts. Call first in `main`.
///
/// * `HOME` and `XDG_CACHE_HOME` point into the app's private directory, so
///   fontconfig can keep a cache instead of rescanning every font per launch.
/// * `<app>/env` is read as `KEY=VALUE` lines (written with
///   `adb shell run-as <pkg>`), so debug variables such as `GST_DEBUG` can be
///   set without rebuilding. Not under `files/`: GTK's runtime empties that
///   whenever the APK's assets change and re-extracts its own.
/// * stdout and stderr are copied into logcat under `tag`.
/// * The font cache is built here, before any window exists; see
///   [`warm_font_cache`].
pub fn prepare(tag: &'static str) -> Prepared {
    // The runtime's first system data dir is <app>/files/share.
    let app_dir = glib::system_data_dirs()
        .first()
        .and_then(|share| Some(share.parent()?.parent()?.to_path_buf()));
    let mut env_file_vars = Vec::new();
    if let Some(app_dir) = &app_dir {
        // SAFETY: called before any other thread of ours exists; GTK's own
        // threads are not reading the environment yet.
        unsafe {
            std::env::set_var("HOME", app_dir);
            std::env::set_var("XDG_CACHE_HOME", app_dir.join("cache"));
        }
        if let Ok(text) = std::fs::read_to_string(app_dir.join("env")) {
            for line in text.lines().map(str::trim) {
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some((key, value)) = line.split_once('=') {
                    // SAFETY: as above.
                    unsafe { std::env::set_var(key.trim(), value.trim()) };
                    env_file_vars.push(key.trim().to_owned());
                }
            }
        }
    }
    redirect_stdio_to_logcat(tag);
    warm_font_cache();
    Prepared { app_dir, env_file_vars }
}

/// Load fontconfig now, so a first launch scans the system fonts (seconds)
/// while Android still shows its splash screen.
///
/// Otherwise the scan starts with GTK's first text layout, when the window
/// already exists. GTK's surface callbacks make Android's UI thread wait for
/// the GTK thread, so a scan over 5 s raises "isn't responding". If the scan
/// then ends while Android is still writing that report, the dialog keeps
/// coming back every 5 s although the app is fine.
fn warm_font_cache() {
    let started = std::time::Instant::now();
    // Stretch the scan, to check that a slow one raises no ANR.
    if let Some(ms) = std::env::var("FONT_SCAN_DELAY_MS").ok().and_then(|ms| ms.parse().ok()) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    // SAFETY: fontconfig is already loaded as a dependency of Pango, and
    // `FcBool FcInit(void)` may be called from any thread.
    let loaded = unsafe {
        let library = libc::dlopen(c"libfontconfig.so".as_ptr(), libc::RTLD_NOW);
        let symbol = if library.is_null() {
            std::ptr::null_mut()
        } else {
            libc::dlsym(library, c"FcInit".as_ptr())
        };
        if symbol.is_null() {
            false
        } else {
            let fc_init: extern "C" fn() -> c_int = std::mem::transmute(symbol);
            fc_init() != 0
        }
    };
    println!("fontconfig ready: {loaded}, {} ms", started.elapsed().as_millis());
}

/// Copy fds 1 and 2 into logcat, one line per entry.
pub fn redirect_stdio_to_logcat(tag: &'static str) {
    let mut fds = [0 as c_int; 2];
    // SAFETY: plain pipe/dup2 on fds we own.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return;
        }
        libc::dup2(fds[1], 1);
        libc::dup2(fds[1], 2);
        libc::close(fds[1]);
    }
    // SAFETY: fds[0] is the read end we just created and nothing else owns it.
    let reader = unsafe { std::fs::File::from_raw_fd(fds[0]) };
    std::thread::Builder::new()
        .name("stdio-logcat".into())
        .spawn(move || {
            let tag = CString::new(tag).unwrap_or_default();
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                let text = CString::new(line.replace('\0', "")).unwrap_or_default();
                // SAFETY: both pointers are valid NUL-terminated strings.
                unsafe { __android_log_write(4, tag.as_ptr(), text.as_ptr()) };
            }
        })
        .ok();
}

/// Directory holding this library on disk, if the package extracted its native
/// libraries (`extractNativeLibs`); `None` when they are only inside the APK.
pub fn native_lib_dir() -> Option<PathBuf> {
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    let marker = native_lib_dir as *const libc::c_void;
    // SAFETY: dladdr only reads the address and fills `info`.
    if unsafe { libc::dladdr(marker, &mut info) } == 0 || info.dli_fname.is_null() {
        return None;
    }
    // SAFETY: dli_fname is a NUL-terminated path owned by the linker.
    let path = unsafe { CStr::from_ptr(info.dli_fname) }.to_str().ok()?;
    // Unextracted libraries load as ".../base.apk!/lib/<abi>/libfoo.so".
    if path.contains(".apk!/") {
        return None;
    }
    Path::new(path).parent().map(Path::to_path_buf)
}

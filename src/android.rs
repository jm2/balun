//! Android's entry point and the few platform calls Balun needs there.
//!
//! GTK's Android runtime opens `libbalun.so` and calls its `main` on the GTK
//! thread, having pointed GLib at the app's private directories. The Java half
//! is `android/java/io/github/jm2/balun/Playback.java`.

#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{BufRead, BufReader};
use std::os::fd::FromRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::OnceLock;

use balun::localization::controls::PlayerLabels;
use balun::settings::SettingsStore;
use gtk::glib;
use gtk::prelude::*;
use jni_sys::{JNIEnv, jclass, jobject, jvalue};

unsafe extern "C" {
    fn gdk_android_display_get_env(display: *mut c_void) -> *mut JNIEnv;
    fn gdk_android_toplevel_get_activity(toplevel: *mut c_void) -> jobject;
}

unsafe extern "C" {
    // GLib's, exported by android/subprojects/packagefiles/glib-android-user-dirs.patch.
    fn g_set_user_dirs(first_dir_type: *const c_char, ...);
}

#[link(name = "fontconfig")]
unsafe extern "C" {
    fn FcConfigCreate() -> *mut c_void;
    fn FcConfigParseAndLoadFromMemory(
        config: *mut c_void,
        buffer: *const c_char,
        complain: c_int,
    ) -> c_int;
    fn FcConfigSetCurrent(config: *mut c_void) -> c_int;
    fn FcConfigDestroy(config: *mut c_void);
}

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

/// Run Balun. GTK's runtime looks this symbol up by name.
#[unsafe(no_mangle)]
pub extern "C" fn main(_argc: c_int, _argv: *const *const c_char) -> c_int {
    // A desktop session would name these directories in the environment, but
    // Android's threads are already running and Bionic does not lock it, so
    // each library is told directly instead. GLib first, before anything asks.
    let app_dir = app_directory();
    if let Some(app_dir) = &app_dir {
        set_glib_directories(app_dir);
    }
    copy_output_to_logcat();
    crate::logging::init();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "Balun starting");
    if app_dir.is_none() {
        tracing::error!("GTK's app directory has moved; Balun will not save settings");
    }

    // Scan the system fonts while Android still shows its splash screen. GTK
    // would do it at its first text layout, where a scan of over five seconds
    // makes Android report that Balun isn't responding.
    load_fonts(app_dir.as_deref());

    // The GTK 4 sink is linked in rather than loaded as a plugin, so it must
    // be registered before Balun looks for it.
    match start_gstreamer().map(|()| gstgtk4::plugin_register_static()) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::error!("The video sink could not be registered: {error}"),
        Err(error) => tracing::error!("GStreamer could not start: {error}"),
    }
    let status = crate::app::run();
    // Android would keep this process and reopen Balun in it without a GTK
    // thread, so end it here, with nothing left to run or save.
    // SAFETY: `_exit` takes any status and never returns.
    unsafe { libc::_exit(status.into()) }
}

static APP_DIRECTORY: OnceLock<PathBuf> = OnceLock::new();

/// The app's private directory, `<app>`. GTK's runtime unpacks the APK's assets
/// into `<app>/files` and names `<app>/files/share` as GLib's system data
/// directory. Settings live there, so take nothing else.
fn app_directory() -> Option<PathBuf> {
    let app_dir = glib::system_data_dirs()
        .first()
        .filter(|share| share.ends_with("files/share"))
        .and_then(|share| Some(share.parent()?.parent()?.to_path_buf()))?;
    Some(APP_DIRECTORY.get_or_init(|| app_dir).clone())
}

/// Where settings are kept: `<app>/.config/balun`, as `~/.config/balun` was
/// with HOME set to the app directory.
pub(crate) fn settings_store() -> Option<SettingsStore> {
    let app_dir = APP_DIRECTORY.get()?;
    Some(SettingsStore::new(app_dir.join(".config").join("balun")))
}

/// Make the app directory GLib's home and `<app>/cache` its cache, beside the
/// configuration and data directories GTK's runtime has set. GStreamer keeps
/// its registry in that cache.
fn set_glib_directories(app_dir: &Path) {
    let (Some(home), Some(cache)) = (c_path(app_dir), c_path(&app_dir.join("cache"))) else {
        return;
    };
    // SAFETY: pairs of a known key and a C string, ended by a null pointer.
    // GLib copies the values under its own lock.
    unsafe {
        g_set_user_dirs(
            c"HOME".as_ptr(),
            home.as_ptr(),
            c"XDG_CACHE_HOME".as_ptr(),
            cache.as_ptr(),
            ptr::null::<c_char>(),
        );
    }
}

/// Load fontconfig's own fallback for Android, the system font directories,
/// with its cache in `<app>/cache`: no configuration file ships, and without
/// a writable cache fontconfig scans every font at each launch.
fn load_fonts(app_dir: Option<&Path>) {
    let cache = app_dir
        .and_then(|dir| dir.join("cache").join("fontconfig").to_str().map(xml_text))
        .map(|dir| format!("<cachedir>{dir}</cachedir>"))
        .unwrap_or_default();
    let config = format!(
        "<fontconfig><dir>/system/fonts/</dir><dir>/product/fonts/</dir>{cache}</fontconfig>"
    );
    let Ok(config) = CString::new(config) else {
        return;
    };
    // SAFETY: the configuration is used only while this function holds its
    // reference; `FcConfigSetCurrent` takes one of its own, and scans the
    // fonts first.
    let loaded = unsafe {
        let fonts = FcConfigCreate();
        if fonts.is_null() {
            return;
        }
        let loaded = FcConfigParseAndLoadFromMemory(fonts, config.as_ptr(), 1) != 0
            && FcConfigSetCurrent(fonts) != 0;
        FcConfigDestroy(fonts);
        loaded
    };
    if !loaded {
        tracing::warn!("The font configuration did not load; fonts will be scanned again later");
    }
}

/// Start GStreamer with its plugins found beside Balun, where Android unpacks
/// an APK's libraries, and without the plugin scanner, which Android does not
/// let an app start.
fn start_gstreamer() -> Result<(), gstreamer::glib::Error> {
    let mut args = vec![
        c"balun".to_owned(),
        c"--gst-disable-registry-fork".to_owned(),
    ];
    if let Some(libraries) = library_directory().as_deref().and_then(c_path) {
        let mut arg = c"--gst-plugin-path=".to_owned().into_bytes();
        arg.extend_from_slice(libraries.as_bytes());
        args.extend(CString::new(arg).ok());
    }
    let mut pointers: Vec<*mut c_char> = args.iter().map(|arg| arg.as_ptr().cast_mut()).collect();
    let mut argc = c_int::try_from(pointers.len()).unwrap_or(1);
    let mut argv = pointers.as_mut_ptr();
    let mut error = ptr::null_mut();
    // SAFETY: `argv` holds `argc` C strings that outlive the call. GStreamer
    // may reorder and shorten the array; it copies the values it keeps.
    let started = unsafe { gstreamer::ffi::gst_init_check(&mut argc, &mut argv, &mut error) };
    if started == 0 {
        // SAFETY: on failure GStreamer hands over a new error.
        return Err(unsafe { gstreamer::glib::translate::from_glib_full(error) });
    }
    // GStreamer is running; this tells gstreamer-rs so.
    gstreamer::init()
}

fn c_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

fn xml_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The directory Android unpacked the APK's native libraries into.
fn library_directory() -> Option<PathBuf> {
    // SAFETY: an all-zero `Dl_info` is valid, and `dladdr` only fills it in.
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    let this_library = library_directory as *const c_void;
    // SAFETY: as above; on success `dli_fname` is the linker's own C string.
    let path = unsafe {
        if libc::dladdr(this_library, &raw mut info) == 0 || info.dli_fname.is_null() {
            return None;
        }
        CStr::from_ptr(info.dli_fname)
    };
    Some(PathBuf::from(path.to_str().ok()?).parent()?.to_path_buf())
}

/// Android discards standard output and error; copy both to its log.
fn copy_output_to_logcat() {
    let mut ends = [0; 2];
    // SAFETY: `pipe` fills in two descriptors, which only this function uses.
    let reader = unsafe {
        if libc::pipe(ends.as_mut_ptr()) != 0 {
            return;
        }
        libc::dup2(ends[1], 1);
        libc::dup2(ends[1], 2);
        libc::close(ends[1]);
        std::fs::File::from_raw_fd(ends[0])
    };
    let _ = std::thread::Builder::new()
        .name("balun-logcat".into())
        .spawn(move || {
            const ANDROID_LOG_INFO: c_int = 4;
            for line in BufReader::new(reader).split(b'\n').map_while(Result::ok) {
                let text = CString::new(line).unwrap_or_default();
                // SAFETY: both pointers are C strings that outlive the call.
                unsafe { __android_log_write(ANDROID_LOG_INFO, c"balun".as_ptr(), text.as_ptr()) };
            }
        });
}

/// Tell Android that `window` plays a channel, or has stopped: Playback.java
/// keeps the display awake and lets playback continue in the background. GTK's
/// Android backend accepts idle inhibitors but does nothing with them.
pub(crate) fn set_playing(window: &gtk::Window, labels: Option<&PlayerLabels>) {
    let Some(surface) = window.surface() else {
        return;
    };
    let text = |text: &str| CString::new(text).unwrap_or_default();
    let labels = labels.map(|labels| (text(&labels.watching_reason), text(&labels.stop_label)));
    // SAFETY: this is the GTK thread, whose JNI environment GDK returns
    // whatever the display, and a window's surface is a GdkAndroidToplevel
    // here. The names and signatures match Android's API and Playback.java.
    let called = unsafe {
        let java = Java(gdk_android_display_get_env(ptr::null_mut()));
        java.in_frame(|java| {
            // A new local reference, which the frame releases.
            let activity = gdk_android_toplevel_get_activity(surface.as_ptr().cast());
            java.set_playing(
                activity,
                labels
                    .as_ref()
                    .map(|(text, stop)| (text.as_c_str(), stop.as_c_str())),
            )
        })
    };
    if called.is_none() {
        tracing::warn!("Android did not accept the playback state");
    }
}

/// Android calls this when Playback.java loads the library. Without it, Android
/// finds the one that GTK or GStreamer exports and rejects its JNI version.
#[unsafe(no_mangle)]
pub extern "system" fn JNI_OnLoad(_vm: *mut c_void, _reserved: *mut c_void) -> jni_sys::jint {
    jni_sys::JNI_VERSION_1_6
}

/// Playback.java's `stopPlayback()`: the media controls asked to stop.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_jm2_balun_Playback_stopPlayback(
    _env: *mut JNIEnv,
    _class: jclass,
) {
    // This is Android's UI thread, so hand the stop to the GTK thread, at the
    // priority of input: while video plays, GTK redraws and never reaches idle.
    // Dropping the handle leaves the task to run.
    drop(
        glib::MainContext::default().spawn_with_priority(glib::Priority::DEFAULT, async {
            let application = gtk::gio::Application::default().and_downcast::<gtk::Application>();
            for window in application
                .iter()
                .flat_map(|application| application.windows())
            {
                let action = format!("win.{STOP_PLAYBACK}");
                let _ = gtk::prelude::WidgetExt::activate_action(&window, &action, None);
            }
        }),
    );
}

/// The window action behind Android's media controls.
pub(crate) const STOP_PLAYBACK: &str = "stop-playback";

/// The calling thread's JNI environment. A failed call clears its exception
/// and returns `None`, so the next call is always allowed.
struct Java(*mut JNIEnv);

impl Java {
    /// Run `body` in a local reference frame. Balun's GTK thread never returns
    /// to Java, so references it doesn't free would last as long as the app.
    unsafe fn in_frame(&self, body: impl FnOnce(&Self) -> Option<()>) -> Option<()> {
        unsafe {
            let java = &(**self.0).v1_2;
            if (java.PushLocalFrame)(self.0, 16) != 0 {
                return self.succeeded().and(None);
            }
            let result = body(self);
            (java.PopLocalFrame)(self.0, ptr::null_mut());
            result
        }
    }

    /// Call `Playback.setPlaying()`. `FindClass` sees only Android's own
    /// classes on this thread, so ask the activity's class loader.
    unsafe fn set_playing(&self, activity: jobject, labels: Option<(&CStr, &CStr)>) -> Option<()> {
        unsafe {
            let java = &(**self.0).v1_2;
            let string = |text: &CStr| self.checked((java.NewStringUTF)(self.0, text.as_ptr()));
            let activity = self.checked(activity)?;
            let loader = self.call(
                activity,
                c"getClassLoader",
                c"()Ljava/lang/ClassLoader;",
                &[],
            )?;
            let class = self.call(
                loader,
                c"loadClass",
                c"(Ljava/lang/String;)Ljava/lang/Class;",
                &[jvalue {
                    l: string(c"io.github.jm2.balun.Playback")?,
                }],
            )?;
            let method = (java.GetStaticMethodID)(
                self.0,
                class,
                c"setPlaying".as_ptr(),
                c"(Landroid/app/Activity;Ljava/lang/String;Ljava/lang/String;)V".as_ptr(),
            );
            self.succeeded()?;
            let (description, stop) = match labels {
                Some((description, stop)) => (string(description)?, string(stop)?),
                None => (ptr::null_mut(), ptr::null_mut()),
            };
            let arguments = [
                jvalue { l: activity },
                jvalue { l: description },
                jvalue { l: stop },
            ];
            (java.CallStaticVoidMethodA)(self.0, class, method, arguments.as_ptr());
            self.succeeded()
        }
    }

    /// Call a method that returns an object.
    unsafe fn call(
        &self,
        object: jobject,
        name: &CStr,
        signature: &CStr,
        arguments: &[jvalue],
    ) -> Option<jobject> {
        unsafe {
            let java = &(**self.0).v1_2;
            let class: jclass = (java.GetObjectClass)(self.0, object);
            let method = (java.GetMethodID)(self.0, class, name.as_ptr(), signature.as_ptr());
            self.succeeded()?;
            self.checked((java.CallObjectMethodA)(
                self.0,
                object,
                method,
                arguments.as_ptr(),
            ))
        }
    }

    unsafe fn checked(&self, value: jobject) -> Option<jobject> {
        unsafe { self.succeeded() }?;
        (!value.is_null()).then_some(value)
    }

    unsafe fn succeeded(&self) -> Option<()> {
        unsafe {
            let java = &(**self.0).v1_2;
            if (java.ExceptionCheck)(self.0) {
                (java.ExceptionDescribe)(self.0);
                (java.ExceptionClear)(self.0);
                return None;
            }
        }
        Some(())
    }
}

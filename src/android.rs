//! Android's entry point and the few platform calls Balun needs there.
//!
//! GTK's Android runtime opens `libbalun.so` and calls its `main` on the GTK
//! thread, having pointed GLib at the app's private directories. The Java half
//! is `android/java/io/github/jm2/balun/Playback.java`.

#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{BufRead, BufReader};
use std::os::fd::FromRawFd;
use std::path::PathBuf;
use std::ptr;

use balun::localization::controls::PlayerLabels;
use gtk::glib;
use gtk::prelude::*;
use jni_sys::{JNIEnv, jclass, jobject, jvalue};

unsafe extern "C" {
    fn gdk_android_display_get_env(display: *mut c_void) -> *mut JNIEnv;
    fn gdk_android_toplevel_get_activity(toplevel: *mut c_void) -> jobject;
}

#[link(name = "fontconfig")]
unsafe extern "C" {
    fn FcInit() -> c_int;
}

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

/// Run Balun. GTK's runtime looks this symbol up by name.
#[unsafe(no_mangle)]
pub extern "C" fn main(_argc: c_int, _argv: *const *const c_char) -> c_int {
    // Before Balun starts a thread of its own.
    let saves_settings = prepare_environment();
    copy_output_to_logcat();
    if !saves_settings {
        // Logging hasn't started yet.
        eprintln!("GTK's app directory has moved; Balun will not save settings");
    }
    crate::logging::init();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "Balun starting");

    // Scan the system fonts while Android still shows its splash screen. GTK
    // would do it at its first text layout, where a scan of over five seconds
    // makes Android report that Balun isn't responding.
    // SAFETY: `FcInit` takes no arguments and may run on any thread.
    unsafe { FcInit() };

    // The GTK 4 sink is linked in rather than loaded as a plugin, so it must
    // be registered before Balun looks for it.
    match gstreamer::init().map(|()| gstgtk4::plugin_register_static()) {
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

/// Give the process what a desktop session would have set. GLib, GStreamer, and
/// fontconfig read it, fontconfig to find its font cache. Returns whether HOME
/// was set, which settings need.
fn prepare_environment() -> bool {
    // GTK's runtime unpacks the APK's assets into `<app>/files` and names
    // `<app>/files/share` here. Settings live under HOME, so take nothing else.
    let app_dir = glib::system_data_dirs()
        .first()
        .filter(|share| share.ends_with("files/share"))
        .and_then(|share| Some(share.parent()?.parent()?.to_path_buf()));
    let saves_settings = app_dir.is_some();
    // SAFETY: Balun has started no thread yet. Android's runtime threads are
    // running and Bionic does not lock the environment against them, but they
    // don't read it once the app has started. GStreamer's own Android setup
    // (`gst/gstandroid.c`) writes HOME and its cache paths the same way.
    unsafe {
        if let Some(app_dir) = app_dir {
            std::env::set_var("HOME", &app_dir);
            std::env::set_var("XDG_CACHE_HOME", app_dir.join("cache"));
            std::env::set_var("GST_REGISTRY_1_0", app_dir.join("cache/gstreamer.bin"));
        }
        if let Some(libraries) = library_directory() {
            std::env::set_var("GST_PLUGIN_SYSTEM_PATH_1_0", libraries);
        }
        // Android does not let an app start GStreamer's plugin scanner.
        std::env::set_var("GST_REGISTRY_FORK", "no");
    }
    saves_settings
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

//! Hooks GStreamer's androidmedia plugin looks up with `g_module_symbol` on
//! the whole process: GStreamer's own Android SDK glue (gstreamer_android.c)
//! normally provides them. GTK opens the app library RTLD_GLOBAL and GLib
//! resolves "self" as RTLD_DEFAULT on Android, so exporting them here works.

use std::ffi::{CStr, c_void};
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};

use jni_sys::{JNIEnv, JavaVM, jobject};

static JAVA_VM: AtomicPtr<JavaVM> = AtomicPtr::new(ptr::null_mut());
static CLASS_LOADER: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

unsafe extern "C" {
    // Public GDK API (4.18); it ignores the display and returns the calling
    // thread's JNIEnv, so it works before any display is open.
    fn gdk_android_display_get_env(display: *mut c_void) -> *mut JNIEnv;
}

#[unsafe(no_mangle)]
pub extern "C" fn gst_android_get_java_vm() -> *mut JavaVM {
    JAVA_VM.load(Ordering::SeqCst)
}

#[unsafe(no_mangle)]
pub extern "C" fn gst_android_get_application_class_loader() -> jobject {
    CLASS_LOADER.load(Ordering::SeqCst).cast()
}

/// Fill both hooks from the GTK thread. Returns a description for the log.
pub fn install() -> String {
    // SAFETY: called on the GTK thread, which the runtime attached to the VM;
    // every JNI call below follows the JNI calling rules and clears pending
    // exceptions before the next call.
    unsafe {
        let env = gdk_android_display_get_env(ptr::null_mut());
        if env.is_null() {
            return "no JNIEnv on this thread".into();
        }
        let f = &**env;
        let mut vm: *mut JavaVM = ptr::null_mut();
        if (f.GetJavaVM.unwrap())(env, &mut vm) != 0 || vm.is_null() {
            return "GetJavaVM failed".into();
        }
        JAVA_VM.store(vm, Ordering::SeqCst);

        // The runtime thread was attached from native code, so FindClass only
        // sees framework classes. Ask the framework for the application's
        // loader, falling back to the system loader.
        let (loader, source) = match application_class_loader(env) {
            Some(loader) => (loader, "application"),
            None => (system_class_loader(env), "system"),
        };
        if loader.is_null() {
            return "JavaVM set; no class loader".into();
        }
        let global = (f.NewGlobalRef.unwrap())(env, loader);
        CLASS_LOADER.store(global.cast(), Ordering::SeqCst);
        format!("JavaVM {vm:p}, {source} class loader")
    }
}

unsafe fn clear(env: *mut JNIEnv) -> bool {
    let f = unsafe { &**env };
    if unsafe { (f.ExceptionCheck.unwrap())(env) } != 0 {
        unsafe { (f.ExceptionClear.unwrap())(env) };
        return true;
    }
    false
}

unsafe fn call_static_object(env: *mut JNIEnv, class: &CStr, name: &CStr, sig: &CStr) -> jobject {
    let f = unsafe { &**env };
    let cls = unsafe { (f.FindClass.unwrap())(env, class.as_ptr()) };
    if cls.is_null() || unsafe { clear(env) } {
        return ptr::null_mut();
    }
    let method = unsafe { (f.GetStaticMethodID.unwrap())(env, cls, name.as_ptr(), sig.as_ptr()) };
    if method.is_null() || unsafe { clear(env) } {
        return ptr::null_mut();
    }
    let result = unsafe { (f.CallStaticObjectMethod.unwrap())(env, cls, method) };
    if unsafe { clear(env) } { ptr::null_mut() } else { result }
}

unsafe fn application_class_loader(env: *mut JNIEnv) -> Option<jobject> {
    let f = unsafe { &**env };
    let app = unsafe {
        call_static_object(env, c"android/app/ActivityThread", c"currentApplication", c"()Landroid/app/Application;")
    };
    if app.is_null() {
        return None;
    }
    let cls = unsafe { (f.GetObjectClass.unwrap())(env, app) };
    let method = unsafe {
        (f.GetMethodID.unwrap())(env, cls, c"getClassLoader".as_ptr(), c"()Ljava/lang/ClassLoader;".as_ptr())
    };
    if method.is_null() || unsafe { clear(env) } {
        return None;
    }
    let loader = unsafe { (f.CallObjectMethod.unwrap())(env, app, method) };
    if unsafe { clear(env) } || loader.is_null() { None } else { Some(loader) }
}

unsafe fn system_class_loader(env: *mut JNIEnv) -> jobject {
    unsafe {
        call_static_object(env, c"java/lang/ClassLoader", c"getSystemClassLoader", c"()Ljava/lang/ClassLoader;")
    }
}

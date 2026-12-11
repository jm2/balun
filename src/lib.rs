//! Balun's core services, free of GTK except on Android, where the whole app
//! is this library.

// Windows network-change callbacks and Android's entry point need the crate's
// only unsafe code; see `discovery::changes::windows` and `android`. Every
// other target forbids it outright.
#![cfg_attr(not(any(windows, target_os = "android")), forbid(unsafe_code))]

#[cfg(test)]
mod adversarial;

// Android opens Balun as a library, so the desktop UI that src/main.rs compiles
// elsewhere is part of this crate there; it names the crate `balun` either way.
#[cfg(all(target_os = "android", feature = "desktop"))]
extern crate self as balun;
#[cfg(all(target_os = "android", feature = "desktop"))]
mod android;
#[cfg(all(target_os = "android", feature = "desktop"))]
mod app;
#[cfg(all(target_os = "android", feature = "desktop"))]
mod ui;

pub mod controller;
pub mod discovery;
pub mod domain;
pub mod hdhr;
pub mod localization;
pub mod logging;
#[cfg(feature = "playback")]
pub mod playback;
pub mod settings;

// rust-i18n's t! expansion looks up these generated helpers at the crate root.
use localization::catalog::{_rust_i18n_t, _rust_i18n_try_translate};

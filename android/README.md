# Balun for Android

The same GTK app as on the desktop, packaged with GTK, libadwaita, GStreamer, and FFmpeg. There is
no Gradle project and no separate crate: `build.sh` cross-compiles the native libraries with Meson,
builds Balun against them with Cargo, and packs the APK with the SDK's own tools.

## Build

On x86_64 Linux, with `ANDROID_HOME` pointing at an SDK that has `platforms;android-36`,
`build-tools;37.0.0`, and `ndk;30.0.16248370`:

```bash
rustup target add aarch64-linux-android x86_64-linux-android
android/build.sh           # or name one ABI to build: arm64-v8a or x86_64
adb install dist/balun-android-debug.apk
```

It also needs Java 17 or later, Meson 1.12 ([`requirements.txt`](requirements.txt)), binutils, and
the packages that [`android.yml`](../.github/workflows/android.yml) installs. The native libraries
are built once per ABI under `target/android` and reused until their inputs change. The APK holds
both ABIs' libraries, and Android installs only the device's, and under `assets/licenses` the
licence of each library and Rust crate inside. `build.sh` then checks the APK's
contents, imports, and permissions against the
[release component policy](../docs/release-component-policy.md).

## Layout

| Path | Contents |
| --- | --- |
| `meson.build`, `android.cross` | Which libraries and GStreamer elements are built, and how |
| `subprojects/*.wrap` | Their sources, pinned by SHA-256 or commit |
| `subprojects/packagefiles/` | Patches for GLib and GTK, each with its reason, and build files for the icons and expat |
| `java/`, `res/`, `AndroidManifest.xml` | The playback service, icons, and permissions |
| [`../src/android.rs`](../src/android.rs) | The entry point and the calls into Java |

GTK's own Java comes from its source tree. To update a library, change its wrap's version, URL, and
hash; drop a patch once its fix is in the release. Dependabot does not read these files. The daily
Bundled libraries check reports new releases of GStreamer, FFmpeg, GLib, GTK, Pango, HarfBuzz, and
FreeType; check the others for security releases before each Balun release.

## Releases

CI builds the APK with a throwaway key. The release and the weekly package canary rebuild it
without the cache (`package.yml`); the canary keeps the throwaway key. `release.yml`'s
`android-sign` job signs it with the key in the `android-release` environment, which only the
`main` branch and `v*` tags can use: `ANDROID_KEYSTORE` (a base64 PKCS #12 keystore holding one
key) and `ANDROID_KEYSTORE_PASSWORD`. The job checks the certificate's SHA-256, since Android
installs an update only if the same key signed it. Keep a copy of the keystore somewhere safe.

## Known gaps

Tested on Android 16 and 17 only.

- Android gives an app no network-change notifications from the kernel, so Balun reads the network
  addresses once a second instead (not yet tried on a device). A tuner address found through one
  that is gone expires, but a change undone within that second goes unseen, and so does a new
  default network that leaves every address in place, such as mobile data taking over from Wi-Fi
  without internet access. Subnet search needs those, so it stays unavailable.
- FFmpeg decodes all audio and video in software. Android's own decoders lack MPEG-2 and AC-3, and
  through GStreamer they stall on AAC and can comb 1080i H.264.
- GTK's and libadwaita's own text stays in English, and Balun follows the system language, not
  Android's per-app setting.
- Back from the first page ends Balun, stopping playback.
- On a laptop, fullscreen from a floating window does not fill the screen.

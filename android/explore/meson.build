# Android exploration targets built with Pixiewood (see docs/android-gtk-exploration.md).
project('balun-android-explore', 'c', version: '0.0.1', meson_version: '>= 1.9')

gtk_dep = dependency('gtk4')

executable('hello-c', 'hello-c/main.c',
  dependencies: gtk_dep,
  android_exe_type: 'application',
  install: true,
)

# Rust (gtk4-rs) cdylibs built by cargo. GTK's Android runtime loads
# lib<target-name>.so and calls its exported `main`.
cargo_cdylib = files('scripts/cargo-cdylib.sh')
arch = host_machine.cpu_family()

custom_target('hello-rs',
  output: 'libhello-rs.so',
  command: [cargo_cdylib, arch, meson.current_source_dir() / 'hello-rs', 'hello_rs', '@OUTPUT@'],
  build_always_stale: true,
  install: true,
  install_dir: get_option('libdir'),
  install_tag: 'runtime',
)

gst_root = get_option('gst_root')
if gst_root != ''
  # play-rs links GStreamer from the uninstalled build next to gst_root.
  custom_target('play-rs', output: 'libplay-rs.so',
    command: [cargo_cdylib, arch, meson.current_source_dir() / 'play-rs', 'play_rs', '@OUTPUT@'],
    build_always_stale: true, install: true, install_dir: get_option('libdir'), install_tag: 'runtime')
  # Android packs only lib/<abi>/*.so, with no subdirectories, so GStreamer's
  # libraries and its plugins all land flat next to the app library.
  meson.add_install_script('scripts/install-gstreamer.sh', gst_root, get_option('libdir'),
    install_tag: 'runtime')
endif

if get_option('balun')
  assert(gst_root != '', 'balun needs gst_root')
  # Pull libadwaita in through Pixiewood's wrap and build it before cargo links.
  adw_dep = dependency('libadwaita-1')
  adw_lib = subproject('libadwaita').get_variable('libadwaita')
  custom_target('balun', output: 'libbalun.so',
    command: [cargo_cdylib, arch, meson.current_source_dir() / 'balun-android', 'balun_android', '@OUTPUT@'],
    depends: adw_lib, build_always_stale: true, install: true,
    install_dir: get_option('libdir'), install_tag: 'runtime')
endif

# Chromium build (the Linux release build)

The launcher from `tauri2/`, built with Tauri 3 (alpha) and its CEF runtime,
so that on Linux it runs on Chromium instead of WebKitGTK. Windows keeps the
Tauri 2 build: WebView2 is Chromium already.

It started as a prototype for comparing the two on Linux; since 0.1.0-alpha.5
it is the build the project publishes for Linux, as the deb `dla-launcher`
(product name "DLA Launcher", like the WebKitGTK deb it replaces in place). The
WebKitGTK build of `tauri2/` stays buildable as a fallback.

## What is in this folder

Only what has to differ. The app crate builds `tauri2/src-tauri`'s code and
build script with its `chromium` feature, which:

- selects the CEF runtime (`tauri2/src-tauri/src/chromium.rs`);
- removes the work source of Chromium's GLib message pump from the main loop at
  startup: CEF's external pump never runs that pump, so the source asks GLib
  for a zero poll timeout on every pass and the main thread would spin a core
  at 100% (`remove_idle_glib_work_source` in `chromium.rs`);
- leaves out the WebKitGTK and GTK 3 code: the render recovery (the page
  installs its render watchdog only on WebKitGTK), the media scheme
  registration and the GTK window reveal; SIGINT and SIGTERM end both builds
  cleanly;
- plays video and subtitles from `http://<scheme>.localhost` URLs, as on
  Windows, because Chromium gives each scheme an http origin and does not load
  `file:` URLs into those pages;
- claims the Chromium profile before CEF starts (`Profile` in `chromium.rs`).
  Chromium opens a profile in one process at a time, and the single-instance
  plugin registers only after the runtime has started CEF, so a second start
  used to reach CEF first, which refused it, and the process ended
  (`WebviewRuntimeNotInstalled`, exit code 101) without showing the open
  window. Now a start takes a lock beside the profile; when the lock is taken,
  it hands its arguments to the open launcher through the plugin's D-Bus call
  and ends with code 0. The plugin's name and the lock carry a key of the data
  and profile folders, so a launcher with its own folders never reaches
  another one. A closing launcher gives up its name, and a start then waits
  for it to end and opens its own.

`src-tauri/src/main.rs` also sets GLib's program name to the program's name
(`dla-launcher`) before GTK starts. GTK 4 takes each window's X11 class from
it and, unlike GTK 3, never sets it from the command line; without it the
class was empty, and GNOME showed the launcher under a second, generic dock
icon instead of the desktop entry's. The entry's `StartupWMClass` is the
program's name too.

The CEF runtime itself is built from a vendored copy with the launcher's
patches (`patches/tauri-runtime-cef-*.patch`, applied into the gitignored
`vendor/` by `scripts/prepare-runtime-cef.sh`, which `Cargo.toml` points at
with `[patch.crates-io]`): the released runtime's resource handler cannot skip
to a requested byte range, so every `Range` request past byte 0 failed and
audio could not seek; and its X11 host only follows the window through GDK's
layout, which on mutter once kept a maximized window's old size after it went
fullscreen, leaving a band at the bottom where the page showed through the
video (the second patch sizes the host from the X server when GDK disagrees
for longer than half a second, and logs it). Both are proposed upstream.
The third patch keeps the keyboard in the page: whenever the window manager
focuses the window, GTK 4 puts the X11 input focus on its own focus proxy and
drops the keys, so in some runs no key reached the page while clicks did. While
the window counts as focused and GTK holds the X focus, the patch hands it to
the browser (tauri-apps/tauri#16251, open upstream). The fourth patch sends the
X server's time with the runtime's activation request; without a time, mutter
did not switch to the launcher's workspace when a second start brought the
launcher forward from another workspace.

The UI is `tauri2/ui` built with `DLA_WEBVIEW=chromium` into `ui-dist/`. Video
plays in the page's own `<video>` element on the CEF the project builds itself
with the H.264/AAC decoders (`cef-build/`); the build tells the page so at
startup (`read_video_backend`).

The CEF runtime uses GTK 4, which cannot share a process with GTK 3, so the
dialog plugin uses the desktop portal (`xdg-portal`) for folder pickers instead
of its GTK 3 dialogs.

`crates/dla-android-package-tauri` builds the plugin of the same name from
`tauri2/` against Tauri 3. Every other crate is used as it is. Both builds
have the same identifier, so they open the same library; run only one at a
time. They do not stop each other: the Chromium build's single-instance name
carries its profile key, and the WebKitGTK build's does not.

## Build and run on Linux

Install the prerequisites from [Building](../docs/BUILDING.md#linux-chromium-build)
(GTK 4.14 or newer: Ubuntu 24.04, Debian 13, Fedora 40 or later), the frontend
dependencies and the sidecars, then from the repository root:

```bash
bash tauri3/scripts/prepare-runtime-cef.sh
export CEF_PATH="$PWD/tauri3/.cef"
mkdir -p "$CEF_PATH"
curl -fLO https://downloads.dlsitearchive.com/cef/cef_binary_154.0.34+g14c5a08+chromium-154.0.8037.98_linux64_minimal.tar.bz2
echo "2ec13d795c37a6942512549139cc75879c62c509  cef_binary_154.0.34+g14c5a08+chromium-154.0.8037.98_linux64_minimal.tar.bz2" | sha1sum -c
bash tauri3/cef-build/install-cef.sh cef_binary_154.0.34+g14c5a08+chromium-154.0.8037.98_linux64_minimal.tar.bz2
cd tauri3
DLA_WEBVIEW=chromium pnpm --dir ../tauri2/ui exec vite build --mode production --outDir ../../tauri3/ui-dist --emptyOutDir
cargo build --features tauri/custom-protocol
./target/debug/dla-launcher
```

The first step vendors the patched CEF runtime (above); without it cargo
stops at the missing `vendor/tauri-runtime-cef` path. The next ones install
the project's CEF distribution (`cef-build/`, 170 MB) where the `cef` crate
looks; without `CEF_PATH` the crate downloads Spotify's build of the same
version (about 1 GB), which has no H.264 or AAC decoder, so most videos would
not play. Both go into `tauri3/.cef`, which is gitignored. Each build puts the
CEF from `CEF_PATH` beside the program (`tauri2/src-tauri/cef_runtime.rs`).
In an unprivileged container Chromium's sandbox cannot start; set
`DLA_CHROMIUM_DISABLE_SANDBOX=1` there. Packaged builds keep it.

## Packaging

```bash
bash tauri3/scripts/install-tauri-cli.sh
cd tauri3
cargo tauri build --ci --bundles deb
```

The Tauri 3 CLI (3.0.0-alpha.5, its bundler `tauri-bundler` 3.0.0-alpha.4)
builds the deb. The script installs it from source with two bundler patches
(`patches/`): the released bundler copies `libEGL.so` and `libGLESv2.so`,
which CEF 154 no longer ships on Linux, and stops when they are missing; and
it installs the deb into a folder named after the product, whose space stops
Chromium's setuid sandbox (below). The prebuilt `@tauri-apps/cli@3.0.0-alpha.5`
from npm fails the same way.

- It copies the CEF distribution next to the executable and strips every
  shared library: `libcef.so` is 535 MB with symbols and 272 MB without.
  Only Chromium's `en-US` language packs ship. SwiftShader and ANGLE (software
  GL for machines without a usable GPU driver), the Vulkan loader and
  `chrome-sandbox` (installed setuid root in the deb) ship too.
- The program is `dla-launcher`, as in every build (it was
  `dla-launcher-chromium` up to 0.1.0-alpha.7). In the deb it moves to
  `/usr/share/dla-launcher/` with the CEF files, and `/usr/bin/dla-launcher` is
  a symlink to it. The released bundler names that folder after the product,
  but where user namespaces are restricted (Ubuntu 24.04 and newer) Chromium
  starts the setuid `chrome-sandbox` through a command it splits on spaces,
  and the launcher stops at start; so the patch names it after the executable.
  The licence files stay in `/usr/lib/DLA Launcher/licenses`, from where
  nothing runs; About shows the same texts. An update from 0.1.0-alpha.7
  removes the old program and folder, and the first start of the new version
  deletes the link handler entry the old program wrote in
  `~/.local/share/applications`. `bundle.category` `Game` fills the desktop
  entry's `Categories`. The
  sidecars (`dla-cloudflared`, `dla-7zip`, `dla-gamescope`,
  `dla-gamescopereaper`, `dla-gamebar`, `dla-miniplayer`) stay in
  `/usr/bin`, so the launcher falls back to looking them up on `PATH` when they
  are not beside it.
- The sidecars are not committed. Before a package build, run
  `tauri2/scripts/fetch-cloudflared.sh`, `fetch-7zip.sh` and
  `build-gamescope.sh`; the last builds the launcher's gamescope in a capped
  Ubuntu 24.04 container in a few minutes and needs Docker.
  `build-gamebar.sh` builds the hover bar with the cargo on `PATH`; it links
  only libc, libm and libgcc_s and adds no package dependency.
  `build-miniplayer.sh` builds the mini player the same way; it also links
  libxcb, libxkbcommon and libxkbcommon-x11, and draws through Vulkan or EGL
  (`libegl-mesa0 | mesa-vulkan-drivers` is recommended).
  The effect files of the Picture looks are no sidecar: they are compiled
  into the launcher from `tauri2/crates/dla-launch/effects/`.
- The bundler computes no library dependencies for a CEF app, so the deb's
  `Depends` are declared in `src-tauri/tauri.conf.json`: Chromium's host
  libraries (from `ldd libcef.so`, the same set Chromium's own deb declares)
  and GTK 4. The bundled gamescope adds what it loads or starts and does not
  carry itself (from `ldd dla-gamescope`, plus `xwayland`, `xkb-data` and
  `libegl1`). The system's `gamescope` is no longer recommended.
- The CLI appends `libgtk-3-0` to the depends of every Linux deb; harmless here.
- The deb carries the polkit policy for the launcher's one-click update
  (`tauri2/src-tauri/linux/launcher-update.policy`, installed as
  `/usr/share/polkit-1/actions/org.dlaproject.launcher.install-update.policy`
  through `bundle.linux.deb.files`) and recommends `pkexec`, so the system's
  password box names DLA Launcher and the update. `main.rs` tells apart the
  privileged step `pkexec` starts (`--install-launcher-update`) before CEF's
  helper processes, which is why it writes out what the `cef_entry_point`
  attribute does instead of using it. The policy names `/usr/bin/dla-launcher`,
  the symlink the update hands `pkexec`; polkit matches that path as given,
  without resolving it.
- An AppImage builds too (`--bundles appimage`, through quick-sharun as pinned
  by the bundler) but is not part of the release. Without a terminal set
  `STRACE_MODE=0`, and set
  `ANYLINUX_LIB_SOURCE=https://raw.githubusercontent.com/pkgforge-dev/Anylinux-sharun/refs/heads/main/lib/anylinux.c`
  until the pinned fork follows upstream's move of that file.

## Known differences

- Tauri 3 and the CEF runtime are alphas; versions are pinned exactly.
- It needs GTK 4.14 or newer: Ubuntu 24.04, Debian 13, Fedora 40 or later.
- Chromium ships inside the app, so packages are hundreds of MB larger.
- Only Chromium's `en-US` language pack is bundled, for Chromium's own text.
- Chromium's Safe Browsing, component updater and spell checker are off: the
  page only loads the launcher's own files, and every remote request goes
  through Rust. Playback may start without a click (autoplay allowed). The
  launcher's processes open no socket off loopback, idle and while playing
  audio and reading a PDF.
- A development build uses its own Chromium profile, `cef-dev` beside the
  release build's `cef` under `~/.cache/org.dlaproject.launcher/`: a release
  run writes `devtools.remote_debugging.allowed = false` into the profile it
  opens, which would otherwise close the development build's DevTools port
  (`DLA_CHROMIUM_DEVTOOLS_PORT`).
- Audio streams from the media protocol (`audioDelivery: "stream"`, no blob
  per track) and the reader reads a PDF by byte ranges, as on Windows: CEF
  slices a range request by skipping through the scheme handler's body, which
  the vendored runtime's patch implements. WebKitGTK keeps the blob.
- The HTML Fullscreen API takes the window fullscreen and gives it back when
  the page leaves, as on WebKitGTK and WebView2: `tauri-runtime-cef`
  3.0.0-alpha.7 mirrors the page's fullscreen state to the window. Chromium
  draws its own exit button and message over an element's full screen, so the
  players and the readers take the window full screen instead.
- CEF's standard builds leave out the H.264 and AAC decoders; the project's
  own build (`cef-build/`) has them, so video plays in the page and the deb
  needs no GStreamer. It also decodes H.265 in software.

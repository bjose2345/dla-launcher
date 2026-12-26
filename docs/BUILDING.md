# Building DLA Launcher

Build on the operating system you intend to package. Windows MSI and NSIS
installers should be produced on Windows; Linux bundles should be produced on a
compatible Linux distribution. Cross-compilation is not a substitute for a
native runtime check.

## Pinned tools

| Tool | Version |
| --- | --- |
| Rust | 1.100.1 (from `rust-toolchain.toml`) |
| Node.js | 24 LTS |
| pnpm | 12.29.0 (from `package.json`) |
| Tauri CLI (WebKitGTK and Windows builds) | 2.13.1 |
| Tauri 3 CLI (Chromium build) | 3.0.0-alpha.5, built from source by `tauri3/scripts/install-tauri-cli.sh` |
| CEF (Chromium build) | 154.0.34, the project's own build (`tauri3/cef-build/`) |
| Android compile/target SDK | 36 |
| Android NDK | 29.0.14206865 |
| Android Java | 17 |

Enable pnpm through Corepack and install the pinned frontend dependencies:

```bash
corepack enable
pnpm install --frozen-lockfile
cargo install tauri-cli --version 2.13.1 --locked
```

## Bundled sidecars

The desktop packages bundle two pinned sidecars: `cloudflared`, which carries
the launcher's downloads from the DLA archive through a private route, and the
official 7-Zip console tool for RAR and 7z preparation. Both are installed as
`dla-cloudflared` and `dla-7zip`: on Windows in the `tools` folder of the
install folder, with 7-Zip's `7z.dll` beside it; on Linux in `/usr/bin`. The
launcher looks in `tools`, then beside itself, then on `PATH`. The build
compiles their license texts into the launcher for the License buttons in
About: a release build stops when one is missing, a development build only
leaves that button out. Fetch them once before any desktop build; each download
is verified against the SHA-256 pinned in the script:

```bash
sh tauri2/scripts/fetch-cloudflared.sh
sh tauri2/scripts/fetch-7zip.sh
```

The scripts run on Linux and place the Linux and Windows binaries in
`tauri2/src-tauri/binaries/`, which stays out of Git. A Windows build machine
takes a copy of that folder; `tauri2/scripts/build-windows.ps1` checks the
checksums again before building.

The Linux packages also bundle the launcher's own build of
[gamescope](https://github.com/ValveSoftware/gamescope) (BSD-2-Clause) as
`dla-gamescope` and `dla-gamescopereaper`, the hover bar `dla-gamebar`
(from `tauri2/crates/dla-gamebar`), and the mini player `dla-miniplayer`
(from `tauri2/sidecars/dla-miniplayer`), the small bar shown while the
launcher is minimized and plays audio. Both Linux builds name them as sidecars,
so build them once before a Linux build, `cargo test` or `cargo clippy`:

```bash
sh tauri2/scripts/build-gamescope.sh
sh tauri2/scripts/build-gamebar.sh
sudo apt install libfontconfig-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev
sh tauri2/scripts/build-miniplayer.sh
```

`build-gamescope.sh` needs Docker: it builds the pinned upstream commit with
the patches in `tauri2/patches/gamescope/` in an Ubuntu 24.04 container capped
at 6 GB and 4 CPUs (a few minutes), and writes gamescope's license and the
notices of what it links statically to `tauri2/src-tauri/binaries/gamescope/`.
`build-gamebar.sh` uses the cargo on `PATH` and refuses a result that needs
more than libc, libm and libgcc_s or a glibc newer than Ubuntu 24.04's.
`build-miniplayer.sh` does the same and also allows libxcb, libxkbcommon and
libxkbcommon-x11, whose headers it needs. The build also needs the headers of
fontconfig and FreeType (`libfontconfig-dev` brings both), which the program
does not link. The mini player is a Cargo workspace of its own with its own
`Cargo.lock`, because it draws with GPUI; the launcher's builds, tests and
clippy do not compile it. Windows packages do not have it, and the launcher
there does not offer it.

Install from DLA also needs the launcher's access token for the downloads
route, which the project owner issues. Put it in
`state/tunnel/launcher-token.json` (ignored by Git) or point
`DLA_LAUNCHER_ACCESS_TOKEN_FILE` at it before building. Without it the build
succeeds and Install from DLA reports that DLA is unreachable; everything else
works. The token only keeps unsolicited traffic off the route: access to the
archive is decided by the subscriber's own account.
Translations from the archive use a second route with its own token and CA
certificate: `state/tunnel/overlays-token.json` and `state/overlays/ca.crt`,
or `DLA_LAUNCHER_OVERLAYS_ACCESS_TOKEN_FILE` and `DLA_LAUNCHER_OVERLAYS_CA_FILE`.
Without them the build succeeds and only those translations are unavailable.

The launcher updates itself from the archive's releases folder for the members
who can read it, and checks each installer against a public key built into it:
`tauri2/certs/update-key.pub`, or the file `DLA_LAUNCHER_UPDATE_KEY_FILE` names
(the base64 text `cargo tauri signer generate` writes). Without a key the build
succeeds, says so in a build warning, and has its updates off. Only the NSIS
installation on Windows and the Chromium deb on Linux update themselves; the
MSI, the WebKitGTK build, an AppImage and a development build do not.

## Linux WebKitGTK build (Debian or Ubuntu)

The Tauri 2 build on the system WebKitGTK, in `tauri2/`. Since 0.1.0-alpha.5
the Linux release is the Chromium build (next section), which carries its own
browser engine and plays video in the page; the WebKitGTK build is no longer
published and stays buildable as the fallback and for the Wine and Linux
verification gates.

Install Tauri's native requirements:

```bash
sudo apt update
sudo apt install \
  libwebkit2gtk-4.1-dev \
  build-essential \
  curl \
  wget \
  file \
  libxdo-dev \
  libssl-dev \
  libayatana-appindicator3-dev \
  librsvg2-dev \
  pkg-config \
  gstreamer1.0-gl \
  gstreamer1.0-libav \
  gstreamer1.0-plugins-bad \
  gstreamer1.0-plugins-base \
  gstreamer1.0-plugins-good \
  gstreamer1.0-plugins-ugly \
  gstreamer1.0-tools
```

Then run or package the application:

```bash
cd tauri2
cargo tauri dev
cargo tauri build --ci
```

This build's bundles are built against the Debian 12 / Ubuntu 22.04 x86_64
compatibility baseline. The platform-specific Tauri configuration produces DEB
and RPM packages. Wayland and X11 are the tested display systems. RPM artifacts
target other modern distributions on a best-effort basis until a native runtime
gate is recorded for that distribution. Headless and direct-framebuffer
environments are not supported.

Do not set `GDK_BACKEND` in a package or desktop entry. GTK selects the native
session backend, and WebKitGTK GPU compositing must remain enabled by default.
Backend overrides and `WEBKIT_DISABLE_COMPOSITING_MODE=1` are troubleshooting
measures, not supported release defaults.

The DEB package recommends the GStreamer plugin families used by the built-in
audio and video players. RPM users must install the equivalent packages
supplied by their distribution. RAR extraction uses the bundled 7-Zip.

AppImage is deliberately excluded from the default Linux targets. With Tauri
2.11.5, enabling `bundleMediaFramework` copies build-host GLib, Wayland, and
GStreamer libraries into the artifact. On a newer Mesa/GLib host this currently
causes an EGL failure and a blank WebKit window, matching
[tauri-apps/tauri#15665](https://github.com/tauri-apps/tauri/issues/15665).
Replacing those libraries with host files makes one machine work but is not a
portable package, so do not publish a manually post-processed AppImage.

AppImage can return to the release targets after Tauri exposes a supported
library-exclusion fix and one artifact passes startup plus representative audio
and video playback on both the oldest supported baseline and a current
Wayland/Mesa system. If media libraries are bundled again, retain the copyright
and license information for every component; `plugins-ugly` and `libav` require
an explicit redistribution review.

Wine is optional and is required only to launch reviewed Windows executables
on Linux. A functioning 32-bit Wine environment is required for 32-bit titles:
when the system's `wine` is used and a `wine32` command exists, the launcher
starts 32-bit games with `wine32`, which on Ubuntu keeps its own prefix
(`~/.wine32`). Setting `DLA_WINE_BINARY` turns that choice off.

Some RPG Maker XP, VX and VX Ace games need their engine's runtime package
(RTP). It is not part of the build. When a game names a runtime the Wine
prefix lacks, the launcher says so beside Play and, on the player's click,
downloads it from its maker's site (`cdn.tkool.jp`), accepts it only with the
expected size and SHA-256, and runs its setup in that prefix.

On Linux, the **Display** tab in a game's Edit details sets a resolution and
refresh rate for older games that open in a small window by running them
through gamescope, which needs a Vulkan-capable GPU. The launcher
uses the gamescope its package bundles (see Bundled sidecars), else a
`gamescope` on the `PATH`, and shows the tab only when a short headless start
of that gamescope succeeds. `DLA_GAMESCOPE_BINARY` names another gamescope and
turns the bundled one off. Only the bundled build draws the Picture looks
(old TV screen, scanlines, rounded pixel art, drawn art with clearer lines;
their effect files are compiled into the launcher from
`tauri2/crates/dla-launch/effects/`) and the hover bar, which takes the place
of the desktop's title bar on the enlarged window. The package recommends
libdecor-0-plugin-1-cairo, and `mangoapp` for the performance overlay when the
hover bar is off.

On Windows the same tab uses [Magpie](https://github.com/Blinue/Magpie)
(GPL-3.0). It is not part of the build: the launcher downloads the pinned
release from Magpie's GitHub releases the first time a game needs it, checks
its SHA-256 and runs it unmodified as a separate program.

## Linux Chromium build

`tauri3/` builds the same launcher with Tauri 3 (alpha) and its CEF runtime,
so it runs on Chromium instead of WebKitGTK; see [its README](../tauri3/README.md)
for what differs. This is the Linux release build: the releases carry its DEB
(package `dla-launcher`, replacing an installed WebKitGTK package in place) and
nothing else for Linux. It needs GTK 4.14 or newer: Ubuntu 24.04, Debian 13,
Fedora 40 or later. On Debian or Ubuntu:

```bash
sudo apt update
sudo apt install \
  build-essential \
  cmake \
  ninja-build \
  curl \
  file \
  pkg-config \
  libssl-dev \
  libgtk-4-dev \
  libasound2-dev \
  libatk-bridge2.0-dev \
  libcups2-dev \
  libdrm-dev \
  libgbm-dev \
  libnss3-dev \
  libudev-dev \
  libxcomposite-dev \
  libxdamage-dev \
  libxkbcommon-dev \
  libxrandr-dev \
  libxshmfence-dev
```

Three things are prepared once, from the repository root, after the frontend
dependencies and the sidecars:

```bash
bash tauri3/scripts/install-tauri-cli.sh
bash tauri3/scripts/prepare-runtime-cef.sh
export CEF_PATH="$PWD/tauri3/.cef"
mkdir -p "$CEF_PATH"
curl -fLO https://downloads.dlsitearchive.com/cef/cef_binary_154.0.34+g14c5a08+chromium-154.0.8037.98_linux64_minimal.tar.bz2
echo "2ec13d795c37a6942512549139cc75879c62c509  cef_binary_154.0.34+g14c5a08+chromium-154.0.8037.98_linux64_minimal.tar.bz2" | sha1sum -c
bash tauri3/cef-build/install-cef.sh cef_binary_154.0.34+g14c5a08+chromium-154.0.8037.98_linux64_minimal.tar.bz2
```

The first builds the Tauri 3 CLI from its crate source with the launcher's
bundler patch (the released bundler stops on two files CEF 154 no longer
ships) into `~/.cargo/bin`. The second vendors `tauri-runtime-cef` with the
launcher's patches into `tauri3/vendor/`, where `tauri3/Cargo.toml` points.
The last ones install the project's own CEF distribution, built with the
H.264 and AAC decoders (`tauri3/cef-build/README.md`), where the `cef` crate
looks; without `CEF_PATH` the crate downloads Spotify's build of the same
version (about 1 GB), which cannot decode most of a library's videos. Keep
`CEF_PATH` exported for every build.

Then run or package the application:

```bash
cd tauri3
cargo tauri dev
cargo tauri build --ci --bundles deb
```

The deb installs the launcher with its CEF files under
`/usr/share/dla-launcher/` (a folder without a space, so Chromium's
setuid sandbox can start) and a `/usr/bin/dla-launcher` symlink,
declares Chromium's host libraries and GTK 4 as dependencies, and needs no
GStreamer: video decodes inside Chromium. It also installs a polkit policy
(`/usr/share/polkit-1/actions/org.dlaproject.launcher.install-update.policy`)
and recommends `pkexec`, so an update installs in one click after the
system's password box. The package is a few hundred MB
because Chromium ships inside it. An AppImage can be built with
`--bundles appimage` and an RPM with `--bundles rpm`, but neither is part of
the release; the RPM still uses `/usr/share/DLA Launcher/`.

## Windows 11

Install:

1. Git for Windows.
2. Microsoft Visual Studio 2022 Build Tools with **Desktop development with
   C++**.
3. Microsoft Edge WebView2 Runtime if it is not already present.
4. Rustup with the `x86_64-pc-windows-msvc` host.
5. Node.js 24 LTS and Corepack.

Copy `tauri2\src-tauri\binaries` from a Linux checkout where the fetch scripts
ran (see Bundled sidecars). Then, in PowerShell:

```powershell
rustup toolchain install 1.100.1-x86_64-pc-windows-msvc `
  --profile minimal `
  --component rustfmt `
  --component clippy
rustup override set 1.100.1-x86_64-pc-windows-msvc
corepack enable
pnpm install --frozen-lockfile
cargo install tauri-cli --version 2.13.1 --locked
Set-Location tauri2
cargo tauri build --ci
```

`tauri2\scripts\build-windows.ps1` performs the same steps with pinned tools
installed under `tauri2\.windows-tools`, verifies the sidecar checksums, and
produces the NSIS installer.

The packages are written below `tauri2/target/release/bundle`. The default
machine-wide installation is `C:\Program Files\DLA Launcher`, holding
`dla-launcher.exe`, `uninstall.exe` and `tools\` (`dla-7zip.exe`, `7z.dll`,
`dla-cloudflared.exe`). Up to 0.1.0-alpha.7 the program was
`dla-launcher-tauri.exe` with the helpers and a `licenses\` folder beside it;
the NSIS installer's hook (`tauri2/src-tauri/windows/installer-hooks.nsh`)
closes and removes those when it updates such an install. If MSI creation
fails while running WiX `light.exe`, confirm that Windows' optional VBSCRIPT
feature is enabled.

## Android

Install Android Studio or equivalent command-line SDK tooling with JDK 17,
platform 36, build tools 36.0.0 and 35.0.0, NDK 29.0.14206865, and platform
tools. Set `JAVA_HOME`, `ANDROID_HOME`, and `NDK_HOME`, then add the Rust targets:

```bash
rustup target add \
  aarch64-linux-android \
  armv7-linux-androideabi \
  i686-linux-android \
  x86_64-linux-android
```

The checked-in Android project contains the launcher-owned Kotlin integration.
Tauri generates its machine-specific Gradle glue as part of the first Android
build. From a clean clone, build a debug APK before invoking Gradle directly:

```bash
cd tauri2
cargo tauri android build --debug --apk --target x86_64 aarch64 --ci
```

After that build succeeds, run Kotlin unit tests and compile the two synthetic
test applications:

```bash
cd tauri2/src-tauri/gen/android
./gradlew testDebugUnitTest
./gradlew -p ../../../tests/android-apk-fixture assembleDebug
./gradlew -p ../../../tests/android-launch-fixture assembleDebug
```

### Signed Android releases

Copy `tauri2/src-tauri/gen/android/keystore.properties.example` to
`keystore.properties` and point it at an owner-managed keystore outside Git.
Never use a disposable development key for production.

With `apkanalyzer`, `bundletool`, `jarsigner`, `keytool`, `zipalign`, and
`apksigner` available:

```bash
cd tauri2
bash scripts/build-android-release.sh
```

The script validates signatures, package identity, SDK levels, ABI contents,
alignment, size budgets, mappings, and checksums. A release still needs a clean
emulator or trusted-device install, launch, and same-key upgrade check.

## Archive tool override

DLA Launcher prefers the bundled `dla-7zip`, then `7z`, `7zz`, or `7z.exe` on
`PATH`. Set an explicit executable to use another copy:

```bash
export DLA_ARCHIVE_TOOL=/absolute/path/to/7zz
```

PowerShell:

```powershell
[Environment]::SetEnvironmentVariable(
  "DLA_ARCHIVE_TOOL",
  "C:\Program Files\7-Zip\7z.exe",
  "User"
)
```

ZIP support is built in. The external tool is used only for supported RAR
inspection and extraction and is never used to execute archive contents.

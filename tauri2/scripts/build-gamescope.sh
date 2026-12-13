#!/bin/sh
# Builds the gamescope the Linux packages bundle for enlarging small game
# windows (ADR 0057, ADR 0085): the pinned upstream commit with the patches in
# tauri2/patches/gamescope, and its helper gamescopereaper. Sidecars are named
# dla-gamescope and dla-gamescopereaper because Linux packages install
# sidecars in /usr/bin, beside any gamescope the system already has.
#
# Patches 0003 and 0004 are what the launcher's Picture looks need (ADR 0086):
# effect files read from a folder of the launcher's, a strength passed in, and
# an effect that draws the enlarged picture itself. The effect files are
# compiled into the launcher from tauri2/crates/dla-launch/effects; the notices
# of the two that are ports go into the third-party file written here.
#
# Patch 0005 is what the hover bar needs (ADR 0087): an overlay window that
# takes the pointer over the regions it names (also after a quick move off the
# top edge over them), moves the window from its empty parts, asks the nested
# window to minimize, change full screen or close, pins itself on Super+K
# (also under GNOME, which keeps the Super press from windows) and reads the
# output size, scale and shown frames from the root window. Patch 0006 makes
# Super+S save a PNG, as this build has no AVIF writer and upstream aborts
# there. The bar itself is built by build-gamebar.sh.
#
# Patch 0007 presents the nested window with mailbox where the desktop offers
# it: with FIFO, Mesa waits on wp_fifo_v1 barriers that mutter 50 clears only
# when it repaints for another reason, and gamescope stops until the pointer
# moves.
#
# The build runs in an Ubuntu 24.04 container, the oldest system the packages
# support, so the result also starts on Debian 13 and later Ubuntu and Fedora.
# Ubuntu 24.04's wayland, wayland-protocols, libdrm, pixman and libxkbcommon
# are older than the wlroots inside gamescope accepts, so the script builds
# those from pinned commits as static archives and links them into gamescope;
# every other library is the system's and has to be a dependency of the
# package. gamescope fetches its GLM and stb at the commits its own wrap files
# pin. The container is capped at 6 GB and 4 CPUs and compiles with 3 jobs.
# Two runs from scratch give the same bytes. Keep
# tauri2/ui/src/includedSoftware.ts in step with the gamescope commit.
set -eu
gamescope_commit=865a71c4048b5137f03b0711bbd80c1d24bc6915
wayland_commit=736d12ac67c20c60dc406dc49bb06be878501f86
wayland_protocols_commit=88223018d1b578d0d8869866da66d9608e05f928
libdrm_commit=a8e5e10a873f67f557dc70e5407af4553f35edd9
pixman_commit=9cc163c9da0fb4da430641715313d95a6ec466d9
libxkbcommon_commit=b3465081878e80ca6c11fe35c81787ec374ec15a
image=ubuntu:24.04
target=x86_64-unknown-linux-gnu

if [ "${1:-}" != --in-container ]; then
  tauri2="$(cd "$(dirname "$0")/.." && pwd)"
  dir="$tauri2/src-tauri/binaries"
  mkdir -p "$dir/gamescope"
  exec docker run --rm --name dla-gamescope-build \
    --memory=6g --memory-swap=6g --oom-score-adj=1000 --cpus=4 \
    -e DLA_OWNER="$(id -u):$(id -g)" \
    -v "$tauri2/scripts/build-gamescope.sh:/dla/build-gamescope.sh:ro" \
    -v "$tauri2/patches/gamescope:/dla/patches:ro" \
    -v "$tauri2/crates/dla-launch/effects:/dla/effects:ro" \
    -v "$dir:/dla/out" \
    "$image" /dla/build-gamescope.sh --in-container
fi

jobs=3
work=/build
deps=$work/deps
out=/dla/out
export DEBIAN_FRONTEND=noninteractive

# Shows a step's output only when the step fails.
quiet() {
  if ! "$@" > /tmp/step.log 2>&1; then
    cat /tmp/step.log >&2
    exit 1
  fi
}

quiet apt-get update
quiet apt-get install -y --no-install-recommends \
  build-essential ca-certificates git pkg-config meson ninja-build bison \
  glslang-tools hwdata xwayland \
  libx11-dev libxdamage-dev libxcomposite-dev libxcursor-dev libxrender-dev \
  libxext-dev libxfixes-dev libxxf86vm-dev libxtst-dev libxres-dev libxmu-dev \
  libxi-dev libxcb1-dev libxcb-composite0-dev libxcb-ewmh-dev \
  libxcb-icccm4-dev libxcb-render0-dev libxcb-res0-dev libxcb-xfixes0-dev \
  libwayland-dev libffi-dev libexpat1-dev libvulkan-dev libsdl2-dev \
  libudev-dev libsystemd-dev libinput-dev libseat-dev libdecor-0-dev \
  libluajit-5.1-dev

fetch() {
  name=$1 url=$2 commit=$3
  git init -q "$work/$name"
  git -C "$work/$name" fetch -q --depth 1 "$url" "$commit"
  git -C "$work/$name" -c advice.detachedHead=false checkout -q FETCH_HEAD
  if [ "$(git -C "$work/$name" rev-parse HEAD)" != "$commit" ]; then
    echo "$name is not at $commit; nothing was installed" >&2
    exit 1
  fi
}

library() {
  name=$1
  shift
  quiet meson setup "$work/$name-build" "$work/$name" --prefix="$deps" \
    --libdir=lib --buildtype=release --default-library=static \
    --wrap-mode=nodownload "$@"
  quiet ninja -C "$work/$name-build" -j "$jobs" install
}

mkdir -p "$work"
fetch wayland https://gitlab.freedesktop.org/wayland/wayland.git "$wayland_commit"
fetch wayland-protocols https://gitlab.freedesktop.org/wayland/wayland-protocols.git "$wayland_protocols_commit"
fetch libdrm https://gitlab.freedesktop.org/mesa/drm.git "$libdrm_commit"
fetch pixman https://gitlab.freedesktop.org/pixman/pixman.git "$pixman_commit"
fetch libxkbcommon https://github.com/xkbcommon/libxkbcommon.git "$libxkbcommon_commit"
fetch gamescope https://github.com/ValveSoftware/gamescope.git "$gamescope_commit"
git -C "$work/gamescope" submodule --quiet update --init --depth 1 \
  src/reshade thirdparty/SPIRV-Headers \
  subprojects/wlroots subprojects/libdisplay-info subprojects/libliftoff
for patch_file in /dla/patches/*.patch; do
  patch -d "$work/gamescope" -p1 < "$patch_file"
done

export PKG_CONFIG_PATH="$deps/lib/pkgconfig:$deps/share/pkgconfig"
export PATH="$deps/bin:$PATH"
library wayland -Dtests=false -Ddocumentation=false -Ddtd_validation=false
library wayland-protocols -Dtests=false
library libdrm -Dauto_features=disabled -Dtests=false -Dman-pages=disabled \
  -Dvalgrind=disabled
library pixman -Dtests=disabled -Ddemos=disabled -Dgtk=disabled \
  -Dlibpng=disabled -Dopenmp=disabled
# A static libxkbcommon would look for keyboard layouts below its own prefix.
library libxkbcommon -Denable-tools=false -Denable-x11=false \
  -Denable-docs=false -Denable-xkbregistry=false -Denable-wayland=false \
  -Denable-bash-completion=false \
  -Dxkb-config-root=/usr/share/X11/xkb -Dx-locale-root=/usr/share/X11/locale

# SDL, libdecor and the Vulkan driver in gamescope's process use the system's
# libwayland-client and hand its objects to gamescope, so gamescope must use
# that same copy: only the headers of the newer one are kept. A function
# Ubuntu 24.04's copy lacks then fails at link time instead of at a player's.
rm "$deps/lib/libwayland-client.a" "$deps/lib/libwayland-cursor.a" \
  "$deps/lib/libwayland-egl.a"

# meson asks pkg-config for shared linking, which leaves out what a static
# archive needs beside itself (libffi for wayland-server, libm).
for pc in wayland-server libdrm pixman-1 xkbcommon; do
  libs=$(pkg-config --static --libs "$pc")
  sed -i -e '/^Libs\.private:/d' -e '/^Requires\.private:/d' \
    -e "s|^Libs:.*|Libs: $libs|" "$deps/lib/pkgconfig/$pc.pc"
done

# drm_backend stays on: this commit does not compile without it, and libdrm is
# linked statically, so it adds no dependency. The Vulkan layer is left out:
# it would have to be installed system-wide, where a gamescope package has its
# own. --exclude-libs keeps the static copies out of the dynamic symbol
# table, so no shared library in the process binds to them. --gc-sections
# drops wlroots' own Wayland backend, which gamescope never creates and which
# calls a libwayland-client function Ubuntu 24.04 lacks (wl_proxy_get_queue).
# libwayland-server.a is named ahead of the system's libwayland-client so the
# core interface tables (wl_shm_interface and the rest, which both define)
# are the newer static ones: wlroots offers clients wl_shm version 2, and
# Ubuntu 24.04's table stops at version 1.
compile_args='-ffunction-sections -fdata-sections'
link_args="-Wl,--gc-sections -Wl,--exclude-libs,ALL -Wl,-u,wl_display_interface $deps/lib/libwayland-server.a"
cd "$work/gamescope"
quiet meson subprojects download glm stb
quiet meson setup "$work/gamescope-build" "$work/gamescope" --buildtype=release \
  --wrap-mode=nodownload \
  -Dsdl2_backend=enabled -Ddrm_backend=enabled -Dpipewire=disabled \
  -Davif_screenshots=disabled -Dinput_emulation=disabled -Drt_cap=disabled \
  -Denable_openvr_support=false -Denable_gamescope_wsi_layer=false \
  -Denable_tests=false -Dbenchmark=disabled \
  -Dc_args="$compile_args" -Dcpp_args="$compile_args" \
  -Dc_link_args="$link_args" -Dcpp_link_args="$link_args"
quiet ninja -C "$work/gamescope-build" -j "$jobs" src/gamescope src/gamescopereaper
if nm -D "$work/gamescope-build/src/gamescope" | grep -q ' wl_.*_interface$'; then
  echo "gamescope takes Wayland interface tables from the system library; nothing was installed" >&2
  exit 1
fi

notice() {
  printf '\n\n==== %s ====\n\n' "$1"
  cat "$2"
}

# For sources that carry their license only as the comment that opens a file.
opening_comment() {
  printf '\n\n==== %s ====\n\n' "$1"
  sed '/^#/,$d' "$2"
}

third_party=$work/THIRD-PARTY-LICENSES.txt
{
  echo "dla-gamescope contains the following software besides gamescope itself."
  notice wlroots subprojects/wlroots/LICENSE
  notice Wayland "$work/wayland/COPYING"
  notice wayland-protocols "$work/wayland-protocols/COPYING"
  opening_comment libdrm "$work/libdrm/xf86drm.h"
  notice pixman "$work/pixman/COPYING"
  notice libxkbcommon "$work/libxkbcommon/LICENSE"
  notice libdisplay-info subprojects/libdisplay-info/LICENSE
  notice libliftoff subprojects/libliftoff/LICENSE
  notice ReShade src/reshade/LICENSE.md
  notice SPIRV-Headers thirdparty/SPIRV-Headers/LICENSE
  opening_comment sol2 thirdparty/sol/sol.hpp
  notice GLM subprojects/glm/copying.txt
  notice stb subprojects/stb/LICENSE
  notice "NVIDIA Image Scaling" src/shaders/NVIDIAImageScaling/licence.txt
  opening_comment "AMD FidelityFX Super Resolution" src/shaders/ffx_fsr1.h
  opening_comment "Snapdragon Game Super Resolution" src/shaders/sgsr1.h
  printf '\n\n%s\n' "The launcher's Picture looks are effect files dla-gamescope draws. Two of them are ports of the following."
  opening_comment "xBR (Rounded pixel art)" /dla/effects/dla-xbr.fx
  opening_comment "Anime4K (Drawn art, clearer lines)" /dla/effects/dla-lines.fx
} > "$third_party"

strip "$work/gamescope-build/src/gamescope" "$work/gamescope-build/src/gamescopereaper"
place() {
  install -o "${DLA_OWNER%:*}" -g "${DLA_OWNER#*:}" -m "$1" "$2" "$out/$3"
}
place 0755 "$work/gamescope-build/src/gamescope" "dla-gamescope-$target"
place 0755 "$work/gamescope-build/src/gamescopereaper" "dla-gamescopereaper-$target"
place 0644 LICENSE gamescope/LICENSE
place 0644 "$third_party" gamescope/THIRD-PARTY-LICENSES.txt
echo "installed gamescope $(git rev-parse --short HEAD) with $(ls /dla/patches/*.patch | wc -l) patches in tauri2/src-tauri/binaries"

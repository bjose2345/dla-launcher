#!/bin/sh
# Downloads the pinned official 7-Zip release that the desktop app bundles for
# RAR and 7z preparation, verifies each download against its pinned SHA-256,
# and lays out the sidecar, Windows' 7z.dll and each platform's license text.
# The pins are the SHA-256 digests GitHub lists for the release that the
# 7-zip.org download page links to. Linux gets the static 7zzs; Windows gets
# 7z.exe and 7z.dll from the installer, unpacked with that 7zzs. Keep
# tauri2/ui/src/includedSoftware.ts in step with the version.
set -eu
version=2606
linux_sha256=2b539cf067b2ad48e1baa5093dbaa8818b73542d1222a0ffde9dc5f2922ea62e
windows_sha256=9b697f65ecc2d9b0152f5ee96d72dde522a7827690349d9307935dacf40f42ec
base="https://github.com/ip7z/7zip/releases/download/26.06"
dir="$(cd "$(dirname "$0")/.." && pwd)/src-tauri/binaries"
linux_bin="$dir/dla-7zip-x86_64-unknown-linux-gnu"
windows_bin="$dir/dla-7zip-x86_64-pc-windows-msvc.exe"
mkdir -p "$dir/7zip/linux" "$dir/7zip/windows"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

fetch() {
  asset=$1 expected=$2
  curl -fsSL --retry 3 -o "$work/$asset" "$base/$asset"
  if ! echo "$expected  $work/$asset" | sha256sum -c --status; then
    echo "checksum mismatch for $asset; nothing was installed" >&2
    exit 1
  fi
}

fetch "7z$version-linux-x64.tar.xz" "$linux_sha256"
mkdir "$work/linux"
tar -xJf "$work/7z$version-linux-x64.tar.xz" -C "$work/linux" 7zzs License.txt
fetch "7z$version-x64.exe" "$windows_sha256"
"$work/linux/7zzs" x -y -bd -bso0 -o"$work/windows" "$work/7z$version-x64.exe" \
  7z.exe 7z.dll License.txt

install -m 0755 "$work/linux/7zzs" "$linux_bin"
install -m 0644 "$work/linux/License.txt" "$dir/7zip/linux/License.txt"
install -m 0755 "$work/windows/7z.exe" "$windows_bin"
install -m 0644 "$work/windows/7z.dll" "$dir/7zip/windows/7z.dll"
install -m 0644 "$work/windows/License.txt" "$dir/7zip/windows/License.txt"
echo "installed 7-Zip 26.06 for Linux and Windows in $dir"

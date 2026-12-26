#!/bin/sh
# Builds dla-miniplayer, the bar the launcher shows while it is minimized
# (ADR 0114), and places it in src-tauri/binaries as a sidecar, or at the path
# given as the first argument. The program is its own Cargo workspace under
# sidecars/dla-miniplayer with its own lock file, so GPUI stays out of the
# launcher's. It uses the cargo on PATH: run it in the tauri2 development
# container (Debian 12, glibc 2.36) or in the release job that builds the Linux
# package, before `cargo tauri build`; both need the headers of libxcb,
# libxkbcommon and libxkbcommon-x11. The program links those three libraries
# besides libc, libm and libgcc_s; the script refuses a result that needs
# another library or a glibc newer than Ubuntu 24.04's, the oldest system the
# packages support. Vulkan and EGL are opened at run time and are not linked.
# Paths are remapped, so two runs with the same toolchain give the same bytes.
set -eu
target=x86_64-unknown-linux-gnu
glibc_limit=2.39
allowed="ld-linux-x86-64.so.2 libc.so.6 libgcc_s.so.1 libm.so.6 libxcb.so.1 libxkbcommon-x11.so.0 libxkbcommon.so.0 "
tauri2="$(cd "$(dirname "$0")/.." && pwd)"
crate="$tauri2/sidecars/dla-miniplayer"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
out="${1:-$tauri2/src-tauri/binaries/dla-miniplayer-$target}"

cd "$crate"
RUSTFLAGS="--remap-path-prefix=$tauri2=. --remap-path-prefix=$cargo_home=cargo" \
  nice -n 10 cargo build --release --locked -j 3 --target "$target"
bin="$crate/target/$target/release/dla-miniplayer"

needed="$(readelf -d "$bin" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' | sort -u | tr '\n' ' ')"
for library in $needed; do
  case " $allowed" in
    *" $library "*) ;;
    *)
      echo "dla-miniplayer links an unexpected library: $library (all: $needed)" >&2
      exit 1
      ;;
  esac
done
newest="$(objdump -T "$bin" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -n 1)"
if [ "$(printf '%s\n%s\n' "$newest" "$glibc_limit" | sort -V | tail -n 1)" != "$glibc_limit" ]; then
  echo "dla-miniplayer needs glibc $newest, newer than $glibc_limit" >&2
  exit 1
fi
mkdir -p "$(dirname "$out")"
install -m 0755 "$bin" "$out"
echo "dla-miniplayer: glibc $newest, links $needed, $(wc -c < "$out") bytes, sha256 $(sha256sum "$out" | cut -d ' ' -f 1)"

#!/bin/sh
# Builds dla-gamebar, the hover bar the launcher starts beside a game inside the
# bundled gamescope (ADR 0087), and places it in src-tauri/binaries as the
# third gamescope sidecar. It uses the cargo on PATH: run it in the tauri2
# development container (Debian 12, glibc 2.36) or in the release job that
# builds the Linux package, before `cargo tauri build`. The bar links only what
# Rust's standard library needs, libc, libm and libgcc_s, which every system
# has (Ubuntu's libc6 and libgcc-s1 are required packages); the script refuses
# a result that needs another library or a glibc newer than Ubuntu 24.04's,
# the oldest system the packages support. Paths are remapped, so two runs with
# the same toolchain give the same bytes.
set -eu
target=x86_64-unknown-linux-gnu
glibc_limit=2.39
tauri2="$(cd "$(dirname "$0")/.." && pwd)"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
out="$tauri2/src-tauri/binaries/dla-gamebar-$target"

cd "$tauri2"
RUSTFLAGS="--remap-path-prefix=$tauri2=. --remap-path-prefix=$cargo_home=cargo" \
  nice -n 10 cargo build --release --locked -j 3 -p dla-gamebar --target "$target"
bin="$tauri2/target/$target/release/dla-gamebar"

needed="$(readelf -d "$bin" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' | sort -u | tr '\n' ' ')"
if [ "$needed" != "libc.so.6 libgcc_s.so.1 libm.so.6 " ]; then
  echo "dla-gamebar links unexpected libraries: $needed" >&2
  exit 1
fi
newest="$(objdump -T "$bin" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -n 1)"
if [ "$(printf '%s\n%s\n' "$newest" "$glibc_limit" | sort -V | tail -n 1)" != "$glibc_limit" ]; then
  echo "dla-gamebar needs glibc $newest, newer than $glibc_limit" >&2
  exit 1
fi
mkdir -p "$(dirname "$out")"
install -m 0755 "$bin" "$out"
echo "dla-gamebar: glibc $newest, $(wc -c < "$out") bytes, sha256 $(sha256sum "$out" | cut -d ' ' -f 1)"

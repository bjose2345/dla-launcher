# Tauri application

This directory contains the active DLA Launcher product implementation.

```text
crates/       Rust domain, application, and native adapters
src-tauri/    Tauri composition root, commands, configuration, and assets
ui/           Thin frontend gateway and router around shared/ui
scripts/      Sidecar builds, platform verification, Android release tooling
patches/      Changes the bundled Linux gamescope is built with
sidecars/     Bundled programs with a Cargo workspace of their own (the mini player)
tests/        Synthetic native test applications
```

From this directory:

```bash
cargo tauri dev
cargo tauri build --ci
```

See [the root build guide](../docs/BUILDING.md) for prerequisites, verification,
Windows packaging, Android targets, signing, and archive-tool configuration.

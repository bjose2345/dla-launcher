# DLA Launcher

DLA Launcher is an open-source, local-first catalog, library, scanner, reader,
player, and launcher for a user's DLsite works. It is built with Tauri, Rust,
React, TypeScript, Vite, TanStack, SQLite, and Tantivy: Tauri 2 on the system
webview for Windows, and on Linux Tauri 3 with the Chromium Embedded Framework
(CEF), so the launcher carries its own browser engine there.

This repository is the distributable product source. It contains no catalog
database, imported package, user library, ROM collection, or personal path.
The launcher creates empty local databases on first run. Catalog information is
added only when the user imports a `.dla` package, available from the
[DLA website](https://dlsitearchive.com/).

> DLA Launcher is pre-release software. Back up irreplaceable files and review
> destructive confirmations carefully.

## Video

https://github.com/user-attachments/assets/c986dbfb-a035-496b-9a50-90c4514733a6

## Screenshots

### Catalog

![DLA Launcher catalog](docs/images/readme/catalog.webp)

| Library | Built-in reader |
| --- | --- |
| ![DLA Launcher library](docs/images/readme/library.webp) | ![DLA Launcher document reader](docs/images/readme/reader.webp) |

## Current capabilities

- Import and atomically switch versioned `.dla` catalog packages, including
  the packages the DLA website exports today, with voice actor credits.
  Before an import, the launcher says which details a package leaves out.
- Browse and search catalog data locally, including Japanese text.
- Scan user-selected folders and retain explainable matching evidence. An
  archive says which release of its work it holds, and whether that is newer
  or older than the one installed.
- Look for new works in the default works folder by itself, when the launcher
  starts and while the Scanner is open. New finds are marked New and counted
  in the sidebar, and each one is added with a click. A switch in Settings
  turns this off.
- Review, prepare, verify, relocate, repair, launch, and remove installations.
- See the Library as shelves, a grid or a list, with add-ons beside their
  game and each work's size on the disk. The launcher remembers the view.
- Install works that come with a setup without running it: an archive that
  holds only a self-extracting installer of a kind the launcher knows is
  unpacked as plain files, and when a game's files come with a setup that
  says what it registers, the launcher writes that before each start and
  starts the program the setup names.
- Choose the program Play starts in a game's Edit details, for games added
  from an archive too. When a game closes within seconds of starting, the
  launcher offers to start another of its programs instead and keeps it once
  it runs. Published [start corrections](#start-corrections) set the program
  for games where the launcher's own pick is wrong.
- Open a work with its cover growing from the catalog card, search result,
  Library or Downloads row into the work's page.
- Play supported local audio and video and read images and PDF documents.
  Audio and video share one player bar and the same keys.
- Listen to voice works on a full audio page: the work's pictures, a Sound
  room with background sounds and a sleep timer, an equalizer with presets,
  full screen, and the work's own files or the player's list as the queue.
  On Linux the equalizer works for video too.
- Show subtitles on the audio page, in Japanese (as written, in romaji, or
  both) and in English: from files beside the tracks, from the DLA archive
  with an Elite subscription, or made with a speech server the player runs,
  where the player's own translator adds the English. A line can be
  corrected in place, and each work keeps its own word list.
- Move the audio page's panel into its own window, which can stay on top. On
  Linux, a mini player can stay on screen while the launcher is minimized.
- Translate Japanese games into English with the player's own translator
  (DeepL or a local model) or, for Elite subscribers, with translations from
  the DLA archive: RPG Maker MV, MZ, VX Ace, VX and XP, and WOLF RPG Editor
  2 and 3 (version 3 only when the game's data is not packed). Removing a
  translation puts the game back as it was.
- Enlarge older games that open in a small window: through gamescope on Linux
  and Magpie on Windows, from the **Display** tab of a game's Edit details.
  The Linux packages bring their own build of gamescope, which adds Picture
  looks (old TV screen, scanlines, rounded pixel art, drawn art with clearer
  lines) and a hover bar in place of the title bar, with pin, screenshot,
  frame rate, minimize, full screen and close.
- Use cheats in RPG Maker MV, MZ, VX Ace, VX and XP games, from the **Cheats**
  tab of a game's Edit details. Every game the launcher's cheat script can be
  added to gets the standard cheats: money, levels, no damage and no random
  battles. A game's own [cheat sheet](#cheat-sheets) adds what only that game
  has, such as an open gallery, full MP or more skill points. Sheets are data,
  free for every user, built into the release and refreshed from this
  repository. The saves are backed up first, and turning a cheat off puts
  back what it changed.
- Keep a history of a game's saves in the **Saves** tab, for RPG Maker and
  WOLF RPG games: a backup after playing, before cheats, before a restore,
  before an update, and whenever the player asks. Any backup can be restored.
- On Linux, tell the player when a Windows game needs an RPG Maker runtime
  (XP, VX or VX Ace) that the Wine prefix lacks, and install it from its
  maker's download site on request.
- On Linux, give Wine stand-ins for the Japanese fonts of Windows before a
  game starts, so Japanese text in its windows and message boxes does not
  show as squares. The package recommends a Japanese font.
- On Linux, tell the player when a game runs only on Windows.
- On Linux, notice when a game under Wine has closed its window but never
  ended, and end what is left of it, so it does not show as running.
- Download and install works from the DLA archive with an Elite subscription,
  signing in with the subscriber's own account inside the launcher; transfers
  are verified, resumable, and unpacked with the bundled 7-Zip.
- Update an installed game to its newer release and keep its saves,
  translation and cheats. The new version comes from a newer archive the
  scanner found on the computer, which stays where it is, or from the DLA
  archive with an Elite subscription. The earlier version stays in its own
  folder until the player deletes it.
- Apply fixes from the DLA archive to an installed game with an Elite
  subscription. A fix replaces some of the game's files and keeps the
  originals, so it can be removed at any time; when a newer fix for the
  game's version comes out, the launcher offers it.
- Install an add-on (DLC, patch) into its base game with a click and take it
  out again. The game files it replaces are kept, so taking it out puts the
  game back as it was, and after an update or a repair the launcher puts the
  add-on back when it still fits. Published [add-on places](#add-on-places)
  cover add-ons the launcher cannot place by itself.
- Update the launcher itself from the DLA archive with an Elite subscription:
  a new version is downloaded and verified, and it is installed when the
  player agrees. A switch in Settings downloads new versions by themselves.
  Everyone else gets new versions from this repository's releases.
- Ask before closing the launcher, and say when a game it started is still
  running; **Close everything** closes the games too. A switch in Settings
  turns the question off.
- Handle read-only work deep links on desktop and Android.
- Inspect and install a user-selected standalone APK through Android's system
  confirmation flow, then associate, observe, and launch the installed app.
- Create bounded, path-redacted support reports for issue submissions.

Linux and Windows are the active desktop targets. Android has emulator-backed
runtime coverage. macOS and iOS are not currently release targets.

## Support the project

DLA Launcher is free and open source. To support its development, join on
[Patreon](https://www.patreon.com/c/DLALauncher).

## Cheat sheets

A cheat sheet is one small data file a work, under `shared/cheats/works/`. It
names the engines it is for, the game versions the cheats were tried on, and
the cheats, each with one effect out of a closed list (`money_max`,
`level_max`, `no_damage`, `no_encounters`, `variables`, `mp_full`, `tp_full`,
`variable_floor`, `skill_points`). A sheet holds no code and nothing of a
game's text or pictures, so it can only switch what the launcher's own script
already does. A game without a sheet gets the four standard cheats; a game
with one gets only the cheats its sheet lists, so a sheet can leave out a
standard cheat that does not suit its game.

The launcher is built with `shared/cheats/sheets.json`, the one file packed
from the work files, and fetches the same file from this repository's `main`
branch. A sheet merged here therefore reaches installed launchers without a
new release.

```bash
cd tauri2
cargo run -p dla-game-translation --example cheat_sheet -- scan "<game folder>" RJ000000 2026-11-12
cargo run -p dla-game-translation --example cheat_sheet -- check ../shared/cheats/works/RJ000000.json "<game folder>"
cargo run -p dla-game-translation --example cheat_sheet -- pack ../shared/cheats
```

`scan` reads an RPG Maker MV or MZ game and prints what a cheat could be
about, with a first sheet for the work; the day is the day that version of the
game came out. `check` reads a sheet against the game and says what the sheet
cannot do there. `pack` writes the published file; raise a sheet's `revision`
with each change, since the launcher uses the later one.

## Start corrections

A start correction names the program Play starts for a work where the
launcher's own pick is wrong. All of them are in one file,
`shared/start-programs/starts.json`: for each work a revision, the program's
path inside the work's folder and, if needed, the SHA-256 of the game versions
it fits. Like the cheat sheets, the launcher is built with this file and
fetches it from this repository's `main` branch, so a correction merged here
reaches installed launchers without a new release. A correction only ever
names a program in the work's own folder, and the player's own choice in Edit
details comes first.

```bash
cd tauri2
cargo run -p dla-launch --example start_program -- add RJ000000 Game.exe --game "<installed folder>"
cargo run -p dla-launch --example start_program -- check
```

`add` finds the program in the installed game as the launcher finds it and
writes the work's correction with the program's SHA-256; the same program in
another version of the game adds that version's hash, and each change raises
the work's revision. `check` reads the file as the launcher does and lists
each work's correction.

## Add-on places

An add-on place says where the files of an add-on go in its base game, for
the add-ons the launcher cannot place by itself. Each add-on has one file
under `shared/addon-places/works/` with the checks it passed beside it, and
all of them are packed into `shared/addon-places/places.json`. Like the cheat
sheets, the launcher is built with this file and fetches it from this
repository's `main` branch, so a place merged here reaches installed
launchers without a new release. A place only says where the add-on's own
files are copied to; the launcher never runs an add-on's program.
[Places of add-ons](shared/addon-places/README.md) describes the tool that
writes and checks an entry.

## Linux support

Two Linux builds exist, from the same code:

- The Chromium build (`tauri3/`, Tauri 3 with CEF) is the Linux release build
  since 0.1.0-alpha.5: the only Linux package the releases carry, a DEB for
  x86_64 (package `dla-launcher`, which replaces an installed WebKitGTK package
  in place). It needs GTK 4.14 or newer: Ubuntu 24.04, Debian 13, Fedora 40 or
  later. Chromium ships inside the package, so it is a few hundred MB, decodes
  video itself (H.264, H.265, AAC, VP9, AV1) and plays it in the page.
  It runs as an X11 client, under XWayland on a Wayland session. Other
  distributions build it from source; no RPM is published.
- The WebKitGTK build (`tauri2/`, Tauri 2 on the system webview) is no longer
  published. It stays buildable from source as DEB and RPM for x86_64 Debian 12
  or Ubuntu 22.04 and newer, as the fallback and for the Wine and Linux
  verification gates, and keeps WebKit's media limits: audio is copied into a
  blob per track and video plays through a separate webview window.

AppImage distribution is withheld. The Tauri 2.11 AppImage bundler mixes
build-host GLib, Wayland, and GStreamer libraries with newer host graphics
stacks, which can leave a blank WebKitGTK window on current Mesa systems; the
Chromium build's AppImage builds but has not passed a release gate yet.

DLA Launcher requires a graphical Wayland or X11-compatible session; headless
and direct-framebuffer systems are not supported. For the WebKitGTK build, GTK
selects the available display backend automatically and GPU compositing
remains enabled by default; launch the installed application normally rather
than setting `GDK_BACKEND` or disabling compositing.

## Build from source

Install the platform prerequisites in [Building](docs/BUILDING.md), then:

```bash
git clone https://github.com/bjose2345/dla-launcher.git
cd dla-launcher
corepack enable
pnpm install --frozen-lockfile
cargo install tauri-cli --version 2.12.4 --locked
sh tauri2/scripts/fetch-cloudflared.sh
sh tauri2/scripts/fetch-7zip.sh
sh tauri2/scripts/build-gamescope.sh  # Linux builds only; needs Docker
sh tauri2/scripts/build-gamebar.sh    # Linux builds only
sh tauri2/scripts/build-miniplayer.sh # Linux builds only; headers in docs/BUILDING.md
cd tauri2
cargo tauri dev
```

Build a native package on the target operating system:

```bash
cd tauri2
cargo tauri build --ci
```

Windows produces MSI and NSIS installers. From `tauri2/`, Linux produces DEB
and RPM packages of the WebKitGTK build, which the releases no longer carry;
the Chromium build, the Linux release build, has its own prerequisites and
CLI, described in [Building](docs/BUILDING.md#linux-chromium-build):

```bash
bash tauri3/scripts/install-tauri-cli.sh
bash tauri3/scripts/prepare-runtime-cef.sh
cd tauri3
cargo tauri build --ci --bundles deb
```

Android setup and release signing are documented in
[Building](docs/BUILDING.md#android).

The program is `dla-launcher` on every system. Up to 0.1.0-alpha.7 it was
`dla-launcher-tauri` on Windows and `dla-launcher-chromium` on Linux;
installing a newer version over one of those removes the old program.

The desktop packages bundle [cloudflared](https://github.com/cloudflare/cloudflared)
(Apache-2.0) and the official [7-Zip](https://www.7-zip.org/) console tool
(LGPL-2.1 with the unRAR restriction) as `dla-cloudflared` and `dla-7zip`, on
Windows in the `tools` folder of the install folder; the Linux packages also
bundle the project's own build of
[gamescope](https://github.com/ValveSoftware/gamescope) (BSD-2-Clause) as
`dla-gamescope` and `dla-gamescopereaper`, with the launcher's own hover bar
`dla-gamebar` and mini player `dla-miniplayer`. About lists the third-party
ones under Included software, where a License button shows each one's full
license text. Install from DLA needs an access token for the downloads route;
see [Building](docs/BUILDING.md#bundled-sidecars).

## Verify a change

```bash
pnpm install --frozen-lockfile
pnpm test
pnpm typecheck
pnpm build
cd tauri2
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo tauri build --ci --no-bundle
cd ../tauri3
cargo clippy -p dla-launcher-chromium --all-targets -- -D warnings
cargo test -p dla-launcher-chromium
```

The last two need the Chromium build's prerequisites from
[Building](docs/BUILDING.md#linux-chromium-build).

Platform-specific runtime checks remain necessary; a cross-compile alone does
not prove that native dialogs, storage, launch, media, or Android flows work.

## Repository layout

```text
shared/ui/              Framework-neutral React product UI and localization
shared/contracts/       Versioned interchange and application schemas
shared/fixtures/        Synthetic, test-only contract and media fixtures
shared/cheats/          Cheat sheets: one data file a work, and the published file
shared/start-programs/  Start corrections: the published file
shared/addon-places/    Add-on places: one data file an add-on, and the published file
tauri2/crates/          Rust domain, application, and adapter crates
tauri2/src-tauri/       Tauri composition root and platform configuration
tauri2/ui/              Thin Tauri frontend gateway and router
tauri2/scripts/         Sidecar fetch and build, Windows build, and Android verification scripts
tauri2/patches/         The launcher's patches to the bundled gamescope
tauri2/sidecars/        The mini player the Linux packages bundle, a Cargo workspace of its own
tauri2/tests/           Native Android test applications
tauri3/                 The Chromium build: Tauri 3 manifests, runtime patches and scripts
tauri3/cef-build/       Scripts that build the project's CEF with the video decoders
docs/                   Public build documentation
```

Read [Contributing](CONTRIBUTING.md) before submitting a patch.

## Privacy and project independence

DLA Launcher is designed to keep catalog, library, preferences, notes, media
progress, and scan evidence on the user's device. Support bundles are created
only on request, are bounded, redact known local paths, and should still be
reviewed before upload.

DLsite is a trademark of its respective owner. DLA Launcher and DLA Project are
independent community projects and are not affiliated with or endorsed by
DLsite or EISYS.

## License

Copyright (C) 2026 DLA Project contributors.

The source is licensed under the GNU Affero General Public License v3.0 only.
See [LICENSE](LICENSE) and [NOTICE](NOTICE).

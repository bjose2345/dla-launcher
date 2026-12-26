# Places of add-ons

Where the files of an add-on go in its base game, for the add-ons the launcher
cannot place itself. `places.json` is built into the launcher and fetched by
it. How the launcher uses it: the main README's
[Add-on places](../../README.md#add-on-places).

Each add-on has one file, `works/<add-on>.json`, and its passed checks beside
it, `works/<add-on>.check.json`. Do not edit `places.json` or a check by hand.

**An entry also answers for the version.** With one, the launcher puts the
add-on into each listed version without asking the player "Install anyway?".
So the check and the game start below are not optional, for any day listed.

## Write an entry

Run the tool from `tauri2/`, in the development container. Give it a **copy**
of the catalog: opening it can change it.

```sh
cargo run -p dla-game-translation --example addon_places -- <command>
```

1. `propose <add-on> <catalog.sqlite>` reads the file lists, says what the
   add-on looks like, prints every file that would go in and writes a draft.
   `SAVE`, `PROGRAM` or `LIBRARY` marks what an add-on may not bring.
2. Read the add-on's readme. If it says another place, or the tool could not
   tell, propose again with the place:
   `--from "<folder or file of the add-on>" --into "<folder of the game>"`.
   `--into` is counted from the folder of the program Play starts: `""` is
   that folder, `{data}` its `<name>_Data`. `--start <program>` names the
   program when the tool cannot choose.
3. `check works/<add-on>.json <add-on folder> <game folder>` works on copies in
   `TMPDIR`. It puts the add-on in with the launcher's code, compares, takes it
   out and compares byte for byte. The game folder is one the launcher
   unpacked from the release of that very day, without translation, cheats or
   a fix; the tool cannot tell whether it is. With more than one day in the
   entry, `--day <day>` says which version it is.
4. **A person starts the game of that version once with the add-on in, before
   the entry is published**, and sees that the game takes it. To try it in the launcher,
   serve a packed file on this PC and start the launcher with
   `DLA_LAUNCHER_ADDON_PLACES=http://127.0.0.1:<port>/places.json`.
5. `pack` writes `places.json`. It refuses an entry without a passed check for
   each of its days.

## Later

- `stale <catalog.sqlite>` lists the entries whose add-on or base has a release
  they do not name. Propose again: the new day is added and the revision goes
  up. Then check that version, start it once, and pack.
- To take a place back, set `"put": []` and `"days": []`, raise `revision` by
  one and pack. The launcher then shows the guide, also where it would find a
  place itself. An add-on that is in a game stays until the player removes it.
- Each change needs a higher `revision`, or launchers keep what they have.

Write no title, no file name of the add-on and no note into an entry.

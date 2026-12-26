import type { CatalogWork } from "../catalog";
import type { LibraryCollectionEntry } from "./LibraryCollection";
import { catalogContentKind, libraryContentKind, type LibraryContentKind } from "./libraryHome";
import { effectiveIdentity } from "./libraryPresentation";

/**
 * The game each add-on stands under, by installation: the one it is in, else
 * the one the catalog names, where the page shows that game. An add-on of an
 * add-on stands under the game of both.
 */
export function gamesOfAddons(
  entries: readonly LibraryCollectionEntry[],
  addonsInGames: ReadonlyMap<string, string>,
  shown: (installationId: string) => boolean,
): Map<string, string> {
  const visible = entries.filter((entry) => shown(entry.installation.id));
  const ids = new Set(visible.map((entry) => entry.installation.id));
  const byCode = new Map<string, string>();
  for (const { installation } of visible) {
    const code = effectiveIdentity(installation)?.toLocaleLowerCase();
    if (code && !byCode.has(code)) byCode.set(code, installation.id);
  }
  const bases = new Map<string, string>();
  for (const { installation, addonBase } of visible) {
    if (!addonBase) continue;
    const held = addonsInGames.get(installation.id);
    const base = held && ids.has(held) ? held : byCode.get(addonBase.code.toLocaleLowerCase());
    if (base && base !== installation.id) bases.set(installation.id, base);
  }
  const games = new Map<string, string>();
  for (const addon of bases.keys()) {
    const seen = new Set([addon]);
    let game = bases.get(addon);
    while (game && bases.has(game) && !seen.has(game)) {
      seen.add(game);
      game = bases.get(game);
    }
    if (game && !seen.has(game)) games.set(addon, game);
  }
  return games;
}

/** What the list and the grid draw: each work the page shows, a game with its add-ons. */
export function groupAddons(
  entries: readonly LibraryCollectionEntry[],
  games: ReadonlyMap<string, string>,
  shown: (installationId: string) => boolean,
): LibraryCollectionEntry[] {
  const addons = new Map<string, LibraryCollectionEntry[]>();
  for (const entry of entries) {
    const game = games.get(entry.installation.id);
    if (!game) continue;
    const held = addons.get(game);
    if (held) held.push(entry);
    else addons.set(game, [entry]);
  }
  return entries.flatMap((entry) => {
    const { id } = entry.installation;
    if (!shown(id) || games.has(id)) return [];
    const held = addons.get(id);
    return [held ? { ...entry, addons: held } : entry];
  });
}

/**
 * The kind tab of every entry. A work goes by its files, and by its catalog
 * type where they tell nothing. An add-on goes with its game, and without the
 * game by what the catalog says of the game, then of the add-on: its own
 * files, a soundtrack or a picture set, would take it away from the games.
 */
export function filedKinds(
  entries: readonly LibraryCollectionEntry[],
  games: ReadonlyMap<string, string>,
  workOf: (code: string) => CatalogWork | undefined,
): Map<string, LibraryContentKind> {
  const alone = new Map(entries.map(({ installation, action, addonBase, work }) => {
    const files = libraryContentKind(installation, action);
    const kind = addonBase
      ? catalogContentKind(workOf(addonBase.code)) ?? catalogContentKind(work) ?? files
      : files === "other" ? catalogContentKind(work) ?? files : files;
    return [installation.id, kind] as const;
  }));
  return new Map([...alone].map(([id, kind]) => [id, alone.get(games.get(id) ?? id) ?? kind]));
}

/** The entry that holds a work: itself, or the game whose add-on it is. */
export function groupOf(
  entries: readonly LibraryCollectionEntry[],
  installationId: string | null,
): LibraryCollectionEntry | undefined {
  return entries.find((entry) => (
    entry.installation.id === installationId
    || entry.addons?.some((addon) => addon.installation.id === installationId)
  ));
}

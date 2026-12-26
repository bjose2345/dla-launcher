import type { AudioListEntry } from "./types";

/** The list with other paths, as it will be read once they are saved. */
export function withPaths(list: readonly AudioListEntry[], paths: readonly string[]): AudioListEntry[] {
  const known = new Map(list.map((entry) => [entry.path, entry]));
  return paths.map((path) => known.get(path) ?? { path, missing: false });
}

/** The list with `tracks` at its end, each once. */
export function addedToList(paths: readonly string[], tracks: readonly string[]): string[] {
  return [...new Set([...paths, ...tracks])];
}

export function movedInList<T>(list: readonly T[], from: number, to: number): T[] {
  const moved = [...list];
  moved.splice(to, 0, ...moved.splice(from, 1));
  return moved;
}

/** The folders of a track, below the folder all of the work is in. */
export function listFolderName(path: string, root: string): string {
  const inside = root !== "" && path.startsWith(`${root}/`) ? path.slice(root.length + 1) : path;
  return inside.split("/").slice(0, -1).join(" / ");
}

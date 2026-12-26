import type { AudioFilesRow } from "./audioFiles";

/** A name as it is compared: without case, full-width and half-width letters alike. */
export function searchKey(text: string): string {
  return text.normalize("NFKC").toLowerCase();
}

const letters = new Intl.Segmenter(undefined, { granularity: "grapheme" });

/**
 * Where `key` is in a name, as places in the name itself: a letter can have
 * another length once it is normalized. Null where it is not there.
 */
export function findInName(name: string, key: string): [number, number] | null {
  if (key === "" || !searchKey(name).includes(key)) return null;
  const from: number[] = [];
  const to: number[] = [];
  let folded = "";
  for (const { segment, index } of letters.segment(name)) {
    const part = searchKey(segment);
    for (let at = 0; at < part.length; at += 1) {
      from.push(index);
      to.push(index + segment.length);
    }
    folded += part;
  }
  const at = folded.indexOf(key);
  return at < 0 ? null : [from[at]!, to[at + key.length - 1]!];
}

/** The tracks with `key` in their own name or that of a folder they are in, below `root`. */
export function tracksFound(paths: readonly string[], root: string, key: string): Set<string> {
  const above = root === "" ? 0 : root.length + 1;
  const known = new Map<string, boolean>();
  const inFolder = (folder: string): boolean => {
    if (folder.length < above || folder === "") return false;
    const before = known.get(folder);
    if (before !== undefined) return before;
    const at = folder.lastIndexOf("/");
    const found = searchKey(folder.slice(Math.max(at + 1, above))).includes(key) || (at > 0 && inFolder(folder.slice(0, at)));
    known.set(folder, found);
    return found;
  };
  return new Set(paths.filter((path) => {
    const at = path.lastIndexOf("/");
    return searchKey(path.slice(at + 1)).includes(key) || (at > 0 && inFolder(path.slice(0, at)));
  }));
}

/** The rows of the tracks in `found` and of what they are in, from all rows of the tree with everything open. */
export function rowsFound(rows: readonly AudioFilesRow[], found: ReadonlySet<string>): AudioFilesRow[] {
  const kept: AudioFilesRow[] = [];
  let outer = 0;
  for (let at = rows.length - 1; at >= 0; at -= 1) {
    const row = rows[at]!;
    if (row.kind === "file" ? !found.has(row.file.path) : row.level !== outer) continue;
    kept.push(row);
    outer = row.level - 1;
  }
  kept.reverse();

  const counts: number[] = [];
  const places = kept.map(({ level }) => {
    counts.length = level;
    return counts[level - 1] = (counts[level - 1] ?? 0) + 1;
  });
  const siblings: number[] = [];
  const last: (number | undefined)[] = [];
  for (let at = kept.length - 1; at >= 0; at -= 1) {
    const { level } = kept[at]!;
    siblings[at] = last[level - 1] ??= places[at]!;
    if (places[at] === 1) last[level - 1] = undefined;
  }
  return kept.map((row, at) => ({ ...row, position: places[at]!, siblings: siblings[at]! }));
}

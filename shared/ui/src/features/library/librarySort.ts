import { readStoredRecord, writeStoredJson } from "../../preferences/browserStorage";
import type { LibraryLaunchTotals } from "./types";

export const librarySorts = ["lastOpened", "title", "circle", "playTime", "size", "added"] as const;

export type LibrarySort = (typeof librarySorts)[number];

export interface LibrarySorting {
  by: LibrarySort;
  descending: boolean;
}

export const defaultLibrarySorting: LibrarySorting = { by: "lastOpened", descending: true };

const STORAGE_KEY = "dla-launcher:library-sort:v1";

const namesFirst = (by: LibrarySort) => by === "title" || by === "circle";

/** The order kept from last time; a sort this version does not have reads as the default. */
export function readLibrarySorting(): LibrarySorting {
  const stored = readStoredRecord(STORAGE_KEY);
  const by = librarySorts.find((sort) => sort === stored.by);
  if (!by) return defaultLibrarySorting;
  return { by, descending: typeof stored.descending === "boolean" ? stored.descending : !namesFirst(by) };
}

export function writeLibrarySorting(sorting: LibrarySorting): void {
  writeStoredJson(STORAGE_KEY, sorting);
}

/** Another sort starts from A, the newest or the most; the one in use turns round. */
export function nextLibrarySorting(current: LibrarySorting, by: LibrarySort): LibrarySorting {
  return current.by === by
    ? { by, descending: !current.descending }
    : { by, descending: !namesFirst(by) };
}

export interface SortableLibraryRow {
  title: string;
  creator: string;
  entry: {
    installation: { discoveredAt: string };
    launchTotals: Pick<LibraryLaunchTotals, "totalDurationMs"> | null;
    lastOpenedAt?: string | null;
    sizeBytes?: number | null;
  };
}

/** The rows in order. One without the fact comes last whichever way the order runs; equal ones go by title. */
export function sortLibraryRows<Row extends SortableLibraryRow>(
  rows: Row[],
  { by, descending }: LibrarySorting,
  locale: string,
): Row[] {
  const { compare } = new Intl.Collator(locale, { numeric: true, sensitivity: "base" });
  const known = (row: Row): string | number | null => {
    if (by === "title") return row.title;
    if (by === "circle") return row.creator || null;
    if (by === "playTime") return row.entry.launchTotals?.totalDurationMs ?? null;
    if (by === "size") return row.entry.sizeBytes ?? null;
    const time = Date.parse((by === "added" ? row.entry.installation.discoveredAt : row.entry.lastOpenedAt) ?? "");
    return Number.isFinite(time) ? time : null;
  };
  return rows
    .map((row) => ({ row, value: known(row) }))
    .sort((left, right) => {
      if (left.value === null || right.value === null) {
        return Number(left.value === null) - Number(right.value === null)
          || compare(left.row.title, right.row.title);
      }
      const order = typeof left.value === "string"
        ? compare(left.value, String(right.value))
        : left.value - Number(right.value);
      return (descending ? -order : order) || compare(left.row.title, right.row.title);
    })
    .map(({ row }) => row);
}

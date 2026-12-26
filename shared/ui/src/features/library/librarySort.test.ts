// @vitest-environment jsdom

import { afterEach, describe, expect, it } from "vitest";

import {
  defaultLibrarySorting,
  librarySorts,
  nextLibrarySorting,
  readLibrarySorting,
  sortLibraryRows,
  writeLibrarySorting,
  type LibrarySorting,
  type SortableLibraryRow,
} from "./librarySort";

const KEY = "dla-launcher:library-sort:v1";

afterEach(() => window.localStorage.clear());

function row(title: string, facts: { creator?: string; opened?: string; played?: number; added?: string } = {}): SortableLibraryRow {
  return {
    title,
    creator: facts.creator ?? "",
    entry: {
      installation: { discoveredAt: facts.added ?? "2026-08-01T00:00:00Z" },
      launchTotals: facts.played === undefined ? null : { totalDurationMs: facts.played },
      lastOpenedAt: facts.opened ?? null,
    },
  };
}

const order = (rows: SortableLibraryRow[], sorting: LibrarySorting) => (
  sortLibraryRows(rows, sorting, "en-US").map(({ title }) => title)
);

describe("library list order", () => {
  const rows = [
    row("Part 10", { creator: "Beta", played: 5, added: "2026-08-03T00:00:00Z" }),
    row("part 2", { creator: "alpha", opened: "2026-08-09T10:00:00Z", played: 0, added: "2026-08-02T00:00:00Z" }),
    row("Arrival", { opened: "2026-08-10T10:00:00Z", added: "2026-08-01T00:00:00Z" }),
  ];

  it("sorts by each fact, both ways", () => {
    expect(order(rows, { by: "title", descending: false })).toEqual(["Arrival", "part 2", "Part 10"]);
    expect(order(rows, { by: "title", descending: true })).toEqual(["Part 10", "part 2", "Arrival"]);
    expect(order(rows, { by: "added", descending: true })).toEqual(["Part 10", "part 2", "Arrival"]);
    expect(order(rows, { by: "added", descending: false })).toEqual(["Arrival", "part 2", "Part 10"]);
  });

  it("puts a work without the fact last whichever way the order runs", () => {
    expect(order(rows, { by: "lastOpened", descending: true })).toEqual(["Arrival", "part 2", "Part 10"]);
    expect(order(rows, { by: "lastOpened", descending: false })).toEqual(["part 2", "Arrival", "Part 10"]);
    expect(order(rows, { by: "playTime", descending: true })).toEqual(["Part 10", "part 2", "Arrival"]);
    expect(order(rows, { by: "playTime", descending: false })).toEqual(["part 2", "Part 10", "Arrival"]);
    expect(order(rows, { by: "circle", descending: false })).toEqual(["part 2", "Part 10", "Arrival"]);
    expect(order(rows, { by: "circle", descending: true })).toEqual(["Part 10", "part 2", "Arrival"]);
  });

  it("orders works without the fact by title", () => {
    expect(order([row("C"), row("A"), row("B", { opened: "2026-08-09T10:00:00Z" })], defaultLibrarySorting))
      .toEqual(["B", "A", "C"]);
  });

  it("starts names from A and the rest from the newest or the most, and turns round on a second press", () => {
    const start = Object.fromEntries(librarySorts.map((by) => (
      [by, nextLibrarySorting({ by: by === "title" ? "added" : "title", descending: false }, by).descending]
    )));
    expect(start).toEqual({ lastOpened: true, title: false, circle: false, playTime: true, size: true, added: true });
    expect(nextLibrarySorting({ by: "title", descending: false }, "title")).toEqual({ by: "title", descending: true });
  });

  it("keeps the player's order, and reads one that no longer exists as the default", () => {
    expect(readLibrarySorting()).toEqual(defaultLibrarySorting);
    writeLibrarySorting({ by: "circle", descending: true });
    expect(readLibrarySorting()).toEqual({ by: "circle", descending: true });

    for (const by of ["files", "progress", "kind", 3, null]) {
      window.localStorage.setItem(KEY, JSON.stringify({ by, descending: false }));
      expect(readLibrarySorting()).toEqual(defaultLibrarySorting);
    }
    window.localStorage.setItem(KEY, JSON.stringify({ by: "added", descending: "yes" }));
    expect(readLibrarySorting()).toEqual({ by: "added", descending: true });
    window.localStorage.setItem(KEY, "not json");
    expect(readLibrarySorting()).toEqual(defaultLibrarySorting);
  });
});

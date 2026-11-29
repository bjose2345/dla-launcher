import { describe, expect, it } from "vitest";

import { availableUpdate } from "./gameUpdate";
import type { Installation } from "./types";

function installed(updateDate: string, version: string) {
  return {
    detection: { packageInspection: { catalogRelease: { romPosition: 0, romCount: 2, name: "x.zip", version, updateDate } } },
  } as unknown as Installation;
}

const unpacked = {};

describe("availableUpdate", () => {
  it("finds the catalog's newer release for an unpacked game", () => {
    expect(availableUpdate(installed("2026-11-12", "1.11"), unpacked, { date: "2026-12-01", version: "1.12" })).toEqual({
      installed: { day: "2026-11-12", version: "1.11" },
      newest: { day: "2026-12-01", version: "1.12" },
    });
    // A maker that numbers no versions: the days tell them apart.
    expect(availableUpdate(installed("2026-11-12T00:00:00Z", " "), unpacked, { date: "2026-12-01", version: null })).toEqual({
      installed: { day: "2026-11-12" },
      newest: { day: "2026-12-01" },
    });
  });

  it("goes by the release unpacked, whatever archive lies where the work was added from", () => {
    const updated = { version: { day: "2026-12-01", version: "1.12" } };
    expect(availableUpdate(installed("2026-11-12", "1.11"), updated, { date: "2026-12-01", version: "1.12" })).toBeNull();
    expect(availableUpdate(installed("2026-11-12", "1.11"), updated, { date: "2027-01-05", version: null })).toEqual({
      installed: { day: "2026-12-01", version: "1.12" },
      newest: { day: "2027-01-05" },
    });
  });

  it("offers none for the newest release, an unknown one, or a work that is not unpacked", () => {
    expect(availableUpdate(installed("2026-12-01", "1.12"), unpacked, { date: "2026-12-01", version: "1.12" })).toBeNull();
    expect(availableUpdate(installed("2026-12-01", "1.12"), unpacked, { date: "2026-11-12", version: "1.11" })).toBeNull();
    expect(availableUpdate(installed("", "1.11"), unpacked, { date: "2026-12-01", version: "1.12" })).toBeNull();
    expect(availableUpdate(installed("2026-11-12", "1.11"), unpacked, null)).toBeNull();
    expect(availableUpdate(installed("2026-11-12", "1.11"), null, { date: "2026-12-01", version: "1.12" })).toBeNull();
    expect(availableUpdate(
      { detection: { packageInspection: null } } as unknown as Installation,
      unpacked,
      { date: "2026-12-01", version: "1.12" },
    )).toBeNull();
    expect(availableUpdate(null, unpacked, { date: "2026-12-01", version: "1.12" })).toBeNull();
  });
});

import { describe, expect, it } from "vitest";

import {
  findingName,
  findingRelease,
  findingSection,
  findingWorkCodes,
  groupFindings,
  looksLikeWorkCode,
} from "./scanFindings";
import type { ScanFinding } from "./types";

function finding(overrides: Partial<ScanFinding>): ScanFinding {
  return {
    key: "directory:work",
    relativePath: "work",
    kind: "folder",
    state: "ready",
    workCode: "RJ01000001",
    candidates: [{ workCode: "RJ01000001", confidence: "exact" }],
    fileCount: 3,
    sizeBytes: 300,
    volumeCount: 0,
    incompleteSet: null,
    inLibrary: null,
    ignored: false,
    ...overrides,
  };
}

describe("scan findings", () => {
  it("lists each finding by what adding it needs", () => {
    expect(findingSection(finding({ state: "ready" }), false)).toBe("ready");
    expect(findingSection(finding({ state: "choose" }), false)).toBe("choose");
    expect(findingSection(finding({ state: "unknown" }), false)).toBe("unknown");
    expect(findingSection(finding({ state: "mixed" }), false)).toBe("blocked");
    expect(findingSection(finding({ state: "incomplete" }), false)).toBe("blocked");
  });

  it("moves works in the Library and ignored findings aside unless just acted on", () => {
    const added = finding({ inLibrary: { installationId: "installation-1", sameFiles: true, workCode: "RJ01000001" } });
    const ignored = finding({ key: "entry:old", ignored: true });

    expect(findingSection(added, false)).toBe("library");
    expect(findingSection(ignored, false)).toBe("ignored");
    expect(findingSection(added, true)).toBe("ready");

    const groups = groupFindings([added, ignored], new Set([added.key]));
    expect(groups.ready).toEqual([added]);
    expect(groups.ignored).toEqual([ignored]);
    expect(groups.library).toEqual([]);
  });

  it("lists an archive that is a newer version of a game in the Library first, and keeps it there", () => {
    const installed = { day: "2021-11-15", version: "1.02" };
    const inLibrary = { installationId: "installation-1", sameFiles: false, workCode: "RJ01000001", installed };
    const newer = finding({
      key: "entry:new",
      kind: "archive",
      release: { day: "2021-12-05", version: "1.03" },
      inLibrary: { ...inLibrary, update: true },
    });
    const older = finding({
      key: "entry:old",
      kind: "archive",
      release: { day: "2021-10-01" },
      inLibrary: { ...inLibrary, update: false },
    });
    const same = finding({ key: "entry:same", kind: "archive", release: installed, inLibrary });

    expect(findingRelease(newer)).toBe("newer");
    expect(findingRelease(older)).toBe("older");
    expect(findingRelease(same)).toBe("same");
    expect(findingRelease(finding({ kind: "archive", inLibrary }))).toBeNull();

    expect(findingSection(newer, false)).toBe("update");
    expect(findingSection(older, false)).toBe("library");
    // Once updated, the archive is no longer newer; its row stays to say so.
    const updated = { ...newer, inLibrary: { ...inLibrary, update: false } };
    const groups = groupFindings([updated, older], new Set([updated.key]), new Set([updated.key]));
    expect(groups.update).toEqual([updated]);
    expect(groups.library).toEqual([older]);
  });

  it("collects every named work once", () => {
    expect(findingWorkCodes([
      finding({}),
      finding({
        key: "directory:kanojo",
        workCode: null,
        state: "choose",
        candidates: [
          { workCode: "RJ01000003", confidence: "strong" },
          { workCode: "RJ01000001", confidence: "possible" },
        ],
      }),
    ])).toEqual(["RJ01000001", "RJ01000003"]);
  });

  it("names a finding by its folder, file or scanned folder", () => {
    expect(findingName(finding({ relativePath: "Games/KUMQUAT MOTHS" }), "D:\\Works")).toBe("KUMQUAT MOTHS");
    expect(findingName(finding({ relativePath: "" }), "D:\\Works\\RJ01000001")).toBe("RJ01000001");
  });

  it("recognises a typed work code", () => {
    expect(looksLikeWorkCode(" rj01000001 ")).toBe(true);
    expect(looksLikeWorkCode("kumquat")).toBe(false);
  });
});

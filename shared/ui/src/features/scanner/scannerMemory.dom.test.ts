// @vitest-environment jsdom

import { describe, expect, it } from "vitest";

import {
  forgetListed,
  markAutomaticScan,
  readScannerMemory,
  rememberListed,
  rememberSeen,
  unseenFindings,
} from "./scannerMemory";
import type { ScanFinding, ScanSessionView } from "./types";

describe("scanner memory", () => {
  it("keeps the newest complete library scan as the list to hold on screen", () => {
    rememberListed(sessionView("session-1", "completed"));
    rememberListed(sessionView("session-2", "running"));
    rememberListed(sessionView("session-3", "failed"));
    rememberListed({ ...sessionView("session-4", "completed"), session: {
      ...sessionView("session-4", "completed").session,
      options: { followSymlinks: false, hashPolicy: "candidate_archives", workerLimit: 4, purpose: "install" },
    } });

    expect(readScannerMemory().listed?.session.id).toBe("session-1");
  });

  it("forgets the kept list only while it is still the one named", () => {
    rememberListed(sessionView("session-1", "completed"));
    forgetListed("session-0");
    expect(readScannerMemory().listed?.session.id).toBe("session-1");

    forgetListed("session-1");
    expect(readScannerMemory().listed).toBeNull();
  });

  it("remembers the last eight scans the launcher started by itself", () => {
    for (let index = 1; index <= 10; index += 1) markAutomaticScan(`session-${index}`);

    expect(readScannerMemory().automatic).toEqual([
      "session-3", "session-4", "session-5", "session-6", "session-7", "session-8", "session-9", "session-10",
    ]);
  });

  it("remembers what was seen in the last four folders", () => {
    for (const root of ["root-1", "root-2", "root-3", "root-4", "root-5"]) rememberSeen(root, [`${root}:a`]);

    expect(Object.keys(readScannerMemory().seen)).toEqual(["root-2", "root-3", "root-4", "root-5"]);
    expect(readScannerMemory().seen["root-5"]).toEqual(["root-5:a"]);
  });

  it("reads a damaged record as empty", () => {
    window.localStorage.setItem("dla-launcher:scanner:v1", "{not json");
    expect(readScannerMemory()).toEqual({ automatic: [], listed: null, seen: {} });

    window.localStorage.setItem("dla-launcher:scanner:v1", JSON.stringify({ automatic: [1, "session-1"], listed: {}, seen: { "root-1": [2] } }));
    expect(readScannerMemory()).toEqual({ automatic: ["session-1"], listed: null, seen: {} });
  });

  it("counts as new only what was not seen, is not in the Library and is not ignored", () => {
    const findings = [
      finding("a"),
      finding("b"),
      finding("c", { inLibrary: { installationId: "installation-c", sameFiles: true, workCode: null } }),
      finding("d", { ignored: true }),
    ];

    expect(unseenFindings(findings, undefined)).toEqual([]);
    expect(unseenFindings(findings, ["a"]).map((item) => item.key)).toEqual(["b"]);
  });
});

function finding(key: string, overrides: Partial<ScanFinding> = {}): ScanFinding {
  return {
    key,
    relativePath: key,
    kind: "folder",
    state: "ready",
    workCode: null,
    candidates: [],
    fileCount: 1,
    sizeBytes: 1,
    volumeCount: 0,
    incompleteSet: null,
    inLibrary: null,
    ignored: false,
    ...overrides,
  };
}

function sessionView(id: string, status: ScanSessionView["session"]["status"]): ScanSessionView {
  return {
    root: {
      id: "root-1",
      platform: "linux",
      pathKey: "/home/developer/My Works",
      displayPath: "/home/developer/My Works",
      createdAt: "2026-12-08T09:00:00Z",
      updatedAt: "2026-12-08T09:00:00Z",
    },
    session: {
      id,
      rootId: "root-1",
      status,
      options: { followSymlinks: false, hashPolicy: "candidate_archives", workerLimit: 4, purpose: "library" },
      counters: {
        discoveredFiles: 0,
        discoveredDirectories: 0,
        inspectedFiles: 0,
        matched: 0,
        ambiguous: 0,
        unmatched: 0,
        recoverableErrors: 0,
      },
      startedAt: "2026-12-08T09:00:00Z",
      finishedAt: null,
      fatalErrorCode: null,
      fatalErrorMessage: null,
    },
  };
}

// @vitest-environment jsdom

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { LibraryCollection, type LibraryCollectionEntry } from "./LibraryCollection";
import type { Installation } from "./types";

vi.mock("./NowPlayingBars", () => ({ NowPlayingBars: () => null }));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("LibraryCollection", () => {
  it("lays out the grid when its first work arrives after an empty start", () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 1000, 400));
    const collection = (entries: LibraryCollectionEntry[]) => (
      <PresentationProvider>
        <LibraryCollection
          entries={entries}
          activatingInstallationId={null}
          selectedId={null}
          onSelect={() => undefined}
          onActivate={() => undefined}
          onManage={() => undefined}
          onOpenWork={() => undefined}
        />
      </PresentationProvider>
    );
    const { container, rerender } = render(collection([]));
    expect(container.querySelector(".library-collection-grid")).toBeNull();

    rerender(collection([entry("installation-1")]));

    const grid = container.querySelector<HTMLElement>(".library-collection-grid");
    expect(grid?.style.getPropertyValue("--library-grid-columns")).toBe("4");
  });

  it("keeps the play-time line on a card without play time, so that a row's buttons stand on one level", () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 1000, 400));
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(400);
    vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(400);
    const played = {
      ...entry("installation-1"),
      launchTotals: {
        installationId: "installation-1", launchCount: 2, totalDurationMs: 60_000, lastStartedAt: "2026-08-15T00:00:00Z",
      },
    };
    const cards = () => {
      const { container } = render(
        <PresentationProvider>
          <div className="library-page">
            <LibraryCollection
              entries={[played, entry("installation-2")]}
              activatingInstallationId={null}
              selectedId={null}
              onSelect={() => undefined}
              onActivate={() => undefined}
              onManage={() => undefined}
              onOpenWork={() => undefined}
            />
          </div>
        </PresentationProvider>,
      );
      return [...container.querySelectorAll(".library-collection-card")].map((card) => (
        [...card.children].map((part) => part.className || part.tagName).concat(
          [...card.querySelectorAll(".library-play-time")].map((line) => line.textContent ?? ""),
        )
      ));
    };
    const parts = ["library-collection-frame", "library-collection-copy", "FOOTER"];
    expect(cards()).toEqual([[...parts, "1 m2"], [...parts, ""]]);

    cleanup();
    window.localStorage.setItem("dla-launcher:presentation:v1", JSON.stringify({ showPlayTime: false }));
    expect(cards()).toEqual([parts, parts]);
    window.localStorage.clear();
  });
});

function entry(id: string): LibraryCollectionEntry {
  const installation = {
    id,
    scanRootId: null,
    rootPath: `/library/${id}`,
    platform: "linux",
    status: "ready",
    detection: {
      sourceScanSessionId: null,
      catalogIdentity: null,
      suggestedStatus: "ready",
      contentItems: [],
      launchCandidates: [],
      packageInspection: null,
    },
    overrides: {
      catalogIdentity: null,
      customTitle: "Arrival",
      preferredAction: null,
      contentItems: [],
      reviewedAt: "2026-08-15T00:00:00Z",
    },
    discoveredAt: "2026-08-15T00:00:00Z",
    updatedAt: "2026-08-15T00:00:00Z",
  } as Installation;
  return {
    installation,
    action: null,
    resume: null,
    latestLaunch: null,
    launchTotals: null,
    fileCount: 0,
    health: null,
  };
}

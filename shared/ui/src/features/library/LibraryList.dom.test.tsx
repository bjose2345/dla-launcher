// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import type { LibraryCollectionEntry } from "./LibraryCollection";
import { LibraryList } from "./LibraryTable";
import type { Installation } from "./types";

beforeEach(() => {
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 1000, 700));
  vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(700);
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(146);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  window.localStorage.clear();
});

const NOW = new Date().toISOString();

function entry(title: string, change: Partial<LibraryCollectionEntry> = {}): LibraryCollectionEntry {
  return {
    installation: {
      id: `id-${title}`,
      scanRootId: null,
      rootPath: `/library/${title}`,
      platform: "linux",
      status: "ready",
      detection: {
        sourceScanSessionId: null, catalogIdentity: null, suggestedStatus: "ready",
        contentItems: [], launchCandidates: [], packageInspection: null,
      },
      overrides: {
        catalogIdentity: null, customTitle: title, preferredAction: null, contentItems: [], reviewedAt: NOW,
      },
      discoveredAt: "2026-08-15T00:00:00Z",
      updatedAt: "2026-08-15T00:00:00Z",
    } as Installation,
    action: "launch_executable",
    resume: null,
    latestLaunch: null,
    launchTotals: null,
    fileCount: 0,
    health: null,
    ...change,
  };
}

function renderList(entries: LibraryCollectionEntry[]) {
  const onSelect = vi.fn();
  const onActivate = vi.fn();
  render(
    <PresentationProvider>
      <div className="library-page">
        <LibraryList
          entries={entries}
          activatingInstallationId={null}
          selectedId={entries[0]?.installation.id ?? null}
          onSelect={onSelect}
          onActivate={onActivate}
          onManage={() => undefined}
          onOpenWork={() => undefined}
        />
      </div>
    </PresentationProvider>,
  );
  return { onSelect, onActivate };
}

const titles = () => [...document.querySelectorAll(".library-list-title")].map((title) => title.textContent);
const facts = (title: string) => {
  const row = screen.getByRole("button", { name: title }).closest<HTMLElement>("article")!;
  return [...row.querySelectorAll(".library-list-fact, .library-list-place")].map((fact) => fact.textContent);
};
const played = (totalDurationMs: number) => ({
  installationId: "x", launchCount: 1, totalDurationMs, lastStartedAt: NOW,
});

describe("LibraryList", () => {
  it("shows what is known of a work and nothing for what is not", () => {
    renderList([
      entry("Played", { launchTotals: played(3_720_000), lastOpenedAt: NOW, sizeBytes: 1_800_000_000 }),
      entry("Read", {
        action: "read_images",
        lastOpenedAt: NOW,
        resume: {
          installationId: "x", action: "read_images", relativePath: "018.png",
          positionMs: 18, durationMs: 72, completed: false, updatedAt: NOW,
        },
      }),
      entry("Fresh"),
    ]);
    expect(facts("Played")).toEqual(["Last opened Today", "Play time 1 h 2 m", "Size 1.7 GiB"]);
    expect(facts("Read")).toEqual(["Last opened Today", "Progress 25%", "Image 18 of 72"]);
    expect(facts("Fresh")).toEqual(["Date added Aug 15, 2026"]);
  });

  it("sorts by size once a work has one, the works without a size last", () => {
    window.localStorage.setItem("dla-launcher:library-sort:v1", JSON.stringify({ by: "size", descending: true }));
    renderList([entry("Alpha"), entry("Beta")]);
    expect(screen.queryByRole("button", { name: /^Size/ })).toBeNull();
    expect(screen.getByRole("button", { name: "Last opened, descending" })).toBeTruthy();

    cleanup();
    renderList([entry("Alpha"), entry("Small", { sizeBytes: 0 }), entry("Big", { sizeBytes: 2048 })]);
    expect(titles()).toEqual(["Big", "Small", "Alpha"]);
    expect(facts("Small")).toContain("Size 0 B");
    fireEvent.click(screen.getByRole("button", { name: "Size, descending" }));
    expect(titles()).toEqual(["Small", "Big", "Alpha"]);
  });

  it("checks an add-on that is in its game and says which games run only on Windows", () => {
    const addonBase = {
      code: "RJ09000001", title: "本編", titleEnglish: "Sample Base", relationType: "dlc" as const, thumbnailUrls: [],
    };
    renderList([
      entry("In", { addonBase, inGame: true }),
      entry("Out", { addonBase }),
      entry("Locked", { windowsOnly: true }),
    ]);
    const about = (title: string) => screen.getByRole("button", { name: title }).closest<HTMLElement>("article")!;
    expect(within(about("In")).getByRole("img", { name: "DLC, installed" })).toBeTruthy();
    expect(within(about("Out")).queryByRole("img", { name: "DLC, installed" })).toBeNull();
    expect(within(about("Locked")).getByText("Windows only")).toBeTruthy();
    expect(screen.getAllByText("Windows only")).toHaveLength(1);
  });

  it("sorts with real buttons that say which order is on and which way it runs", () => {
    renderList([
      entry("Beta", { lastOpenedAt: "2026-08-10T00:00:00Z" }),
      entry("Alpha"),
      entry("Gamma", { lastOpenedAt: "2026-08-12T00:00:00Z", launchTotals: played(60_000) }),
    ]);
    const sorts = within(screen.getByRole("group", { name: "Sort by" }));
    const states = () => sorts.getAllByRole("button").map((button) => [button.textContent, button.getAttribute("aria-pressed")]);
    expect(states()).toEqual([
      ["Last opened, descending", "true"], ["Title", "false"], ["Circle", "false"], ["Play time", "false"], ["Date added", "false"],
    ]);
    expect(titles()).toEqual(["Gamma", "Beta", "Alpha"]);

    fireEvent.click(sorts.getByRole("button", { name: /^Last opened/ }));
    expect(titles()).toEqual(["Beta", "Gamma", "Alpha"]);
    fireEvent.click(sorts.getByRole("button", { name: "Title" }));
    expect(titles()).toEqual(["Alpha", "Beta", "Gamma"]);
    fireEvent.click(sorts.getByRole("button", { name: "Title, ascending" }));
    expect(titles()).toEqual(["Gamma", "Beta", "Alpha"]);

    cleanup();
    renderList([entry("Alpha"), entry("Gamma")]);
    expect(titles()).toEqual(["Gamma", "Alpha"]);
  });

  it("leaves play time out of the list where the player hides it, and out of its order", () => {
    window.localStorage.setItem("dla-launcher:presentation:v1", JSON.stringify({ showPlayTime: false }));
    window.localStorage.setItem("dla-launcher:library-sort:v1", JSON.stringify({ by: "playTime", descending: true }));
    renderList([entry("Played", { launchTotals: played(3_720_000), lastOpenedAt: NOW })]);
    expect(facts("Played")).toEqual(["Last opened Today"]);
    expect(screen.queryByRole("button", { name: /Play time/ })).toBeNull();
    expect(screen.getByRole("button", { name: "Last opened, descending" }).getAttribute("aria-pressed")).toBe("true");
  });

  it("names an add-on's game, keeps Play beside an update, and picks the work with a click on its row", () => {
    const game = entry("Game", { update: { day: "2026-12-12", version: "1.2" }, lastOpenedAt: NOW });
    const { onActivate, onSelect } = renderList([
      game,
      entry("Extra", {
        action: null,
        opensFolder: true,
        addonBase: { code: "RJ09000001", title: "本編", titleEnglish: "Sample Base", relationType: "dlc", thumbnailUrls: [] },
      }),
    ]);
    expect(screen.getByText("DLC for Sample Base")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Open folder: Extra" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Play: Game" }));
    expect(onActivate).toHaveBeenCalledWith(game);
    fireEvent.click(screen.getByRole("button", { name: "Update 1.2" }));
    expect(onSelect).toHaveBeenLastCalledWith("id-Game");
    fireEvent.click(screen.getByRole("button", { name: "Extra" }));
    expect(onSelect).toHaveBeenLastCalledWith("id-Extra");
    expect(screen.getByRole("button", { name: "Game" }).getAttribute("aria-current")).toBe("true");
    // The mark is the row's own: nothing in its button tells it from another row's.
    const [play, folder] = [...document.querySelectorAll(".library-list-action")];
    expect([play!.className, play!.hasAttribute("aria-current")]).toEqual([folder!.className, false]);
  });

  it("draws only the rows near the window, and says how many there are", () => {
    renderList(Array.from({ length: 60 }, (_, index) => entry(`Work ${String(index).padStart(2, "0")}`)));
    const rows = screen.getAllByRole("listitem");
    expect(rows.length).toBeGreaterThan(3);
    expect(rows.length).toBeLessThan(20);
    expect(rows[0]!.getAttribute("aria-setsize")).toBe("60");
    expect(rows[0]!.getAttribute("aria-posinset")).toBe("1");
  });
});

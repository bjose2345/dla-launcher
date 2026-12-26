// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import type { CatalogWork } from "../catalog";
import { LibraryCollection, type LibraryCollectionEntry } from "./LibraryCollection";
import { LibraryHomeBar } from "./LibraryHomeBar";
import { filedKinds, gamesOfAddons, groupAddons } from "./libraryGroups";
import { LibraryList } from "./LibraryTable";
import { libraryLensCounts } from "./libraryHome";
import type { Installation } from "./types";

vi.mock("./NowPlayingBars", () => ({ NowPlayingBars: () => null }));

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

function work(title: string, change: Partial<LibraryCollectionEntry> = {}): LibraryCollectionEntry {
  return {
    installation: {
      id: title, scanRootId: null, rootPath: `/library/${title}`, platform: "linux", status: "ready",
      detection: {
        sourceScanSessionId: null, catalogIdentity: { workCode: `code-${title}`, confidence: "exact", reasonCodes: [] },
        suggestedStatus: "ready", contentItems: [], launchCandidates: [], packageInspection: null,
      },
      overrides: {
        catalogIdentity: null, customTitle: title, preferredAction: null, contentItems: [],
        reviewedAt: "2026-08-15T00:00:00Z",
      },
      discoveredAt: "2026-08-15T00:00:00Z", updatedAt: "2026-08-15T00:00:00Z",
    } as unknown as Installation,
    action: "launch_executable", resume: null, latestLaunch: null, launchTotals: null, fileCount: 0, health: null,
    ...change,
  };
}

const addon = (title: string, game: string, change: Partial<LibraryCollectionEntry> = {}) => work(title, {
  action: null,
  opensFolder: true,
  addonBase: { code: `CODE-${game}`, title: game, titleEnglish: game, relationType: "dlc", thumbnailUrls: [] },
  ...change,
});

const named = (entries: LibraryCollectionEntry[]) => entries.map((entry) => (
  entry.addons ? [entry.installation.id, ...entry.addons.map((held) => held.installation.id)] : entry.installation.id
));
const all = () => true;

describe("grouping add-ons", () => {
  const group = (entries: LibraryCollectionEntry[], inGames = new Map<string, string>(), shown: (id: string) => boolean = all) => (
    named(groupAddons(entries, gamesOfAddons(entries, inGames, all), shown))
  );

  it("puts add-ons under the game the catalog names, and leaves the others alone", () => {
    expect(group([addon("One", "Game"), work("Game"), addon("Lost", "Missing"), addon("Two", "Game"), work("Other")]))
      .toEqual([["Game", "One", "Two"], "Lost", "Other"]);
  });

  it("follows the launcher's record of the game an add-on is in", () => {
    const entries = [work("Game"), work("Copy"), addon("One", "Game")];
    expect(group(entries, new Map([["One", "Copy"]]))).toEqual(["Game", ["Copy", "One"]]);
    expect(group(entries, new Map([["One", "gone"]]))).toEqual([["Game", "One"], "Copy"]);
  });

  it("puts an add-on of an add-on under the game of both, and never loses two that name each other", () => {
    expect(group([work("Game"), addon("One", "Game"), addon("Patch", "One")])).toEqual([["Game", "One", "Patch"]]);
    expect(group([addon("A", "B"), addon("B", "A")])).toEqual(["A", "B"]);
  });

  it("leaves out what the page does not show", () => {
    const entries = [work("Game"), addon("Song", "Game"), work("Hidden")];
    expect(group(entries, undefined, (id) => id !== "Hidden")).toEqual([["Game", "Song"]]);
  });

  it("files every entry under one tab, an add-on under its game's, so that the tabs add up", () => {
    const typed = (code: string) => ({ categories: [{ code, name: "", nameEnglish: "" }] }) as unknown as CatalogWork;
    const entries = [
      work("Game"),
      addon("Song", "Game", { action: "play_audio" }),
      addon("Cover", "Song", { action: "read_images" }),
      work("Voice", { action: "play_audio" }),
      addon("Voice pictures", "Voice", { action: "read_images" }),
      work("Unread", { action: null, work: typed("RPG") }),
      work("Riddle", { action: null }),
      addon("Lost song", "Missing", { action: "play_audio" }),
      addon("Lost voice", "Elsewhere", { action: null, work: typed("SOU") }),
    ];
    const games = gamesOfAddons(entries, new Map(), all);
    const kinds = filedKinds(entries, games, (code) => (code === "CODE-Missing" ? typed("ADV") : undefined));
    expect(Object.fromEntries(kinds)).toEqual({
      Game: "apps", Song: "apps", Cover: "apps", Voice: "audio", "Voice pictures": "audio", Unread: "apps",
      Riddle: "other", "Lost song": "apps", "Lost voice": "audio",
    });
    const top = groupAddons(entries, games, all);
    const { all: total, ...tabs } = Object.fromEntries(libraryLensCounts(top.map((entry) => kinds.get(entry.installation.id)!)));
    expect(tabs).toEqual({ apps: 3, audio: 2, other: 1 });
    expect(total).toBe(6);
  });
});

function Shown({ as: View, entries, first, calls }: {
  as: typeof LibraryList | typeof LibraryCollection;
  entries: LibraryCollectionEntry[];
  first: string;
  calls: { onSelect: (id: string) => void; onActivate: (entry: LibraryCollectionEntry) => void; onBrowse: (id: string) => void };
}) {
  const [selected, setSelected] = useState(first);
  return (
    <PresentationProvider>
      <button type="button" onClick={() => setSelected("Game")}>Feature the game</button>
      <button type="button" onClick={() => setSelected("Add-on 5")}>Feature the fifth</button>
      <div className="library-page">
        <View
          entries={entries}
          activatingInstallationId={null}
          selectedId={selected}
          onSelect={(id) => {
            calls.onSelect(id);
            setSelected(id);
          }}
          onActivate={calls.onActivate}
          onManage={() => undefined}
          onOpenWork={() => undefined}
          onBrowse={calls.onBrowse}
        />
      </div>
    </PresentationProvider>
  );
}

function show(as: typeof LibraryList | typeof LibraryCollection, count: number, first = "Other") {
  const calls = { onSelect: vi.fn(), onActivate: vi.fn(), onBrowse: vi.fn() };
  const addons = Array.from({ length: count }, (_, index) => addon(`Add-on ${index + 1}`, "Game", { inGame: index === 0 }));
  render(<Shown as={as} entries={[work("Game", { addons }), work("Other")]} first={first} calls={calls} />);
  return calls;
}

describe("a game's add-ons in the list", () => {
  const rows = () => within(screen.getByRole("list", { name: "Add-ons of Game" }));
  const titles = () => [...document.querySelectorAll(".library-addon-title")].map((title) => title.textContent);

  it("opens the folder and features the add-on, or only features it, and never starts anything", () => {
    const { onSelect, onActivate, onBrowse } = show(LibraryList, 2);
    fireEvent.click(rows().getByRole("button", { name: "Add-on 2" }));
    expect(onSelect).toHaveBeenLastCalledWith("Add-on 2");
    expect(onBrowse).not.toHaveBeenCalled();
    expect([...document.querySelectorAll("[data-selected]")].map((row) => row.className)).toEqual(["library-addon-row"]);
    fireEvent.click(rows().getByRole("button", { name: "Open folder: Add-on 1" }));
    expect(onSelect).toHaveBeenLastCalledWith("Add-on 1");
    expect(onBrowse).toHaveBeenCalledWith("Add-on 1");
    expect(rows().queryByRole("button", { name: /Play/ })).toBeNull();
    expect(onActivate).not.toHaveBeenCalled();
    expect(rows().getAllByRole("img", { name: "DLC, installed" })).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "Play: Game" }));
    expect(onActivate).toHaveBeenCalledTimes(1);
  });

  it("shows the first three of many, all at once on request, and the keyboard goes on at the fourth", () => {
    show(LibraryList, 30);
    expect(titles()).toEqual(["Add-on 1", "Add-on 2", "Add-on 3"]);
    const more = rows().getByRole("button", { name: "Show 27 more" });
    expect(more.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(more);
    expect(titles()).toHaveLength(30);
    expect(document.activeElement!.textContent).toBe("Add-on 4");
    fireEvent.click(rows().getByRole("button", { name: "Show less" }));
    expect(titles()).toHaveLength(3);
    expect(document.activeElement).toBe(rows().getByRole("button", { name: "Show 27 more" }));
  });

  it("has no button to show a single one", () => {
    show(LibraryList, 4);
    expect(titles()).toHaveLength(4);
    expect(rows().queryByRole("button", { name: /^Show/ })).toBeNull();
  });

  it("opens for a featured add-on that it hides, once", () => {
    show(LibraryList, 7);
    fireEvent.click(screen.getByRole("button", { name: "Feature the fifth" }));
    expect(titles()).toHaveLength(7);
    expect(rows().getByRole("button", { name: "Add-on 5" }).getAttribute("aria-current")).toBe("true");
    fireEvent.click(rows().getByRole("button", { name: "Show less" }));
    expect(titles()).toHaveLength(3);
    cleanup();

    show(LibraryList, 7, "Add-on 6");
    expect(titles()).toHaveLength(7);
    cleanup();
    show(LibraryList, 7, "Add-on 2");
    expect(titles()).toHaveLength(3);
  });

  it("sorts a game by its own value and its add-ons among themselves", () => {
    window.localStorage.setItem("dla-launcher:library-sort:v1", JSON.stringify({ by: "size", descending: true }));
    const calls = { onSelect: vi.fn(), onActivate: vi.fn(), onBrowse: vi.fn() };
    render(
      <Shown
        as={LibraryList}
        entries={[
          work("Game", {
            sizeBytes: 10,
            addons: [addon("Small", "Game", { sizeBytes: 5 }), addon("Huge", "Game", { sizeBytes: 9_000 })],
          }),
          work("Other", { sizeBytes: 20 }),
        ]}
        first="Other"
        calls={calls}
      />,
    );
    expect([...document.querySelectorAll(".library-list-title, .library-addon-title")].map((title) => title.textContent))
      .toEqual(["Other", "Game", "Huge", "Small"]);
  });
});

describe("a game's add-ons in the grid", () => {
  const card = () => document.querySelector<HTMLElement>(".library-collection-card")!;
  const front = () => card().querySelector(".library-collection-copy strong")!.textContent;
  const next = () => card().querySelector<HTMLButtonElement>(".library-stack-next")!;

  it("turns through the add-ons and back to the game, whose Play stays", () => {
    const { onSelect, onActivate } = show(LibraryCollection, 2);
    expect(document.querySelectorAll(".library-collection-card")).toHaveLength(2);
    expect(next().textContent).toBe("2 add-ons, Next card: Add-on 1");
    const seen = [front()];
    next().focus();
    for (let turn = 0; turn < 3; turn += 1) {
      fireEvent.click(next());
      expect(document.activeElement).toBe(next());
      seen.push(front());
    }
    expect(seen).toEqual(["Game", "Add-on 1", "Add-on 2", "Game"]);
    expect(onSelect).not.toHaveBeenCalled();

    fireEvent.click(next());
    expect(next().textContent).toBe("1 / 2, Next card: Add-on 2");
    expect(within(card()).getByRole("status").textContent).toBe("Add-on 1");
    expect(card().querySelector(".library-collection-meta")!.textContent).toBe("DLC for Game");
    expect(card().querySelector("[data-depth='0'] .library-collection-state")).toBeNull();
    fireEvent.click(within(card()).getByRole("button", { name: "Play: Game" }));
    expect(onActivate.mock.calls[0]![0].installation.id).toBe("Game");
  });

  it("lets only the front card be reached, and draws four of many", () => {
    show(LibraryCollection, 30);
    const covers = () => [...card().querySelectorAll<HTMLElement>(".library-collection-cover")];
    expect(covers().map((cover) => [cover.dataset.depth, cover.hasAttribute("inert")])).toEqual([
      ["0", false], ["1", true], ["2", true], ["3", true],
    ]);
    fireEvent.click(next());
    const leaving = covers().filter((cover) => cover.classList.contains("is-leaving"));
    expect(leaving).toHaveLength(1);
    expect(covers()).toHaveLength(5);
    fireEvent(leaving[0]!, new Event("AnimationEvent" in window ? "animationend" : "webkitAnimationEnd", { bubbles: true }));
    expect(covers()).toHaveLength(4);
    fireEvent.click(next());
    fireEvent.click(next());
    expect(front()).toBe("Add-on 3");
    expect(covers().filter((cover) => cover.classList.contains("is-leaving"))).toHaveLength(1);
    expect(covers().filter((cover) => cover.dataset.depth === "0")).toHaveLength(1);
  });

  it("turns to the featured add-on, and stays free to turn on", () => {
    const { onSelect } = show(LibraryCollection, 7, "Add-on 2");
    expect(front()).toBe("Add-on 2");
    expect(card().querySelector("[aria-current]")!.getAttribute("data-depth")).toBe("0");
    fireEvent.click(screen.getByRole("button", { name: "Feature the fifth" }));
    expect(front()).toBe("Add-on 5");
    fireEvent.click(next());
    expect(front()).toBe("Add-on 6");
    expect(card().querySelector(".library-collection-cover[aria-current]")).toBeNull();
    fireEvent.click(card().querySelector("[data-depth='0']")!);
    expect(onSelect).toHaveBeenLastCalledWith("Add-on 6");
    fireEvent.click(screen.getByRole("button", { name: "Feature the game" }));
    expect(front()).toBe("Game");
  });

  it("offers the folder of the add-on in front in its menu", () => {
    const { onBrowse } = show(LibraryCollection, 1);
    expect(next().textContent).toBe("1 add-on, Next card: Add-on 1");
    fireEvent.click(next());
    fireEvent.click(within(card()).getByRole("button", { name: "More for Add-on 1" }));
    expect(screen.queryByRole("menuitem", { name: "Browse files…" })).toBeNull();
    fireEvent.click(screen.getByRole("menuitem", { name: "Open folder" }));
    expect(onBrowse).toHaveBeenCalledWith("Add-on 1");
  });

  it("lists all add-ons, and gives the focus back however the keyboard leaves", () => {
    const { onSelect, onBrowse, onActivate } = show(LibraryCollection, 30);
    const button = () => within(card()).getByRole("button", { name: "Show all add-ons" });
    const open = () => {
      fireEvent.click(button());
      return screen.getByRole("dialog", { name: "Add-ons of Game" });
    };
    const list = open();
    expect(button().getAttribute("aria-expanded")).toBe("true");
    expect(within(list).getAllByRole("listitem")).toHaveLength(30);
    expect(within(list).queryByRole("button", { name: /Play/ })).toBeNull();
    const focused = () => document.activeElement!.getAttribute("title");
    expect(focused()).toBe("Add-on 1");
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(focused()).toBe("Add-on 2");
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    expect(focused()).toBe("Add-on 30");
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(button());

    open();
    fireEvent.keyDown(document.activeElement!, { key: "Tab", shiftKey: true });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(button());

    fireEvent.click(within(open()).getByRole("button", { name: /^Add-on 9/ }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(button());
    expect(front()).toBe("Add-on 9");
    expect(onSelect).toHaveBeenLastCalledWith("Add-on 9");
    expect(onBrowse).not.toHaveBeenCalled();

    const again = open();
    expect(focused()).toBe("Add-on 9");
    fireEvent.click(within(again).getByRole("button", { name: "Open folder: Add-on 12" }));
    expect(onBrowse).toHaveBeenCalledWith("Add-on 12");
    expect(onSelect).toHaveBeenLastCalledWith("Add-on 12");
    expect(onActivate).not.toHaveBeenCalled();
  });

  it("keeps the card in front while its row is recycled", async () => {
    const calls = { onSelect: vi.fn(), onActivate: vi.fn(), onBrowse: vi.fn() };
    const others = Array.from({ length: 80 }, (_, index) => work(`Other ${index}`));
    render(
      <Shown
        as={LibraryCollection}
        entries={[work("Game", { addons: [addon("Add-on 1", "Game")] }), ...others]}
        first="Other 0"
        calls={calls}
      />,
    );
    fireEvent.click(next());
    expect(front()).toBe("Add-on 1");
    const page = document.querySelector<HTMLElement>(".library-page")!;
    const scroll = (top: number) => act(async () => {
      page.scrollTop = top;
      fireEvent.scroll(page);
    });
    await scroll(2_000);
    expect(document.querySelector(".library-stack-next")).toBeNull();
    await scroll(0);
    expect(front()).toBe("Add-on 1");
    expect(card().querySelector(".is-leaving")).toBeNull();
  });
});

describe("the count of the bar", () => {
  it.each([
    [6, 10, "6 works and 10 add-ons installed"],
    [1, 1, "1 work and 1 add-on installed"],
    [6, 0, "6 works installed"],
    [0, 2, "0 works and 2 add-ons installed"],
    [0, 0, ""],
    [null, 0, ""],
  ])("names %s works and %s add-ons", (count, addons, says) => {
    render(
      <PresentationProvider>
        <LibraryHomeBar count={count} addons={addons} view="list" onView={() => undefined} refreshing={false} onRefresh={() => undefined} />
      </PresentationProvider>,
    );
    expect(document.querySelector(".library-home-count")!.textContent).toBe(says);
  });
});

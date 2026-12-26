// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, onTestFinished, vi } from "vitest";

import type { CatalogDetailGateway } from "../catalog";
import { ScanInstallActivity } from "../scanner/ScanInstallActivity";
import type { ScanInstall, ScanInstallGateway, ScanInstallView } from "../scanner/types";
import type { TranslationGateway } from "../translation/types";
import type { AndroidAppGateway, AndroidAppView } from "../../android-package";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { ReaderProvider } from "./ReaderProvider";
import { LibraryPage } from "./LibraryPage";
import { MediaPlaybackProvider, useMediaPlayback } from "./MediaPlaybackProvider";
import type {
  AddonGameProgress,
  AddonGameView,
  AddonPlace,
  GameAddon,
  GameFixProgress,
  GameFixView,
  Installation,
  LaunchActionKind,
  LaunchActivity,
  LibraryAddonGame,
  LibraryGateway,
  LibraryShelves,
  MediaResume,
  MediaSession,
  MediaSessionItem,
  PersonalizedRecommendationItem,
  PlacedAddon,
  PreparedPackageInstallation,
} from "./types";

afterEach(() => {
  cleanup();
  window.localStorage.clear();
});

describe("LibraryPage data loading", () => {
  it("loads preparation and catalog metadata through one batch call each", async () => {
    const installations = [
      installation("installation-1", "RJ00000001"),
      installation("installation-2", "RJ00000002"),
    ];
    const readPreparedPackage = vi.fn();
    const readPreparedPackages = vi.fn().mockResolvedValue([]);
    const readCatalogWork = vi.fn();
    const readCatalogWorks = vi.fn().mockResolvedValue([]);
    const shelves: LibraryShelves = {
      installations,
      recent: [],
      continueItems: [],
      neverLaunched: [],
      unfinished: [],
      launchTotals: [],
    };
    const gateway = {
      readShelves: vi.fn().mockResolvedValue(shelves),
      listRecentLaunches: vi.fn().mockResolvedValue([]),
      readLocalPersonalization: vi.fn().mockResolvedValue({
        favorites: [],
        becauseYou: [],
        voiceMix: [],
        activityWorkCount: 0,
        voiceActivityWorkCount: 0,
        becauseYouMinimum: 2,
        voiceMixMinimum: 2,
      }),
      readPreparedPackage,
      readPreparedPackages,
      mediaAssetUrl: vi.fn().mockReturnValue(""),
    } as unknown as LibraryGateway;
    const catalogGateway = {
      read: readCatalogWork,
      readWorks: readCatalogWorks,
    } as unknown as CatalogDetailGateway;
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });

    render(
      <QueryClientProvider client={client}>
        <PresentationProvider>
          <KeyBindingsProvider>
            <MediaPlaybackProvider gateway={gateway}>
              <ReaderProvider gateway={gateway}>
                <LibraryPage
                  gateway={gateway}
                  catalogGateway={catalogGateway}
                  onManage={vi.fn()}
                  onOpenMedia={vi.fn()}
                  onOpenWork={vi.fn()}
                />
              </ReaderProvider>
            </MediaPlaybackProvider>
          </KeyBindingsProvider>
        </PresentationProvider>
      </QueryClientProvider>,
    );

    await waitFor(() => {
      expect(readPreparedPackages).toHaveBeenCalledWith(["installation-1", "installation-2"]);
      expect(readCatalogWorks).toHaveBeenCalledWith(["RJ00000001", "RJ00000002"]);
    });
    expect(readPreparedPackage).not.toHaveBeenCalled();
    expect(readCatalogWork).not.toHaveBeenCalled();
  });

  it("shows and explicitly launches a certificate-bound Android Library entry", async () => {
    const shelves: LibraryShelves = {
      installations: [],
      recent: [],
      continueItems: [],
      neverLaunched: [],
      unfinished: [],
      launchTotals: [],
    };
    const gateway = {
      readShelves: vi.fn().mockResolvedValue(shelves),
      listRecentLaunches: vi.fn().mockResolvedValue([]),
      readLocalPersonalization: vi.fn().mockResolvedValue({
        favorites: [], becauseYou: [], voiceMix: [], activityWorkCount: 0,
        voiceActivityWorkCount: 0, becauseYouMinimum: 2, voiceMixMinimum: 2,
      }),
      readPreparedPackages: vi.fn().mockResolvedValue([]),
      mediaAssetUrl: vi.fn().mockReturnValue(""),
    } as unknown as LibraryGateway;
    const item = androidAppView();
    const androidGateway: AndroidAppGateway = {
      list: vi.fn().mockResolvedValue([item]),
      associateInstalled: vi.fn().mockResolvedValue(item),
      launch: vi.fn().mockResolvedValue({
        ...item,
        association: { ...item.association, launchCount: 1 },
      }),
      remove: vi.fn().mockResolvedValue(undefined),
    };
    const catalogGateway = {
      readWorks: vi.fn().mockResolvedValue([]),
    } as unknown as CatalogDetailGateway;
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });

    render(
      <QueryClientProvider client={client}>
        <PresentationProvider>
          <KeyBindingsProvider>
            <MediaPlaybackProvider gateway={gateway}>
              <ReaderProvider gateway={gateway}>
                <LibraryPage
                  gateway={gateway}
                  androidAppGateway={androidGateway}
                  catalogGateway={catalogGateway}
                  onManage={vi.fn()}
                  onOpenMedia={vi.fn()}
                  onOpenWork={vi.fn()}
                  onReinstallAndroidApp={vi.fn()}
                />
              </ReaderProvider>
            </MediaPlaybackProvider>
          </KeyBindingsProvider>
        </PresentationProvider>
      </QueryClientProvider>,
    );

    expect(await screen.findByRole("heading", { name: "Android apps" })).toBeTruthy();
    expect(screen.getByText("Installed and ready")).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Your library is empty" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Open app" }));
    await waitFor(() => expect(androidGateway.launch).toHaveBeenCalledWith(item.association.id));
  });
});

describe("Library executable actions", () => {
  it("launches a prepared executable from Recent with its button instead of opening its review", async () => {
    const onManage = vi.fn();
    const { gateway } = renderExecutableLibrary({ onManage });

    const recent = (await screen.findByRole("heading", { name: "Recent" })).closest("section");
    expect(recent).toBeTruthy();
    await screen.findByRole("button", { name: "Play" });
    fireEvent.click(within(recent!).getByRole("button", { name: /^Play: / }));

    await waitFor(() => expect(gateway.launchInstallation).toHaveBeenCalledWith("installation-app"));
    expect(onManage).not.toHaveBeenCalled();
  });

  it("selects a shelf card into the featured spot without launching it", async () => {
    const onManage = vi.fn();
    const { gateway } = renderExecutableLibrary({ onManage });

    const recent = (await screen.findByRole("heading", { name: "Recent" })).closest("section");
    expect(recent).toBeTruthy();
    const card = within(recent!).getByRole("button", { name: /^(?!More for |Play: )[\s\S]*RJ00000003/ });
    await screen.findByRole("button", { name: "Play" });
    fireEvent.click(card);

    await waitFor(() => expect(card.getAttribute("aria-current")).toBe("true"));
    expect(gateway.launchInstallation).not.toHaveBeenCalled();
    expect(onManage).not.toHaveBeenCalled();
  });

  it("offers Edit details, Browse files and Remove from Library in the work's menu", async () => {
    const onManage = vi.fn();
    const { gateway } = renderExecutableLibrary({ onManage });

    const menus = await screen.findAllByRole("button", { name: /^More for / });
    fireEvent.click(menus[0]!);
    expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
      "Edit details…",
      "Browse files…",
      "Remove from Library…",
    ]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Edit details…" }));
    expect(onManage).toHaveBeenCalledWith("installation-app", "general");

    fireEvent.click(menus[0]!);
    fireEvent.click(screen.getByRole("menuitem", { name: "Browse files…" }));
    expect(gateway.openInstallationFolder).toHaveBeenCalledWith("installation-app");

    fireEvent.click(menus[0]!);
    fireEvent.click(screen.getByRole("menuitem", { name: "Remove from Library…" }));
    expect(onManage).toHaveBeenCalledWith("installation-app", "files");
  });

  it("shows a played game's time by Play and its product format in place of its kind and file count", async () => {
    const { gateway } = renderExecutableLibrary({ played: true, english: true });

    const feature = await screen.findByRole("region", { name: "Ready when you are" });
    expect(await within(feature).findByText("1 h 57 m played")).toBeTruthy();
    expect(within(feature).getByText(/^Last played Aug 26, 2026 · 4 times$/)).toBeTruthy();
    expect(await within(feature).findByText("English")).toBeTruthy();
    expect(await within(feature).findByText("Adventure")).toBeTruthy();
    expect([...feature.querySelectorAll(".library-feature-meta > span")].map((chip) => chip.textContent)).toEqual([
      "Adventure",
      "2026",
      "English",
      "RJ00000003",
    ]);

    const menu = within(feature).getByRole("button", { name: /^More for / });
    fireEvent.click(menu);
    expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
      "Catalog page",
      "Edit details…",
      "Browse files…",
      "Hide play time",
      "Reset play time…",
      "Remove from Library…",
    ]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Reset play time…" }));
    expect(gateway.resetPlayTime).not.toHaveBeenCalled();
    fireEvent.click(within(feature).getByRole("button", { name: "Reset" }));
    await waitFor(() => expect(gateway.resetPlayTime).toHaveBeenCalledWith("installation-app"));

    fireEvent.click(menu);
    fireEvent.click(screen.getByRole("menuitem", { name: "Hide play time" }));
    expect(within(feature).queryByText("1 h 57 m played")).toBeNull();
    fireEvent.click(menu);
    expect(screen.getByRole("menuitem", { name: "Show play time" })).toBeTruthy();
  });

  it("says on the featured card that a game runs only on Windows, by a chip and by Play, and keeps Play", async () => {
    const readWindowsOnly = vi.fn().mockResolvedValue(true);
    renderExecutableLibrary({ played: true, readWindowsOnly });

    const feature = await screen.findByRole("region", { name: "Ready when you are" });
    await within(feature).findByText("Windows only");
    await within(feature).findByText("Adventure");
    expect([...feature.querySelectorAll(".library-feature-meta > span")].map((chip) => chip.textContent)).toEqual([
      "Adventure",
      "2026",
      "RJ00000003",
      "Windows only",
    ]);
    const notes = feature.querySelector<HTMLElement>(".library-feature-notes")!;
    const notice = within(notes).getByRole("status");
    expect(notice.querySelector("strong")?.textContent).toBe("Not supported on Linux");
    expect(notice.querySelector("p")?.textContent).toBe("This game runs only on Windows.");
    expect(notice.querySelector("button")).toBeNull();
    const play = within(feature).getByRole("button", { name: "Play" }) as HTMLButtonElement;
    expect(play.disabled).toBe(false);
    expect(readWindowsOnly).toHaveBeenCalledTimes(1);
    expect(readWindowsOnly).toHaveBeenCalledWith("installation-app");
  });

  /** Keeps the quarter second the card waits for an answer from ending by itself. */
  const holdQuarterSecond = () => {
    const setTimer = window.setTimeout.bind(window);
    const clearTimer = window.clearTimeout.bind(window);
    const held = new Map<number, () => void>();
    let next = 0;
    const timers = vi.spyOn(window, "setTimeout").mockImplementation(((run: () => void, delay?: number, ...rest: unknown[]) => {
      if (delay !== 250) return setTimer(run, delay, ...rest);
      next -= 1;
      const id = next;
      held.set(id, run);
      return id;
    }) as typeof window.setTimeout);
    const clears = vi.spyOn(window, "clearTimeout").mockImplementation(((id?: number) => {
      if (id === undefined || !held.delete(id)) clearTimer(id);
    }) as typeof window.clearTimeout);
    onTestFinished(() => {
      timers.mockRestore();
      clears.mockRestore();
    });
    return () => act(() => {
      const due = [...held.values()];
      held.clear();
      expect(due).toHaveLength(1);
      due[0]!();
    });
  };

  it("draws the featured card's text only once the answer is in, so the chip and notice never move it", async () => {
    holdQuarterSecond();
    let answer: (windowsOnly: boolean) => void = () => undefined;
    const readWindowsOnly = vi.fn().mockReturnValue(new Promise<boolean>((resolve) => { answer = resolve; }));
    renderExecutableLibrary({ readWindowsOnly });

    const feature = await screen.findByRole("region", { name: "Ready when you are" });
    const copy = feature.querySelector(".library-feature-copy")!;
    await waitFor(() => expect(readWindowsOnly).toHaveBeenCalledWith("installation-app"));
    expect(copy.hasAttribute("data-settling")).toBe(true);
    expect(copy.getAttribute("aria-busy")).toBe("true");

    act(() => answer(true));
    await waitFor(() => expect(copy.hasAttribute("data-settling")).toBe(false));
    expect(within(feature).getByText("Windows only")).toBeTruthy();
    expect(within(feature).getByText("Not supported on Linux")).toBeTruthy();
  });

  it("keeps the featured work on screen until the next one's answer is in, and gives up waiting after a quarter second", async () => {
    const endQuarterSecond = holdQuarterSecond();
    const answers = new Map<string, (windowsOnly: boolean) => void>();
    const readWindowsOnly = vi.fn((installationId: string) => (
      installationId === "installation-app"
        ? Promise.resolve(false)
        : new Promise<boolean>((resolve) => { answers.set(installationId, resolve); })
    ));
    renderExecutableLibrary({ readWindowsOnly, second: true });

    const feature = await screen.findByRole("region", { name: "Ready when you are" });
    await waitFor(() => expect(within(feature).getByRole("heading", { level: 2 }).textContent).toBe("RJ00000003"));
    await waitFor(() => expect(feature.querySelector(".library-feature-copy[data-settling]")).toBeNull());
    const never = (await screen.findByRole("heading", { name: "Not opened yet" })).closest("section")!;
    fireEvent.click(within(never).getByRole("button", { name: /^(?!More for |Play: )[\s\S]*RJ00000004/ }));

    await waitFor(() => expect(readWindowsOnly).toHaveBeenCalledWith("installation-two"));
    expect(within(feature).getByRole("heading", { level: 2 }).textContent).toBe("RJ00000003");
    act(() => answers.get("installation-two")!(true));
    await waitFor(() => expect(within(feature).getByRole("heading", { level: 2 }).textContent).toBe("RJ00000004"));
    expect(within(feature).getByText("Windows only")).toBeTruthy();
    expect(readWindowsOnly).toHaveBeenCalledTimes(2);

    cleanup();
    const silent = vi.fn().mockReturnValue(new Promise<boolean>(() => undefined));
    renderExecutableLibrary({ readWindowsOnly: silent });
    const late = await screen.findByRole("region", { name: "Ready when you are" });
    expect(late.querySelector(".library-feature-copy")!.hasAttribute("data-settling")).toBe(true);
    endQuarterSecond();
    expect(late.querySelector(".library-feature-copy")!.hasAttribute("data-settling")).toBe(false);
    expect(within(late).queryByText("Windows only")).toBeNull();
  });

  it("launches a prepared executable from Not opened yet with its button instead of opening its review", async () => {
    const onManage = vi.fn();
    const { gateway } = renderExecutableLibrary({ onManage, shelf: "never" });

    const neverLaunched = (await screen.findByRole("heading", { name: "Not opened yet" }))
      .closest("section");
    expect(neverLaunched).toBeTruthy();
    fireEvent.click(await within(neverLaunched!).findByRole("button", { name: /^Play: / }));

    await waitFor(() => expect(gateway.launchInstallation).toHaveBeenCalledWith("installation-app"));
    expect(onManage).not.toHaveBeenCalled();
  });

  it("coalesces repeated executable activation while launch is pending", async () => {
    let resolveLaunch: ((activity: LaunchActivity) => void) | undefined;
    const launchResult = new Promise<LaunchActivity>((resolve) => {
      resolveLaunch = resolve;
    });
    const { gateway } = renderExecutableLibrary({ launchResult });

    const recent = (await screen.findByRole("heading", { name: "Recent" })).closest("section");
    expect(recent).toBeTruthy();
    const arrow = within(recent!).getByRole("button", { name: /^Play: / });
    await screen.findByRole("button", { name: "Play" });
    fireEvent.click(arrow);
    await waitFor(() => expect(gateway.launchInstallation).toHaveBeenCalledTimes(1));
    fireEvent.click(arrow);

    expect(gateway.launchInstallation).toHaveBeenCalledTimes(1);
    resolveLaunch?.(executableActivity("running"));
    await waitFor(() => expect(arrow.getAttribute("disabled")).not.toBeNull());
  });

  it("says to wait, in the player's words, when Play is refused while an update changes the game", async () => {
    const launchResult = Promise.reject("held_by_update");
    launchResult.catch(() => undefined);
    renderExecutableLibrary({ launchResult });

    fireEvent.click(await screen.findByRole("button", { name: "Play" }));
    expect((await screen.findByRole("alert")).textContent).toBe("Wait for the update to finish.");
  });

  it("preserves the media action recorded by a Recent shelf item", async () => {
    const onOpenMedia = vi.fn();
    const { gateway } = renderExecutableLibrary({
      onOpenMedia,
      recentAction: "play_video",
    });

    const recent = (await screen.findByRole("heading", { name: "Recent" })).closest("section");
    expect(recent).toBeTruthy();
    fireEvent.click(within(recent!).getByRole("button", { name: /^Watch: / }));

    await waitFor(() => expect(onOpenMedia).toHaveBeenCalledWith("installation-app"));
    expect(gateway.launchInstallation).not.toHaveBeenCalled();
  });

  it("turns Play into Stop while the executable launch is active", async () => {
    const { gateway } = renderExecutableLibrary({ running: true });

    const stop = await screen.findByRole("button", { name: "Stop" });
    fireEvent.click(stop);
    await waitFor(() => expect(gateway.stopLaunch).toHaveBeenCalledWith("launch-app"));
    expect(gateway.launchInstallation).not.toHaveBeenCalled();
  });

  it("polls launch status without reloading shelves until the app exits", async () => {
    vi.useFakeTimers();
    try {
      const { readShelves, listRecentLaunches } = renderExecutableLibrary({ running: true });

      await vi.waitFor(() => expect(readShelves).toHaveBeenCalledTimes(1));
      await vi.waitFor(() => expect(listRecentLaunches).toHaveBeenCalledTimes(1));

      await act(async () => {
        await vi.advanceTimersByTimeAsync(800);
      });

      expect(listRecentLaunches).toHaveBeenCalledTimes(2);
      expect(readShelves).toHaveBeenCalledTimes(1);
      expect((screen.getByRole("button", { name: "Refresh" }) as HTMLButtonElement).disabled)
        .toBe(false);

      listRecentLaunches.mockResolvedValue([executableActivity("exited")]);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(800);
      });

      await vi.waitFor(() => expect(readShelves).toHaveBeenCalledTimes(2));
    } finally {
      cleanup();
      vi.useRealTimers();
    }
  });
});

describe("Library fixes", () => {
  const nothing: GameFixView = {
    installationId: "installation-app",
    offer: null,
    applied: null,
    unfinished: false,
    checked: true,
    working: null,
  };
  const letterA = { day: "2026-08-01", letter: "A" };
  const letterB = { day: "2026-08-01", letter: "B" };

  function progress(overrides: Partial<GameFixProgress> = {}): GameFixProgress {
    return {
      operationId: "fix-1",
      installationId: "installation-app",
      action: "apply",
      stage: "checking",
      code: null,
      setBack: 0,
      left: 0,
      turnedOff: [],
      ...overrides,
    };
  }

  /** The fix methods of a desktop gateway; `send` stands for the shell's progress events. */
  function fixGateway(views: GameFixView[], answer: GameFixProgress = progress()) {
    let listener: (progress: GameFixProgress) => void = () => undefined;
    let read = 0;
    const gateway = {
      readGameFix: vi.fn(() => Promise.resolve(views[Math.min(read++, views.length - 1)]!)),
      applyGameFix: vi.fn().mockResolvedValue(answer),
      undoGameFix: vi.fn().mockResolvedValue({ ...answer, operationId: "fix-2", action: "undo" }),
      subscribeGameFixProgress: vi.fn((next: (progress: GameFixProgress) => void) => {
        listener = next;
        return Promise.resolve(() => undefined);
      }),
    };
    const send = (next: GameFixProgress) => act(() => listener(next));
    return { gateway, send };
  }

  async function featured() {
    const feature = await screen.findByRole("region", { name: "Ready when you are" });
    await waitFor(() => expect(feature.querySelector(".library-feature-copy[data-settling]")).toBeNull());
    return feature;
  }

  const notice = (feature: HTMLElement) => feature.querySelector<HTMLElement>(".game-update-notice");
  const chips = (feature: HTMLElement) => [...feature.querySelectorAll(".library-feature-meta > span")]
    .map((chip) => chip.textContent);

  async function menuItems() {
    const menus = await screen.findAllByRole("button", { name: /^More for / });
    fireEvent.click(menus[0]!);
    const items = screen.getAllByRole("menuitem").map((item) => item.textContent);
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    return items;
  }

  it("offers a listed fix under Play, applies it on one click, then shows the chip and Remove fix in the menu", async () => {
    const applied = { ...nothing, applied: letterA };
    const { gateway, send } = fixGateway([{ ...nothing, offer: letterA }, applied, { ...nothing, offer: letterA }]);
    renderExecutableLibrary({ fix: gateway });

    const feature = await featured();
    await waitFor(() => expect(notice(feature)).not.toBeNull());
    const offer = notice(feature)!;
    expect(offer.getAttribute("role")).toBe("status");
    expect(offer.querySelector("strong")?.textContent).toBe("Fix available");
    expect(offer.querySelector("p")?.textContent).toBe("Replaces some game files. You can remove it any time.");
    fireEvent.click(within(offer).getByRole("button", { name: "Apply fix" }));
    await waitFor(() => expect(gateway.applyGameFix).toHaveBeenCalledWith("installation-app", "A"));
    await waitFor(() => expect(notice(feature)?.querySelector("strong")?.textContent).toBe("Applying fix…"));
    expect(notice(feature)!.querySelector(".app-spin")).not.toBeNull();
    expect(notice(feature)!.querySelector("button")).toBeNull();
    expect(chips(feature)).not.toContain("Fix applied");

    send(progress({ stage: "downloading" }));
    send(progress({ stage: "done" }));
    await waitFor(() => expect(chips(feature)).toContain("Fix applied"));
    expect(gateway.readGameFix).toHaveBeenCalledTimes(2);
    expect(notice(feature)).toBeNull();
    expect(await menuItems()).toContain("Remove fix");

    const menus = await screen.findAllByRole("button", { name: /^More for / });
    fireEvent.click(menus[0]!);
    fireEvent.click(screen.getByRole("menuitem", { name: "Remove fix" }));
    await waitFor(() => expect(gateway.undoGameFix).toHaveBeenCalledWith("installation-app"));
    await waitFor(() => expect(notice(feature)?.querySelector("strong")?.textContent).toBe("Removing fix…"));
    expect(await menuItems()).not.toContain("Remove fix");

    send(progress({ operationId: "fix-2", action: "undo", stage: "done" }));
    await waitFor(() => expect(notice(feature)?.querySelector("strong")?.textContent).toBe("Fix available"));
    expect(chips(feature)).not.toContain("Fix applied");
    expect(gateway.applyGameFix).toHaveBeenCalledTimes(1);
  });

  it("keeps a finished job on screen until the view is read again, never the offer it answered", async () => {
    let answer: (view: GameFixView) => void = () => undefined;
    const { gateway, send } = fixGateway([{ ...nothing, offer: letterA }]);
    gateway.readGameFix
      .mockImplementationOnce(() => Promise.resolve({ ...nothing, offer: letterA }))
      .mockImplementationOnce(() => new Promise<GameFixView>((resolve) => { answer = resolve; }));
    renderExecutableLibrary({ fix: gateway });

    const feature = await featured();
    await waitFor(() => expect(notice(feature)?.querySelector("button")).not.toBeNull());
    fireEvent.click(within(notice(feature)!).getByRole("button", { name: "Apply fix" }));
    await waitFor(() => expect(gateway.applyGameFix).toHaveBeenCalled());
    send(progress({ stage: "done" }));
    await waitFor(() => expect(gateway.readGameFix).toHaveBeenCalledTimes(2));
    expect(notice(feature)?.querySelector("strong")?.textContent).toBe("Applying fix…");
    expect(notice(feature)!.querySelector("button")).toBeNull();

    act(() => answer({ ...nothing, applied: letterA }));
    await waitFor(() => expect(chips(feature)).toContain("Fix applied"));
    expect(notice(feature)).toBeNull();
  });

  it("offers a newer letter over the fix applied as an update of the fix", async () => {
    const { gateway } = fixGateway([{ ...nothing, offer: letterB, applied: letterA }]);
    renderExecutableLibrary({ fix: gateway });

    const feature = await featured();
    await waitFor(() => expect(notice(feature)?.querySelector("strong")?.textContent).toBe("A newer fix is available"));
    expect(notice(feature)!.querySelector("p")).toBeNull();
    expect(chips(feature)).toContain("Fix applied");
    fireEvent.click(within(notice(feature)!).getByRole("button", { name: "Update fix" }));
    await waitFor(() => expect(gateway.applyGameFix).toHaveBeenCalledWith("installation-app", "B"));
  });

  it("shows a change cut short as one line with Remove fix, which runs Undo again", async () => {
    const { gateway } = fixGateway([{ ...nothing, unfinished: true }]);
    renderExecutableLibrary({ fix: gateway });

    const feature = await featured();
    await waitFor(() => expect(notice(feature)?.querySelector("strong")?.textContent).toBe("The fix didn't finish."));
    expect(notice(feature)!.querySelector("p")).toBeNull();
    expect(chips(feature)).not.toContain("Fix applied");
    expect(await menuItems()).not.toContain("Remove fix");
    fireEvent.click(within(notice(feature)!).getByRole("button", { name: "Remove fix" }));
    await waitFor(() => expect(gateway.undoGameFix).toHaveBeenCalledWith("installation-app"));
  });

  it("shows the job of a page opened while it runs, from the view", async () => {
    const { gateway } = fixGateway([{ ...nothing, unfinished: true, working: "undo" }]);
    renderExecutableLibrary({ fix: gateway });

    const feature = await featured();
    await waitFor(() => expect(notice(feature)?.querySelector("strong")?.textContent).toBe("Removing fix…"));
    expect(notice(feature)!.querySelector("button")).toBeNull();
  });

  it.each([
    ["declined", "apply", "This fix can't be applied to this game."],
    ["download_failed", "apply", "The fix couldn't be downloaded. Try again later."],
    ["in_use", "apply", "Close the game first."],
    ["busy", "apply", "Wait for the current task to finish."],
    ["failed", "apply", "The fix couldn't be applied. Your game is unchanged."],
    ["translation_or_cheats_on", "apply", "The fix couldn't be applied. Your game is unchanged."],
    ["not_offered", "apply", "This fix is no longer available."],
    ["originals_missing", "undo", "The fix can't be removed: its original files are missing."],
    ["failed", "undo", "The fix couldn't be removed."],
  ] as const)("says in short words why a job stopped with %s (%s)", async (code, action, text) => {
    const start = action === "apply" ? { ...nothing, offer: letterA } : { ...nothing, applied: letterA };
    const { gateway, send } = fixGateway([start]);
    renderExecutableLibrary({ fix: gateway });

    const feature = await featured();
    if (action === "apply") {
      await waitFor(() => expect(notice(feature)).not.toBeNull());
      fireEvent.click(within(notice(feature)!).getByRole("button", { name: "Apply fix" }));
    } else {
      await waitFor(() => expect(chips(feature)).toContain("Fix applied"));
      const menus = await screen.findAllByRole("button", { name: /^More for / });
      fireEvent.click(menus[0]!);
      fireEvent.click(screen.getByRole("menuitem", { name: "Remove fix" }));
    }
    await waitFor(() => expect(notice(feature)?.querySelector(".app-spin")).not.toBeNull());
    send(progress({ operationId: action === "apply" ? "fix-1" : "fix-2", action, stage: "failed", code }));

    await waitFor(() => expect(within(feature).getByText(text)).toBeTruthy());
    expect(feature.textContent).not.toMatch(/activation|hash|letter|[a-z]_[a-z]/);
  });

  it("names what the change left off, after a fix that was applied", async () => {
    const { gateway, send } = fixGateway([{ ...nothing, offer: letterA }, { ...nothing, applied: letterA }]);
    renderExecutableLibrary({ fix: gateway });

    const feature = await featured();
    await waitFor(() => expect(notice(feature)).not.toBeNull());
    fireEvent.click(within(notice(feature)!).getByRole("button", { name: "Apply fix" }));
    await waitFor(() => expect(gateway.applyGameFix).toHaveBeenCalled());
    send(progress({ stage: "done", turnedOff: ["translation", "cheats"] }));

    await waitFor(() => expect(chips(feature)).toContain("Fix applied"));
    expect([...notice(feature)!.querySelectorAll("p")].map((line) => line.textContent)).toEqual([
      "Translation was turned off. Turn it on again from the Translation tab.",
      "Cheats were turned off. Turn them on again from the Cheats tab.",
    ]);
    expect(notice(feature)!.querySelector("button")).toBeNull();
  });

  it("says a refused start answer at once, with no job", async () => {
    const { gateway } = fixGateway([{ ...nothing, offer: letterA }], progress({ stage: "failed", code: "busy" }));
    renderExecutableLibrary({ fix: gateway });

    const feature = await featured();
    await waitFor(() => expect(notice(feature)).not.toBeNull());
    fireEvent.click(within(notice(feature)!).getByRole("button", { name: "Apply fix" }));
    await waitFor(() => expect(within(feature).getByText("Wait for the current task to finish.")).toBeTruthy());
    expect(within(notice(feature)!).getByRole("button", { name: "Apply fix" })).toBeTruthy();
  });

  it.each([
    ["no fix listed", { ...nothing }],
    ["the list could not be read", { ...nothing, checked: false }],
  ])("shows nothing about fixes when %s", async (_case, view) => {
    const { gateway } = fixGateway([view]);
    renderExecutableLibrary({ fix: gateway, played: true });

    const feature = await featured();
    await waitFor(() => expect(gateway.readGameFix).toHaveBeenCalledWith("installation-app"));
    await within(feature).findByText("Adventure");
    expect(notice(feature)).toBeNull();
    expect(chips(feature)).toEqual(["Adventure", "2026", "RJ00000003"]);
    expect(await menuItems()).not.toContain("Remove fix");
  });

  it("reads nothing and shows nothing where the launcher cannot apply fixes, or for a work that is not a game", async () => {
    renderExecutableLibrary({ played: true });
    let feature = await featured();
    await within(feature).findByText("Adventure");
    expect(notice(feature)).toBeNull();
    expect(chips(feature)).toEqual(["Adventure", "2026", "RJ00000003"]);
    cleanup();

    const { gateway } = fixGateway([{ ...nothing, offer: letterA }]);
    renderExecutableLibrary({ fix: gateway, preparedAction: "play_audio" });
    feature = await featured();
    expect(notice(feature)).toBeNull();
    expect(gateway.readGameFix).not.toHaveBeenCalled();
  });

  it("never holds the card for the fix read", async () => {
    const readGameFix = vi.fn().mockReturnValue(new Promise<GameFixView>(() => undefined));
    const { gateway } = fixGateway([nothing]);
    renderExecutableLibrary({ fix: { ...gateway, readGameFix }, readWindowsOnly: vi.fn().mockResolvedValue(false) });

    const feature = await featured();
    expect(readGameFix).toHaveBeenCalledWith("installation-app");
    expect(within(feature).getByRole("button", { name: "Play" })).toBeTruthy();
    expect(notice(feature)).toBeNull();
  });

  it("reads which games show English again after a job ends", async () => {
    const { gateway, send } = fixGateway([{ ...nothing, offer: letterA }, { ...nothing, applied: letterA }]);
    const { translationGateway } = renderExecutableLibrary({ fix: gateway, english: true });

    const feature = await featured();
    await within(feature).findByText("English");
    await waitFor(() => expect(notice(feature)).not.toBeNull());
    fireEvent.click(within(notice(feature)!).getByRole("button", { name: "Apply fix" }));
    await waitFor(() => expect(gateway.applyGameFix).toHaveBeenCalled());
    expect(translationGateway!.shownGames).toHaveBeenCalledTimes(1);
    send(progress({ stage: "done" }));
    await waitFor(() => expect(chips(feature)).toContain("Fix applied"));
    await waitFor(() => expect(translationGateway!.shownGames).toHaveBeenCalledTimes(2));
  });
});

describe("Library add-ons", () => {
  const base = {
    code: "RJ09000001",
    title: "本編",
    titleEnglish: "Sample Base",
    relationType: "patch" as const,
    thumbnailUrls: [],
  };

  it("shows an add-on with what it needs, Open folder and Readme in place of Play", async () => {
    const openReadme = vi.fn().mockResolvedValue(undefined);
    const onManage = vi.fn();
    const onOpenWork = vi.fn();
    const { gateway } = renderExecutableLibrary({
      onManage,
      onOpenWork,
      addons: {
        readLibraryAddons: vi.fn().mockResolvedValue([{ installationId: "installation-app", workCode: "RJ00000003", base }]),
        readWorkAddons: vi.fn().mockResolvedValue({ base, installedAddons: [], installedRelated: [] }),
        hasInstallationReadme: vi.fn().mockResolvedValue(true),
        openInstallationReadme: openReadme,
      },
    });

    const feature = await screen.findByRole("region", { name: "Ready when you are" });
    const readme = await within(feature).findByRole("button", { name: "Readme" });
    expect(within(feature).getByRole("heading", { level: 2 }).textContent).toBe("RJ00000003");
    expect(within(feature).queryByText(/to play/)).toBeNull();
    const belongs = within(feature).getByRole("button", { name: "Patch for Sample Base" });
    expect(belongs.getAttribute("data-family")).toBe("patch");
    expect(belongs.querySelector(".addon-for-mark")).toBeNull();
    expect(feature.querySelector(".library-feature-dock .addon-row")).toBeNull();
    expect(within(feature).getByRole("note").textContent)
      .toBe("Copy its files into Sample Base. The steps are in its readme.");
    expect(within(feature).queryByRole("button", { name: "Play" })).toBeNull();

    fireEvent.click(within(feature).getByRole("button", { name: "Open folder" }));
    expect(gateway.openInstallationFolder).toHaveBeenCalledWith("installation-app");
    fireEvent.click(readme);
    expect(openReadme).toHaveBeenCalledWith("installation-app");

    const recent = screen.getByRole("heading", { name: "Recent" }).closest("section")!;
    fireEvent.click(within(recent).getByRole("button", { name: /^Open folder: / }));
    expect(gateway.openInstallationFolder).toHaveBeenCalledTimes(2);
    expect(gateway.launchInstallation).not.toHaveBeenCalled();
    expect(onManage).not.toHaveBeenCalled();

    // A base the Library does not have opens on its catalog page.
    fireEvent.click(belongs);
    expect(onOpenWork).toHaveBeenCalledWith("RJ09000001");
  });

  it("brings the base into the featured spot when the Library has it", async () => {
    const held = { ...base, code: "RJ00000004", thumbnailUrls: ["https://img.example.test/base.jpg"] };
    const onOpenWork = vi.fn();
    renderExecutableLibrary({
      second: true,
      onOpenWork,
      addons: {
        readLibraryAddons: vi.fn().mockResolvedValue([{ installationId: "installation-app", workCode: "RJ00000003", base: held }]),
        readWorkAddons: vi.fn(async (workCode: string) => ({
          base: workCode === "RJ00000003" ? held : null,
          installedAddons: [],
          installedRelated: [],
        })),
        hasInstallationReadme: vi.fn().mockResolvedValue(false),
      },
    });

    const feature = await screen.findByRole("region", { name: "Ready when you are" });
    fireEvent.click(await within(feature).findByRole("button", { name: "Patch for Sample Base" }));

    await waitFor(() => expect(within(feature).getByRole("heading", { level: 2 }).textContent).toBe("RJ00000004"));
    expect(feature.querySelector(".addon-for")).toBeNull();
    expect(onOpenWork).not.toHaveBeenCalled();
  });

  it("leaves out Readme when the add-on has none", async () => {
    renderExecutableLibrary({
      addons: {
        readLibraryAddons: vi.fn().mockResolvedValue([{ installationId: "installation-app", workCode: "RJ00000003", base }]),
        hasInstallationReadme: vi.fn().mockResolvedValue(false),
        openInstallationReadme: vi.fn(),
      },
    });

    const feature = await screen.findByRole("region", { name: "Ready when you are" });
    expect(await within(feature).findByRole("button", { name: "Open folder" })).toBeTruthy();
    expect(within(feature).getByRole("note").textContent).toBe("Copy its files into Sample Base.");
    expect(within(feature).queryByRole("button", { name: "Readme" })).toBeNull();
  });

  const byHand = (place: AddonPlace): AddonGameView => ({
    state: "by_hand",
    baseInstallationId: "installation-two",
    operationId: null,
    place,
    adds: 0,
    replaces: 0,
    older: false,
    working: null,
  });
  const withPlace = (place: AddonPlace, more: Partial<LibraryGateway> = {}) => {
    const readAddonGame = vi.fn().mockResolvedValue(byHand(place));
    const openAddonPlace = vi.fn().mockResolvedValue(undefined);
    const onOpenWork = vi.fn();
    const { gateway } = renderExecutableLibrary({
      onOpenWork,
      addons: {
        readLibraryAddons: vi.fn().mockResolvedValue([{ installationId: "installation-app", workCode: "RJ00000003", base }]),
        hasInstallationReadme: vi.fn().mockResolvedValue(true),
        openInstallationReadme: vi.fn().mockResolvedValue(undefined),
        readAddonGame,
        openAddonPlace,
        ...more,
      },
    });
    return { gateway, readAddonGame, openAddonPlace, onOpenWork };
  };
  const placed = (change: Partial<PlacedAddon> = {}): PlacedAddon => ({
    state: "placed",
    items: ["www"],
    copyFrom: "Pack",
    copyInto: null,
    inside: null,
    adds: 12,
    replaces: 0,
    alreadyIn: false,
    ...change,
  });
  const featured = () => screen.findByRole("region", { name: "Ready when you are" });
  const actions = (feature: HTMLElement) => within(feature.querySelector<HTMLElement>(".library-feature-actions")!)
    .getAllByRole("button").map((button) => button.textContent).filter(Boolean);
  const lines = (feature: HTMLElement) => {
    const note = within(feature).getByRole("note");
    return [note.querySelector("p")!.textContent, note.querySelector("small")?.textContent ?? null];
  };

  it("says what to copy into the base's folder and opens both folders", async () => {
    const { gateway, openAddonPlace, readAddonGame, onOpenWork } = withPlace(placed({ items: ["www", "img"] }));
    const feature = await featured();
    fireEvent.click(await within(feature).findByRole("button", { name: "Add-on folder" }));
    expect(lines(feature)).toEqual([
      "Copy www and img into the folder of Sample Base.",
      "12 files · replaces none",
    ]);
    expect([...feature.querySelectorAll(".addon-place strong")].map((name) => name.textContent))
      .toEqual(["www", "img", "Sample Base"]);
    await within(feature).findByRole("button", { name: "Readme" });
    expect(actions(feature)).toEqual(["Add-on folder", "Game folder", "Readme"]);
    expect(openAddonPlace).toHaveBeenLastCalledWith("installation-app", "addon");
    fireEvent.click(within(feature).getByRole("button", { name: "Game folder" }));
    expect(openAddonPlace).toHaveBeenLastCalledWith("installation-app", "game");
    fireEvent.click(within(feature).getByRole("button", { name: "Readme" }));
    expect(gateway.openInstallationReadme).toHaveBeenCalledWith("installation-app");
    expect(gateway.openInstallationFolder).not.toHaveBeenCalled();
    fireEvent.click(within(within(feature).getByRole("note")).getByRole("button", { name: "Sample Base" }));
    expect(onOpenWork).toHaveBeenCalledWith("RJ09000001");

    // The player copied the files and comes back.
    readAddonGame.mockResolvedValue({ ...byHand(placed()), state: "already_in", place: null });
    fireEvent.focus(window);
    await waitFor(() => expect(lines(feature)).toEqual(["Already in Sample Base.", null]));
    expect(actions(feature)).toEqual(["Game folder", "Readme"]);
  });

  it.each([
    [placed({ adds: 1 }), "Copy www into the folder of Sample Base.", "1 file · replaces none"],
    [placed({ replaces: 1 }), "Copy www into the folder of Sample Base.", "13 files · replaces 1 game file"],
    [
      placed({ items: ["data", "img", "js"], adds: 1000, replaces: 234 }),
      "Copy data, img, and js into the folder of Sample Base.",
      "1,234 files · replaces 234 game files",
    ],
    [
      placed({ items: ["audio", "data", "img", "index.html"] }),
      "Copy audio, data and 2 more into the folder of Sample Base.",
      "12 files · replaces none",
    ],
    [
      placed({ items: ["extra.dat"], copyInto: "Work/Game_Data", inside: "Game_Data", adds: 1 }),
      "Copy extra.dat into the Game_Data folder of Sample Base.",
      "1 file · replaces none",
    ],
  ])("names up to three items and counts the files (%#)", async (place, copy, count) => {
    withPlace(place);
    const feature = await featured();
    await within(feature).findByRole("button", { name: "Add-on folder" });
    expect(lines(feature)).toEqual([copy, count]);
  });

  it("cuts a long name in the middle and keeps it whole for a screen reader", async () => {
    const name = "追加データの入っているとても長い名前のフォルダー";
    withPlace(placed({ items: [name] }));
    const feature = await featured();
    await within(feature).findByRole("button", { name: "Add-on folder" });
    const item = feature.querySelector(".addon-place .middle-cut-name")!;
    expect(item.querySelector(".middle-cut-name-whole")!.textContent).toBe(name);
    expect([...item.querySelectorAll("[aria-hidden]")].map((part) => part.textContent).join("")).toBe(name);
  });

  it.each([
    ["has no sure place", vi.fn().mockResolvedValue(byHand({ state: "not_placed", reason: "own_program" }))],
    ["has no installed base", vi.fn().mockResolvedValue(byHand({ state: "not_placed", reason: "base_not_installed" }))],
    ["cannot be read", vi.fn().mockRejectedValue(new Error("unreadable"))],
    ["is still being read", vi.fn(() => new Promise<AddonGameView>(() => undefined))],
  ])("keeps the card as it was for an add-on that %s", async (_, readAddonGame) => {
    const { gateway } = withPlace(placed(), { readAddonGame });
    const feature = await featured();
    await within(feature).findByRole("button", { name: "Readme" });
    await waitFor(() => expect(readAddonGame).toHaveBeenCalledWith("installation-app"));
    expect(actions(feature)).toEqual(["Open folder", "Readme"]);
    expect(within(feature).getByRole("note").textContent)
      .toBe("Copy its files into Sample Base. The steps are in its readme.");
    fireEvent.click(within(feature).getByRole("button", { name: "Open folder" }));
    expect(gateway.openInstallationFolder).toHaveBeenCalledWith("installation-app");
  });

  it("asks where the files go only for an add-on", async () => {
    const readAddonGame = vi.fn();
    withPlace(placed(), { readAddonGame, readLibraryAddons: vi.fn().mockResolvedValue([]) });
    await within(await featured()).findByRole("button", { name: "Play" });
    expect(readAddonGame).not.toHaveBeenCalled();
  });

  it("shows a base work's installed add-ons, each opening its own entry here", async () => {
    renderExecutableLibrary({
      second: true,
      addons: {
        readWorkAddons: vi.fn(async (workCode: string) => ({
          base: null,
          installedAddons: workCode === "RJ00000003"
            ? [{ code: "RJ00000004", title: "追加", titleEnglish: "Sample Extra", thumbnailUrls: [], installationId: "installation-two" }]
            : [],
          installedRelated: [],
        })),
      },
    });

    const feature = await screen.findByRole("region", { name: "Ready when you are" });
    const row = await within(feature).findByRole("group", { name: "Add-ons" });
    fireEvent.click(within(row).getByRole("button", { name: "Sample Extra" }));

    await waitFor(() => expect(within(feature).getByRole("heading", { level: 2 }).textContent).toBe("RJ00000004"));
    expect(within(feature).queryByRole("group", { name: "Add-ons" })).toBeNull();
  });
});

describe("Library add-ons in their game", () => {
  const base = {
    code: "RJ00000004",
    title: "本編",
    titleEnglish: "Sample Base",
    relationType: "dlc" as const,
    thumbnailUrls: [],
  };
  const other = { code: "RJ00000009", title: "別の追加", titleEnglish: "Other Extra" };
  const view = (change: Partial<AddonGameView> = {}): AddonGameView => ({
    state: "ready",
    baseInstallationId: "installation-two",
    operationId: null,
    place: null,
    adds: 12,
    replaces: 0,
    older: false,
    working: null,
    ...change,
  });
  const inGame = view({ state: "in_game", operationId: "layer-1", adds: 0 });
  const progress = (change: Partial<AddonGameProgress> = {}): AddonGameProgress => ({
    operationId: "job-1",
    baseInstallationId: "installation-two",
    addonInstallationId: "installation-app",
    action: "install",
    stage: "checking",
    copiedBytes: 0,
    totalBytes: 0,
    code: null,
    other: null,
    setBack: 0,
    left: 0,
    turnedOff: [],
    ...change,
  });

  /** The featured work is the add-on "installation-app" of the game "installation-two". */
  function addonCard(first: AddonGameView, options: Parameters<typeof renderExecutableLibrary>[0] = {}) {
    let listener: (progress: AddonGameProgress) => void = () => undefined;
    const readAddonGame = vi.fn().mockResolvedValue(first);
    const methods = {
      readLibraryAddons: vi.fn().mockResolvedValue([{ installationId: "installation-app", workCode: "RJ00000003", base }]),
      hasInstallationReadme: vi.fn().mockResolvedValue(true),
      openInstallationReadme: vi.fn().mockResolvedValue(undefined),
      openAddonPlace: vi.fn().mockResolvedValue(undefined),
      readAddonGame,
      readGameAddons: vi.fn<(id: string) => Promise<GameAddon[]>>().mockResolvedValue([]),
      installAddonIntoGame: vi.fn().mockResolvedValue(progress()),
      removeAddonFromGame: vi.fn().mockResolvedValue(progress({ operationId: "job-2", action: "remove" })),
      subscribeAddonGameProgress: vi.fn((next: (progress: AddonGameProgress) => void) => {
        listener = next;
        return Promise.resolve(() => undefined);
      }),
    };
    const rendered = renderExecutableLibrary({
      second: true,
      ...options,
      addons: { ...methods, ...options.addons },
    });
    const send = (next: AddonGameProgress) => act(() => listener(next));
    return { ...rendered, ...methods, send };
  }

  const featured = () => screen.findByRole("region", { name: "Ready when you are" });
  const actions = (feature: HTMLElement) => within(feature.querySelector<HTMLElement>(".library-feature-actions")!)
    .getAllByRole("button").map((button) => (
      button.querySelector(".middle-cut-name-whole") ? null : button.textContent
    )).filter(Boolean);
  const line = (feature: HTMLElement) => within(feature).getByRole("note").textContent;
  const notices = (feature: HTMLElement) => [...feature.querySelectorAll(".addon-game-notes [role=status] > div")]
    .map((notice) => notice.textContent);
  const openMenu = (feature: HTMLElement) => {
    fireEvent.click(within(feature).getByRole("button", { name: /^More for / }));
    return screen.getAllByRole("menuitem").map((item) => item.textContent);
  };
  const pick = (name: string) => fireEvent.click(screen.getByRole("menuitem", { name }));

  it("offers a placed add-on, installs it on one click, then plays the base", async () => {
    const { gateway, readAddonGame, installAddonIntoGame, openAddonPlace, send } = addonCard(view({ replaces: 3 }));
    const feature = await featured();
    const install = await within(feature).findByRole("button", { name: "Install into game" });
    await within(feature).findByRole("button", { name: "Readme" });
    expect(actions(feature)).toEqual(["Install into game", "Readme"]);
    expect(line(feature)).toBe("Ready to install into Sample Base.15 files · replaces 3 game files");
    const items = openMenu(feature);
    expect(items).toContain("Add-on folder");
    expect(items).toContain("Game folder");
    expect(items).not.toContain("Remove from game");
    expect(items).not.toContain("Browse files");
    pick("Game folder");
    expect(openAddonPlace).toHaveBeenCalledWith("installation-app", "game");

    fireEvent.click(install);
    const busy = await within(feature).findByRole("button", { name: /^Installing into Sample Base…$/ });
    expect(installAddonIntoGame).toHaveBeenCalledWith("installation-app", false);
    expect(busy.hasAttribute("disabled")).toBe(true);
    expect(busy.querySelector(".app-spin")).not.toBeNull();
    expect(within(feature).getByRole("button", { name: /^More for / }).hasAttribute("disabled")).toBe(true);
    expect(within(feature).getByRole("button", { name: "Readme" }).hasAttribute("disabled")).toBe(true);

    readAddonGame.mockResolvedValue(inGame);
    send(progress({ stage: "copying", copiedBytes: 1, totalBytes: 2 }));
    send(progress({ stage: "done" }));
    fireEvent.click(await within(feature).findByRole("button", { name: "Play Sample Base" }));
    expect(within(feature).queryByRole("note")).toBeNull();
    expect(within(feature).getByRole("button", { name: "DLC for Sample Base, installed" }).querySelector(".addon-for-mark"))
      .not.toBeNull();
    await waitFor(() => expect(gateway.launchInstallation).toHaveBeenCalledWith("installation-two"));
    expect(gateway.openInstallationFolder).not.toHaveBeenCalled();
    const after = openMenu(feature);
    expect(after).toEqual(expect.arrayContaining(["Add-on folder", "Game folder", "Remove from game"]));
  });

  it("shows the base's running state and stops the base", async () => {
    const running = { ...executableActivity("running"), id: "launch-base", installationId: "installation-two" };
    const { gateway, listRecentLaunches, readShelves } = addonCard(inGame, { launchResult: Promise.resolve(running) });
    const feature = await featured();
    const play = await within(feature).findByRole("button", { name: "Play Sample Base" });
    listRecentLaunches.mockResolvedValue([running]);
    const shelves = await readShelves();
    readShelves.mockResolvedValue({
      ...shelves,
      recent: [{ ...shelves.recent[0], installationId: "installation-two", active: true }],
    });
    fireEvent.click(play);
    fireEvent.click(await within(feature).findByRole("button", { name: "Stop" }));
    expect(feature.querySelector(".library-feature-kicker")?.textContent).toContain("Running");
    await waitFor(() => expect(gateway.stopLaunch).toHaveBeenCalledWith("launch-base"));
    expect(within(feature).getByRole("heading", { level: 2 }).textContent).toBe("RJ00000003");
    expect(within(feature).queryByRole("button", { name: "Play Sample Base" })).toBeNull();
  });

  it("asks before it installs an add-on that may be for another version", async () => {
    const { installAddonIntoGame, send } = addonCard(view());
    const feature = await featured();
    const failed = progress({ stage: "failed", code: "other_version" });
    fireEvent.click(await within(feature).findByRole("button", { name: "Install into game" }));
    await waitFor(() => expect(installAddonIntoGame).toHaveBeenCalledTimes(1));
    send(failed);

    const question = await screen.findByRole("alertdialog", { name: "Install anyway?" });
    expect(question.querySelector("p")?.textContent)
      .toBe("This add-on may be for another version of Sample Base. You can remove it again.");
    fireEvent.click(within(question).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(notices(feature)).toEqual([]);
    expect(installAddonIntoGame).toHaveBeenCalledTimes(1);

    installAddonIntoGame.mockResolvedValue({ ...failed, operationId: "job-3" });
    fireEvent.click(within(feature).getByRole("button", { name: "Install into game" }));
    const again = await screen.findByRole("alertdialog");
    installAddonIntoGame.mockResolvedValue(progress({ operationId: "job-4" }));
    fireEvent.click(within(again).getByRole("button", { name: "Install anyway" }));
    await waitFor(() => expect(installAddonIntoGame).toHaveBeenLastCalledWith("installation-app", true));
    await within(feature).findByRole("button", { name: /^Installing into/ });
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("asks each time before it takes the add-on out, and says the base is as before", async () => {
    const { readAddonGame, removeAddonFromGame, send } = addonCard(inGame);
    const feature = await featured();
    await within(feature).findByRole("button", { name: "Play Sample Base" });
    openMenu(feature);
    pick("Remove from game");
    const question = screen.getByRole("alertdialog", { name: "Remove from game?" });
    expect(question.querySelector("p")?.textContent).toBe("Saves made with this add-on may not load without it.");
    fireEvent.click(within(question).getByRole("button", { name: "Cancel" }));
    expect(removeAddonFromGame).not.toHaveBeenCalled();

    openMenu(feature);
    pick("Remove from game");
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(removeAddonFromGame).toHaveBeenCalledWith("layer-1"));
    await within(feature).findByRole("button", { name: /^Removing from Sample Base…$/ });
    readAddonGame.mockResolvedValue(view());
    send(progress({ operationId: "job-2", action: "remove", stage: "done" }));
    await within(feature).findByRole("button", { name: "Install into game" });
    expect(notices(feature)).toEqual(["Removed. Sample Base is as it was before."]);
  });

  it("says so when changed files stayed in the game, and what is off now", async () => {
    const { send } = addonCard(view());
    const feature = await featured();
    await within(feature).findByRole("button", { name: "Install into game" });
    send(progress({ action: "remove", stage: "done", left: 1, turnedOff: ["translation"] }));
    await waitFor(() => expect(notices(feature)).toEqual([
      "Removed. Files that changed since are still in Sample Base."
        + "Translation was turned off. Turn it on again from the Translation tab.",
    ]));
  });

  it.each([
    ["install", "failed", null, "The add-on couldn't be installed. Your game is unchanged."],
    ["install", "no_place", null, "The add-on couldn't be installed. Your game is unchanged."],
    ["install", "clash", other, "Doesn't work together with Other Extra."],
    ["install", "fix_first", null, "Remove the fix first."],
    ["install", "in_use", null, "Close the game first."],
    ["install", "no_space", null, "Not enough disk space."],
    ["install", "already_in", null, "Already in Sample Base."],
    ["install", "busy", null, "Wait for the current task to finish."],
    ["remove", "addon_first", other, "Remove Other Extra first."],
    ["remove", "originals_missing", null, "The add-on can't be removed: the original files are missing."],
    ["remove", "failed", null, "The add-on couldn't be removed."],
  ] as const)("says in one line why %s stopped with %s", async (action, code, named, text) => {
    const { send } = addonCard(action === "install" ? view() : inGame);
    const feature = await featured();
    await within(feature).findByRole("button", { name: action === "install" ? "Install into game" : "Play Sample Base" });
    send(progress({ action, stage: "failed", code, other: named }));
    await waitFor(() => expect(notices(feature)).toEqual([text]));
  });

  it("offers only the removal for one that was cut short", async () => {
    const { removeAddonFromGame } = addonCard(view({ state: "unfinished", operationId: "layer-1" }));
    const feature = await featured();
    fireEvent.click(await within(feature).findByRole("button", { name: "Remove from game" }));
    expect(line(feature)).toBe("The change to Sample Base didn't finish.");
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(removeAddonFromGame).toHaveBeenCalledWith("layer-1"));
  });

  it("keeps a long title whole for a screen reader and cuts it in the middle on screen", async () => {
    const long = "Sample Base With a Title That Goes On and On Until It No Longer Fits: Complete Edition";
    addonCard(inGame, {
      addons: {
        readLibraryAddons: vi.fn().mockResolvedValue([{
          installationId: "installation-app", workCode: "RJ00000003", base: { ...base, titleEnglish: long },
        }]),
      },
    });
    const play = await within(await featured()).findByRole("button", { name: `Play ${long}` });
    expect(play.classList.contains("addon-game-button")).toBe(true);
    expect([...play.querySelectorAll(".middle-cut-name [aria-hidden]")].map((part) => part.textContent).join("")).toBe(long);
  });

  const gameAddon = (change: Partial<GameAddon> = {}): GameAddon => ({
    operationId: "layer-1",
    work: { code: "RJ00000007", title: "追加", titleEnglish: "Sample Extra" },
    addonInstallationId: "installation-extra",
    state: "in_game",
    ready: change.state === "not_in_this_version",
    back: false,
    working: null,
    ...change,
  });
  const gameCard = (list: GameAddon[]) => addonCard(view(), {
    addons: {
      readLibraryAddons: vi.fn().mockResolvedValue([]),
      readGameAddons: vi.fn(async (id: string) => (id === "installation-app" ? list : [])),
      readWorkAddons: vi.fn(async (workCode: string) => ({
        base: null,
        installedAddons: workCode === "RJ00000003"
          ? [
            { code: "RJ00000007", title: "追加", titleEnglish: "Sample Extra", thumbnailUrls: [], installationId: "installation-extra" },
            { ...other, thumbnailUrls: [], installationId: "installation-other" },
          ]
          : [],
        installedRelated: [],
      })),
    },
  });

  it("offers each add-on that an update left out, one row each, on the game's card", async () => {
    const { installAddonIntoGame, readAddonGame } = gameCard([
      gameAddon({ state: "not_in_this_version" }),
      gameAddon({ operationId: "layer-2", work: other, addonInstallationId: "installation-other", state: "not_in_this_version" }),
    ]);
    const feature = await featured();
    const rows = await within(feature).findAllByRole("button", { name: "Install into game" });
    expect(notices(feature)).toEqual([
      "Sample Extra isn't in the new version yet.",
      "Other Extra isn't in the new version yet.",
    ]);
    expect(within(feature).getByRole("button", { name: "Play" }).hasAttribute("disabled")).toBe(false);
    installAddonIntoGame.mockResolvedValue(progress({
      baseInstallationId: "installation-app", addonInstallationId: "installation-other",
    }));
    fireEvent.click(rows[1]!);
    await waitFor(() => expect(installAddonIntoGame).toHaveBeenCalledWith("installation-other", false));
    await waitFor(() => expect(notices(feature)).toEqual(["Installing Other Extra…"]));
    expect(within(feature).getByRole("button", { name: "Play" }).hasAttribute("disabled")).toBe(true);
    expect(within(feature).getByRole("button", { name: /^More for / }).hasAttribute("disabled")).toBe(true);
    expect(readAddonGame).not.toHaveBeenCalled();
  });

  it("offers an add-on that an update left out only where the launcher can put it in", async () => {
    let list = [
      gameAddon({ state: "not_in_this_version", ready: false }),
      gameAddon({ operationId: "layer-2", work: other, addonInstallationId: "installation-other", state: "not_in_this_version" }),
    ];
    const readGameAddons = vi.fn(async (id: string) => (id === "installation-app" ? list : []));
    const { send } = addonCard(view(), { addons: { readLibraryAddons: vi.fn().mockResolvedValue([]), readGameAddons } });
    const feature = await featured();
    const lines = ["Sample Extra isn't in the new version yet.", "Other Extra isn't in the new version yet."];
    await waitFor(() => expect(notices(feature)).toEqual(lines));
    expect(within(feature).getAllByRole("button", { name: "Install into game" })).toHaveLength(1);
    expect(readGameAddons.mock.calls.every(([id]) => id === "installation-app")).toBe(true);

    // Its place went between the look and the click.
    fireEvent.click(within(feature).getByRole("button", { name: "Install into game" }));
    list = list.map((item) => ({ ...item, ready: false }));
    send(progress({
      baseInstallationId: "installation-app", addonInstallationId: "installation-other", stage: "failed", code: "no_place",
    }));
    await waitFor(() => expect(notices(feature)).toEqual(lines));
    expect(within(feature).queryByRole("button", { name: "Install into game" })).toBeNull();
  });

  it("offers an add-on of the game's card again at the next look once it has a place", async () => {
    let ready = false;
    addonCard(view(), {
      addons: {
        readLibraryAddons: vi.fn().mockResolvedValue([]),
        readGameAddons: vi.fn(async (id: string) => (
          id === "installation-app" ? [gameAddon({ state: "not_in_this_version", ready })] : []
        )),
        readWorkAddons: vi.fn(async (workCode: string) => ({
          base: null,
          installedAddons: workCode === "RJ00000003"
            ? [{ ...other, thumbnailUrls: [], installationId: "installation-two" }]
            : [{ ...base, code: "RJ00000003", thumbnailUrls: [], installationId: "installation-app" }],
          installedRelated: [],
        })),
      },
    });
    const feature = await featured();
    await waitFor(() => expect(notices(feature)).toEqual(["Sample Extra isn't in the new version yet."]));
    expect(within(feature).queryByRole("button", { name: "Install into game" })).toBeNull();

    ready = true;
    fireEvent.click(await within(feature).findByRole("button", { name: "Other Extra" }));
    await waitFor(() => expect(notices(feature)).toEqual([]));
    fireEvent.click(await within(feature).findByRole("button", { name: "Sample Base" }));
    await within(feature).findByRole("button", { name: "Install into game" });
    expect(notices(feature)).toEqual(["Sample Extra isn't in the new version yet."]);
  });

  it("turns the add-on's card to the guide when its place went before the click", async () => {
    const { readAddonGame, send } = addonCard(view());
    const feature = await featured();
    fireEvent.click(await within(feature).findByRole("button", { name: "Install into game" }));
    readAddonGame.mockResolvedValue(view({ state: "by_hand", adds: 0, place: { state: "not_placed", reason: "unclear" } }));
    send(progress({ stage: "failed", code: "no_place" }));
    await within(feature).findByRole("button", { name: "Open folder" });
    expect(notices(feature)).toEqual([]);
    expect(actions(feature)).toEqual(["Open folder", "Readme"]);
    expect(line(feature)).toBe("Copy its files into Sample Base. The steps are in its readme.");
  });

  it("says once which add-ons went back by themselves", async () => {
    const forgetAddonsBack = vi.fn().mockResolvedValue(undefined);
    const lists: GameAddon[][] = [[gameAddon({ state: "not_in_this_version" })]];
    const { send } = addonCard(view(), {
      addons: {
        readLibraryAddons: vi.fn().mockResolvedValue([]),
        readGameAddons: vi.fn(async (id: string) => (id === "installation-app" ? lists.at(-1)! : [])),
        forgetAddonsBack,
      },
    });
    const feature = await featured();
    await waitFor(() => expect(notices(feature)).toEqual(["Sample Extra isn't in the new version yet."]));

    // The update put it back and has the page read again.
    lists.push([gameAddon({ back: true })]);
    const read = progress({ baseInstallationId: "installation-app", addonInstallationId: null, stage: "done" });
    send(read);
    await waitFor(() => expect(notices(feature)).toEqual([expect.stringMatching(/^Sample Extra is back in .+\.$/)]));
    expect(within(feature).getByRole("button", { name: "Play" }).hasAttribute("disabled")).toBe(false);
    lists.push([
      gameAddon({ back: true }),
      gameAddon({ operationId: "layer-2", work: other, back: true }),
      gameAddon({ operationId: "layer-3", state: "not_in_this_version" }),
    ]);
    send({ ...read, operationId: "job-9" });
    await waitFor(() => expect(notices(feature)).toEqual([
      expect.stringMatching(/^2 add-ons are back in .+\.$/),
      "Sample Extra isn't in the new version yet.",
    ]));
    expect(forgetAddonsBack).not.toHaveBeenCalled();
    cleanup();
    expect(forgetAddonsBack).toHaveBeenCalledExactlyOnceWith("installation-app");
  });

  it("says when the game still has the version of before of the add-on", async () => {
    addonCard({ ...inGame, older: true });
    const feature = await featured();
    await waitFor(() => expect(line(feature)).toBe("Sample Base still has the older version."));
    expect(within(feature).getByRole("button", { name: "DLC for Sample Base" }).querySelector(".addon-for-mark")).toBeNull();
    expect(within(feature).getByRole("note").querySelector("[data-done]")).toBeNull();
    expect(openMenu(feature)).toContain("Remove from game");
  });

  it("puts the main button first in the dock, and no line over the title of a work never started", async () => {
    addonCard(view());
    const feature = await featured();
    await within(feature).findByRole("button", { name: "Install into game" });
    const dock = feature.querySelector<HTMLElement>(".library-feature-dock")!;
    const named = within(dock).getAllByRole("button").map((button) => button.getAttribute("aria-label") ?? button.textContent);
    expect(named[0]).toBe("Install into game");
    expect(named).toContain("Readme");
    expect(feature.querySelector(".library-feature-kicker")).toBeNull();
  });

  it.each<[string, AddonGameView, boolean]>([
    ["ready", view(), false],
    ["in the game", inGame, true],
    ["in the game in an older version", { ...inGame, older: true }, false],
    ["already there", view({ state: "already_in" }), true],
    ["cut short", view({ state: "unfinished", operationId: "layer-1" }), false],
    ["copied by hand", view({ state: "by_hand" }), false],
    ["being installed", view({ working: "install" }), false],
  ])("says under the title what an add-on belongs to, with a check only once it is in: %s", async (_, state, held) => {
    const { readAddonGame } = addonCard(state);
    const feature = await featured();
    await waitFor(() => expect(readAddonGame).toHaveBeenCalled());
    const name = held ? "DLC for Sample Base, installed" : "DLC for Sample Base";
    const belongs = await within(feature).findByRole("button", { name });
    expect(belongs.querySelector(".addon-for-mark") !== null).toBe(held);
    expect(belongs.closest(".library-feature-copy")).not.toBeNull();
  });

  /** Rows are drawn only for a list with a height. */
  const drawRows = () => {
    const sizes = [
      vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(700),
      vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(146),
      vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 1000, 700)),
    ];
    onTestFinished(() => sizes.forEach((size) => size.mockRestore()));
  };
  const views = [
    ["Shelves", ".library-shelf-item", ".library-shelf-card-launch"],
    ["Grid", ".library-collection-card", ".library-collection-action"],
    ["List", ".library-list-row", ".library-list-action"],
  ] as const;
  const mainButton = async (name: string, item: string, button: string) => {
    fireEvent.click(await screen.findByRole("button", { name }));
    return waitFor(() => {
      const found = [...document.querySelectorAll(item)].find((card) => card.textContent!.includes("RJ00000003")
        || card.querySelector("[title*='RJ00000003']"));
      return found!.querySelector<HTMLButtonElement>(button)!;
    });
  };
  const listed = (change: Partial<LibraryAddonGame> = {}) => ({
    readLibraryAddonGames: vi.fn().mockResolvedValue([{
      installationId: "installation-app", baseInstallationId: "installation-two", state: "in_game", older: false, ...change,
    }]),
  });

  const withoutGame = () => ({
    readLibraryAddons: vi.fn().mockResolvedValue([
      { installationId: "installation-app", workCode: "RJ00000003", base: { ...base, code: "RJ00000009" } },
    ]),
  });

  it("plays the game from the shelf card of an add-on that is in it, once", async () => {
    const running = { ...executableActivity("running"), installationId: "installation-two" };
    const { gateway, listRecentLaunches } = addonCard(inGame, {
      addons: listed(),
      contentKind: "audio_collection",
      launchResult: Promise.resolve(running),
    });
    const play = await mainButton(...views[0]);
    await waitFor(() => expect(play.getAttribute("aria-label")).toBe("Play Sample Base"));
    expect(play.title).toBe("Play Sample Base");
    expect(play.textContent).toBe("Play");
    listRecentLaunches.mockResolvedValue([running]);
    fireEvent.click(play);
    await waitFor(() => expect(gateway.launchInstallation).toHaveBeenCalledWith("installation-two"));
    await waitFor(() => expect(play.disabled).toBe(true));
    fireEvent.click(play);
    expect(gateway.launchInstallation).toHaveBeenCalledTimes(1);
    expect(gateway.openInstallationFolder).not.toHaveBeenCalled();
  });

  it.each<[string, Partial<LibraryAddonGame>]>([
    ["with older files in the game", { older: true }],
    ["cut short", { state: "unfinished" }],
  ])("opens the folder from an add-on's shelf card otherwise: %s", async (_, change) => {
    const addons = listed(change);
    const { gateway } = addonCard(inGame, { addons });
    const open = await mainButton(...views[0]);
    await waitFor(() => expect(addons.readLibraryAddonGames).toHaveBeenCalled());
    await act(async () => undefined);
    await waitFor(() => expect(open.textContent).toBe("Open folder"));
    fireEvent.click(open);
    expect(gateway.openInstallationFolder).toHaveBeenCalledWith("installation-app");
    expect(gateway.launchInstallation).not.toHaveBeenCalled();
  });

  it.each([views[1], views[2]])("opens the folder of an add-on whose game is missing: %s", async (name, item, button) => {
    drawRows();
    const { gateway } = addonCard(view(), { addons: withoutGame() });
    const open = await mainButton(name, item, button);
    await waitFor(() => expect(open.textContent).toBe("Open folder"));
    fireEvent.click(open);
    expect(gateway.openInstallationFolder).toHaveBeenCalledWith("installation-app");
  });

  const flags = [
    ["Shelves", ".library-shelf-card .library-flag"],
    ["Grid", ".library-collection-cover[data-depth='0'] .library-flag"],
    ["List", ".library-addon-row .library-list-kind"],
  ] as const;
  it.each(flags.flatMap(([name, tag]) => ["unknown", "audio_collection", "image_collection"].map((kind) => (
    [name, kind, tag] as const
  ))))("tags an add-on by what it is, whatever its files are: %s, %s", async (name, contentKind, tag) => {
    drawRows();
    addonCard(inGame, { addons: listed(), contentKind });
    fireEvent.click(await screen.findByRole("button", { name }));
    const check = await screen.findByRole("img", { name: "DLC, installed" });
    await waitFor(() => expect(document.querySelector(tag)?.textContent).toBe("DLC"));
    expect(document.querySelector(tag)!.getAttribute("data-family")).toBe("dlc");
    expect(document.querySelector(tag)!.nextElementSibling).toBe(check);
    const cover = (await featured()).querySelector(".library-feature-art .library-flag")!;
    expect(cover.textContent).toBe("DLC");
  });

  const tabs = () => Object.fromEntries(
    [...document.querySelectorAll(".library-lens")].map((tab) => [
      tab.querySelector(".library-lens-name")!.textContent, Number(tab.querySelector(".library-lens-count")!.textContent),
    ]),
  );
  const tabButton = (name: string) => [...document.querySelectorAll<HTMLButtonElement>(".library-lens")]
    .find((tab) => tab.querySelector(".library-lens-name")!.textContent === name)!;
  const openTab = (name: string) => fireEvent.click(tabButton(name));
  const listRows = () => [...document.querySelectorAll(".library-list-title, .library-addon-title")]
    .map((title) => `${title.classList.contains("library-addon-title") ? "- " : ""}${title.textContent}`);

  it.each([
    ["a soundtrack in its game", "audio_collection", true],
    ["a picture set not in its game", "image_collection", false],
  ])("files %s with the game and nowhere else", async (_, contentKind, held) => {
    drawRows();
    addonCard(held ? inGame : view(), { addons: held ? listed() : {}, contentKind });
    fireEvent.click(await screen.findByRole("button", { name: "List" }));
    await waitFor(() => expect(tabs()).toEqual({ All: 1, Apps: 1 }));
    expect(listRows()).toEqual(["RJ00000004", "- RJ00000003"]);
    expect(screen.getByRole("list", { name: "Add-ons of RJ00000004" })).toBeTruthy();
    expect(document.querySelector(".library-home-count")!.textContent).toBe("1 work and 1 add-on installed");

    openTab("Apps");
    await waitFor(() => expect(listRows()).toEqual(["RJ00000004", "- RJ00000003"]));
    fireEvent.click(document.querySelector(".library-addon-title")!);
    await waitFor(async () => expect((await featured()).textContent).toContain("DLC for Sample Base"));
    expect(document.querySelector(".library-addon-row")!.hasAttribute("data-selected")).toBe(true);
    expect(screen.getByRole("button", { name: /^Apps/ }).getAttribute("aria-pressed")).toBe("true");

    fireEvent.click(screen.getByRole("button", { name: "Grid" }));
    await waitFor(() => expect(document.querySelectorAll(".library-collection-card")).toHaveLength(1));
    expect(document.querySelector(".library-stack-next")).not.toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Shelves" }));
    await waitFor(() => expect(
      [...document.querySelectorAll(".library-shelf-card strong")].map((title) => title.textContent),
    ).toContain("RJ00000003"));
  });

  it.each<[string, string, string | null, string | null, string]>([
    ["a game", "audio_collection", "ADV", "SOU", "Apps"],
    ["an audio work", "unknown", "SOU", null, "Audio"],
    ["not told, itself a game", "image_collection", null, "RPG", "Apps"],
    ["not told, nor what it is itself", "image_collection", null, null, "Images"],
    ["not told, with files that tell nothing", "unknown", null, null, "Other"],
  ])("files an add-on whose game is missing by what the game is: %s", async (_, contentKind, baseType, ownType, tab) => {
    drawRows();
    addonCard(view(), { addons: withoutGame(), contentKind, workTypes: { RJ00000009: baseType, RJ00000003: ownType } });
    fireEvent.click(await screen.findByRole("button", { name: "List" }));
    const expected = tab === "Apps" ? { All: 2, Apps: 2 } : { All: 2, Apps: 1, [tab]: 1 };
    await waitFor(() => expect(tabs()).toEqual(expected));
    openTab(tab);
    await waitFor(() => expect(listRows()).toHaveLength(tab === "Apps" ? 2 : 1));
    expect(listRows()).toContain("RJ00000003");
    fireEvent.click(screen.getByRole("button", { name: "Shelves" }));
    await waitFor(() => expect(document.querySelectorAll(".library-shelf-card")).toHaveLength(tab === "Apps" ? 2 : 1));
  });

  const shelfCards = () => {
    const shelf = screen.queryByRole("heading", { name: "Not opened yet" })?.parentElement;
    return [...shelf?.querySelectorAll(".library-shelf-card strong") ?? []].map((title) => title.textContent);
  };

  it.each<[string, AddonGameView, Partial<LibraryAddonGame> | null]>([
    ["in its game", inGame, {}],
    ["in it in an older version", { ...inGame, older: true }, { older: true }],
    ["not in it", view(), null],
  ])("leaves an add-on whose game is here out of Not opened yet, so that the tab counts its cards: %s", async (_, state, held) => {
    addonCard(state, { addons: held ? listed(held) : {}, contentKind: "audio_collection", shelf: "never" });
    await waitFor(() => expect(tabs()).toEqual({ All: 1, Apps: 1 }));
    expect(shelfCards()).toEqual(["RJ00000004"]);
    openTab("Apps");
    expect(tabButton("Apps").getAttribute("aria-pressed")).toBe("true");
    expect(shelfCards()).toHaveLength(tabs().Apps!);
    expect(document.querySelectorAll(".library-shelf-card")).toHaveLength(tabs().Apps!);
  });

  it("keeps an add-on whose game is missing on Not opened yet, and counts it", async () => {
    addonCard(view(), { addons: withoutGame(), workTypes: { RJ00000009: "ADV" }, shelf: "never" });
    await waitFor(() => expect(tabs()).toEqual({ All: 2, Apps: 2 }));
    openTab("Apps");
    await waitFor(() => expect(shelfCards()).toEqual(["RJ00000003", "RJ00000004"]));
  });

  it("checks an add-on on its shelf card and its row as its card does", async () => {
    drawRows();
    const inGames = (older: boolean) => ({
      readLibraryAddonGames: vi.fn().mockResolvedValue([
        { installationId: "installation-app", baseInstallationId: "installation-two", state: "in_game", older },
      ]),
      readWindowsOnlyWorks: vi.fn().mockResolvedValue(["installation-two"]),
    });
    addonCard(inGame, { addons: inGames(false) });
    const check = await screen.findByRole("img", { name: "DLC, installed" });
    expect(check.closest(".library-shelf-card")).not.toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "List" }));
    const row = (await screen.findByRole("img", { name: "DLC, installed" })).closest(".library-addon-row");
    expect(row).not.toBeNull();
    // Only the game's row starts the game.
    await waitFor(() => expect(screen.getAllByText("Windows only")).toHaveLength(1));
    cleanup();
    window.localStorage.clear();

    const older = inGames(true);
    addonCard(view({ state: "in_game", operationId: "layer-1", older: true }), { addons: older });
    await waitFor(() => expect(older.readLibraryAddonGames).toHaveBeenCalled());
    await waitFor(() => expect(document.querySelector(".library-shelf-card")).not.toBeNull());
    await act(async () => undefined);
    expect(document.querySelector(".library-cover-in")).toBeNull();
  });

  it("marks the add-ons that are in the game", async () => {
    gameCard([gameAddon()]);
    const row = await within(await featured()).findByRole("group", { name: "Add-ons" });
    const marked = await within(row).findByRole("button", { name: "Sample Extra, installed" });
    expect(marked.querySelector(".addon-row-mark")).not.toBeNull();
    expect(within(row).getByRole("button", { name: "Other Extra" }).querySelector(".addon-row-mark")).toBeNull();
  });

  it("keeps the removal on the game's card once the Library no longer has the add-on", async () => {
    const { removeAddonFromGame } = gameCard([gameAddon({ addonInstallationId: null })]);
    const feature = await featured();
    await within(feature).findByRole("group", { name: "Add-ons" });
    await waitFor(() => {
      expect(openMenu(feature)).toContain("Remove Sample Extra from game");
    });
    pick("Remove Sample Extra from game");
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(removeAddonFromGame).toHaveBeenCalledWith("layer-1"));
  });
});

describe("Library page top", () => {
  const works = (count: number) => Array.from({ length: count }, (_, index) => (
    installation(`installation-${index}`, `RJ0000010${index}`)
  ));
  function renderWorks(installations: Installation[], change: Partial<LibraryShelves> = {}) {
    const gateway = {
      readShelves: vi.fn().mockResolvedValue({
        installations, recent: [], continueItems: [], neverLaunched: installations.map(({ id }) => id),
        unfinished: [], launchTotals: [], ...change,
      }),
      listRecentLaunches: vi.fn().mockResolvedValue([]),
      readLocalPersonalization: vi.fn().mockResolvedValue({
        favorites: [], becauseYou: [], voiceMix: [], activityWorkCount: 0,
        voiceActivityWorkCount: 0, becauseYouMinimum: 2, voiceMixMinimum: 2,
      }),
      readPreparedPackages: vi.fn().mockResolvedValue([]),
      readInstallationHealths: vi.fn().mockResolvedValue([]),
      mediaAssetUrl: vi.fn().mockReturnValue(""),
    } as unknown as LibraryGateway;
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <PresentationProvider>
          <KeyBindingsProvider>
            <MediaPlaybackProvider gateway={gateway}>
              <ReaderProvider gateway={gateway}>
                <LibraryPage
                  gateway={gateway}
                  catalogGateway={{ readWorks: vi.fn().mockResolvedValue([]) } as unknown as CatalogDetailGateway}
                  onManage={vi.fn()}
                  onOpenMedia={vi.fn()}
                  onOpenWork={vi.fn()}
                />
              </ReaderProvider>
            </MediaPlaybackProvider>
          </KeyBindingsProvider>
        </PresentationProvider>
      </QueryClientProvider>,
    );
  }
  const count = () => document.querySelector(".library-home-count")!.textContent;

  it("counts each installed work once, and only those the page shows", async () => {
    const [first, second, third] = works(3);
    const twice = { ...first!, id: "installation-again" };
    const hidden = { ...third!, status: "needs_review" as const };
    renderWorks([first!, second!, twice, hidden]);
    await waitFor(() => expect(count()).toBe("3 works installed"));
    expect(screen.getByRole("heading", { level: 1, name: "Library" })).toBeTruthy();

    cleanup();
    window.localStorage.setItem("dla-launcher:presentation:v1", JSON.stringify({ includeUnreviewed: false }));
    renderWorks([first!, twice, hidden]);
    await waitFor(() => expect(count()).toBe("1 work installed"));
  });

  it("gives no count to an empty Library", async () => {
    renderWorks([]);
    expect(await screen.findByRole("heading", { name: "No installations yet" })).toBeTruthy();
    expect(count()).toBe("");
  });

  it("switches the view with three named buttons, the chosen one pressed", async () => {
    renderWorks(works(2));
    const group = within(await screen.findByRole("group", { name: "Library view" }));
    const pressed = () => group.getAllByRole("button").map((button) => [
      button.getAttribute("aria-label"), button.getAttribute("title"), button.getAttribute("aria-pressed"),
    ]);
    expect(pressed()).toEqual([["Shelves", "Shelves", "true"], ["Grid", "Grid", "false"], ["List", "List", "false"]]);
    expect(await screen.findByRole("heading", { name: "Not opened yet" })).toBeTruthy();

    const list = group.getByRole("button", { name: "List" });
    // A native button in the tab order: Enter and Space press it.
    expect([list.tagName, list.getAttribute("type"), list.tabIndex]).toEqual(["BUTTON", "button", 0]);
    list.focus();
    fireEvent.click(list);
    expect(document.activeElement).toBe(list);
    expect(pressed().map(([, , state]) => state)).toEqual(["false", "false", "true"]);
    expect(screen.getByRole("group", { name: "Sort by" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Not opened yet" })).toBeNull();
  });

  it("opens on the shelves the first time, and then in the view used last", async () => {
    const chosen = async () => {
      const group = within(await screen.findByRole("group", { name: "Library view" }));
      return group.getAllByRole("button", { pressed: true }).map((button) => button.getAttribute("aria-label"));
    };
    renderWorks(works(2));
    expect(await chosen()).toEqual(["Shelves"]);

    for (const name of ["Grid", "List", "Shelves"]) {
      fireEvent.click(screen.getByRole("button", { name }));
      cleanup();
      renderWorks(works(2));
      expect(await chosen()).toEqual([name]);
    }
  });

  it("opens on the shelves when the view kept is not one of its own", async () => {
    window.localStorage.setItem("dla-launcher:library-view:v1", "carousel");
    renderWorks(works(2));
    expect(await screen.findByRole("heading", { name: "Not opened yet" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Shelves" }).getAttribute("aria-pressed")).toBe("true");
  });

  it("puts started works first under Continue, with Resume in sight, and not again under Recent", async () => {
    const [started, played] = works(2);
    const occurredAt = new Date().toISOString();
    renderWorks([started!, played!], {
      neverLaunched: [],
      unfinished: [{
        installationId: started!.id, action: "play_audio", relativePath: "disc/02 Rain.mp3",
        positionMs: 25_000, durationMs: 100_000, completed: false, updatedAt: occurredAt,
      }],
      recent: [
        { installationId: started!.id, action: "play_audio", kind: "media_session", occurredAt, active: false },
        { installationId: played!.id, action: "launch_executable", kind: "executable_launch", occurredAt, active: false },
      ],
    });
    const shelves = await screen.findByRole("region", { name: "Library shelves" });
    expect(within(shelves).getAllByRole("heading").map((heading) => heading.textContent)).toEqual(["Continue", "Recent"]);
    const section = (name: string) => within(within(shelves).getByRole("heading", { name }).closest("section")!);
    expect(section("Continue").getByRole("button", { name: "Resume: RJ00000100" })).toBeTruthy();
    expect(section("Continue").getByRole("button", { name: "More for RJ00000100" })).toBeTruthy();
    expect(section("Continue").getByText("02 Rain")).toBeTruthy();
    expect(section("Continue").getByLabelText("25% complete")).toBeTruthy();
    expect(section("Recent").queryByText("RJ00000100")).toBeNull();
    expect(section("Recent").getByText("RJ00000101")).toBeTruthy();
    expect(section("Recent").getByText("Today")).toBeTruthy();
  });
});

describe("Library discovery", () => {
  it("opens the first lane that has content and never the Activity block", async () => {
    renderLibrary({
      favorites: [personalWork("RJ00000009")],
    });

    const favorites = await screen.findByRole("tab", { name: /Favorites/ });
    expect(favorites.getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("tab", { name: /Because you played/ }).getAttribute("aria-selected"))
      .toBe("false");
    expect(screen.queryByText(/Activity & management/i)).toBeNull();
    expect(screen.queryByText(/Launch history/i)).toBeNull();
  });

  it("switches lanes on click and shows one panel at a time", async () => {
    renderLibrary({ favorites: [personalWork("RJ00000009")] });

    const voice = await screen.findByRole("tab", { name: /Your voice mix/ });
    fireEvent.click(voice);

    await waitFor(() => {
      expect(voice.getAttribute("aria-selected")).toBe("true");
    });
    expect(screen.getAllByRole("tabpanel")).toHaveLength(1);
    expect(screen.getByRole("tab", { name: /Favorites/ }).getAttribute("aria-selected"))
      .toBe("false");
  });

  it("moves and activates discovery tabs from the keyboard", async () => {
    renderLibrary({ favorites: [personalWork("RJ00000009")] });

    const favorites = await screen.findByRole("tab", { name: /Favorites/ });
    favorites.focus();
    fireEvent.keyDown(favorites, { key: "ArrowRight" });

    const voice = screen.getByRole("tab", { name: /Your voice mix/ });
    expect(document.activeElement).toBe(voice);
    expect(voice.getAttribute("aria-selected")).toBe("true");

    fireEvent.keyDown(voice, { key: "Home" });
    const suggested = screen.getByRole("tab", { name: /Because you played/ });
    expect(document.activeElement).toBe(suggested);
    expect(suggested.getAttribute("aria-selected")).toBe("true");
  });

  it("exposes every recommendation anchor in an accessible tooltip", async () => {
    renderLibrary({ becauseYou: [personalRecommendation("RJ00000009")] });

    const reason = await screen.findByRole("button", { name: "Similar to what you played" });
    reason.focus();

    const tooltip = await screen.findByRole("tooltip");
    expect(tooltip.textContent).toContain("Similar to what you played: First source");
    expect(tooltip.textContent).toContain("Similar to what you listened to: Second source");
    expect(reason.getAttribute("aria-describedby")).toBe(tooltip.id);
  });

  it("moves preference management out of the library", async () => {
    renderLibrary({ favorites: [personalWork("RJ00000009")] });

    await screen.findByRole("tab", { name: /Because you played/ });
    expect(screen.queryByText("Manage the explicit signals that shape recommendations on this device.")).toBeNull();
  });
});

describe("Library time bar of an audio work", () => {
  const track = (ordinal: number, relativePath: string): MediaSessionItem => ({
    ordinal,
    installationId: "installation-app",
    workCode: "RJ00000003",
    relativePath,
    mediaType: "audio",
    sizeBytes: 1024,
    discNumber: null,
    trackNumber: ordinal + 1,
    bonus: false,
  });
  const items = [track(0, "mp3/01.mp3"), track(1, "mp3/02.mp3")];
  const at = "2026-12-20T12:00:00Z";

  async function dragTo90Seconds(savedIn: string, opensAt: { itemOrdinal: number; positionMs: number }) {
    vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => undefined);
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
    vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
    const session: MediaSession = {
      id: "media-audio",
      kind: "work",
      installationId: "installation-app",
      action: "play_audio",
      status: "active",
      repeatMode: "off",
      shuffle: false,
      items,
      progress: { ...opensAt, durationMs: null, completed: false, updatedAt: at },
      openedAt: at,
      updatedAt: at,
      endedAt: null,
      error: null,
    };
    const listMediaItems = vi.fn().mockResolvedValue(items);
    const openMediaSession = vi.fn().mockResolvedValue(session);
    const onOpenMedia = vi.fn();
    renderExecutableLibrary({
      recentAction: "play_audio",
      preparedAction: "play_audio",
      onOpenMedia,
      resume: {
        installationId: "installation-app",
        action: "play_audio",
        relativePath: savedIn,
        positionMs: 42_000,
        durationMs: 300_000,
        completed: false,
        updatedAt: at,
      },
      media: { listMediaItems, openMediaSession },
    });
    const bar = await screen.findByRole<HTMLInputElement>("slider", { name: "Playback position" });
    await waitFor(() => expect(listMediaItems).toHaveBeenCalled());
    await act(async () => undefined);
    fireEvent.change(bar, { target: { value: "90" } });
    fireEvent.pointerUp(bar);
    await waitFor(() => expect(onOpenMedia).toHaveBeenCalled());
    return screen.getByTestId("playing").textContent;
  }

  afterEach(() => vi.restoreAllMocks());

  it("lists the tracks and reads the card again after another choice of the work's audio", async () => {
    vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => undefined);
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
    vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
    const bonus = [{ ...items[0]!, relativePath: "extra/talk.mp3" }, { ...items[1]!, relativePath: "extra/song.mp3" }];
    const listed = (sessionItems: typeof items, id: string): MediaSession => ({
      id,
      kind: "work",
      installationId: "installation-app",
      action: "play_audio",
      status: "active",
      repeatMode: "off",
      shuffle: false,
      items: sessionItems,
      progress: { itemOrdinal: 0, positionMs: 0, durationMs: null, completed: false, updatedAt: at },
      openedAt: at,
      updatedAt: at,
      endedAt: null,
      error: null,
    });
    const listMediaItems = vi.fn().mockResolvedValue(items);
    const openAudioSource = vi.fn(async () => {
      listMediaItems.mockResolvedValue(bonus);
      return listed(bonus, "media-bonus");
    });
    const { gateway } = renderExecutableLibrary({
      recentAction: "play_audio",
      preparedAction: "play_audio",
      media: {
        listMediaItems,
        openMediaSession: vi.fn().mockResolvedValue(listed(items, "media-audio")),
        openAudioSource,
      },
      resume: {
        installationId: "installation-app",
        action: "play_audio",
        relativePath: items[1]!.relativePath,
        positionMs: 0,
        durationMs: 300_000,
        completed: false,
        updatedAt: at,
      },
    });
    const bar = await screen.findByRole<HTMLInputElement>("slider", { name: "Playback position" });
    await act(async () => undefined);
    fireEvent.change(bar, { target: { value: "90" } });
    fireEvent.pointerUp(bar);
    await waitFor(() => expect(screen.getByTestId("playing").textContent).toMatch(/^mp3/));
    const reads = vi.mocked(gateway.readShelves).mock.calls.length;

    fireEvent.click(screen.getByRole("button", { name: "Choose bonus" }));

    await waitFor(() => expect(screen.getByTestId("playing").textContent).toBe("extra/talk.mp3 0"));
    expect(await screen.findByRole("button", { name: /song/ })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /02$/ })).toBeNull();
    expect(vi.mocked(gateway.readShelves).mock.calls.length).toBeGreaterThan(reads);
  });

  it("seeks in the track the place was saved in", async () => {
    expect(await dragTo90Seconds("mp3/02.mp3", { itemOrdinal: 1, positionMs: 42_000 })).toBe("mp3/02.mp3 90");
  });

  it("seeks in the version that plays when the place was saved in another", async () => {
    expect(await dragTo90Seconds("wav/02.wav", { itemOrdinal: 1, positionMs: 42_000 })).toBe("mp3/02.mp3 90");
  });

  it("starts the work at its first track when the saved recording is gone", async () => {
    expect(await dragTo90Seconds("trial/other.mp3", { itemOrdinal: 0, positionMs: 0 })).toBe("mp3/01.mp3 0");
  });
});

describe("Library refresh", () => {
  it("shows a work the scanner installed while the Library is open and the Scanner is not", async () => {
    const before = installation("installation-1", "RJ00000001");
    const arrived = { ...installation("installation-2", "RJ00000002"), updatedAt: "2026-08-16T00:00:00Z" };
    const shelves = (installations: Installation[], neverLaunched: string[]): LibraryShelves => ({
      installations,
      recent: [],
      continueItems: [],
      neverLaunched,
      unfinished: [],
      launchTotals: [],
    });
    const readShelves = vi.fn()
      .mockResolvedValueOnce(shelves([before], ["installation-1"]))
      .mockResolvedValue(shelves([arrived, before], ["installation-2", "installation-1"]));
    const gateway = {
      readShelves,
      listRecentLaunches: vi.fn().mockResolvedValue([]),
      readLocalPersonalization: vi.fn().mockResolvedValue({
        favorites: [],
        becauseYou: [],
        voiceMix: [],
        activityWorkCount: 0,
        voiceActivityWorkCount: 0,
        becauseYouMinimum: 2,
        voiceMixMinimum: 2,
      }),
      readPreparedPackages: vi.fn().mockResolvedValue([]),
      mediaAssetUrl: vi.fn().mockReturnValue(""),
    } as unknown as LibraryGateway;
    const catalogGateway = {
      read: vi.fn(),
      readWorks: vi.fn().mockResolvedValue([]),
    } as unknown as CatalogDetailGateway;
    let publish: (view: ScanInstallView) => void = () => undefined;
    const scanInstall = (status: ScanInstall["status"]): ScanInstall => ({
      installationId: "installation-2",
      rootId: "root-1",
      key: "package:entry:installation-2",
      name: "Arrival.zip",
      workCode: null,
      status,
      detail: null,
      conflict: null,
    });
    const installs: ScanInstallGateway = {
      readInstalls: vi.fn().mockResolvedValue({ revision: 1, installFolder: "/library", installs: [scanInstall("installing")] }),
      subscribeInstalls: vi.fn(async (listener) => {
        publish = listener;
        return () => undefined;
      }),
      selectInstallFolder: vi.fn(),
      installArchive: vi.fn(),
      cancelInstall: vi.fn(),
    };
    // As the app's own client: nothing is read again until it is invalidated.
    const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Number.POSITIVE_INFINITY } } });

    render(
      <QueryClientProvider client={client}>
        <PresentationProvider>
          <KeyBindingsProvider>
            <MediaPlaybackProvider gateway={gateway}>
              <ReaderProvider gateway={gateway}>
                <ScanInstallActivity
                  gateway={installs}
                  progressGateway={{
                    readPackagePreparationProgress: vi.fn().mockResolvedValue(null),
                    subscribePackagePreparationProgress: vi.fn().mockResolvedValue(() => undefined),
                  }}
                  catalogGateway={catalogGateway}
                  onOpenScanner={vi.fn()}
                  onShowInLibrary={vi.fn()}
                />
                <LibraryPage
                  gateway={gateway}
                  catalogGateway={catalogGateway}
                  onManage={vi.fn()}
                  onOpenMedia={vi.fn()}
                  onOpenWork={vi.fn()}
                />
              </ReaderProvider>
            </MediaPlaybackProvider>
          </KeyBindingsProvider>
        </PresentationProvider>
      </QueryClientProvider>,
    );
    await screen.findByRole("button", { name: "Arrival is installing. Open the Scanner." });
    expect((await screen.findAllByText("RJ00000001")).length).toBeGreaterThan(0);
    expect(screen.queryByText("RJ00000002")).toBeNull();

    act(() => publish({ revision: 2, installFolder: "/library", installs: [scanInstall("installed")] }));

    await waitFor(() => expect(readShelves).toHaveBeenCalledTimes(2));
    expect((await screen.findAllByText("RJ00000002")).length).toBeGreaterThan(0);
  });
});

function renderLibrary(personalization: Record<string, unknown>) {
  const shelves: LibraryShelves = {
    installations: [],
    recent: [],
    continueItems: [],
    neverLaunched: [],
    unfinished: [],
    launchTotals: [],
  };
  const gateway = {
    readShelves: vi.fn().mockResolvedValue(shelves),
    listRecentLaunches: vi.fn().mockResolvedValue([]),
    readLocalPersonalization: vi.fn().mockResolvedValue({
      favorites: [],
      becauseYou: [],
      voiceMix: [],
      activityWorkCount: 0,
      voiceActivityWorkCount: 0,
      becauseYouMinimum: 2,
      voiceMixMinimum: 2,
      ...personalization,
    }),
    readPreparedPackages: vi.fn().mockResolvedValue([]),
    listWorkPreferences: vi.fn().mockResolvedValue([]),
    mediaAssetUrl: vi.fn().mockReturnValue(""),
  } as unknown as LibraryGateway;
  const catalogGateway = {
    read: vi.fn(),
    readWorks: vi.fn().mockResolvedValue([]),
  } as unknown as CatalogDetailGateway;
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });

  render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway}>
            <ReaderProvider gateway={gateway}>
              <LibraryPage
                gateway={gateway}
                catalogGateway={catalogGateway}
                onManage={vi.fn()}
                onOpenMedia={vi.fn()}
                onOpenWork={vi.fn()}
              />
            </ReaderProvider>
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
}

function personalWork(code: string) {
  return {
    code,
    sourceCode: code,
    title: code,
    titleEnglish: "",
    addedDate: "2026-01-03",
    releaseDate: "2026-01-02",
    updatedDate: "2026-01-04",
    ageRating: "r18",
    releaseType: "digital",
    mainImageUrls: ["main.webp"],
    thumbnailUrls: ["small.webp", "large.webp"],
    circles: [],
    categories: [],
    tags: [],
    synthetic: false,
  };
}

function personalRecommendation(code: string): PersonalizedRecommendationItem {
  return {
    work: personalWork(code),
    score: 10,
    anchors: [
      {
        workCode: "RJ00000001",
        title: "First source",
        action: "launch_executable",
      },
      {
        workCode: "RJ00000002",
        title: "Second source",
        action: "play_audio",
      },
    ],
  };
}

function installation(id: string, workCode: string): Installation {
  return {
    id,
    scanRootId: null,
    rootPath: `/library/${workCode}`,
    platform: "linux",
    status: "ready",
    detection: {
      sourceScanSessionId: null,
      catalogIdentity: { workCode, confidence: "exact", reasonCodes: [] },
      suggestedStatus: "ready",
      contentItems: [],
      launchCandidates: [{
        id: `${id}-launch`,
        action: "launch_executable",
        target: { kind: "relative_path", path: "game" },
        supportedPlatforms: ["linux"],
        confidence: "high",
        reasonCodes: [],
      }],
      packageInspection: {
        classification: { contentKind: "unknown" },
      } as Installation["detection"]["packageInspection"],
    },
    overrides: {
      catalogIdentity: null,
      customTitle: workCode,
      preferredAction: null,
      contentItems: [],
      reviewedAt: "2026-08-15T00:00:00Z",
    },
    discoveredAt: "2026-08-15T00:00:00Z",
    updatedAt: "2026-08-15T00:00:00Z",
  };
}

function androidAppView(): AndroidAppView {
  return {
    association: {
      id: "android-app-1234567890",
      workCode: "RJ00000104",
      packageName: "org.dlaproject.fixture.launch",
      applicationLabel: "DLA Launch Fixture",
      expectedSigningCertificateSha256: ["a".repeat(64)],
      associatedVersionName: "1.0",
      associatedVersionCode: "1",
      associatedAt: "2026-08-22T12:00:00Z",
      updatedAt: "2026-08-22T12:00:00Z",
      lastLaunchedAt: null,
      launchCount: 0,
    },
    runtime: {
      state: "ready",
      applicationLabel: "DLA Launch Fixture",
      versionName: "1.0",
      versionCode: "1",
      technicalDetail: null,
    },
  };
}

function PlayingPlace() {
  const { item, positionSeconds } = useMediaPlayback();
  return <output data-testid="playing">{item ? `${item.relativePath} ${positionSeconds}` : ""}</output>;
}

function ChooseBonus() {
  const { openAudioSource } = useMediaPlayback();
  return <button type="button" onClick={() => void openAudioSource({ kind: "folder", of: "bonus" })}>Choose bonus</button>;
}

function renderExecutableLibrary({
  launchResult = Promise.resolve(executableActivity("running")),
  running = false,
  onOpenMedia = vi.fn(),
  onManage = vi.fn(),
  recentAction = "launch_executable",
  shelf = "recent",
  contentKind = "unknown",
  workTypes = {},
  played = false,
  english = false,
  readWindowsOnly,
  second = false,
  fix = {},
  addons = {},
  preparedAction = "launch_executable",
  onOpenWork = vi.fn(),
  resume,
  media = {},
}: {
  launchResult?: Promise<LaunchActivity>;
  running?: boolean;
  onOpenMedia?: (installationId: string) => void | Promise<void>;
  onManage?: (installationId: string) => void | Promise<void>;
  recentAction?: LaunchActionKind;
  shelf?: "never" | "recent";
  /** What the files of "installation-app" are. */
  contentKind?: string;
  /** The catalog's work type of works, by code. */
  workTypes?: Record<string, string | null>;
  played?: boolean;
  english?: boolean;
  readWindowsOnly?: (installationId: string) => Promise<boolean>;
  /** A second game, never launched, to select into the featured spot. */
  second?: boolean;
  fix?: Partial<Pick<LibraryGateway, "readGameFix" | "applyGameFix" | "undoGameFix" | "subscribeGameFixProgress">>;
  addons?: Partial<Pick<
    LibraryGateway,
    | "readWorkAddons" | "readLibraryAddons" | "hasInstallationReadme" | "openInstallationReadme"
    | "readAddonGame" | "openAddonPlace" | "readGameAddons" | "forgetAddonsBack" | "installAddonIntoGame" | "removeAddonFromGame"
    | "subscribeAddonGameProgress" | "readLibraryAddonGames" | "readWindowsOnlyWorks"
  >>;
  preparedAction?: LaunchActionKind;
  onOpenWork?: (workCode: string) => void | Promise<void>;
  resume?: MediaResume;
  media?: Partial<Pick<LibraryGateway, "listMediaItems" | "openMediaSession" | "openAudioSource">>;
} = {}) {
  const executable = installation("installation-app", "RJ00000003");
  executable.detection.packageInspection!.classification.contentKind = contentKind as "unknown";
  const other = installation("installation-two", "RJ00000004");
  other.detection.packageInspection!.classification.contentKind = "windows_game";
  const activity = executableActivity(running ? "running" : "exited");
  const shelves: LibraryShelves = {
    installations: second ? [executable, other] : [executable],
    recent: shelf === "recent" ? [{
      installationId: executable.id,
      action: recentAction,
      kind: recentAction === "launch_executable" ? "executable_launch" : "media_session",
      occurredAt: activity.attemptedAt,
      active: running,
    }] : [],
    continueItems: resume ? [resume] : [],
    neverLaunched: [...(shelf === "never" ? [executable.id] : []), ...(second ? [other.id] : [])],
    unfinished: [],
    launchTotals: played ? [{
      installationId: executable.id,
      launchCount: 4,
      totalDurationMs: 7_020_000,
      lastStartedAt: "2026-08-26T12:00:00Z",
    }] : [],
  };
  const readShelves = vi.fn().mockResolvedValue(shelves);
  const listRecentLaunches = vi.fn().mockResolvedValue(running ? [activity] : []);
  const gateway = {
    readShelves,
    listRecentLaunches,
    readLocalPersonalization: vi.fn().mockResolvedValue({
      favorites: [], becauseYou: [], voiceMix: [], activityWorkCount: 0,
      voiceActivityWorkCount: 0, becauseYouMinimum: 2, voiceMixMinimum: 2,
    }),
    readPreparedPackages: vi.fn().mockResolvedValue(
      second
        ? [preparedExecutable(executable.id, preparedAction), preparedExecutable(other.id)]
        : [preparedExecutable(executable.id, preparedAction)],
    ),
    readInstallationHealths: vi.fn().mockResolvedValue([]),
    launchInstallation: vi.fn().mockReturnValue(launchResult),
    stopLaunch: vi.fn().mockResolvedValue(executableActivity("stopping")),
    mediaAssetUrl: vi.fn().mockReturnValue(""),
    openInstallationFolder: vi.fn().mockResolvedValue(undefined),
    resetPlayTime: vi.fn().mockResolvedValue(undefined),
    readWindowsOnly,
    ...fix,
    ...addons,
    ...media,
  } as unknown as LibraryGateway;
  const catalogGateway = {
    readWorks: vi.fn(async (codes: string[]) => (played ? [{
      ...personalWork("RJ00000003"),
      categories: [{ code: "ADV", name: "アドベンチャー", nameEnglish: "Adventure" }],
    }] : codes.flatMap((code) => (workTypes[code] ? [{
      ...personalWork(code),
      title: code,
      titleEnglish: code,
      categories: [{ code: workTypes[code], name: "", nameEnglish: "" }],
    }] : [])))),
  } as unknown as CatalogDetailGateway;
  const translationGateway = english ? {
    shownGames: vi.fn().mockResolvedValue([executable.id]),
    translatedWorks: vi.fn().mockResolvedValue({}),
  } as unknown as TranslationGateway : undefined;
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });

  render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway}>
            <ReaderProvider gateway={gateway}>
              <LibraryPage
                gateway={gateway}
                catalogGateway={catalogGateway}
                translationGateway={translationGateway}
                onManage={onManage}
                onOpenMedia={onOpenMedia}
                onOpenWork={onOpenWork}
              />
              <PlayingPlace />
              {media.openAudioSource ? <ChooseBonus /> : null}
            </ReaderProvider>
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
  return { gateway, readShelves, listRecentLaunches, translationGateway };
}

function preparedExecutable(
  installationId: string,
  action: LaunchActionKind = "launch_executable",
): PreparedPackageInstallation {
  return {
    installationId,
    destinationRoot: `/library/${installationId}`,
    contentRoot: null,
    preferredAction: {
      action,
      relativePath: "Game.exe",
      supportedPlatforms: ["windows"],
      confidence: "high",
      reasonCodes: [],
      expectedSha256: null,
    },
    sourceSet: { kind: "single_archive", volumes: [] },
    archiveRetention: "keep",
    sourcesDeleted: false,
    sourceCleanupError: null,
    installedFileCount: 1,
    installedBytes: 1,
    preparedAt: "2026-08-26T19:37:28Z",
  };
}

function executableActivity(status: LaunchActivity["status"]): LaunchActivity {
  const active = status === "starting" || status === "running" || status === "stopping";
  return {
    id: "launch-app",
    installationId: "installation-app",
    action: "launch_executable",
    targetPath: "Game.exe",
    adapter: "linux_wine",
    status,
    processId: active ? 42 : null,
    error: null,
    attemptedAt: "2026-08-26T19:37:28Z",
    startedAt: "2026-08-26T19:37:28Z",
    endedAt: active ? null : "2026-08-26T19:37:50Z",
    durationMs: active ? null : 22_000,
    exitCode: active ? null : 0,
    stopRequestedAt: null,
  };
}

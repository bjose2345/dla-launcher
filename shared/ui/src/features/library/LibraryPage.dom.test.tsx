// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { CatalogDetailGateway } from "../catalog";
import { ScanInstallActivity } from "../scanner/ScanInstallActivity";
import type { ScanInstall, ScanInstallGateway, ScanInstallView } from "../scanner/types";
import type { TranslationGateway } from "../translation/types";
import type { AndroidAppGateway, AndroidAppView } from "../../android-package";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { ReaderProvider } from "./ReaderProvider";
import { LibraryPage } from "./LibraryPage";
import { MediaPlaybackProvider } from "./MediaPlaybackProvider";
import type {
  GameFixProgress,
  GameFixView,
  Installation,
  LaunchActionKind,
  LaunchActivity,
  LibraryGateway,
  LibraryShelves,
  PersonalizedRecommendationItem,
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
  it("launches a prepared executable from Recent with its arrow instead of opening its review", async () => {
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
      "RJ00000003",
      "Adventure",
      "2026",
      "English",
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
      "RJ00000003",
      "Adventure",
      "2026",
      "Windows only",
    ]);
    const actions = feature.querySelector(".library-feature-actions")!;
    const notice = within(actions as HTMLElement).getByRole("status");
    expect(notice.querySelector("strong")?.textContent).toBe("Not supported on Linux");
    expect(notice.querySelector("p")?.textContent).toBe("This game runs only on Windows.");
    expect(notice.querySelector("button")).toBeNull();
    const play = within(feature).getByRole("button", { name: "Play" }) as HTMLButtonElement;
    expect(play.disabled).toBe(false);
    expect(readWindowsOnly).toHaveBeenCalledTimes(1);
    expect(readWindowsOnly).toHaveBeenCalledWith("installation-app");
  });

  it("draws the featured card's text only once the answer is in, so the chip and notice never move it", async () => {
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
    const never = (await screen.findByRole("heading", { name: "Never launched" })).closest("section")!;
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
    await waitFor(() => expect(late.querySelector(".library-feature-copy")!.hasAttribute("data-settling")).toBe(false), { timeout: 1_000 });
    expect(within(late).queryByText("Windows only")).toBeNull();
  });

  it("launches a prepared executable from Never launched with its arrow instead of opening its review", async () => {
    const onManage = vi.fn();
    const { gateway } = renderExecutableLibrary({ onManage, shelf: "never" });

    const neverLaunched = (await screen.findByRole("heading", { name: "Never launched" }))
      .closest("section");
    expect(neverLaunched).toBeTruthy();
    const card = within(neverLaunched!).getByRole("button", { name: /^(?!More for |Play: )[\s\S]*RJ00000003/ });
    await within(card).findByText("Play");
    fireEvent.click(within(neverLaunched!).getByRole("button", { name: /^Play: / }));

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
    expect(chips(feature)).toEqual(["RJ00000003", "Adventure", "2026"]);
    expect(await menuItems()).not.toContain("Remove fix");
  });

  it("reads nothing and shows nothing where the launcher cannot apply fixes, or for a work that is not a game", async () => {
    renderExecutableLibrary({ played: true });
    let feature = await featured();
    await within(feature).findByText("Adventure");
    expect(notice(feature)).toBeNull();
    expect(chips(feature)).toEqual(["RJ00000003", "Adventure", "2026"]);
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
    const chip = feature.querySelector(".library-feature-meta .library-feature-relation");
    expect(chip?.textContent).toBe("Patch");
    expect(chip?.getAttribute("data-family")).toBe("patch");
    const requires = within(feature).getByRole("group", { name: "Requires" });
    expect(requires.querySelectorAll(".addon-row-placeholder")).toHaveLength(1);
    expect(within(requires).getByRole("button", { name: "Sample Base" }).getAttribute("title")).toBe("Sample Base");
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
    fireEvent.click(within(requires).getByRole("button", { name: "Sample Base" }));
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
    const requires = await within(feature).findByRole("group", { name: "Requires" });
    expect(requires.querySelectorAll("img")).toHaveLength(1);
    fireEvent.click(within(requires).getByRole("button", { name: "Sample Base" }));

    await waitFor(() => expect(within(feature).getByRole("heading", { level: 2 }).textContent).toBe("RJ00000004"));
    expect(within(feature).queryByRole("group", { name: "Requires" })).toBeNull();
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

function renderExecutableLibrary({
  launchResult = Promise.resolve(executableActivity("running")),
  running = false,
  onOpenMedia = vi.fn(),
  onManage = vi.fn(),
  recentAction = "launch_executable",
  shelf = "recent",
  played = false,
  english = false,
  readWindowsOnly,
  second = false,
  fix = {},
  addons = {},
  preparedAction = "launch_executable",
  onOpenWork = vi.fn(),
}: {
  launchResult?: Promise<LaunchActivity>;
  running?: boolean;
  onOpenMedia?: (installationId: string) => void | Promise<void>;
  onManage?: (installationId: string) => void | Promise<void>;
  recentAction?: LaunchActionKind;
  shelf?: "never" | "recent";
  played?: boolean;
  english?: boolean;
  readWindowsOnly?: (installationId: string) => Promise<boolean>;
  /** A second game, never launched, to select into the featured spot. */
  second?: boolean;
  fix?: Partial<Pick<LibraryGateway, "readGameFix" | "applyGameFix" | "undoGameFix" | "subscribeGameFixProgress">>;
  addons?: Partial<Pick<
    LibraryGateway,
    "readWorkAddons" | "readLibraryAddons" | "hasInstallationReadme" | "openInstallationReadme"
  >>;
  preparedAction?: LaunchActionKind;
  onOpenWork?: (workCode: string) => void | Promise<void>;
} = {}) {
  const executable = installation("installation-app", "RJ00000003");
  const other = installation("installation-two", "RJ00000004");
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
    continueItems: [],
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
  } as unknown as LibraryGateway;
  const catalogGateway = {
    readWorks: vi.fn().mockResolvedValue(played ? [{
      ...personalWork("RJ00000003"),
      categories: [{ code: "ADV", name: "アドベンチャー", nameEnglish: "Adventure" }],
    }] : []),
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

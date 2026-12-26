// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { MediaPlaybackProvider } from "../library/MediaPlaybackProvider";
import type { DeliveryGateway, DeliveryView } from "../delivery/types";
import type { Installation, LaunchActivity, LibraryGateway, LibraryLaunchTotals } from "../library/types";
import type { ScanInstallGateway, WorkOnThisPc } from "../scanner/types";
import { WorkLibraryRow, WorkLocalActionButton, WorkPlayedRows } from "./WorkDetailPage";

afterEach(() => {
  cleanup();
  window.localStorage.clear();
  vi.useRealTimers();
});

const INSTALLATION = "installation-1";

describe("a work's launch block outside the Library", () => {
  it("shows play time in the data table and no list of launches", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(2026, 10, 17, 12));
    const onOpenLibrary = vi.fn();
    renderBlock({
      totals: { installationId: INSTALLATION, launchCount: 14, totalDurationMs: 18_720_000, lastStartedAt: new Date(2026, 10, 16, 19, 34).toISOString() },
      launches: [launch("exited")],
      onOpenLibrary,
    });

    await waitFor(() => expect(rows()).toEqual([
      ["Played", "5 h 12 m"],
      ["Last played", "Yesterday"],
      ["In Library", "Open →"],
    ]));
    expect(screen.getByRole("button", { name: /^Play/ })).toBeTruthy();
    expect(screen.queryByText("Recent launches")).toBeNull();
    expect(screen.queryByText(/Exited after/)).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: /^Open in Library/ }));
    expect(onOpenLibrary).toHaveBeenCalledWith(INSTALLATION);
  });

  it("says a running work is running and offers Stop", async () => {
    renderBlock({
      totals: { installationId: INSTALLATION, launchCount: 2, totalDurationMs: 600_000, lastStartedAt: "2026-11-10T10:00:00Z" },
      launches: [launch("running")],
    });

    await waitFor(() => expect(rows()).toEqual([["Played", "10 m"], ["Last played", "Now…"]]));
    expect(document.querySelector(".is-running dd")?.textContent).toBe("Now…");
    expect(screen.getByRole("button", { name: /^Stop/ })).toBeTruthy();
  });

  it("has no play rows for a work never started, and none when play time is hidden", async () => {
    renderBlock({ totals: null, launches: [] });
    await waitFor(() => expect(screen.getByRole("button", { name: /^Play/ })).toBeTruthy());
    expect(rows()).toEqual([]);
    cleanup();

    window.localStorage.setItem(PREFERENCES_KEY, JSON.stringify({ showPlayTime: false }));
    renderBlock({
      totals: { installationId: INSTALLATION, launchCount: 3, totalDurationMs: 600_000, lastStartedAt: "2026-11-10T10:00:00Z" },
      launches: [launch("exited")],
    });
    await waitFor(() => expect(screen.getByRole("button", { name: /^Play/ })).toBeTruthy());
    expect(rows()).toEqual([]);
  });

  it("keeps the error of a start that failed, and has no Library row inside the Library", async () => {
    renderBlock({ totals: null, launches: [{ ...launch("failed"), error: "wine is not installed" }] });

    expect((await screen.findByRole("alert")).textContent).toBe("Could not start this work: wine is not installed");
    expect(screen.queryByRole("button", { name: /^Open in Library/ })).toBeNull();
  });

  it("says to wait, in the player's words, when Play is refused while a fix changes the game", async () => {
    renderBlock({ totals: null, launches: [], launchInstallation: vi.fn().mockRejectedValue("held_by_fix") });

    fireEvent.click(await screen.findByRole("button", { name: /^Play/ }));
    expect((await screen.findByRole("alert")).textContent).toBe("Wait for the fix to finish.");
  });

  it("starts a sound work in the app's own player", async () => {
    const openMediaSession = vi.fn(() => new Promise<never>(() => undefined));
    const entry = installation();
    renderBlock({
      totals: null,
      launches: [],
      openMediaSession,
      installed: {
        ...entry,
        overrides: { ...entry.overrides, preferredAction: { action: "play_audio", target: { kind: "relative_path", path: "mp3" } } },
      },
    });

    fireEvent.click(await screen.findByRole("button", { name: /^(Play|Listen)/ }));
    await waitFor(() => expect(openMediaSession).toHaveBeenCalledTimes(1));
    expect(openMediaSession.mock.calls[0]).toContain(INSTALLATION);
  });
});

describe("a work's copy on this PC", () => {
  it("offers the copy the scan found in place of Scan to install, the download as a link", async () => {
    const { openScanner } = renderOffer({
      entries: [],
      here: {
        pending: null,
        copy: { sessionId: "scan", key: "copy", kind: "folder", name: "copy", fileCount: 3, sizeBytes: 4096, volumeCount: 1 },
        archiveNewer: null,
      },
    });

    expect(await screen.findByRole("button", { name: "Install from this PC" })).toBeTruthy();
    expect(screen.getByText("Already on this PC")).toBeTruthy();
    expect(await screen.findByRole("button", { name: "or download from the Archive" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Scan to install/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /Download from the Archive/ })).toBeNull();
    expect(openScanner).not.toHaveBeenCalled();
  });

  it("offers what a work without a copy gets when a Library entry's archive is gone", async () => {
    renderOffer({
      entries: [waitingEntry()],
      here: { pending: { installationId: "waiting", present: false }, copy: null, archiveNewer: null },
    });

    expect(await screen.findByRole("button", { name: /Scan to install/ })).toBeTruthy();
    expect(await screen.findByRole("button", { name: /Download from the Archive/ })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Install from this PC" })).toBeNull();
  });

  it("installs a Library entry still waiting to be unpacked from the page, in one click", async () => {
    const { installArchive } = renderOffer({
      entries: [waitingEntry()],
      here: { pending: { installationId: "waiting", present: true }, copy: null, archiveNewer: null },
    });

    fireEvent.click(await screen.findByRole("button", { name: "Install from this PC" }));

    await waitFor(() => expect(installArchive).toHaveBeenCalledWith("waiting"));
  });
});

function renderOffer({ entries, here }: { entries: Installation[]; here: WorkOnThisPc }) {
  const gateway = {
    listInstallationsForWork: vi.fn().mockResolvedValue(entries),
    readPreparedPackages: vi.fn().mockResolvedValue([]),
    listInstallationLaunchHistory: vi.fn().mockResolvedValue([]),
  } as unknown as LibraryGateway;
  const view: DeliveryView = { revision: 0, available: true, account: "demo", installFolder: "/games", jobs: [], progress: null };
  const delivery = {
    read: vi.fn().mockResolvedValue(view),
    subscribe: () => () => undefined,
  } as unknown as DeliveryGateway;
  const installArchive = vi.fn(async () => ({ revision: 1, installFolder: "/games", installs: [] }));
  const installs = {
    readInstalls: vi.fn().mockResolvedValue({ revision: 0, installFolder: "/games", installs: [] }),
    subscribeInstalls: vi.fn(async () => () => undefined),
    selectInstallFolder: vi.fn(),
    installArchive,
    cancelInstall: vi.fn(),
    findWorkOnThisPc: vi.fn().mockResolvedValue(here),
  } as unknown as ScanInstallGateway;
  const openScanner = vi.fn();
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway}>
            <WorkLocalActionButton
              workCode="RJ00000001"
              gateway={gateway}
              deliveryGateway={delivery}
              installs={installs}
              onOpenScanner={openScanner}
              onOpenInstallation={vi.fn()}
              onOpenMedia={vi.fn()}
            />
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
  return { openScanner, installArchive };
}

function waitingEntry(): Installation {
  const entry = installation();
  return {
    ...entry,
    id: "waiting",
    status: "needs_review",
    detection: {
      ...entry.detection,
      packageInspection: { safety: "safe" } as Installation["detection"]["packageInspection"],
    },
    overrides: { ...entry.overrides, preferredAction: null, reviewedAt: null },
  };
}

const PREFERENCES_KEY = "dla-launcher:presentation:v1";

function rows(): string[][] {
  return [...document.querySelectorAll("dl > div")].map((row) => [
    row.querySelector("dt")?.textContent ?? "",
    row.querySelector("dd")?.textContent ?? "",
  ]);
}

function renderBlock({
  totals,
  launches,
  onOpenLibrary,
  launchInstallation = vi.fn(),
  openMediaSession = vi.fn(),
  installed = installation(),
}: {
  totals: LibraryLaunchTotals | null;
  launches: LaunchActivity[];
  onOpenLibrary?: (installationId: string) => void;
  launchInstallation?: LibraryGateway["launchInstallation"];
  openMediaSession?: LibraryGateway["openMediaSession"];
  installed?: Installation;
}) {
  const gateway = {
    listInstallationsForWork: vi.fn().mockResolvedValue([installed]),
    readPreparedPackages: vi.fn().mockResolvedValue([]),
    readShelves: vi.fn().mockResolvedValue({
      installations: [],
      recent: [],
      continueItems: [],
      neverLaunched: [],
      unfinished: [],
      launchTotals: totals ? [totals] : [],
    }),
    listInstallationLaunchHistory: vi.fn().mockResolvedValue(launches),
    launchInstallation,
    openMediaSession,
    stopLaunch: vi.fn(),
  } as unknown as LibraryGateway;
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway}>
            <dl>
              <WorkPlayedRows workCode="RJ00000001" gateway={gateway} />
              {onOpenLibrary ? (
                <WorkLibraryRow workCode="RJ00000001" gateway={gateway} onOpen={onOpenLibrary} />
              ) : null}
            </dl>
            <WorkLocalActionButton
              workCode="RJ00000001"
              gateway={gateway}
              onOpenScanner={vi.fn()}
              onOpenInstallation={vi.fn()}
              onOpenMedia={vi.fn()}
            />
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
}

function launch(status: LaunchActivity["status"]): LaunchActivity {
  return {
    id: `launch-${status}`,
    installationId: INSTALLATION,
    action: "launch_executable",
    targetPath: "game",
    adapter: null,
    status,
    processId: 4242,
    error: null,
    attemptedAt: "2026-11-16T19:34:00Z",
    startedAt: "2026-11-16T19:34:00Z",
    endedAt: status === "running" ? null : "2026-11-16T19:39:50Z",
    durationMs: status === "running" ? null : 350_000,
    exitCode: status === "exited" ? 0 : null,
    stopRequestedAt: null,
  };
}

function installation(): Installation {
  return {
    id: INSTALLATION,
    scanRootId: null,
    rootPath: "/library/RJ00000001",
    platform: "linux",
    status: "ready",
    detection: {
      sourceScanSessionId: null,
      catalogIdentity: { workCode: "RJ00000001", confidence: "exact", reasonCodes: [] },
      suggestedStatus: "ready",
      contentItems: [],
      launchCandidates: [],
      packageInspection: null,
    },
    overrides: {
      catalogIdentity: null,
      customTitle: "RJ00000001",
      preferredAction: {
        action: "launch_executable",
        target: { kind: "relative_path", path: "game" },
      } as Installation["overrides"]["preferredAction"],
      contentItems: [],
      reviewedAt: "2026-08-15T00:00:00Z",
    },
    discoveredAt: "2026-08-15T00:00:00Z",
    updatedAt: "2026-08-15T00:00:00Z",
  };
}

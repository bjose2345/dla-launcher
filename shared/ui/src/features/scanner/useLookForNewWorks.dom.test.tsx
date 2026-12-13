// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import type { DeliveryEvents, DeliveryGateway, DeliveryJob, DeliveryView } from "../delivery/types";
import { markAutomaticScan, readScannerMemory, rememberListed, rememberSeen } from "./scannerMemory";
import type {
  ScanFinding,
  ScanInstallView,
  ScanProgress,
  ScanSessionView,
  ScannerGateway,
} from "./types";
import { LOOK_INTERVAL_MS, useLookForNewWorks } from "./useLookForNewWorks";

type Options = Parameters<typeof useLookForNewWorks>[0];

let clock = Date.parse("2026-12-08T10:00:00Z");

beforeEach(() => {
  vi.spyOn(Date, "now").mockImplementation(() => clock);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("useLookForNewWorks", () => {
  it("looks when the launcher starts, and when the Scanner opens no sooner than a minute later", async () => {
    const gateway = scannerGateway();
    const hook = renderLook({ gateway });
    await waitFor(() => expect(gateway.startAutomaticScan).toHaveBeenCalledOnce());

    hook.rerender({ scannerOnScreen: true });
    await settle();
    expect(gateway.startAutomaticScan).toHaveBeenCalledOnce();

    hook.rerender({ scannerOnScreen: false });
    clock += LOOK_INTERVAL_MS;
    hook.rerender({ scannerOnScreen: true });
    await waitFor(() => expect(gateway.startAutomaticScan).toHaveBeenCalledTimes(2));
  });

  it("looks when the window comes back while the Scanner is on screen, and not while another page is", async () => {
    const gateway = scannerGateway();
    const focus = windowFocus();
    const hook = renderLook({ gateway, windowGateway: focus.gateway });
    await waitFor(() => expect(gateway.startAutomaticScan).toHaveBeenCalledOnce());

    clock += LOOK_INTERVAL_MS;
    focus.come();
    await settle();
    expect(gateway.startAutomaticScan).toHaveBeenCalledOnce();

    hook.rerender({ scannerOnScreen: true });
    await waitFor(() => expect(gateway.startAutomaticScan).toHaveBeenCalledTimes(2));

    clock += LOOK_INTERVAL_MS;
    focus.come();
    await waitFor(() => expect(gateway.startAutomaticScan).toHaveBeenCalledTimes(3));
  });

  it("waits for an install to end before it looks", async () => {
    const gateway = scannerGateway();
    let publish: (view: ScanInstallView) => void = () => undefined;
    vi.mocked(gateway.readInstalls).mockResolvedValue(installView(1, "installing"));
    vi.mocked(gateway.subscribeInstalls).mockImplementation(async (listener) => {
      publish = listener;
      return () => undefined;
    });
    renderLook({ gateway });
    await waitFor(() => expect(gateway.readInstalls).toHaveBeenCalled());
    await settle();
    expect(gateway.startAutomaticScan).not.toHaveBeenCalled();

    act(() => publish(installView(2, "installed")));
    await waitFor(() => expect(gateway.startAutomaticScan).toHaveBeenCalledOnce());
  });

  it("waits for a download to end before it looks", async () => {
    const gateway = scannerGateway();
    let events: DeliveryEvents | undefined;
    const delivery = {
      read: vi.fn().mockResolvedValue(deliveryView(1, "downloading")),
      subscribe: vi.fn((listener: DeliveryEvents) => {
        events = listener;
        return () => undefined;
      }),
    } as unknown as DeliveryGateway;
    renderLook({ gateway, deliveryGateway: delivery });
    await waitFor(() => expect(delivery.read).toHaveBeenCalled());
    await settle();
    expect(gateway.startAutomaticScan).not.toHaveBeenCalled();

    act(() => events!.onChange(deliveryView(2, "installed")));
    await waitFor(() => expect(gateway.startAutomaticScan).toHaveBeenCalledOnce());
  });

  it("waits for a scan to end before it looks, even one the Scanner page started and left", async () => {
    const gateway = scannerGateway();
    let report: (progress: ScanProgress) => void = () => undefined;
    vi.mocked(gateway.readLatest).mockResolvedValue(sessionView("session-1", "running"));
    vi.mocked(gateway.subscribeProgress).mockImplementation(async (listener) => {
      report = listener;
      return () => undefined;
    });
    renderLook({ gateway });
    await waitFor(() => expect(gateway.readLatest).toHaveBeenCalled());
    await settle();
    expect(gateway.startAutomaticScan).not.toHaveBeenCalled();

    const done = sessionView("session-1", "completed");
    vi.mocked(gateway.readLatest).mockResolvedValue(done);
    act(() => report({
      sessionId: "session-1",
      status: "completed",
      counters: done.session.counters,
      currentRelativePath: null,
    }));
    await waitFor(() => expect(gateway.startAutomaticScan).toHaveBeenCalledOnce());
  });

  it("never looks once the user turned looking off", async () => {
    window.localStorage.setItem("dla-launcher:presentation:v1", JSON.stringify({ lookForNewWorks: false }));
    const gateway = scannerGateway();
    renderLook({ gateway, scannerOnScreen: true });
    await waitFor(() => expect(gateway.readLatest).toHaveBeenCalled());
    await settle();

    expect(gateway.startAutomaticScan).not.toHaveBeenCalled();
    expect(count()).toBe(0);
  });

  it("counts none on a folder's first list, then the works the user has not had on screen", async () => {
    const gateway = scannerGateway({
      findings: [
        finding("a"),
        finding("b"),
        finding("c", { inLibrary: { installationId: "installation-c", sameFiles: true, workCode: null } }),
        finding("d", { ignored: true }),
      ],
    });
    renderLook({ gateway });
    await waitFor(() => expect(readScannerMemory().seen["root-1"]).toEqual(["a", "b", "c", "d"]));
    expect(count()).toBe(0);

    act(() => rememberSeen("root-1", ["a"]));
    expect(count()).toBe(1);
  });

  it("counts what a look found once it ends, and reads the list on screen before it starts", async () => {
    rememberSeen("root-1", ["a"]);
    const gateway = scannerGateway({ findings: [finding("a")] });
    let report: (progress: ScanProgress) => void = () => undefined;
    vi.mocked(gateway.subscribeProgress).mockImplementation(async (listener) => {
      report = listener;
      return () => undefined;
    });
    const look = sessionView("session-2", "running");
    vi.mocked(gateway.startAutomaticScan!).mockResolvedValue(look);
    renderLook({ gateway });
    await waitFor(() => expect(gateway.startAutomaticScan).toHaveBeenCalledOnce());
    expect(gateway.listFindings).toHaveBeenCalledWith("session-1");
    expect(vi.mocked(gateway.listFindings).mock.invocationCallOrder[0])
      .toBeLessThan(vi.mocked(gateway.startAutomaticScan!).mock.invocationCallOrder[0]!);
    await waitFor(() => expect(readScannerMemory().automatic).toEqual(["session-2"]));

    const done = sessionView("session-2", "completed");
    vi.mocked(gateway.readLatest).mockResolvedValue(done);
    vi.mocked(gateway.listFindings).mockResolvedValue(findingList("session-2", [finding("a"), finding("b")]));
    act(() => report({
      sessionId: "session-2",
      status: "completed",
      counters: done.session.counters,
      currentRelativePath: null,
    }));

    await waitFor(() => expect(count()).toBe(1));
    expect(readScannerMemory().listed?.session.id).toBe("session-2");
  });

  it("forgets a kept list that can no longer be read, and looks all the same", async () => {
    rememberListed(sessionView("session-1", "completed"));
    markAutomaticScan("session-2");
    const gateway = scannerGateway();
    vi.mocked(gateway.readLatest).mockResolvedValue(sessionView("session-2", "failed"));
    vi.mocked(gateway.listFindings).mockRejectedValue(new Error("scan session was not found"));
    renderLook({ gateway });

    await waitFor(() => expect(gateway.startAutomaticScan).toHaveBeenCalledOnce());
    expect(gateway.listFindings).toHaveBeenCalledWith("session-1");
    expect(readScannerMemory().listed).toBeNull();
  });

  it("neither looks nor counts where the launcher has no scanner", async () => {
    renderLook({ gateway: undefined, scannerOnScreen: true });
    await settle();
    expect(count()).toBe(0);
  });
});

function Probe(options: Options) {
  return <output aria-label="New works">{useLookForNewWorks(options)}</output>;
}

function renderLook(options: Partial<Options> & Pick<Options, "gateway">) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity }, mutations: { retry: false } },
  });
  let current: Options = {
    progressGateway: undefined,
    deliveryGateway: undefined,
    scannerOnScreen: false,
    ...options,
  };
  const tree = () => (
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <Probe {...current} />
      </PresentationProvider>
    </QueryClientProvider>
  );
  const view = render(tree());
  return {
    rerender(next: Partial<Options>) {
      current = { ...current, ...next };
      view.rerender(tree());
    },
  };
}

function count(): number {
  return Number(screen.getByRole("status", { name: "New works" }).textContent);
}

async function settle() {
  for (let round = 0; round < 5; round += 1) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

function windowFocus() {
  let listener: () => void = () => undefined;
  return {
    gateway: {
      subscribeWindowFocus: vi.fn(async (next: () => void) => {
        listener = next;
        return () => undefined;
      }),
    },
    come: () => act(() => listener()),
  };
}

function scannerGateway(options: { findings?: ScanFinding[] } = {}): ScannerGateway {
  return {
    readLatest: vi.fn().mockResolvedValue(sessionView("session-1", "completed")),
    startAutomaticScan: vi.fn().mockResolvedValue(null),
    listFindings: vi.fn().mockResolvedValue(findingList("session-1", options.findings ?? [])),
    readInstalls: vi.fn().mockResolvedValue(installView(1)),
    subscribeInstalls: vi.fn().mockResolvedValue(() => undefined),
    subscribeProgress: vi.fn().mockResolvedValue(() => undefined),
  } as unknown as ScannerGateway;
}

function installView(revision: number, status?: "installing" | "installed"): ScanInstallView {
  return {
    revision,
    installFolder: "/home/developer/DLA Library",
    installs: status ? [{
      installationId: "installation-1",
      rootId: "root-1",
      key: "a",
      name: "a.zip",
      workCode: null,
      status,
      detail: null,
      conflict: null,
    }] : [],
  };
}

function deliveryView(revision: number, status: DeliveryJob["status"]): DeliveryView {
  return {
    revision,
    available: true,
    account: "subscriber",
    installFolder: "/home/developer/DLA Library",
    jobs: [{
      id: "job-1",
      workCode: "RJ01000001",
      releaseDate: "2026-10-01",
      version: "1.0",
      updateDate: "2026-10-01",
      archives: [],
      installFolder: "/home/developer/DLA Library",
      status,
      receivedBytes: 0,
      problem: null,
      detail: null,
      installationId: null,
      createdAt: "2026-12-08T09:00:00Z",
      updatedAt: "2026-12-08T09:00:00Z",
    }],
    progress: null,
  };
}

function findingList(sessionId: string, findings: ScanFinding[]) {
  return { sessionId, rootId: "root-1", rootPath: "/home/developer/My Works", findings };
}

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
      options: { followSymlinks: false, hashPolicy: "candidate_archives", workerLimit: 4 },
      counters: {
        discoveredFiles: 2,
        discoveredDirectories: 1,
        inspectedFiles: 2,
        matched: 0,
        ambiguous: 0,
        unmatched: 2,
        recoverableErrors: 0,
      },
      startedAt: "2026-12-08T09:00:00Z",
      finishedAt: status === "running" ? null : "2026-12-08T09:01:00Z",
      fatalErrorCode: null,
      fatalErrorMessage: null,
    },
  };
}

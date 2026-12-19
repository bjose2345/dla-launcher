// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import type {
  FoundCopy,
  ScanAddResponse,
  ScanInstall,
  ScanInstallGateway,
  ScanInstallView,
  WorkOnThisPc,
} from "../scanner/types";
import type { AddonInstallQuestion, DeliveryGateway, DeliveryView } from "./types";
import { WorkInstallFromThisPc, type ThisPcStarted } from "./WorkInstallFromThisPc";

afterEach(cleanup);

const WORK = "RJ09000020";

function copy(overrides: Partial<FoundCopy> = {}): FoundCopy {
  return {
    sessionId: "scan",
    key: "copy",
    kind: "archive",
    name: "copy.zip",
    fileCount: 1,
    sizeBytes: 2048,
    volumeCount: 1,
    release: null,
    ...overrides,
  };
}

function queued(installationId: string, workCode: string): ScanInstall {
  return {
    installationId,
    rootId: "root",
    key: installationId,
    name: `${installationId}.zip`,
    workCode,
    status: "queued",
    detail: null,
    conflict: null,
  };
}

function setup({
  here,
  installFolder = "/games",
  question = null,
  refusal = false,
  account = null,
}: {
  here: WorkOnThisPc;
  installFolder?: string | null;
  question?: AddonInstallQuestion | null;
  refusal?: boolean;
  account?: string | null;
}) {
  const calls: string[] = [];
  let installView: ScanInstallView = { revision: 0, installFolder, installs: [] };
  const next = (installs: ScanInstall[]) => {
    installView = { ...installView, revision: installView.revision + 1, installs: [...installView.installs, ...installs] };
    return installView;
  };
  const installs = {
    readInstalls: vi.fn(async () => installView),
    subscribeInstalls: vi.fn(async () => () => undefined),
    selectInstallFolder: vi.fn(async () => {
      calls.push("choose folder");
      return null;
    }),
    installArchive: vi.fn(async (installationId: string) => {
      calls.push(`unpack ${installationId}`);
      return next([queued(installationId, WORK)]);
    }),
    cancelInstall: vi.fn(async (installationId: string) => {
      calls.push(`cancel ${installationId}`);
      installView = {
        ...installView,
        revision: installView.revision + 1,
        installs: installView.installs.map((install) => (
          install.installationId === installationId ? { ...install, status: "cancelled" as const } : install
        )),
      };
      return installView;
    }),
    addFindings: vi.fn(async (sessionId: string, findings: { key: string }[]): Promise<ScanAddResponse> => {
      const key = findings[0]!.key;
      calls.push(`add ${sessionId}/${key}`);
      if (refusal) {
        return {
          results: [{ key, outcome: "refused", installationId: null, refusal: "needs_base", detail: null }],
          installs: installView,
        };
      }
      const workCode = key === "base-copy" ? "RJ09000010" : WORK;
      return {
        results: [{ key, outcome: "installing", installationId: `entry-${key}`, refusal: null, detail: null }],
        installs: next([queued(`entry-${key}`, workCode)]),
      };
    }),
  } as unknown as ScanInstallGateway;

  const deliveryView: DeliveryView = {
    revision: 0,
    available: true,
    account,
    installFolder: "/games",
    jobs: [],
    progress: null,
  };
  const delivery = {
    read: vi.fn().mockResolvedValue(deliveryView),
    subscribe: () => () => undefined,
    install: vi.fn(async (workCode: string) => {
      calls.push(`download ${workCode}`);
      return { ...deliveryView, revision: calls.length };
    }),
    readAddonInstallQuestion: vi.fn().mockResolvedValue(question),
  } as unknown as DeliveryGateway;

  function Page() {
    const [started, setStarted] = useState<ThisPcStarted | null>(null);
    return (
      <div className="work-source-actions">
        <WorkInstallFromThisPc
          workCode={WORK}
          workTitle="Sample Add-on"
          here={here}
          installs={installs}
          deliveryGateway={delivery}
          started={started}
          onStarted={setStarted}
          onOpenInstallation={() => undefined}
        />
      </div>
    );
  }
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PresentationProvider>
        <Page />
      </PresentationProvider>
    </QueryClientProvider>,
  );
  return { calls, installs };
}

const found: WorkOnThisPc = { pending: null, copy: copy(), archiveNewer: null };

describe("WorkInstallFromThisPc", () => {
  it("puts the copy first and the download in a link, and installs the copy without downloading", async () => {
    const { calls } = setup({ here: found });

    expect(screen.getByText("Already on this PC")).toBeTruthy();
    expect(document.querySelector(".delivery-work-hint")).toBeNull();
    const link = await screen.findByRole("button", { name: "or download from the Archive" });
    expect(link.parentElement?.textContent).toContain("(requires an Elite account)");

    fireEvent.click(screen.getByRole("button", { name: "Install from this PC" }));

    expect(await screen.findByText("Waiting to install")).toBeTruthy();
    expect(calls).toEqual(["add scan/copy"]);
    expect(screen.getByRole("button", { name: "Install from this PC" }).hasAttribute("disabled")).toBe(true);
  });

  it("names the copy's version, and its day when the release has no version name", async () => {
    setup({ here: { ...found, copy: copy({ release: { day: "2024-05-01" } }) } });

    expect(screen.getByText("Version 2024-05-01 is already on this PC")).toBeTruthy();
  });

  it("puts the download first when the Archive has a newer release than the copy", async () => {
    const { calls } = setup({
      here: { pending: null, copy: copy({ release: { day: "2020-01-01", version: "1.0" } }), archiveNewer: { day: "2021-01-01", version: "2.0.5" } },
      account: "demo",
    });

    expect(await screen.findByText("Version 1.0 is on this PC · The Archive has 2.0.5")).toBeTruthy();
    expect(screen.getByText("The Archive has a newer version. You can also install yours and update later.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Install from this PC" })).toBeNull();

    fireEvent.click(await screen.findByRole("button", { name: /Download version 2\.0\.5/ }));
    await waitFor(() => expect(calls).toEqual(["download RJ09000020"]));
  });

  it("still installs an older copy when asked to", async () => {
    const { calls } = setup({
      here: { pending: null, copy: copy({ release: { day: "2020-01-01", version: "1.0" } }), archiveNewer: { day: "2021-01-01", version: "2.0.5" } },
    });

    fireEvent.click(await screen.findByRole("button", { name: "or install version 1.0 from this PC" }));

    await waitFor(() => expect(calls).toEqual(["add scan/copy"]));
  });

  it("unpacks a Library entry still waiting to be installed, and cancels it", async () => {
    const { calls } = setup({ here: { pending: { installationId: "waiting", present: true }, copy: null, archiveNewer: null } });

    expect(screen.getByText("Already on this PC")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Install from this PC" }));
    fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));

    await waitFor(() => expect(calls).toEqual(["unpack waiting", "cancel waiting"]));
    expect(await screen.findByRole("button", { name: "Install from this PC" })).toBeTruthy();
  });

  it("asks for the install folder first, and stops when none is chosen", async () => {
    const { calls } = setup({ here: found, installFolder: null });

    fireEvent.click(screen.getByRole("button", { name: "Install from this PC" }));

    await waitFor(() => expect(calls).toEqual(["choose folder"]));
    expect(screen.queryByText("Waiting to install")).toBeNull();
  });

  it("says why the Scanner refused the copy", async () => {
    setup({ here: found, refusal: true });

    fireEvent.click(screen.getByRole("button", { name: "Install from this PC" }));

    expect((await screen.findByRole("alert")).textContent).toBe("Add its base work first");
  });

  it("installs an add-on's base from this PC first, then the add-on", async () => {
    const baseHere: WorkOnThisPc = { pending: null, copy: copy({ key: "base-copy" }), archiveNewer: null };
    const { calls } = setup({
      here: found,
      question: {
        base: { code: "RJ09000010", title: "", titleEnglish: "Sample Base", relationType: "dlc", thumbnailUrls: [] },
        baseState: "not_installed",
        baseAvailable: true,
        baseSource: "this_pc",
        baseOnThisPc: baseHere,
      },
    });

    fireEvent.click(screen.getByRole("button", { name: "Install from this PC" }));
    const dialog = await screen.findByRole("dialog", { name: "This add-on needs Sample Base" });
    expect(within(dialog).getByText("It's on this PC but not installed yet. Install both?")).toBeTruthy();
    expect(within(dialog).getAllByRole("listitem").map((item) => item.textContent))
      .toEqual(["Sample BaseFrom this PC", "Sample Add-onFrom this PC"]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Install both" }));

    await waitFor(() => expect(calls).toEqual(["add scan/base-copy", "add scan/copy"]));
    expect(await screen.findByText("Waiting to install")).toBeTruthy();
  });
});

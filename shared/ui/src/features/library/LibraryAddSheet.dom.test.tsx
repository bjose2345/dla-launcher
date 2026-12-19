// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import type { CatalogWork } from "../catalog/types";
import type { ScanFinding, ScanInstallGateway, ScanInstallView } from "../scanner/types";
import type { LibraryAddFinding, LibraryAddGateway, LibraryAddView } from "./libraryAdd";
import { LibraryAddButton, LibraryAddSheet } from "./LibraryAddSheet";
import type { AddonBaseState, AddonNeed, AddonRelationType } from "./types";

afterEach(() => {
  cleanup();
});

describe("LibraryAddSheet", () => {
  it("adds the ticked works, waits for a pick where several works fit, and offers to delete archives", async () => {
    const gateway = addGateway();
    renderWithProviders(<LibraryAddSheet {...sheetProps(gateway, reviewView())} />);

    expect(await screen.findByText("5 works found")).toBeTruthy();
    expect(await screen.findByText("Newer version out")).toBeTruthy();
    expect(screen.getByText("Not in the catalog")).toBeTruthy();
    expect((screen.getByRole("checkbox", { name: /RJ00000106/ }) as HTMLInputElement).disabled).toBe(true);
    expect(screen.getByText("1 still need the work picked")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Add 3 works" })).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Pick" }));
    fireEvent.click(screen.getByRole("button", { name: /RJ02000002/ }));
    expect(screen.getByRole("button", { name: "Add 4 works" })).toBeTruthy();

    fireEvent.click(screen.getByLabelText("Delete archives after unpacking"));
    fireEvent.click(screen.getByRole("button", { name: "Add 4 works" }));

    await waitFor(() => expect(gateway.confirmLibraryAdd).toHaveBeenCalledOnce());
    const request = gateway.confirmLibraryAdd.mock.calls[0]![0];
    expect(request.deleteArchives).toBe(true);
    expect(request.items).toEqual([
      { sourceId: "s1", key: "a", workCode: null, unknown: false },
      { sourceId: "s1", key: "b", workCode: null, unknown: false },
      { sourceId: "s1", key: "c", workCode: null, unknown: true },
      { sourceId: "s1", key: "f", workCode: "RJ02000002", unknown: false },
    ]);
  });

  it("follows each work as it arrives and offers metadata for a work outside the catalog", async () => {
    const gateway = addGateway();
    const onManage = vi.fn();
    const view: LibraryAddView = {
      ...reviewView(),
      phase: "adding",
      jobs: [
        { sourceId: "s1", key: "a", kind: "copy", state: "running", installationId: null, error: null, warning: null, doneBytes: 45, totalBytes: 100 },
        { sourceId: "s1", key: "c", kind: "add", state: "done", installationId: "installation-c", error: null, warning: null, doneBytes: null, totalBytes: null },
        { sourceId: "s1", key: "b", kind: "unpack", state: "failed", installationId: null, error: "A folder named RJ01111111 is already in your install folder", warning: null, doneBytes: null, totalBytes: null },
      ],
    };
    renderWithProviders(<LibraryAddSheet {...sheetProps(gateway, view)} onManage={onManage} />);

    expect(await screen.findByText("Copying 45%")).toBeTruthy();
    expect(screen.getByText("A folder named RJ01111111 is already in your install folder")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Add metadata" }));
    expect(onManage).toHaveBeenCalledWith("installation-c");
    expect(screen.queryByRole("checkbox")).toBeNull();
  });

  it("asks for the install folder before the first add, and stops if none is chosen", async () => {
    const gateway = addGateway();
    const installs = installGateway(null);
    const onView = vi.fn();
    renderWithProviders(<LibraryAddButton gateway={gateway} installs={installs} view={null} onView={onView} onOpen={vi.fn()} />);

    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    fireEvent.click(screen.getByRole("menuitem", { name: /Work folders/ }));
    await waitFor(() => expect(installs.selectInstallFolder).toHaveBeenCalledOnce());
    expect(gateway.startLibraryAdd).not.toHaveBeenCalled();

    installs.selectInstallFolder.mockResolvedValueOnce(installView("/library"));
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    fireEvent.click(screen.getByRole("menuitem", { name: /Archives/ }));
    await waitFor(() => expect(gateway.startLibraryAdd).toHaveBeenCalledWith("archives"));
    await waitFor(() => expect(onView).toHaveBeenCalled());
  });
});

describe("LibraryAddSheet with add-ons", () => {
  it("tags an add-on, says where its base stands, and adds it only with its base", async () => {
    const gateway = addGateway();
    const readAddonNeeds = vi.fn(async (codes: string[]) => [
      need("RJ03000002", "RJ03000001", "dlc", "missing"),
      need("RJ03000003", "RJ03000009", "patch", "missing"),
      need("RJ03000004", "RJ03000008", "dlc", "installed"),
    ].filter((addon) => codes.includes(addon.workCode)));
    renderWithProviders(
      <LibraryAddSheet {...sheetProps(gateway, addonView())} addons={{ readAddonNeeds }} />,
    );

    // Nothing is sent before the launcher has said which works are add-ons.
    expect((screen.getByRole("button", { name: "Add 5 works" }) as HTMLButtonElement).disabled).toBe(true);
    expect(await screen.findByRole("button", { name: "Add 4 works" })).toBeTruthy();
    expect(readAddonNeeds).toHaveBeenCalledWith(["RJ03000001", "RJ03000002", "RJ03000003", "RJ03000004", "RJ03000005"]);

    expect(row("RJ03000002").querySelector(".scan-finding-chip")?.textContent).toBe("DLC");
    expect(row("RJ03000003").querySelector(".scan-finding-chip")?.textContent).toBe("Patch");
    // Its base is listed here, not yet added.
    expect(row("RJ03000002").querySelector(".addon-base-status")?.textContent)
      .toBe("Requires Base RJ03000001 · Not installed yet");
    expect(row("RJ03000004").querySelector(".addon-base-status")?.textContent)
      .toBe("Requires Base RJ03000008 · In your Library");
    expect(row("RJ03000001").querySelector(".scan-finding-chip, .addon-base-status")).toBeNull();

    const lonely = tick("RJ03000003");
    expect(lonely.disabled).toBe(true);
    expect(lonely.checked).toBe(false);
    expect(lonely.title).toBe("Add Base RJ03000009 to your Library first");
    expect(document.getElementById(lonely.getAttribute("aria-describedby")!)?.textContent)
      .toBe("Requires Base RJ03000009 · Not in your Library");
    expect(tick("RJ03000002").disabled).toBe(false);
    expect(tick("RJ03000004").disabled).toBe(false);

    // Without its base the add-on waits; with it, both go in one click.
    fireEvent.click(tick("RJ03000001"));
    expect(screen.getByRole("button", { name: "Add 2 works" })).toBeTruthy();
    expect(tick("RJ03000002").disabled).toBe(true);
    expect(tick("RJ03000002").title).toBe("Add Base RJ03000001 to your Library first");
    fireEvent.click(tick("RJ03000001"));
    expect(tick("RJ03000002").disabled).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: "Add 4 works" }));
    await waitFor(() => expect(gateway.confirmLibraryAdd).toHaveBeenCalledOnce());
    expect(gateway.confirmLibraryAdd.mock.calls[0]![0].items.map((item: { key: string }) => item.key))
      .toEqual(["dlc", "base", "held", "plain"]);
  });

  it("holds a work picked by hand to the rule and a work added as the user's own to none", async () => {
    const gateway = addGateway();
    const view: LibraryAddView = {
      ...addonView(),
      findings: [
        found("bundle", { relativePath: "Bundle", state: "choose", workCode: null, candidates: [{ workCode: "RJ03000003", confidence: "possible" }, { workCode: "RJ03000005", confidence: "possible" }] }, "move"),
        found("mine", { relativePath: "My set", state: "unknown", workCode: null, candidates: [] }, "move"),
      ],
    };
    const readAddonNeeds = vi.fn(async (codes: string[]) => (
      codes.includes("RJ03000003") ? [need("RJ03000003", "RJ03000009", "patch", "missing")] : []
    ));
    renderWithProviders(<LibraryAddSheet {...sheetProps(gateway, view)} addons={{ readAddonNeeds }} />);

    fireEvent.click(await screen.findByRole("button", { name: "Pick" }));
    fireEvent.click(screen.getByRole("button", { name: /RJ03000003/ }));

    await screen.findByText("Not in your Library");
    await waitFor(() => expect(tick("RJ03000003").disabled).toBe(true));
    expect(tick("My set").disabled).toBe(false);
    expect(screen.getByRole("button", { name: "Add 1 work" })).toBeTruthy();
  });

  it("says where each base stands and lets an add-on go only once its base is installed or ticked", async () => {
    const gateway = addGateway();
    const view: LibraryAddView = {
      ...reviewView(),
      findings: [
        found("held", { relativePath: "RJ03000004.zip", kind: "archive", workCode: "RJ03000004" }, "unpack"),
        found("entry", { relativePath: "RJ03000002", workCode: "RJ03000002" }, "move"),
        found("queued", { relativePath: "RJ03000003", workCode: "RJ03000003" }, "move"),
        found("download", { relativePath: "RJ03000005", workCode: "RJ03000005" }, "move"),
        found("nowhere", { relativePath: "RJ03000006", workCode: "RJ03000006" }, "move"),
      ],
    };
    const readAddonNeeds = vi.fn(async (codes: string[]) => [
      need("RJ03000004", "RJ03000008", "dlc", "installed"),
      need("RJ03000002", "RJ03000001", "dlc", "not_installed"),
      need("RJ03000003", "RJ03000007", "patch", "missing"),
      need("RJ03000005", "RJ03000010", "dlc", "installing"),
      need("RJ03000006", "RJ03000009", "patch", "missing"),
    ].filter((addon) => codes.includes(addon.workCode)));
    const installs = installGateway("/library");
    installs.readInstalls.mockResolvedValue({
      revision: 2,
      installFolder: "/library",
      installs: [{
        installationId: "installation-7",
        rootId: "root-1",
        key: "package:entry:7",
        name: "RJ03000007.zip",
        workCode: "RJ03000007",
        status: "queued",
        detail: null,
        conflict: null,
      }],
    });
    renderWithProviders(
      <LibraryAddSheet {...sheetProps(gateway, view)} installs={installs} addons={{ readAddonNeeds }} />,
    );

    expect(await screen.findByRole("button", { name: "Add 1 work" })).toBeTruthy();
    const line = (code: string) => row(code).querySelector(".addon-base-status")?.textContent;
    await waitFor(() => expect(line("RJ03000003")).toBe("Requires Base RJ03000007 · Waiting to install"));
    expect(line("RJ03000004")).toBe("Requires Base RJ03000008 · In your Library");
    expect(line("RJ03000002")).toBe("Requires Base RJ03000001 · Not installed yet");
    expect(line("RJ03000005")).toBe("Requires Base RJ03000010 · Installing…");
    expect(line("RJ03000006")).toBe("Requires Base RJ03000009 · Not in your Library");

    expect(tick("RJ03000004").disabled).toBe(false);
    expect(tick("RJ03000002").title).toBe("Add Base RJ03000001 to your Library first");
    expect(tick("RJ03000003").title).toBe("Base RJ03000007 is still installing");
    expect(tick("RJ03000005").title).toBe("Base RJ03000010 is still installing");
    expect(tick("RJ03000006").title).toBe("Add Base RJ03000009 to your Library first");
    expect(["RJ03000002", "RJ03000003", "RJ03000005", "RJ03000006"].every((code) => tick(code).disabled)).toBe(true);
  });

  it("looks as before when the launcher cannot tell add-ons apart", async () => {
    const gateway = addGateway();
    renderWithProviders(<LibraryAddSheet {...sheetProps(gateway, addonView())} />);

    expect(await screen.findByRole("button", { name: "Add 5 works" })).toBeTruthy();
    expect((screen.getByRole("button", { name: "Add 5 works" }) as HTMLButtonElement).disabled).toBe(false);
    expect(document.querySelector(".addon-base-status")).toBeNull();
  });
});

function addonView(): LibraryAddView {
  return {
    ...reviewView(),
    findings: [
      found("dlc", { relativePath: "RJ03000002", workCode: "RJ03000002" }, "move"),
      found("base", { relativePath: "RJ03000001", workCode: "RJ03000001" }, "move"),
      found("lonely", { relativePath: "RJ03000003", workCode: "RJ03000003" }, "copy"),
      found("held", { relativePath: "RJ03000004.zip", kind: "archive", workCode: "RJ03000004" }, "unpack"),
      found("plain", { relativePath: "RJ03000005", workCode: "RJ03000005" }, "in_place"),
    ],
  };
}

function need(workCode: string, base: string, relationType: AddonRelationType, baseState: AddonBaseState): AddonNeed {
  return { workCode, base: { code: base, title: `Base ${base}`, titleEnglish: "", relationType, thumbnailUrls: [] }, baseState };
}

function row(text: string): HTMLElement {
  return screen.getByRole("checkbox", { name: new RegExp(text) }).closest("li")!;
}

function tick(text: string): HTMLInputElement {
  return screen.getByRole("checkbox", { name: new RegExp(text) }) as HTMLInputElement;
}

function sheetProps(gateway: ReturnType<typeof addGateway>, view: LibraryAddView) {
  return {
    view,
    gateway,
    installs: installGateway("/library"),
    catalogGateway: { readWorks: vi.fn(async (codes: string[]) => codes.map(work)) },
    onHide: vi.fn(),
    onManage: vi.fn(),
  };
}

function renderWithProviders(node: ReactNode) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <PresentationProvider>{node}</PresentationProvider>
    </QueryClientProvider>,
  );
}

function addGateway() {
  return {
    startLibraryAdd: vi.fn().mockResolvedValue(reviewView()),
    readLibraryAdd: vi.fn().mockResolvedValue(null),
    confirmLibraryAdd: vi.fn().mockResolvedValue({ ...reviewView(), phase: "adding" }),
    cancelLibraryAdd: vi.fn().mockResolvedValue(null),
    dismissLibraryAdd: vi.fn().mockResolvedValue(undefined),
    subscribeLibraryAdd: vi.fn().mockResolvedValue(() => undefined),
  } satisfies LibraryAddGateway;
}

function installGateway(folder: string | null) {
  return {
    readInstalls: vi.fn().mockResolvedValue(installView(folder)),
    subscribeInstalls: vi.fn().mockResolvedValue(() => undefined),
    selectInstallFolder: vi.fn<() => Promise<ScanInstallView | null>>().mockResolvedValue(null),
    installArchive: vi.fn(),
    cancelInstall: vi.fn(),
  } satisfies ScanInstallGateway;
}

function installView(folder: string | null): ScanInstallView {
  return { revision: 1, installFolder: folder, installs: [] } as unknown as ScanInstallView;
}

function reviewView(): LibraryAddView {
  return {
    batchId: "batch-1",
    revision: 3,
    phase: "review",
    installFolder: "/library",
    deleteArchives: false,
    sources: [{ sourceId: "s1", displayName: "Downloads", kind: "scan", status: "done", error: null, sessionId: "session-1" }],
    findings: [
      found("a", { relativePath: "RJ01234567 (2024-05-01-01)", workCode: "RJ01234567" }, "copy"),
      found("b", { relativePath: "RJ01111111.zip", kind: "archive", workCode: "RJ01111111" }, "unpack"),
      found("c", { relativePath: "My set", state: "unknown", workCode: null, candidates: [] }, "move"),
      found("d", { relativePath: "RJ00000106", workCode: "RJ00000106", inLibrary: { installationId: "x", sameFiles: true, workCode: "RJ00000106" } }, "move"),
      found("f", { relativePath: "Bundle", state: "choose", workCode: null, candidates: [{ workCode: "RJ02000001", confidence: "possible" }, { workCode: "RJ02000002", confidence: "possible" }] }, "move"),
    ],
    jobs: [],
  };
}

function found(key: string, patch: Partial<ScanFinding>, placement: LibraryAddFinding["placement"]): LibraryAddFinding {
  return {
    sourceId: "s1",
    placement,
    finding: {
      key,
      relativePath: "",
      kind: "folder",
      state: "ready",
      workCode: null,
      candidates: [],
      fileCount: 10,
      sizeBytes: 2048,
      volumeCount: 0,
      incompleteSet: null,
      inLibrary: null,
      ignored: false,
      ...patch,
    },
  };
}

function work(code: string): CatalogWork {
  return {
    code,
    title: `Title ${code}`,
    titleEnglish: "",
    circles: [{ name: "Circle", nameEnglish: "" }],
    mainImageUrls: [],
    thumbnailUrls: [],
    latestUpdate: code === "RJ01234567" ? { date: "2024-07-10", version: "1.1" } : null,
  } as unknown as CatalogWork;
}

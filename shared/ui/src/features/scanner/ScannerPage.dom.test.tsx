// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import type { CatalogWork } from "../catalog/types";
import type { AddonBaseState, AddonNeed, LibraryGateway } from "../library/types";
import { ScannerPage } from "./ScannerPage";
import { markAutomaticScan, readScannerMemory, rememberListed, rememberSeen } from "./scannerMemory";
import { scannerLatestKey } from "./types";
import type {
  ScanAddResponse,
  ScanFinding,
  ScanInstall,
  ScanInstallView,
  ScanProgress,
  ScanSessionView,
  ScannerGateway,
} from "./types";

const rows = vi.hoisted(() => ({ rendered: [] as string[] }));

vi.mock("./ScanFindingRow", async (original) => {
  const { ScanFindingRow } = await original<typeof import("./ScanFindingRow")>();
  return {
    ScanFindingRow: (props: Parameters<typeof ScanFindingRow>[0]) => {
      rows.rendered.push(props.finding.key);
      return ScanFindingRow(props);
    },
  };
});

afterEach(() => {
  cleanup();
});

describe("ScannerPage", () => {
  it("lists one row per work, grouped by what adding it needs", async () => {
    renderScanner(scannerGateway({
      findings: [
        finding({ key: "package:entry:1", relativePath: "RJ01000001.zip", kind: "archive", workCode: "RJ01000001" }),
        finding({
          key: "directory:kanojo",
          relativePath: "kanojo",
          state: "choose",
          workCode: null,
          candidates: [
            { workCode: "RJ01000003", confidence: "strong" },
            { workCode: "RJ01000004", confidence: "strong" },
          ],
        }),
        finding({ key: "directory:old", relativePath: "old_backup", state: "unknown", workCode: null, candidates: [] }),
        finding({
          key: "directory:done",
          relativePath: "RJ01000005",
          workCode: "RJ01000005",
          inLibrary: { installationId: "installation-5", sameFiles: true, workCode: "RJ01000005" },
        }),
      ],
    }));

    const ready = (await screen.findByRole("heading", { name: "Ready to add" })).closest("section")!;
    expect(await within(ready).findByText("Moss Lantern")).toBeTruthy();
    expect(within(ready).getByRole("button", { name: "Install" })).toBeTruthy();
    expect(within(ready).getByText("Exact match")).toBeTruthy();

    const choose = screen.getByRole("heading", { name: "Choose the right work" }).closest("section")!;
    expect(within(choose).getByRole("radio", { name: /^Her Secret ?RJ01000003/ })).toBeTruthy();
    expect(within(choose).getByRole("radio", { name: /English/ })).toBeTruthy();

    const unknown = screen.getByRole("heading", { name: "Not recognised" }).closest("section")!;
    expect(within(unknown).getByText("old_backup", { selector: "strong" })).toBeTruthy();
    expect(within(unknown).getByRole("button", { name: "Add as an unknown work" })).toBeTruthy();

    const library = screen.getByRole("heading", { name: "Already in your Library" }).closest("details")!;
    expect(library.open).toBe(true);
    expect(within(library).getByText("Voice Drama")).toBeTruthy();
  });

  it("says which part of an incomplete archive set to rename or find", async () => {
    renderScanner(scannerGateway({
      findings: [
        finding({
          key: "package:entry:9",
          relativePath: "RJ01000009.part1.exe",
          kind: "archive",
          state: "incomplete",
          workCode: "RJ01000009",
          volumeCount: 2,
          incompleteSet: {
            missingParts: [3],
            renames: [{ from: "RJ01000009part2.rar", to: "RJ01000009.part2.rar" }],
          },
        }),
      ],
    }));

    expect(await screen.findByText("Rename RJ01000009part2.rar to RJ01000009.part2.rar.")).toBeTruthy();
    expect(screen.getByText("Missing: part 3.")).toBeTruthy();
  });

  it("adds a folder in one click, confirms it, and undoes it", async () => {
    const gateway = scannerGateway({
      findings: [finding({ key: "directory:game", relativePath: "KUMQUAT MOTHS", workCode: "RJ01000002" })],
      add: addResponse([{ key: "directory:game", outcome: "added", installationId: "installation-2" }]),
    });
    const library = libraryGateway();
    const onShowInLibrary = vi.fn();
    renderScanner(gateway, { library, onShowInLibrary });

    await screen.findByText("Kumquat Moths");
    fireEvent.click(screen.getByRole("button", { name: "Add" }));

    await waitFor(() => expect(gateway.addFindings).toHaveBeenCalledWith("session-1", [{ key: "directory:game" }]));
    expect(await screen.findByText("Kumquat Moths was added to your Library")).toBeTruthy();
    expect(screen.getByText("In your Library")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Open in Library" }));
    expect(onShowInLibrary).toHaveBeenCalledWith("installation-2");

    fireEvent.click(screen.getAllByRole("button", { name: "Undo" })[0]!);
    await waitFor(() => expect(library.removeInstallation).toHaveBeenCalledWith("installation-2"));
    expect(await screen.findByRole("button", { name: "Add" })).toBeTruthy();
  });

  it("asks for an install folder once before installing an archive", async () => {
    const gateway = scannerGateway({
      findings: [finding({ key: "package:entry:1", relativePath: "RJ01000001.zip", kind: "archive", workCode: "RJ01000001" })],
      installFolder: null,
      add: addResponse([{ key: "package:entry:1", outcome: "installing", installationId: "installation-1" }], {
        installs: [{
          installationId: "installation-1",
          rootId: "root-1",
          key: "package:entry:1",
          name: "RJ01000001.zip",
          workCode: "RJ01000001",
          status: "queued",
          detail: null,
          conflict: null,
        }],
      }),
    });
    renderScanner(gateway);

    expect(await screen.findByText("Archives need an install folder.")).toBeTruthy();
    await screen.findByText("Moss Lantern");
    fireEvent.click(screen.getByRole("button", { name: "Install" }));

    await waitFor(() => expect(gateway.selectInstallFolder).toHaveBeenCalledOnce());
    await waitFor(() => expect(gateway.addFindings).toHaveBeenCalledWith("session-1", [{ key: "package:entry:1" }]));
    expect(await screen.findByText("Waiting to install")).toBeTruthy();
    expect(noticeCount()).toBe(0);
    expect(document.querySelector(".scan-install-folder")?.textContent)
      .toContain("Archives install to /home/developer/DLA Library. Your archives stay where they are.");
  });

  it("confirms a batch with one notice whose Undo takes back every work in it", async () => {
    const gateway = scannerGateway({
      findings: [
        finding({ key: "directory:a", relativePath: "KUMQUAT MOTHS", workCode: "RJ01000002" }),
        finding({ key: "package:entry:1", relativePath: "RJ01000001.zip", kind: "archive", workCode: "RJ01000001" }),
      ],
      add: addResponse([
        { key: "directory:a", outcome: "added", installationId: "installation-a" },
        { key: "package:entry:1", outcome: "installing", installationId: "installation-1" },
      ], { installs: [install({ status: "queued" })] }),
    });
    const library = libraryGateway();
    renderScanner(gateway, { library });

    fireEvent.click(await screen.findByRole("button", { name: "Add all 2" }));

    expect(await screen.findByText("2 works were added to your Library")).toBeTruthy();
    expect(screen.getByText("1 of them are installing in the background.")).toBeTruthy();
    const notice = document.querySelector<HTMLElement>(".app-notice")!;
    fireEvent.click(within(notice).getByRole("button", { name: "Undo" }));
    await waitFor(() => expect(gateway.cancelInstall).toHaveBeenCalledWith("installation-1"));
    expect(library.removeInstallation).toHaveBeenCalledWith("installation-a");
  });

  it("follows an install from the install list after the page comes back, and cancels it there", async () => {
    const gateway = scannerGateway({
      findings: [
        finding({ key: "package:entry:1", relativePath: "RJ01000001.zip", kind: "archive", workCode: "RJ01000001" }),
        finding({ key: "package:entry:2", relativePath: "RJ01000002.zip", kind: "archive", workCode: "RJ01000002" }),
      ],
    });
    vi.mocked(gateway.readInstalls).mockResolvedValue(installView({
      installFolder: "/home/developer/DLA Library",
      installs: [install({ status: "installing" })],
    }));
    const first = renderScanner(gateway);
    expect(await screen.findByText("Installing…")).toBeTruthy();
    first.unmount();

    renderScanner(gateway);
    const row = (await screen.findByText("Installing…")).closest("article")!;
    expect(within(row).queryByRole("button", { name: "Install" })).toBeNull();
    expect(within(row).getByRole("progressbar", { name: "Installing…" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /^Add all/ })).toBeNull();

    fireEvent.click(within(row).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(gateway.cancelInstall).toHaveBeenCalledWith("installation-1"));
  });

  it("shows an install whose Cancel came after the unpack as installed, with Undo", async () => {
    const archive = finding({ key: "package:entry:1", relativePath: "RJ01000001.zip", kind: "archive", workCode: "RJ01000001" });
    const gateway = scannerGateway({ findings: [archive] });
    const running = installView({
      revision: 2,
      installFolder: "/home/developer/DLA Library",
      installs: [install({ status: "installing" })],
    });
    vi.mocked(gateway.readInstalls).mockResolvedValue(running);
    vi.mocked(gateway.cancelInstall).mockResolvedValue(running);
    let publish: (view: ScanInstallView) => void = () => undefined;
    vi.mocked(gateway.subscribeInstalls).mockImplementation(async (listener) => {
      publish = listener;
      return () => undefined;
    });
    const library = libraryGateway();
    renderScanner(gateway, { library });

    const row = (await screen.findByText("Installing…")).closest("article")!;
    fireEvent.click(within(row).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(gateway.cancelInstall).toHaveBeenCalledWith("installation-1"));
    expect(within(row).getByRole("progressbar", { name: "Installing…" })).toBeTruthy();

    vi.mocked(gateway.listFindings).mockResolvedValue({
      sessionId: "session-1",
      rootId: "root-1",
      rootPath: "/home/developer/My Works",
      findings: [{ ...archive, inLibrary: { installationId: "installation-1", sameFiles: true, workCode: "RJ01000001" } }],
    });
    act(() => publish(installView({
      revision: 3,
      installFolder: "/home/developer/DLA Library",
      installs: [install({ status: "installed" })],
    })));

    const installed = (await screen.findByText("Installed and in your Library")).closest("article")!;
    fireEvent.click(within(installed).getByRole("button", { name: "Undo" }));
    await waitFor(() => expect(library.uninstallInstallation).toHaveBeenCalledWith("installation-1"));
  });

  it("keeps an install's bar on its row when a new scan replaces the list", async () => {
    const archive = finding({ key: "package:entry:1", relativePath: "RJ01000001.zip", kind: "archive", workCode: "RJ01000001" });
    const gateway = scannerGateway({
      findings: [archive],
      add: addResponse([{ key: "package:entry:1", outcome: "installing", installationId: "installation-1" }], {
        installs: [install({ status: "queued" })],
      }),
    });
    renderScanner(gateway);

    fireEvent.click(await screen.findByRole("button", { name: "Install" }));
    expect(await screen.findByText("Waiting to install")).toBeTruthy();

    const next = sessionView("completed");
    next.session.id = "session-2";
    vi.mocked(gateway.start).mockResolvedValue(next);
    vi.mocked(gateway.readLatest).mockResolvedValue(next);
    fireEvent.click(screen.getByRole("button", { name: "Scan again" }));

    await waitFor(() => expect(gateway.listFindings).toHaveBeenCalledWith("session-2"));
    const row = (await screen.findByText("Waiting to install")).closest("article")!;
    expect(within(row).queryByRole("button", { name: "Install" })).toBeNull();
    expect(within(row).getByRole("button", { name: "Cancel" })).toBeTruthy();
  });

  it("shows a finished install while the Library holds it, and the archive again once an install was cancelled", async () => {
    const gateway = scannerGateway({
      findings: [
        finding({
          key: "package:entry:1",
          relativePath: "RJ01000001.zip",
          kind: "archive",
          workCode: "RJ01000001",
          inLibrary: { installationId: "installation-1", sameFiles: true, workCode: "RJ01000001" },
        }),
        finding({ key: "package:entry:2", relativePath: "RJ01000002.zip", kind: "archive", workCode: "RJ01000002" }),
      ],
    });
    vi.mocked(gateway.readInstalls).mockResolvedValue(installView({
      installFolder: "/home/developer/DLA Library",
      installs: [
        install({ status: "installed" }),
        install({ installationId: "installation-2", key: "package:entry:2", name: "RJ01000002.zip", status: "cancelled" }),
      ],
    }));
    const library = libraryGateway();
    renderScanner(gateway, { library });

    const installed = (await screen.findByText("Installed and in your Library")).closest("article")!;
    expect(await within(installed).findByText("Moss Lantern")).toBeTruthy();
    const cancelled = (await screen.findByText("Kumquat Moths")).closest("article")!;
    expect(within(cancelled).getByRole("button", { name: "Install" })).toBeTruthy();

    fireEvent.click(within(installed).getByRole("button", { name: "Undo" }));
    await waitFor(() => expect(library.uninstallInstallation).toHaveBeenCalledWith("installation-1"));
  });

  it("follows an update of a work in the Library from the install list", async () => {
    const gateway = scannerGateway({
      findings: [finding({
        key: "package:entry:3",
        relativePath: "RJ01000005_v2.zip",
        kind: "archive",
        workCode: "RJ01000005",
        inLibrary: { installationId: "installation-5", sameFiles: false, workCode: "RJ01000005", update: true },
      })],
    });
    vi.mocked(gateway.readInstalls).mockResolvedValue(installView({
      installs: [install({
        installationId: "installation-5",
        key: "package:entry:3",
        name: "RJ01000005_v2.zip",
        workCode: "RJ01000005",
        status: "installing",
      })],
    }));
    renderScanner(gateway);

    const section = (await screen.findByRole("heading", { name: "Newer versions of your games" })).closest("section")!;
    expect(await within(section).findByText("Installing…")).toBeTruthy();
    expect(within(section).queryByRole("button", { name: "Cancel" })).toBeNull();
    expect(within(section).queryByRole("button", { name: "Update" })).toBeNull();
  });

  it("does not take another scanned folder's install for a finding of the same key", async () => {
    const gateway = scannerGateway({
      findings: [finding({ key: "root", relativePath: "", kind: "archive", workCode: "RJ01000001" })],
    });
    vi.mocked(gateway.readInstalls).mockResolvedValue(installView({
      installFolder: "/home/developer/DLA Library",
      installs: [
        install({ rootId: "root-2", key: "root", name: "My Works", status: "installing" }),
        install({ installationId: "installation-2", rootId: null, key: "root", name: "My Works", status: "installing" }),
      ],
    }));
    renderScanner(gateway);

    expect(await screen.findByRole("button", { name: "Install" })).toBeTruthy();
    expect(screen.queryByText("Installing…")).toBeNull();
  });

  it("needs a pick before it adds a finding with several possible works", async () => {
    const gateway = scannerGateway({
      findings: [finding({
        key: "directory:kanojo",
        relativePath: "kanojo",
        state: "choose",
        workCode: null,
        candidates: [
          { workCode: "RJ01000003", confidence: "strong" },
          { workCode: "RJ01000004", confidence: "strong" },
        ],
      })],
      add: addResponse([{ key: "directory:kanojo", outcome: "added", installationId: "installation-4" }]),
    });
    renderScanner(gateway);

    const section = (await screen.findByRole("heading", { name: "Choose the right work" })).closest("section")!;
    const english = await within(section).findByRole("radio", { name: /English/ });
    const add = within(section).getByRole("button", { name: "Add" }) as HTMLButtonElement;
    expect(add.disabled).toBe(true);

    fireEvent.click(english);
    expect(add.disabled).toBe(false);
    fireEvent.click(add);

    await waitFor(() => expect(gateway.addFindings).toHaveBeenCalledWith("session-1", [
      { key: "directory:kanojo", workCode: "RJ01000004" },
    ]));
  });

  it("adds an unrecognised folder as an unknown work, or ignores it", async () => {
    const gateway = scannerGateway({
      findings: [finding({ key: "directory:old", relativePath: "old_backup", state: "unknown", workCode: null, candidates: [] })],
      add: addResponse([{ key: "directory:old", outcome: "added", installationId: "installation-9" }]),
    });
    renderScanner(gateway);

    fireEvent.click(await screen.findByRole("button", { name: "Ignore" }));
    await waitFor(() => expect(gateway.setFindingIgnored).toHaveBeenCalledWith("root-1", "directory:old", true));

    fireEvent.click(screen.getByRole("button", { name: "Add as an unknown work" }));
    await waitFor(() => expect(gateway.addFindings).toHaveBeenCalledWith("session-1", [
      { key: "directory:old", unknown: true },
    ]));
  });

  it("adds every ready work at once", async () => {
    const gateway = scannerGateway({
      findings: [
        finding({ key: "directory:a", relativePath: "KUMQUAT MOTHS", workCode: "RJ01000002" }),
        finding({ key: "directory:b", relativePath: "RJ01000005", workCode: "RJ01000005" }),
      ],
      add: addResponse([
        { key: "directory:a", outcome: "added", installationId: "installation-a" },
        { key: "directory:b", outcome: "added", installationId: "installation-b" },
      ]),
    });
    renderScanner(gateway);

    fireEvent.click(await screen.findByRole("button", { name: "Add all 2" }));

    await waitFor(() => expect(gateway.addFindings).toHaveBeenCalledWith("session-1", [
      { key: "directory:a" },
      { key: "directory:b" },
    ]));
    expect(await screen.findByText("2 works were added to your Library")).toBeTruthy();
  });

  it("offers editing, showing and removing a work already in the Library from its menu", async () => {
    const onShowInLibrary = vi.fn();
    renderScanner(scannerGateway({
      findings: [finding({
        key: "directory:done",
        relativePath: "RJ01000005",
        workCode: "RJ01000005",
        inLibrary: { installationId: "installation-5", sameFiles: true, workCode: "RJ01000005" },
      })],
    }), { onShowInLibrary });

    const library = (await screen.findByRole("heading", { name: "Already in your Library" })).closest("details")!;
    expect(within(library).queryByRole("button", { name: "Open" })).toBeNull();
    const more = await within(library).findByRole("button", { name: "More for Voice Drama" });

    fireEvent.click(more);
    expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
      "Edit details…",
      "Show in Library",
      "Remove from Library…",
    ]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Show in Library" }));
    expect(onShowInLibrary).toHaveBeenCalledWith("installation-5");

    fireEvent.click(more);
    fireEvent.click(screen.getByRole("menuitem", { name: "Edit details…" }));
    expect(await screen.findByRole("dialog", { name: "Voice Drama" })).toBeTruthy();
    expect(screen.getByRole("tab", { name: "General", selected: true })).toBeTruthy();
  });

  it("shows how far a running scan has got", async () => {
    const gateway = scannerGateway({ status: "running" });
    let report: (progress: ScanProgress) => void = () => undefined;
    vi.mocked(gateway.subscribeProgress).mockImplementation(async (listener) => {
      report = listener;
      return () => undefined;
    });
    renderScanner(gateway);

    expect(await screen.findByRole("heading", { name: "Scanning /home/developer/My Works" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Stop scan" })).toBeTruthy();
    // Before the folder is counted: what has been checked, and a bar without an amount.
    expect(screen.getByText("12 files checked so far")).toBeTruthy();
    const bar = screen.getByRole("progressbar", { name: "Scan progress" });
    expect(bar.getAttribute("aria-valuenow")).toBeNull();

    const counters = sessionView("running").session.counters;
    const running = (extent: ScanProgress["extent"], path: string, sessionId = "session-1"): ScanProgress => ({
      sessionId,
      status: "running",
      counters: { ...counters, inspectedFiles: 3 },
      currentRelativePath: path,
      extent,
    });
    await act(async () => {
      report(running({ totalFiles: 27, totalBytes: 4 * 1024 ** 3, checkedBytes: 1024 ** 3 }, "RJ000112.part3.rar"));
    });
    expect(screen.getByText("25%")).toBeTruthy();
    expect(bar.getAttribute("aria-valuenow")).toBe("25");
    expect(screen.getByText("3 of 27 files checked")).toBeTruthy();
    expect(screen.getByText("1 GiB of 4 GiB")).toBeTruthy();
    expect(screen.getByText("RJ000112.part3.rar")).toBeTruthy();

    // Another scan's report, one the launcher runs for an install, is not this one's.
    await act(async () => {
      report(running({ totalFiles: 1, totalBytes: 10, checkedBytes: 10 }, "staging.zip", "session-9"));
    });
    expect(screen.queryByText("100%")).toBeNull();
    expect(screen.queryByText("staging.zip")).toBeNull();
  });

  it("keeps the list on screen while the launcher looks for new works, and marks what the look found", async () => {
    rememberSeen("root-1", ["directory:a"]);
    const gateway = scannerGateway({
      findings: [finding({ key: "directory:a", relativePath: "KUMQUAT MOTHS", workCode: "RJ01000002" })],
    });
    const report = captureProgress(gateway);
    const client = queryClient();
    renderScanner(gateway, { client });
    expect(await screen.findByText("Kumquat Moths")).toBeTruthy();
    expect(screen.queryByText("New")).toBeNull();

    startLook(client, gateway);

    expect(await screen.findByText("Looking for new files…")).toBeTruthy();
    expect(screen.getByText("Kumquat Moths")).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Scanning /home/developer/My Works" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Stop scan" })).toBeNull();
    expect((screen.getByRole("button", { name: "Scan again" }) as HTMLButtonElement).disabled).toBe(false);

    vi.mocked(gateway.readLatest).mockResolvedValue(sessionView("completed", "session-2"));
    vi.mocked(gateway.listFindings).mockResolvedValue(findingList("session-2", [
      finding({ key: "directory:a", relativePath: "KUMQUAT MOTHS", workCode: "RJ01000002" }),
      finding({ key: "directory:b", relativePath: "RJ01000005", workCode: "RJ01000005" }),
    ]));
    act(() => report(ended("session-2", "completed")));

    const found = (await screen.findByText("Voice Drama")).closest("article")!;
    expect(within(found).getByText("New")).toBeTruthy();
    expect(within(screen.getByText("Kumquat Moths").closest("article")!).queryByText("New")).toBeNull();
    expect(screen.queryByText("Looking for new files…")).toBeNull();
    expect(document.querySelector(".scan-summary")?.textContent).toContain("· 1 new");
  });

  it("marks nothing as new on the first list of a folder", async () => {
    renderScanner(scannerGateway({
      findings: [
        finding({ key: "directory:a", relativePath: "KUMQUAT MOTHS", workCode: "RJ01000002" }),
        finding({ key: "directory:b", relativePath: "RJ01000005", workCode: "RJ01000005" }),
      ],
    }));

    expect(await screen.findByText("Voice Drama")).toBeTruthy();
    expect(screen.queryByText("New")).toBeNull();
    expect(document.querySelector(".scan-summary")?.textContent).not.toMatch(/· \d+ new/);
  });

  it("clears a New mark at once when the work is ignored, even while a look holds the list", async () => {
    rememberSeen("root-1", []);
    const gateway = scannerGateway({
      findings: [finding({ key: "directory:old", relativePath: "old_backup", state: "unknown", workCode: null, candidates: [] })],
    });
    const client = queryClient();
    renderScanner(gateway, { client });
    const row = (await screen.findByText("old_backup", { selector: "strong" })).closest("article")!;
    expect(within(row).getByText("New")).toBeTruthy();
    expect(document.querySelector(".scan-summary")?.textContent).toContain("· 1 new");
    startLook(client, gateway);
    await screen.findByText("Looking for new files…");

    fireEvent.click(within(row).getByRole("button", { name: "Ignore" }));

    await waitFor(() => expect(screen.queryByText("New")).toBeNull());
    expect(screen.getByRole("heading", { name: "Ignored" })).toBeTruthy();
    expect(document.querySelector(".scan-summary")?.textContent).not.toMatch(/· \d+ new/);
    expect(gateway.listFindings).toHaveBeenCalledOnce();
  });

  it("adds a work during a look once the look has ended, to the list it read", async () => {
    const gateway = scannerGateway({
      findings: [finding({ key: "directory:a", relativePath: "KUMQUAT MOTHS", workCode: "RJ01000002" })],
      add: addResponse([{ key: "directory:a", outcome: "added", installationId: "installation-a" }]),
    });
    const client = queryClient();
    renderScanner(gateway, { client });
    await screen.findByText("Kumquat Moths");
    let lookEnded = false;
    startLook(client, gateway);
    vi.mocked(gateway.readLatest).mockImplementation(async () => (
      lookEnded ? sessionView("completed", "session-2") : sessionView("running", "session-2")
    ));
    vi.mocked(gateway.listFindings).mockResolvedValue(findingList("session-2", [
      finding({ key: "directory:a", relativePath: "KUMQUAT MOTHS", workCode: "RJ01000002" }),
    ]));
    await screen.findByText("Looking for new files…");

    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 400));
    });
    expect(gateway.addFindings).not.toHaveBeenCalled();

    lookEnded = true;
    await waitFor(() => expect(gateway.addFindings).toHaveBeenCalledWith("session-2", [{ key: "directory:a" }]));
    expect(gateway.addFindings).toHaveBeenCalledOnce();
    expect(await screen.findByText("Kumquat Moths was added to your Library")).toBeTruthy();
  });

  it("holds an Add pressed during a look that fails, then adds to the list on screen", async () => {
    const gateway = scannerGateway({
      findings: [finding({ key: "directory:a", relativePath: "KUMQUAT MOTHS", workCode: "RJ01000002" })],
      add: addResponse([{ key: "directory:a", outcome: "added", installationId: "installation-a" }]),
    });
    const client = queryClient();
    renderScanner(gateway, { client });
    await screen.findByText("Kumquat Moths");
    let lookFailed = false;
    startLook(client, gateway);
    vi.mocked(gateway.readLatest).mockImplementation(async () => (
      sessionView(lookFailed ? "failed" : "running", "session-2")
    ));
    await screen.findByText("Looking for new files…");

    const add = screen.getByRole("button", { name: "Add" }) as HTMLButtonElement;
    fireEvent.click(add);
    await waitFor(() => expect(add.disabled).toBe(true));
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 400));
    });
    expect(gateway.addFindings).not.toHaveBeenCalled();

    lookFailed = true;
    await waitFor(() => expect(gateway.addFindings).toHaveBeenCalledWith("session-1", [{ key: "directory:a" }]));
    expect(await screen.findByText("Kumquat Moths was added to your Library")).toBeTruthy();
  });

  it("drops an Add pressed during a look once a scan the user starts takes the look's place", async () => {
    const gateway = scannerGateway({
      findings: [finding({ key: "directory:a", relativePath: "KUMQUAT MOTHS", workCode: "RJ01000002" })],
      add: addResponse([{ key: "directory:a", outcome: "added", installationId: "installation-a" }]),
    });
    const report = captureProgress(gateway);
    const client = queryClient();
    renderScanner(gateway, { client });
    await screen.findByText("Kumquat Moths");
    startLook(client, gateway);
    await screen.findByText("Looking for new files…");
    const add = screen.getByRole("button", { name: "Add" }) as HTMLButtonElement;
    fireEvent.click(add);
    await waitFor(() => expect(add.disabled).toBe(true));

    // The launcher stops the look first, then starts the user's scan.
    const manual = sessionView("running", "session-3");
    let startManual: () => void = () => undefined;
    vi.mocked(gateway.start).mockImplementation(() => new Promise((resolve) => {
      startManual = () => {
        vi.mocked(gateway.readLatest).mockResolvedValue(manual);
        resolve(manual);
      };
    }));
    vi.mocked(gateway.readLatest).mockResolvedValue(sessionView("cancelled", "session-2"));
    fireEvent.click(screen.getByRole("button", { name: "Scan again" }));
    await waitFor(() => expect(add.disabled).toBe(false));
    expect(gateway.addFindings).not.toHaveBeenCalled();

    act(() => startManual());
    expect(await screen.findByRole("heading", { name: "Scanning /home/developer/My Works" })).toBeTruthy();
    vi.mocked(gateway.readLatest).mockResolvedValue(sessionView("completed", "session-3"));
    act(() => report(ended("session-3", "completed")));
    const again = await screen.findByRole("button", { name: "Add" }) as HTMLButtonElement;
    expect(again.disabled).toBe(false);
    expect(gateway.addFindings).not.toHaveBeenCalled();
  });

  it("forgets a kept list that can no longer be read and shows the folder as one to scan", async () => {
    rememberListed(sessionView("completed", "session-1"));
    markAutomaticScan("session-2");
    const gateway = scannerGateway();
    vi.mocked(gateway.readLatest).mockResolvedValue(sessionView("failed", "session-2"));
    vi.mocked(gateway.listFindings).mockRejectedValue(new Error("scan session was not found"));
    renderScanner(gateway);

    expect(await screen.findByRole("heading", { name: "Scan a folder for your works" })).toBeTruthy();
    expect(gateway.listFindings).toHaveBeenCalledWith("session-1");
    expect(readScannerMemory().listed).toBeNull();
    expect(screen.queryByText(/scan session was not found/)).toBeNull();
    expect(document.querySelector(".app-callout")).toBeNull();
    expect(screen.getByRole("button", { name: "Scan again" })).toBeTruthy();
  });

  it("keeps the list and says nothing of a stop when a look does not finish", async () => {
    const gateway = scannerGateway({
      findings: [finding({ key: "directory:a", relativePath: "KUMQUAT MOTHS", workCode: "RJ01000002" })],
    });
    const report = captureProgress(gateway);
    const client = queryClient();
    renderScanner(gateway, { client });
    await screen.findByText("Kumquat Moths");
    startLook(client, gateway);
    await screen.findByText("Looking for new files…");

    const failed = sessionView("failed", "session-2");
    failed.session.fatalErrorMessage = "the disk went away";
    vi.mocked(gateway.readLatest).mockResolvedValue(failed);
    act(() => report(ended("session-2", "failed")));

    await waitFor(() => expect(screen.queryByText("Looking for new files…")).toBeNull());
    expect(screen.getByText("Kumquat Moths")).toBeTruthy();
    expect(document.querySelector(".app-callout.is-warning")).toBeNull();
    expect(screen.queryByText(/the disk went away/)).toBeNull();
    expect(gateway.listFindings).not.toHaveBeenCalledWith("session-2");
  });

  it("lets a scan the user starts take the place of a look", async () => {
    const gateway = scannerGateway({
      findings: [finding({ key: "directory:a", relativePath: "KUMQUAT MOTHS", workCode: "RJ01000002" })],
    });
    const client = queryClient();
    renderScanner(gateway, { client });
    await screen.findByText("Kumquat Moths");
    startLook(client, gateway);
    await screen.findByText("Looking for new files…");

    const manual = sessionView("running", "session-3");
    vi.mocked(gateway.start).mockResolvedValue(manual);
    vi.mocked(gateway.readLatest).mockResolvedValue(manual);
    fireEvent.click(screen.getByRole("button", { name: "Scan again" }));

    await waitFor(() => expect(gateway.start).toHaveBeenCalledWith("root-1"));
    expect(await screen.findByRole("heading", { name: "Scanning /home/developer/My Works" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Stop scan" })).toBeTruthy();
    expect(screen.queryByText("Looking for new files…")).toBeNull();
  });

  it("shows how far a first look has got when there is no list to keep", async () => {
    markAutomaticScan("session-1");
    renderScanner(scannerGateway({ status: "running" }));

    expect(await screen.findByRole("heading", { name: "Scanning /home/developer/My Works" })).toBeTruthy();
    expect(screen.queryByText("Looking for new files…")).toBeNull();
  });

  it("offers to scan the default folder again once it has been scanned", async () => {
    const gateway = scannerGateway();
    renderScanner(gateway);

    fireEvent.click(await screen.findByRole("button", { name: "Scan again" }));
    await waitFor(() => expect(gateway.preparePreferredRoot).toHaveBeenCalledOnce());
    expect(gateway.start).toHaveBeenCalledWith("root-1");
    expect(screen.queryByRole("button", { name: "Scan My Works" })).toBeNull();
  });

  it("names the default folder on the button before anything was scanned, or after another folder was", async () => {
    const never = scannerGateway();
    vi.mocked(never.readLatest).mockResolvedValue(null);
    const first = renderScanner(never);
    expect(await screen.findByRole("button", { name: "Scan My Works" })).toBeTruthy();
    first.unmount();

    const other = scannerGateway();
    const elsewhere = sessionView("completed");
    elsewhere.root.displayPath = "/mnt/usb/Works";
    vi.mocked(other.readLatest).mockResolvedValue(elsewhere);
    renderScanner(other);
    expect(await screen.findByRole("button", { name: "Scan My Works" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Scan again" })).toBeNull();
  });
});

describe("ScannerPage with add-ons", () => {
  const need = (workCode: string, baseCode: string, baseState: AddonBaseState): AddonNeed => ({
    workCode,
    base: { code: baseCode, title: "", titleEnglish: "", relationType: "dlc", thumbnailUrls: [] },
    baseState,
  });
  const row = (title: string) => {
    const article = screen.getByText(title).closest("article");
    if (!article) throw new Error(`no row for ${title}`);
    return article;
  };

  it("counts and adds an add-on in Add all only with its base, held or added with it", async () => {
    const gateway = scannerGateway({
      findings: [
        finding({ key: "directory:base", relativePath: "RJ01000001", workCode: "RJ01000001" }),
        finding({ key: "directory:dlc", relativePath: "RJ01000002", workCode: "RJ01000002" }),
        finding({ key: "directory:alone", relativePath: "RJ01000003", workCode: "RJ01000003" }),
        finding({ key: "directory:plain", relativePath: "RJ01000005", workCode: "RJ01000005" }),
      ],
      add: addResponse([
        { key: "directory:base", outcome: "added", installationId: "installation-base" },
        { key: "directory:dlc", outcome: "added", installationId: "installation-dlc" },
        { key: "directory:plain", outcome: "added", installationId: "installation-plain" },
      ]),
    });
    renderScanner(gateway, {
      library: libraryWithAddons(() => [
        need("RJ01000002", "RJ01000001", "missing"),
        need("RJ01000003", "RJ01000009", "missing"),
      ]),
    });

    const addAll = await screen.findByRole("button", { name: "Add all 3" });
    await waitFor(() => expect((within(row("Her Secret")).getByRole("button", { name: "Add" }) as HTMLButtonElement).disabled).toBe(true));
    expect(row("Her Secret").querySelector(".addon-base-status")?.textContent)
      .toBe("Requires RJ01000009 · Not in your Library");
    expect(row("Kumquat Moths").querySelector(".addon-base-status")?.textContent)
      .toBe("Requires RJ01000001 · Not installed yet");
    expect((within(row("Kumquat Moths")).getByRole("button", { name: "Add" }) as HTMLButtonElement).disabled).toBe(true);

    fireEvent.click(addAll);
    await waitFor(() => expect(gateway.addFindings).toHaveBeenCalledWith("session-1", [
      { key: "directory:base" },
      { key: "directory:dlc" },
      { key: "directory:plain" },
    ]));
  });

  it("wakes an add-on's row when its base joins the Library, without a new scan", async () => {
    let state: AddonBaseState = "missing";
    const client = queryClient();
    const gateway = scannerGateway({
      findings: [finding({ key: "directory:dlc", relativePath: "RJ01000002", workCode: "RJ01000002" })],
    });
    renderScanner(gateway, { client, library: libraryWithAddons(() => [need("RJ01000002", "RJ01000001", state)]) });

    await screen.findByText("Not in your Library");
    expect((screen.getByRole("button", { name: "Add" }) as HTMLButtonElement).disabled).toBe(true);

    state = "installed";
    await act(async () => {
      await client.invalidateQueries({ queryKey: ["library"] });
    });

    await screen.findByText("In your Library");
    expect((screen.getByRole("button", { name: "Add" }) as HTMLButtonElement).disabled).toBe(false);
    expect(gateway.listFindings).toHaveBeenCalledTimes(1);
  });

  it("follows the base through the install queue and turns active when it is installed", async () => {
    let state: AddonBaseState = "not_installed";
    let publish: (view: ScanInstallView) => void = () => undefined;
    const gateway = scannerGateway({
      findings: [finding({ key: "directory:dlc", relativePath: "RJ01000002", workCode: "RJ01000002" })],
    });
    vi.mocked(gateway.subscribeInstalls).mockImplementation(async (listener) => {
      publish = listener;
      return () => undefined;
    });
    renderScanner(gateway, { library: libraryWithAddons(() => [need("RJ01000002", "RJ01000001", state)]) });
    const line = () => document.querySelector(".addon-base-status")?.textContent;
    const add = () => screen.getByRole("button", { name: "Add" }) as HTMLButtonElement;

    await waitFor(() => expect(line()).toBe("Requires RJ01000001 · Not installed yet"));
    expect(add().title).toBe("Add RJ01000001 to your Library first");

    const base = { installationId: "installation-base", key: "package:entry:base", workCode: "RJ01000001" };
    act(() => publish(installView({ revision: 2, installFolder: "/home/developer/DLA Library", installs: [install({ ...base, status: "queued" })] })));
    await waitFor(() => expect(line()).toBe("Requires RJ01000001 · Waiting to install"));
    expect(add().disabled).toBe(true);
    expect(add().title).toBe("RJ01000001 is still installing");

    act(() => publish(installView({ revision: 3, installFolder: "/home/developer/DLA Library", installs: [install({ ...base, status: "installing" })] })));
    await waitFor(() => expect(line()).toBe("Requires RJ01000001 · Installing…"));
    expect(add().disabled).toBe(true);
    expect(document.querySelector(".addon-base-held")).toBeNull();

    state = "installed";
    act(() => publish(installView({ revision: 4, installFolder: "/home/developer/DLA Library", installs: [install({ ...base, status: "installed" })] })));
    await waitFor(() => expect(line()).toBe("Requires RJ01000001 · In your Library"));
    expect(add().disabled).toBe(false);
    expect(add().title).toBe("");
    expect(gateway.start).not.toHaveBeenCalled();
  });

  it("lets Add all take an add-on with a base from the same scan only when it can wait for it", async () => {
    const gateway = scannerGateway({
      findings: [
        finding({ key: "package:base", relativePath: "RJ01000001.zip", workCode: "RJ01000001", kind: "archive" }),
        finding({ key: "directory:dlc", relativePath: "RJ01000002", workCode: "RJ01000002" }),
        finding({ key: "package:patch", relativePath: "RJ01000003.zip", workCode: "RJ01000003", kind: "archive" }),
      ],
      add: addResponse([]),
    });
    renderScanner(gateway, {
      library: libraryWithAddons(() => [
        need("RJ01000002", "RJ01000001", "missing"),
        need("RJ01000003", "RJ01000001", "missing"),
      ]),
    });

    const addAll = await screen.findByRole("button", { name: "Add all 2" });
    fireEvent.click(addAll);
    await waitFor(() => expect(gateway.addFindings).toHaveBeenCalledWith("session-1", [
      { key: "package:base" },
      { key: "package:patch" },
    ]));
  });

  it("looks and adds as before when no listed work is an add-on", async () => {
    const gateway = scannerGateway({
      findings: [
        finding({ key: "directory:a", relativePath: "KUMQUAT MOTHS", workCode: "RJ01000002" }),
        finding({ key: "directory:b", relativePath: "RJ01000005", workCode: "RJ01000005" }),
      ],
    });
    renderScanner(gateway, { library: libraryWithAddons(() => []) });

    expect(await screen.findByRole("button", { name: "Add all 2" })).toBeTruthy();
    expect(document.querySelector(".addon-base-status")).toBeNull();
    expect(screen.getAllByRole("button", { name: "Add" }).every((button) => !(button as HTMLButtonElement).disabled))
      .toBe(true);
  });
});

const works: Record<string, CatalogWork> = {
  RJ01000001: work("RJ01000001", "Moss Lantern"),
  RJ01000002: work("RJ01000002", "Kumquat Moths"),
  RJ01000003: work("RJ01000003", "Her Secret"),
  RJ01000004: work("RJ01000004", "Her Secret (English)"),
  RJ01000005: work("RJ01000005", "Voice Drama"),
};

describe("the rows of a long list", () => {
  const archives = [1, 2, 3].map((at) => finding({
    key: `package:entry:${at}`,
    relativePath: `RJ0100000${at}.zip`,
    kind: "archive",
    workCode: `RJ0100000${at}`,
  }));
  const queued = (at: number, status: ScanInstall["status"]) => install({
    installationId: `installation-${at}`,
    key: `package:entry:${at}`,
    name: `RJ0100000${at}.zip`,
    workCode: `RJ0100000${at}`,
    status,
  });
  const row = (path: string) => screen.getByText(path).closest("article")!;

  /** Past the turn in which the query cache tells the page what it has. */
  const told = () => act(async () => void await new Promise((resolve) => setTimeout(resolve)));

  async function settled(gateway: ScannerGateway, client = queryClient()) {
    renderScanner(gateway, { client });
    await screen.findByText("Moss Lantern");
    await screen.findByText("Kumquat Moths");
    await told();
    rows.rendered.length = 0;
  }

  it("stay as they are while a look reports how far it is, and still take a click after", async () => {
    const gateway = scannerGateway({ findings: archives });
    const report = captureProgress(gateway);
    const client = queryClient();
    await settled(gateway, client);
    startLook(client, gateway);
    await waitFor(() => expect(document.querySelector(".scan-looking")).toBeTruthy());
    await told();
    rows.rendered.length = 0;

    for (const files of [20, 40, 60]) {
      report({
        sessionId: "session-2",
        status: "running",
        counters: { ...sessionView("running").session.counters, inspectedFiles: files },
        currentRelativePath: `file-${files}`,
      });
      await told();
    }
    expect(rows.rendered).toEqual([]);

    fireEvent.click(within(row("RJ01000002.zip")).getByRole("button", { name: "More for Kumquat Moths" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Ignore" }));
    await waitFor(() => expect(gateway.setFindingIgnored).toHaveBeenCalledWith("root-1", "package:entry:2", true));
  });

  it("render alone when their own install moves on, in the same order", async () => {
    const gateway = scannerGateway({ findings: archives });
    const view = (revision: number, first: ScanInstall["status"]) => installView({
      installFolder: "/home/developer/DLA Library",
      revision,
      installs: [queued(1, first), queued(2, "queued")],
    });
    vi.mocked(gateway.readInstalls).mockResolvedValue(view(2, "queued"));
    let tell: (next: ScanInstallView) => void = () => undefined;
    vi.mocked(gateway.subscribeInstalls).mockImplementation(async (listener) => {
      tell = listener;
      return () => undefined;
    });
    await settled(gateway);
    const order = () => [...document.querySelectorAll(".scan-finding-path")].map((path) => path.textContent);
    const before = order();

    tell(view(3, "installing"));
    await waitFor(() => expect(row("RJ01000001.zip").className).toContain("is-installing"));

    expect(new Set(rows.rendered)).toEqual(new Set(["package:entry:1"]));
    expect(order()).toEqual(before);
    expect(row("RJ01000002.zip").className).toContain("is-queued");
    expect(within(row("RJ01000003.zip")).getByRole("button", { name: "Install" })).toBeTruthy();
  });
});

function queryClient(): QueryClient {
  return new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
}

function renderScanner(
  gateway: ScannerGateway,
  options: { library?: LibraryGateway; onShowInLibrary?: (id: string) => void; client?: QueryClient } = {},
) {
  const client = options.client ?? queryClient();
  return render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <ScannerPage
          gateway={gateway}
          libraryGateway={options.library ?? libraryGateway()}
          catalogGateway={{
            readWorks: vi.fn(async (codes: string[]) => codes.flatMap((code) => works[code] ? [works[code]] : [])),
          }}
          onShowInLibrary={options.onShowInLibrary ?? (() => undefined)}
          onOpenLibrary={() => undefined}
        />
      </PresentationProvider>
    </QueryClientProvider>,
  );
}

function libraryGateway(): LibraryGateway {
  return {
    removeInstallation: vi.fn().mockResolvedValue(undefined),
    uninstallInstallation: vi.fn().mockResolvedValue(undefined),
    readPackagePreparationProgress: vi.fn().mockResolvedValue(null),
    subscribePackagePreparationProgress: vi.fn().mockResolvedValue(() => undefined),
    readInstallation: vi.fn().mockResolvedValue(libraryInstallation()),
    readInstallationHealth: vi.fn().mockResolvedValue(null),
    readPreparedPackage: vi.fn().mockResolvedValue(null),
  } as unknown as LibraryGateway;
}

/** A Library that names the add-ons among the works asked about. */
function libraryWithAddons(needs: () => AddonNeed[]): LibraryGateway {
  return {
    ...libraryGateway(),
    readAddonNeeds: vi.fn(async (codes: string[]) => needs().filter((need) => codes.includes(need.workCode))),
  } as LibraryGateway;
}

function libraryInstallation() {
  return {
    id: "installation-5",
    scanRootId: "root-1",
    rootPath: "/home/developer/My Works",
    platform: "linux",
    status: "ready",
    detection: {
      sourceScanSessionId: "session-1",
      catalogIdentity: { workCode: "RJ01000005", confidence: "strong", reasonCodes: ["code_in_directory_name"] },
      suggestedStatus: "ready",
      contentItems: [],
      launchCandidates: [],
      packageInspection: null,
    },
    overrides: { catalogIdentity: null, customTitle: null, preferredAction: null, contentItems: [], reviewedAt: "2026-10-08T00:00:00Z" },
    discoveredAt: "2026-10-08T00:00:00Z",
    updatedAt: "2026-10-08T00:00:00Z",
  };
}

function scannerGateway(options: {
  findings?: ScanFinding[];
  status?: ScanSessionView["session"]["status"];
  installFolder?: string | null;
  add?: ScanAddResponse;
} = {}): ScannerGateway {
  const installs = installView({
    installFolder: options.installFolder === undefined ? "/home/developer/DLA Library" : options.installFolder,
  });
  return {
    readRootPreference: vi.fn().mockResolvedValue({
      platform: "linux",
      displayPath: "/home/developer/My Works",
      source: "platform_default",
      available: true,
      canPrepare: true,
    }),
    selectPreferredRoot: vi.fn().mockResolvedValue(null),
    resetPreferredRoot: vi.fn(),
    preparePreferredRoot: vi.fn().mockResolvedValue({ accessHandle: "root-1", displayPath: "/home/developer/My Works" }),
    selectRoot: vi.fn().mockResolvedValue(null),
    start: vi.fn(),
    cancel: vi.fn().mockResolvedValue(true),
    readLatest: vi.fn().mockResolvedValue(sessionView(options.status ?? "completed")),
    listFindings: vi.fn().mockResolvedValue({
      sessionId: "session-1",
      rootId: "root-1",
      rootPath: "/home/developer/My Works",
      findings: options.findings ?? [],
    }),
    setFindingIgnored: vi.fn().mockResolvedValue(undefined),
    addFindings: vi.fn().mockResolvedValue(options.add ?? addResponse([])),
    browseIssues: vi.fn().mockResolvedValue({ items: [], total: 0, limit: 50, offset: 0 }),
    subscribeProgress: vi.fn().mockResolvedValue(() => undefined),
    readInstalls: vi.fn().mockResolvedValue(installs),
    subscribeInstalls: vi.fn().mockResolvedValue(() => undefined),
    selectInstallFolder: vi.fn().mockResolvedValue(
      installView({ installFolder: "/home/developer/DLA Library", revision: 5 }),
    ),
    installArchive: vi.fn(),
    cancelInstall: vi.fn().mockResolvedValue(installs),
  };
}

/** What the launcher does when it looks by itself: the page only sees the look start. */
function startLook(client: QueryClient, gateway: ScannerGateway) {
  const look = sessionView("running", "session-2");
  vi.mocked(gateway.readLatest).mockResolvedValue(look);
  markAutomaticScan("session-2");
  act(() => {
    client.setQueryData(scannerLatestKey, look);
  });
}

function captureProgress(gateway: ScannerGateway): (progress: ScanProgress) => void {
  let report: (progress: ScanProgress) => void = () => undefined;
  vi.mocked(gateway.subscribeProgress).mockImplementation(async (listener) => {
    report = listener;
    return () => undefined;
  });
  return (progress) => report(progress);
}

function ended(sessionId: string, status: ScanProgress["status"]): ScanProgress {
  return { sessionId, status, counters: sessionView(status).session.counters, currentRelativePath: null };
}

function findingList(sessionId: string, findings: ScanFinding[]) {
  return { sessionId, rootId: "root-1", rootPath: "/home/developer/My Works", findings };
}

function installView(overrides: Partial<ScanInstallView> = {}): ScanInstallView {
  return { revision: 1, installFolder: null, installs: [], ...overrides };
}

function install(overrides: Partial<ScanInstall> & Pick<ScanInstall, "status">): ScanInstall {
  return {
    installationId: "installation-1",
    rootId: "root-1",
    key: "package:entry:1",
    name: "RJ01000001.zip",
    workCode: "RJ01000001",
    detail: null,
    conflict: null,
    ...overrides,
  };
}

function noticeCount(): number {
  return document.querySelectorAll(".app-notice").length;
}

function addResponse(
  results: Array<{ key: string; outcome: ScanAddResponse["results"][number]["outcome"]; installationId: string }>,
  installs: Partial<ScanInstallView> = {},
): ScanAddResponse {
  return {
    results: results.map((result) => ({ ...result, refusal: null, detail: null })),
    installs: installView({ installFolder: "/home/developer/DLA Library", revision: 9, ...installs }),
  };
}

function finding(overrides: Partial<ScanFinding>): ScanFinding {
  const workCode = overrides.workCode === undefined ? "RJ01000001" : overrides.workCode;
  return {
    key: "directory:work",
    relativePath: "work",
    kind: "folder",
    state: "ready",
    workCode,
    candidates: workCode ? [{ workCode, confidence: "exact" }] : [],
    fileCount: 3,
    sizeBytes: 300,
    volumeCount: overrides.kind === "archive" ? 1 : 0,
    incompleteSet: null,
    inLibrary: null,
    ignored: false,
    ...overrides,
  };
}

function sessionView(status: ScanSessionView["session"]["status"], id = "session-1"): ScanSessionView {
  return {
    root: {
      id: "root-1",
      platform: "linux",
      pathKey: "/home/developer/My Works",
      displayPath: "/home/developer/My Works",
      createdAt: "2026-10-08T09:00:00Z",
      updatedAt: "2026-10-08T09:01:00Z",
    },
    session: {
      id,
      rootId: "root-1",
      status,
      options: { followSymlinks: false, hashPolicy: "candidate_archives", workerLimit: 4 },
      counters: {
        discoveredFiles: 12,
        discoveredDirectories: 4,
        inspectedFiles: 12,
        matched: 4,
        ambiguous: 1,
        unmatched: 7,
        recoverableErrors: 0,
      },
      startedAt: "2026-10-08T09:00:00Z",
      finishedAt: status === "running" ? null : "2026-10-08T09:01:00Z",
      fatalErrorCode: null,
      fatalErrorMessage: null,
    },
  };
}

function work(code: string, title: string): CatalogWork {
  return {
    code,
    sourceCode: code,
    title,
    titleEnglish: "",
    addedDate: "2026-10-01",
    releaseDate: "2026-10-01",
    updatedDate: "2026-10-01",
    ageRating: "all_ages",
    releaseType: "game",
    mainImageUrls: [],
    thumbnailUrls: [],
    circles: [],
    categories: [],
    tags: [],
    synthetic: true,
  };
}

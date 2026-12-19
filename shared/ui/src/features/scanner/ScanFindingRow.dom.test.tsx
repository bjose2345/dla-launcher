// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import type { AddonBaseShown } from "../library/addons";
import type { AddonBaseState, AddonNeed } from "../library/types";
import { ScanFindingRow, type RowOutcome } from "./ScanFindingRow";
import type { ScanFinding, ScanInstall } from "./types";

afterEach(() => {
  cleanup();
});

const installed = { day: "2021-11-15", version: "1.02" };

function archive(overrides: Partial<ScanFinding> = {}): ScanFinding {
  return {
    key: "package:entry:new",
    relativePath: "RJ01000001 new.zip",
    kind: "archive",
    state: "ready",
    workCode: "RJ01000001",
    candidates: [{ workCode: "RJ01000001", confidence: "exact" }],
    fileCount: 1,
    sizeBytes: 185_509_999,
    volumeCount: 1,
    incompleteSet: null,
    inLibrary: { installationId: "installation-1", sameFiles: false, workCode: "RJ01000001", installed, update: true },
    release: { day: "2021-12-05", version: "1.03" },
    ignored: false,
    ...overrides,
  };
}

function renderRow(
  finding: ScanFinding,
  options: {
    onUpdate?: (keepOld: boolean) => Promise<void>;
    outcome?: RowOutcome;
    install?: ScanInstall;
    need?: AddonNeed;
    /** Where the page sees the base, when it knows more than the Library. */
    baseShown?: AddonBaseShown;
    onOpenWork?: (code: string) => void;
  } = {},
) {
  const onAdd = vi.fn();
  render(
    <PresentationProvider>
      <ScanFindingRow
        finding={finding}
        rootPath="/home/user/My Works"
        works={new Map()}
        addonNeeds={options.need ? new Map([[options.need.workCode.toLowerCase(), options.need]]) : undefined}
        addonBases={options.need && options.baseShown
          ? new Map([[options.need.workCode.toLowerCase(), options.baseShown]])
          : undefined}
        outcome={options.outcome}
        install={options.install}
        progress={null}
        busy={false}
        catalogGateway={{ readWorks: vi.fn().mockResolvedValue([]) }}
        onAdd={onAdd}
        onUpdate={options.onUpdate}
        onIgnore={vi.fn()}
        onUndo={vi.fn()}
        onManage={vi.fn()}
        onShowInLibrary={vi.fn()}
        onOpenWork={options.onOpenWork}
      />
    </PresentationProvider>,
  );
  return { onAdd };
}

/** A DLC found by the Scanner, and the base work it needs. */
const dlc = (baseState: AddonBaseState): AddonNeed => ({
  workCode: "RJ01000002",
  base: { code: "RJ01000001", title: "本編", titleEnglish: "Sample Base", relationType: "dlc", thumbnailUrls: [] },
  baseState,
});

function addonArchive(overrides: Partial<ScanFinding> = {}): ScanFinding {
  return archive({
    key: "package:entry:dlc",
    relativePath: "RJ01000002 dlc.zip",
    workCode: "RJ01000002",
    candidates: [{ workCode: "RJ01000002", confidence: "exact" }],
    inLibrary: null,
    release: null,
    ...overrides,
  });
}

describe("ScanFindingRow of an add-on", () => {
  it("names what the work is and the base it needs, which the Library holds", () => {
    const onOpenWork = vi.fn();
    const { onAdd } = renderRow(addonArchive(), { need: dlc("installed"), onOpenWork });

    const chips = [...document.querySelectorAll(".scan-finding-chip")].map((chip) => chip.textContent);
    expect(chips).toEqual([expect.stringMatching(/^Archive · /), "DLC", "Exact match"]);
    expect(document.querySelector(".addon-base-status")?.textContent)
      .toBe("Requires Sample Base · In your Library");
    fireEvent.click(screen.getByRole("button", { name: "Sample Base" }));
    expect(onOpenWork).toHaveBeenCalledWith("RJ01000001");

    const install = screen.getByRole("button", { name: "Install" }) as HTMLButtonElement;
    expect(install.disabled).toBe(false);
    expect(install.title).toBe("");
    fireEvent.click(install);
    expect(onAdd).toHaveBeenCalledWith({ key: "package:entry:dlc" });
  });

  it("greys out Install and says why while the Library lacks the base", () => {
    const { onAdd } = renderRow(addonArchive(), { need: dlc("missing") });

    const line = document.querySelector(".addon-base-status");
    expect(line?.textContent).toBe("Requires Sample Base · Not in your Library");
    const install = screen.getByRole("button", { name: "Install" }) as HTMLButtonElement;
    expect(install.disabled).toBe(true);
    expect(install.title).toBe("Add Sample Base to your Library first");
    expect(install.getAttribute("aria-describedby")).toBe(line?.id);
    fireEvent.click(install);
    expect(onAdd).not.toHaveBeenCalled();
  });

  it("waits with no check while the base is still installing, in the queue's own words", () => {
    const { onAdd } = renderRow(addonArchive(), { need: dlc("not_installed"), baseShown: "installing" });

    const line = document.querySelector(".addon-base-status");
    expect(line?.textContent).toBe("Requires Sample Base · Installing…");
    expect(document.querySelector(".addon-base-held")).toBeNull();
    const install = screen.getByRole("button", { name: "Install" }) as HTMLButtonElement;
    expect(install.disabled).toBe(true);
    expect(install.title).toBe("Sample Base is still installing");
    fireEvent.click(install);
    expect(onAdd).not.toHaveBeenCalled();
    cleanup();

    renderRow(addonArchive(), { need: dlc("missing"), baseShown: "queued" });
    expect(document.querySelector(".addon-base-status")?.textContent).toBe("Requires Sample Base · Waiting to install");
    expect((screen.getByRole("button", { name: "Install" }) as HTMLButtonElement).title).toBe("Sample Base is still installing");
  });

  it("says Not installed yet for a base that is found or listed but not in place", () => {
    renderRow(addonArchive(), { need: dlc("not_installed") });

    expect(document.querySelector(".addon-base-status")?.textContent).toBe("Requires Sample Base · Not installed yet");
    expect(document.querySelector(".addon-base-missing")).toBeTruthy();
    const install = screen.getByRole("button", { name: "Install" }) as HTMLButtonElement;
    expect(install.disabled).toBe(true);
    expect(install.title).toBe("Add Sample Base to your Library first");
  });

  it("says why the queue refused an add-on when its turn came, with no technical note", () => {
    renderRow(addonArchive(), {
      need: dlc("not_installed"),
      outcome: { kind: "installing", installationId: "installation-2", workCode: null },
      install: {
        installationId: "installation-2",
        rootId: "root-1",
        key: "package:entry:dlc",
        name: "RJ01000002 dlc.zip",
        workCode: "RJ01000002",
        status: "failed",
        detail: "add the work this one needs first",
        conflict: null,
        refusal: "needs_base",
      },
    });

    expect(screen.getByText("Add its base work first")).toBeTruthy();
    expect(screen.queryByText("Couldn't install it")).toBeNull();
    expect(screen.queryByText(/add the work this one needs first/)).toBeNull();
    const again = screen.getByRole("button", { name: "Try again" }) as HTMLButtonElement;
    expect(again.disabled).toBe(true);
    expect(again.title).toBe("Add Sample Base to your Library first");
  });

  it("greys out Add for a folder, and Try again after a refusal, the same way", () => {
    renderRow(addonArchive({ kind: "folder", relativePath: "RJ01000002", fileCount: 3 }), { need: dlc("missing") });
    expect((screen.getByRole("button", { name: "Add" }) as HTMLButtonElement).disabled).toBe(true);
    cleanup();

    renderRow(addonArchive(), { need: dlc("missing"), outcome: { kind: "refused", refusal: "needs_base" } });
    expect(screen.getByText("Add its base work first")).toBeTruthy();
    const again = screen.getByRole("button", { name: "Try again" }) as HTMLButtonElement;
    expect(again.disabled).toBe(true);
    expect(again.title).toBe("Add Sample Base to your Library first");
  });

  it("says an installed add-on is in the Library, as any work", () => {
    renderRow(addonArchive(), {
      need: dlc("installed"),
      outcome: { kind: "installing", installationId: "installation-2", workCode: null },
      install: {
        installationId: "installation-2",
        rootId: "root-1",
        key: "package:entry:dlc",
        name: "RJ01000002 dlc.zip",
        workCode: "RJ01000002",
        status: "installed",
        detail: null,
        conflict: null,
      },
    });

    expect(screen.getByText("Installed and in your Library")).toBeTruthy();
    expect(screen.queryByText("Installed · choose what Play opens")).toBeNull();
  });

  it("looks as before for a work that is no add-on", () => {
    renderRow(addonArchive());

    expect([...document.querySelectorAll(".scan-finding-chip")].map((chip) => chip.textContent))
      .toEqual([expect.stringMatching(/^Archive · /), "Exact match"]);
    expect(document.querySelector(".addon-base-status")).toBeNull();
    expect((screen.getByRole("button", { name: "Install" }) as HTMLButtonElement).disabled).toBe(false);
  });
});

describe("ScanFindingRow", () => {
  it("offers an update for an archive that is newer than the version in the Library", async () => {
    const onUpdate = vi.fn().mockResolvedValue(undefined);
    const { onAdd } = renderRow(archive(), { onUpdate });

    expect(screen.getByText("Version 1.03 · newer than yours")).toBeTruthy();
    expect(screen.queryByText("Another copy is in your Library")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Update" }));

    const question = screen.getByRole("dialog", { name: "Update to version 1.03" });
    expect(question.textContent).toContain("RJ01000001 new.zip in My Works. The file stays where it is.");
    expect(question.textContent).toContain("The version you have now (1.02)");
    expect(onUpdate).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("radio", { name: "Delete it once the new version is in place" }));
    fireEvent.click(within(question).getByRole("button", { name: "Update" }));

    await waitFor(() => expect(onUpdate).toHaveBeenCalledWith(false));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(onAdd).not.toHaveBeenCalled();
  });

  it("keeps the question open and says why when the update could not start", async () => {
    const onUpdate = vi.fn().mockRejectedValue("this archive is not a newer version of a work in the Library");
    renderRow(archive(), { onUpdate });

    fireEvent.click(screen.getByRole("button", { name: "Update" }));
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Update" }));

    expect((await screen.findByRole("alert")).textContent).toContain("not a newer version");
    expect(screen.getByRole("dialog")).toBeTruthy();
  });

  it("says which version an archive holds without offering what would not be an update", () => {
    renderRow(archive({
      release: { day: "2021-10-01" },
      inLibrary: { installationId: "installation-1", sameFiles: false, workCode: "RJ01000001", installed, update: false },
    }), { onUpdate: vi.fn() });

    expect(screen.getByText("Version 2021-10-01 · older than yours")).toBeTruthy();
    expect(screen.getByText("You have a newer version")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Update" })).toBeNull();
    cleanup();

    renderRow(archive({
      release: installed,
      inLibrary: { installationId: "installation-1", sameFiles: false, workCode: "RJ01000001", installed, update: false },
    }), { onUpdate: vi.fn() });
    expect(screen.getByText("Version 1.02")).toBeTruthy();
    expect(screen.getByText("In your Library")).toBeTruthy();
  });

  it("says the work was updated, and never offers to undo or add it", () => {
    const outcome: RowOutcome = { kind: "updating", installationId: "installation-1", workCode: "RJ01000001" };
    const { onAdd } = renderRow(
      archive({
        inLibrary: { installationId: "installation-1", sameFiles: false, workCode: "RJ01000001", installed: { day: "2021-12-05", version: "1.03" }, update: false },
      }),
      {
        onUpdate: vi.fn(),
        outcome,
        install: {
          installationId: "installation-1",
          rootId: "root-1",
          key: "package:entry:new",
          name: "RJ01000001 new.zip",
          workCode: "RJ01000001",
          status: "installed",
          detail: null,
          conflict: null,
        },
      },
    );

    expect(screen.getByText("Updated in your Library")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Undo" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Update" })).toBeNull();
    expect(onAdd).not.toHaveBeenCalled();
  });
});

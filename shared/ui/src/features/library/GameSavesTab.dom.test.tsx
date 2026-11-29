// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { GameSavesTab } from "./GameSavesTab";
import type { GameSaves, LibraryGateway, SaveBackup } from "./types";

afterEach(() => {
  cleanup();
});

describe("GameSavesTab", () => {
  it("lists the backups newest first with why each was made", async () => {
    renderTab(savesGateway(view()));

    const rows = await screen.findAllByRole("listitem");
    expect(rows).toHaveLength(3);
    expect(rows[0]!.textContent).toContain("After playing");
    expect(rows[0]!.textContent).toContain("22 files, 372 KiB.");
    expect(rows[1]!.textContent).toContain("Before cheats");
    expect(rows[2]!.textContent).toContain("Kept");
    expect(rows[2]!.textContent).toContain("Before the last boss · 20 files");
    expect(screen.getByText("22 files, 372 KiB. A backup holds them.")).toBeTruthy();
    expect(screen.getByRole("switch", { name: /Back up after playing/ }).getAttribute("aria-checked")).toBe("true");
    expect(within(rows[2]!).queryByRole("button", { name: "Keep" })).toBeNull();
    expect(within(rows[2]!).getByRole("button", { name: "Name" })).toBeTruthy();
  });

  it("backs up now and shows what the launcher answers", async () => {
    const gateway = savesGateway(view({ backedUp: false }));
    const answered = view();
    answered.backups.unshift(backup({ id: "D", madeAt: "2026-11-21T18:00:00Z", reason: "manual", kept: true }));
    vi.mocked(gateway.backUpGameSaves!).mockResolvedValue(answered);
    renderTab(gateway);

    expect(await screen.findByText("22 files, 372 KiB. Not in a backup yet.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Back up now" }));

    await waitFor(() => expect(gateway.backUpGameSaves).toHaveBeenCalledWith("installation-1", ""));
    await waitFor(() => expect(screen.getAllByRole("listitem")).toHaveLength(4));
  });

  it("restores after asking, and not while a game runs", async () => {
    const gateway = savesGateway(view());
    vi.mocked(gateway.restoreGameSaves!).mockResolvedValue(view());
    const { rerender } = renderTab(gateway, true);

    const running = await screen.findAllByRole("button", { name: "Restore" });
    expect(running[0]).toHaveProperty("disabled", true);
    expect(screen.getByText("Close the game to restore a backup.")).toBeTruthy();

    rerender(<Providers><GameSavesTab installationId="installation-1" gateway={gateway} gameRunning={false} /></Providers>);
    fireEvent.click((await screen.findAllByRole("button", { name: "Restore" }))[2]!);
    expect(gateway.restoreGameSaves).not.toHaveBeenCalled();
    const question = screen.getByRole("alertdialog");
    expect(question.textContent).toContain("The saves you have now are backed up first.");
    fireEvent.click(within(question).getByRole("button", { name: "Restore" }));

    await waitFor(() => expect(gateway.restoreGameSaves).toHaveBeenCalledWith("installation-1", "A"));
    expect((await screen.findByRole("status")).textContent).toContain("Your saves are back as they were on");
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("shows the version a backup was made with and warns before restoring one from another version", async () => {
    const older = { day: "2026-11-12", version: "1.11" };
    const current = { day: "2026-12-01", version: "1.12" };
    const saves = view({ installed: current });
    saves.backups[0]!.version = current;
    saves.backups[2]!.version = older;
    renderTab(savesGateway(saves));

    const rows = await screen.findAllByRole("listitem");
    expect(rows[0]!.textContent).toContain("made with 1.12");
    expect(rows[1]!.textContent).not.toContain("made with");
    expect(rows[2]!.textContent).toContain("made with 1.11");

    fireEvent.click(within(rows[0]!).getByRole("button", { name: "Restore" }));
    expect(screen.getByRole("alertdialog").textContent).not.toContain("This backup is from version");
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Cancel" }));

    fireEvent.click(within(screen.getAllByRole("listitem")[2]!).getByRole("button", { name: "Restore" }));
    expect(screen.getByRole("alertdialog").textContent).toContain(
      "This backup is from version 1.11; the game is now 1.12. Most games load an older save, some do not.",
    );
  });

  it("keeps, names and deletes a backup", async () => {
    const gateway = savesGateway(view());
    vi.mocked(gateway.keepGameSaveBackup!).mockResolvedValue(view());
    vi.mocked(gateway.deleteGameSaveBackup!).mockResolvedValue(view());
    renderTab(gateway);

    const rows = await screen.findAllByRole("listitem");
    fireEvent.click(within(rows[0]!).getByRole("button", { name: "Keep" }));
    await waitFor(() => expect(gateway.keepGameSaveBackup).toHaveBeenCalledWith("installation-1", "C", true, ""));

    fireEvent.click(within(screen.getAllByRole("listitem")[2]!).getByRole("button", { name: "Name" }));
    const name = screen.getByRole("textbox", { name: "Name" });
    expect(name).toHaveProperty("value", "Before the last boss");
    fireEvent.change(name, { target: { value: "Good ending route" } });
    fireEvent.click(screen.getByRole("button", { name: "Save name" }));
    await waitFor(() => expect(gateway.keepGameSaveBackup).toHaveBeenCalledWith("installation-1", "A", true, "Good ending route"));

    await waitFor(() => expect(screen.queryByRole("textbox", { name: "Name" })).toBeNull());
    fireEvent.click(within(screen.getAllByRole("listitem")[1]!).getByRole("button", { name: "Delete" }));
    expect(gateway.deleteGameSaveBackup).not.toHaveBeenCalled();
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(gateway.deleteGameSaveBackup).toHaveBeenCalledWith("installation-1", "B"));
  });

  it("turns the backup after playing off and shows why a change failed", async () => {
    const gateway = savesGateway(view());
    vi.mocked(gateway.setGameSavesAfterPlaying!).mockRejectedValue("the disk is full");
    renderTab(gateway);

    fireEvent.click(await screen.findByRole("switch", { name: /Back up after playing/ }));

    await waitFor(() => expect(gateway.setGameSavesAfterPlaying).toHaveBeenCalledWith("installation-1", false));
    expect((await screen.findByRole("alert")).textContent).toContain("the disk is full");
  });

  it("says so for a game without saves or whose saves it cannot find", async () => {
    const first = renderTab(savesGateway(view({ files: 0, bytes: 0, backedUp: false, backups: [] })));
    expect(await screen.findByText("This game has no saves yet.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Back up now" })).toHaveProperty("disabled", true);
    expect(screen.getByText("No backups yet.")).toBeTruthy();
    first.unmount();

    renderTab(savesGateway(view({ available: false, files: 0, bytes: 0, backedUp: false, backups: [] })));
    expect(await screen.findByText("The launcher does not know where this game keeps its saves.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Back up now" })).toBeNull();
  });
});

function backup(overrides: Partial<SaveBackup>): SaveBackup {
  return {
    id: "A",
    installationId: "installation-1",
    madeAt: "2026-11-19T21:05:00Z",
    reason: "after_playing",
    label: "",
    kept: false,
    files: 22,
    bytes: 380928,
    fingerprint: "print",
    version: null,
    ...overrides,
  };
}

function view(overrides: Partial<GameSaves> = {}): GameSaves {
  return {
    installationId: "installation-1",
    available: true,
    afterPlaying: true,
    files: 22,
    bytes: 380928,
    backedUp: true,
    installed: null,
    backups: [
      backup({ id: "C", madeAt: "2026-11-21T16:40:00Z" }),
      backup({ id: "B", madeAt: "2026-11-21T12:40:00Z", reason: "before_cheats", files: 21 }),
      backup({ id: "A", reason: "manual", kept: true, label: "Before the last boss", files: 20 }),
    ],
    ...overrides,
  };
}

function savesGateway(initial: GameSaves): LibraryGateway {
  return {
    readGameSaves: vi.fn().mockResolvedValue(initial),
    backUpGameSaves: vi.fn(),
    restoreGameSaves: vi.fn(),
    deleteGameSaveBackup: vi.fn(),
    keepGameSaveBackup: vi.fn(),
    setGameSavesAfterPlaying: vi.fn(),
  } as unknown as LibraryGateway;
}

function Providers({ children }: { children: ReactNode }) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return (
    <QueryClientProvider client={client}>
      <PresentationProvider>{children}</PresentationProvider>
    </QueryClientProvider>
  );
}

function renderTab(gateway: LibraryGateway, gameRunning = false) {
  return render(
    <Providers>
      <GameSavesTab installationId="installation-1" gateway={gateway} gameRunning={gameRunning} />
    </Providers>,
  );
}

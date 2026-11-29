// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { GameCheatsTab } from "./GameCheatsTab";
import type { GameCheats, LibraryGateway } from "./types";

afterEach(() => {
  cleanup();
});

describe("GameCheatsTab", () => {
  it("offers the main switch first and lists the cheats once it is on", async () => {
    const gateway = cheatsGateway(view({ on: false }));
    vi.mocked(gateway.turnOnGameCheats!).mockResolvedValue(view());
    renderTab(gateway);

    const main = await screen.findByRole("switch", { name: /Cheats for this game/ });
    expect(main.getAttribute("aria-checked")).toBe("false");
    expect(screen.getByText(/Cheats can break the game/)).toBeTruthy();
    expect(screen.getByText(/Tested with version 1\.11/)).toBeTruthy();
    expect(screen.queryByRole("switch", { name: /Max money/ })).toBeNull();
    expect(screen.getByText("Revision 3. Tested with version 1.11.")).toBeTruthy();

    fireEvent.click(main);

    await waitFor(() => expect(gateway.turnOnGameCheats).toHaveBeenCalledWith("installation-1"));
    expect(await screen.findByRole("switch", { name: /Max money/ })).toBeTruthy();
    expect(screen.getByRole("switch", { name: /No damage/ }).getAttribute("aria-checked")).toBe("true");
    expect(screen.getByRole("switch", { name: /Unlock the gallery/ })).toBeTruthy();
  });

  it("switches one cheat and shows what the launcher answers", async () => {
    const gateway = cheatsGateway(view());
    const answered = view();
    answered.cheats[0]!.on = true;
    vi.mocked(gateway.setGameCheat!).mockResolvedValue(answered);
    renderTab(gateway);

    fireEvent.click(await screen.findByRole("switch", { name: /Max money/ }));

    await waitFor(() => expect(gateway.setGameCheat).toHaveBeenCalledWith("installation-1", "max_money", true));
    await waitFor(() => expect(screen.getByRole("switch", { name: /Max money/ }).getAttribute("aria-checked")).toBe("true"));
  });

  it("names a cheat of one game as its sheet does, or by its id, and says how it behaves", async () => {
    const custom = view();
    custom.cheats = [
      { id: "skill_points", name: {}, on: false, changesSave: true },
      { id: "calm", name: { en: "Sanity stays full", ja: "正気度が減らない" }, on: false, changesSave: false },
      { id: "max_money", name: { en: "Rich" }, on: false, changesSave: true },
    ];
    renderTab(cheatsGateway(custom));

    expect(await screen.findByRole("switch", { name: /skill_points.*Changes your save/ })).toBeTruthy();
    expect(screen.getByRole("switch", { name: /Sanity stays full.*Works only while it is on/ })).toBeTruthy();
    expect(screen.getByRole("switch", { name: /Max money/ })).toBeTruthy();
    expect(screen.queryByRole("switch", { name: /Rich/ })).toBeNull();
  });

  it("looks for new cheats when asked and shows what came", async () => {
    const gateway = cheatsGateway(view());
    const newer = view({ revision: 4, sheetsCheckedAt: "2026-11-21T15:13:23Z" });
    newer.cheats.push({ id: "calm", name: { en: "Sanity stays full" }, on: false, changesSave: false });
    vi.mocked(gateway.checkCheatSheets!).mockResolvedValue(newer);
    renderTab(gateway);

    fireEvent.click(await screen.findByRole("button", { name: "Check for new cheats" }));

    await waitFor(() => expect(gateway.checkCheatSheets).toHaveBeenCalledWith("installation-1"));
    expect(await screen.findByText(/Revision 4\. Tested with version 1\.11\. Last checked /)).toBeTruthy();
    expect(screen.getByRole("switch", { name: /Sanity stays full/ })).toBeTruthy();
  });

  it("says whether the cheats were tested with the version installed", async () => {
    const same = renderTab(cheatsGateway(view({ installed: { day: "2026-11-12", version: "1.11" } })));
    expect(await screen.findByText("Revision 3. Tested with your version (1.11).")).toBeTruthy();
    same.unmount();

    const newer = renderTab(cheatsGateway(view({ installed: { day: "2026-12-01", version: "1.12" } })));
    expect(await screen.findByText(
      "Revision 3. Tested with version 1.11; you have 1.12. Some cheats may not work.",
    )).toBeTruthy();
    newer.unmount();

    // A game whose maker numbers no versions is known by the day of its release.
    renderTab(cheatsGateway(view({ tested: [{ day: "2026-11-12" }], installed: { day: "2026-12-01" } })));
    expect(await screen.findByText(
      "Revision 3. Tested with version 2026-11-12; you have 2026-12-01. Some cheats may not work.",
    )).toBeTruthy();
  });

  it("says why it could not look for new cheats", async () => {
    const gateway = cheatsGateway(view());
    vi.mocked(gateway.checkCheatSheets!).mockRejectedValue("the published cheat sheets could not be used: http status: 404");
    renderTab(gateway);

    fireEvent.click(await screen.findByRole("button", { name: "Check for new cheats" }));

    expect((await screen.findByRole("alert")).textContent).toContain("404");
    expect(screen.getByText("Revision 3. Tested with version 1.11.")).toBeTruthy();
  });

  it("shows why a change failed", async () => {
    const gateway = cheatsGateway(view());
    vi.mocked(gateway.setGameCheat!).mockRejectedValue("the game's plugin list is laid out in a way the launcher does not know");
    renderTab(gateway);

    fireEvent.click(await screen.findByRole("switch", { name: /No damage/ }));

    expect((await screen.findByRole("alert")).textContent).toContain("plugin list");
  });

  it("says so for a work without cheats", async () => {
    renderTab(cheatsGateway({ ...view(), available: false, on: false, cheats: [] }));

    expect(await screen.findByText("No cheats for this work yet.")).toBeTruthy();
    expect(screen.queryByRole("switch")).toBeNull();
  });
});

function view(overrides: Partial<GameCheats> = {}): GameCheats {
  return {
    installationId: "installation-1",
    available: true,
    on: true,
    tested: [{ day: "2026-11-12", version: "1.11" }],
    installed: null,
    revision: 3,
    sheetsCheckedAt: null,
    cheats: [
      { id: "max_money", name: {}, on: false, changesSave: true },
      { id: "no_damage", name: {}, on: true, changesSave: false },
      { id: "gallery", name: {}, on: false, changesSave: true },
    ],
    ...overrides,
  };
}

function cheatsGateway(initial: GameCheats): LibraryGateway {
  return {
    readGameCheats: vi.fn().mockResolvedValue(initial),
    turnOnGameCheats: vi.fn(),
    turnOffGameCheats: vi.fn(),
    setGameCheat: vi.fn(),
    checkCheatSheets: vi.fn(),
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

function renderTab(gateway: LibraryGateway) {
  return render(
    <Providers>
      <GameCheatsTab installationId="installation-1" gateway={gateway} />
    </Providers>,
  );
}

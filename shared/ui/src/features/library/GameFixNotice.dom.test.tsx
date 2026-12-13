// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { gameTranslationKey, shownGamesKey } from "../translation/GameTranslationTab";
import { gameCheatsQueryKey } from "./GameCheatsTab";
import { gameFixKey, useGameFix } from "./GameFixNotice";
import type { GameFixProgress, GameFixView, LibraryGateway } from "./types";

afterEach(() => {
  cleanup();
});

const view: GameFixView = {
  installationId: "installation-1",
  offer: { day: "2026-08-01", letter: "A" },
  applied: null,
  unfinished: false,
  checked: true,
  working: null,
};

function progress(overrides: Partial<GameFixProgress>): GameFixProgress {
  return {
    operationId: "fix-1",
    installationId: "installation-1",
    action: "apply",
    stage: "checking",
    code: null,
    setBack: 0,
    left: 0,
    turnedOff: [],
    ...overrides,
  };
}

function Probe({ gateway, installationId }: { gateway: LibraryGateway; installationId: string | null }) {
  useGameFix(gateway, installationId);
  return null;
}

describe("useGameFix", () => {
  it("reads the fix, the translation and the cheats of the game again when its job ends, and not before", async () => {
    let send: (progress: GameFixProgress) => void = () => undefined;
    const gateway = {
      readGameFix: vi.fn().mockResolvedValue(view),
      applyGameFix: vi.fn(),
      undoGameFix: vi.fn(),
      subscribeGameFixProgress: vi.fn((listener: (progress: GameFixProgress) => void) => {
        send = listener;
        return Promise.resolve(() => undefined);
      }),
    } as unknown as LibraryGateway;
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const invalidate = vi.spyOn(client, "invalidateQueries");
    render(
      <QueryClientProvider client={client}>
        <PresentationProvider>
          <Probe gateway={gateway} installationId="installation-1" />
        </PresentationProvider>
      </QueryClientProvider>,
    );
    await waitFor(() => expect(gateway.subscribeGameFixProgress).toHaveBeenCalled());

    act(() => send(progress({ stage: "applying" })));
    expect(invalidate).not.toHaveBeenCalled();

    act(() => send(progress({ installationId: "installation-2", stage: "failed", code: "in_use" })));
    const keys = invalidate.mock.calls.map(([filters]) => filters?.queryKey);
    expect(keys).toEqual([
      gameFixKey("installation-2"),
      gameTranslationKey("installation-2"),
      shownGamesKey,
      gameCheatsQueryKey("installation-2"),
      ["library", "installation", "installation-2"],
      ["library", "start-programs", "installation-2"],
    ]);
  });

  it("reads and listens to nothing where the gateway has no fixes or there is no game", async () => {
    const readGameFix = vi.fn().mockResolvedValue(view);
    const subscribeGameFixProgress = vi.fn().mockResolvedValue(() => undefined);
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <PresentationProvider>
          <Probe gateway={{ readGameFix, subscribeGameFixProgress } as unknown as LibraryGateway} installationId="installation-1" />
          <Probe
            gateway={{ readGameFix, applyGameFix: vi.fn(), undoGameFix: vi.fn(), subscribeGameFixProgress } as unknown as LibraryGateway}
            installationId={null}
          />
        </PresentationProvider>
      </QueryClientProvider>,
    );
    await act(async () => { await Promise.resolve(); });
    expect(readGameFix).not.toHaveBeenCalled();
    expect(subscribeGameFixProgress).not.toHaveBeenCalled();
  });
});

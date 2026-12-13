// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { CloseLauncherDialog, type CloseLauncherGateway } from "./CloseLauncherDialog";
import type { Installation, LauncherCloseRequest } from "./types";

afterEach(() => {
  cleanup();
  window.localStorage.clear();
});

function show(closeLauncherAndGames: () => Promise<void> = vi.fn().mockResolvedValue(undefined)) {
  let ask: ((request: LauncherCloseRequest) => void) | undefined;
  const gateway = {
    subscribeCloseRequest: vi.fn(async (listener: (request: LauncherCloseRequest) => void) => {
      ask = listener;
      return () => undefined;
    }),
    acknowledgeCloseRequest: vi.fn().mockResolvedValue(undefined),
    closeLauncherAndGames,
    readInstallation: vi.fn().mockResolvedValue({ overrides: { customTitle: "Yukina" } } as unknown as Installation),
  } satisfies CloseLauncherGateway;
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PresentationProvider>
        <CloseLauncherDialog gateway={gateway} />
      </PresentationProvider>
    </QueryClientProvider>,
  );
  return {
    gateway,
    ask: async (request: LauncherCloseRequest) => {
      await waitFor(() => expect(ask).toBeDefined());
      act(() => ask!(request));
    },
  };
}

describe("CloseLauncherDialog", () => {
  it("shows nothing until the launcher is closed", () => {
    show();
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("asks before closing with nothing running, and tells the launcher it has the request", async () => {
    const { gateway, ask } = show();
    await ask({ installationIds: [] });

    expect(screen.getByRole("alertdialog", { name: "Close DLA Launcher?" })).toBeTruthy();
    expect(screen.getByText("Are you sure you want to exit?")).toBeTruthy();
    expect(gateway.acknowledgeCloseRequest).toHaveBeenCalledOnce();
    expect(gateway.readInstallation).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(gateway.closeLauncherAndGames).toHaveBeenCalledOnce());
  });

  it("closes at once, a running game with it, when the question is turned off", async () => {
    window.localStorage.setItem("dla-launcher:presentation:v1", JSON.stringify({ confirmClose: false }));
    const { gateway, ask } = show();
    await ask({ installationIds: ["installation-1"] });

    expect(gateway.closeLauncherAndGames).toHaveBeenCalledOnce();
    expect(gateway.acknowledgeCloseRequest).toHaveBeenCalledOnce();
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("asks after all when the launcher could not close with the question turned off", async () => {
    window.localStorage.setItem("dla-launcher:presentation:v1", JSON.stringify({ confirmClose: false }));
    const { ask } = show(vi.fn().mockRejectedValue(new Error("no answer")));
    await ask({ installationIds: [] });

    expect(await screen.findByRole("alertdialog", { name: "Close DLA Launcher?" })).toBeTruthy();
  });

  it("names the running game and leaves everything as it is on Cancel", async () => {
    const { gateway, ask } = show();
    await ask({ installationIds: ["installation-1"] });

    expect(screen.getByRole("alertdialog", { name: "Close DLA Launcher?" })).toBeTruthy();
    expect(await screen.findByText(
      "Yukina is still running. Closing the launcher closes it too, and progress you have not saved in the game is lost.",
    )).toBeTruthy();
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Cancel" })));

    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(gateway.closeLauncherAndGames).not.toHaveBeenCalled();
  });

  it("counts the games when more than one is running", async () => {
    const { gateway, ask } = show();
    await ask({ installationIds: ["installation-1", "installation-2"] });

    expect(screen.getByText(
      "2 games are still running. Closing the launcher closes them too, and progress you have not saved in them is lost.",
    )).toBeTruthy();
    expect(gateway.readInstallation).not.toHaveBeenCalled();
  });

  it("closes the games and the launcher on the player's yes, once", async () => {
    let done: (() => void) | undefined;
    const closeLauncherAndGames = vi.fn(() => new Promise<void>((resolve) => { done = resolve; }));
    const { ask } = show(closeLauncherAndGames);
    await ask({ installationIds: ["installation-1"] });

    fireEvent.click(screen.getByRole("button", { name: "Close everything" }));
    const closing = await screen.findByRole("button", { name: "Closing…" });
    expect((closing as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Cancel" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.getByRole("alertdialog")).toBeTruthy();
    expect(closeLauncherAndGames).toHaveBeenCalledOnce();
    act(() => done?.());
  });

  it("says so when the launcher could not close, and can be asked again", async () => {
    const closeLauncherAndGames = vi.fn().mockRejectedValue(new Error("no answer"));
    const { ask } = show(closeLauncherAndGames);
    await ask({ installationIds: ["installation-1"] });

    fireEvent.click(screen.getByRole("button", { name: "Close everything" }));
    expect((await screen.findByRole("alert")).textContent).toContain("no answer");
    expect((screen.getByRole("button", { name: "Close everything" }) as HTMLButtonElement).disabled).toBe(false);
  });
});

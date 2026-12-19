// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { Notice } from "../app/Notice";
import { LauncherUpdateNotice } from "./LauncherUpdateNotice";
import {
  launcherUpdateWaits,
  shortVersion,
  useLauncherUpdate,
  type LauncherUpdateGateway,
  type LauncherUpdateView,
} from "./launcherUpdate";
import { KeyBindingsProvider } from "./KeyBindingsProvider";
import { PresentationProvider } from "./PresentationProvider";
import { SettingsPage } from "./SettingsPage";
import { UpdatesSection } from "./UpdatesSection";

const current = "0.1.0-alpha.9";
const MIB = 1024 * 1024;
const later = "0.1.0-alpha.10";

beforeEach(() => {
  const notices = document.createElement("div");
  notices.id = "app-notices";
  document.body.append(notices);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  document.getElementById("app-notices")?.remove();
});

function view(change: Partial<LauncherUpdateView> = {}): LauncherUpdateView {
  return {
    revision: 1,
    available: true,
    automatic: true,
    current,
    signedIn: true,
    checking: false,
    waiting: false,
    answer: "up_to_date",
    latest: null,
    download: null,
    ready: false,
    blocked: null,
    notice: false,
    opened: false,
    notInstalled: null,
    problem: null,
    ...change,
  };
}

const ready = (change: Partial<LauncherUpdateView> = {}) =>
  view({ answer: "newer", latest: later, ready: true, notice: true, ...change });

function gateway(initial: LauncherUpdateView) {
  let state = initial;
  let listener: ((next: LauncherUpdateView) => void) | undefined;
  const answer = (change: Partial<LauncherUpdateView>) => {
    state = { ...state, ...change, revision: state.revision + 1 };
    return Promise.resolve(state);
  };
  const fake = {
    read: vi.fn(() => Promise.resolve(state)),
    setAutomatic: vi.fn((automatic: boolean) => answer({ automatic })),
    check: vi.fn(() => answer({ checking: true })),
    download: vi.fn(() => answer({ download: { received: 0, total: 190 * MIB } })),
    install: vi.fn(() => answer({ notice: false, opened: true, notInstalled: null })),
    later: vi.fn((_version: string) => answer({ notice: false, notInstalled: null })),
    subscribe: vi.fn((next: (update: LauncherUpdateView) => void) => {
      listener = next;
      return () => {
        listener = undefined;
      };
    }),
  } satisfies LauncherUpdateGateway;
  const push = (change: Partial<LauncherUpdateView>) =>
    act(() => {
      state = { ...state, ...change, revision: state.revision + 1 };
      listener?.(state);
    });
  return { fake, push, answer };
}

function Dot({ gateway: updates }: { gateway: LauncherUpdateGateway }) {
  const { data } = useLauncherUpdate(updates);
  return launcherUpdateWaits(data) ? <span data-testid="settings-dot" /> : null;
}

function renderUpdates(gatewayValue: LauncherUpdateGateway, parts: { section?: boolean; notice?: boolean } = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        {parts.section === false ? null : <UpdatesSection gateway={gatewayValue} />}
        {parts.notice ? <LauncherUpdateNotice gateway={gatewayValue} /> : null}
        <Dot gateway={gatewayValue} />
      </PresentationProvider>
    </QueryClientProvider>,
  );
}

const row = () => document.querySelector(".settings-update") as HTMLElement;

describe("shortVersion", () => {
  it("names a pre-release of the same version by its pre-release part", () => {
    expect(shortVersion("0.1.0-alpha.10", "0.1.0-alpha.9")).toBe("alpha.10");
    expect(shortVersion("0.1.0-alpha.10+build.3", "0.1.0-alpha.9")).toBe("alpha.10");
    expect(shortVersion("0.2.0-alpha.1", "0.1.0-alpha.9")).toBe("0.2.0-alpha.1");
    expect(shortVersion("0.2.0", "0.1.0-alpha.9")).toBe("0.2.0");
  });
});

describe("UpdatesSection", () => {
  it("draws nothing in a copy that does not update itself", async () => {
    const { fake } = gateway(view({ available: false }));
    renderUpdates(fake);

    await waitFor(() => expect(fake.read).toHaveBeenCalled());
    expect(screen.queryByText("Updates")).toBeNull();
    expect(screen.queryByRole("switch")).toBeNull();
  });

  it("says the version is up to date and checks on request", async () => {
    const { fake } = gateway(view());
    renderUpdates(fake);

    await screen.findByText("Version 0.1.0-alpha.9 · Up to date");
    const automatic = screen.getByRole("switch", { name: /Update automatically/ });
    expect(automatic.getAttribute("aria-checked")).toBe("true");
    expect(screen.getByText(/For Elite members\./)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Check now" }));

    await screen.findByText("Checking…");
    expect(fake.check).toHaveBeenCalledTimes(1);
    expect((screen.getByRole("button", { name: "Check now" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("turns automatic updates off, and then offers the download a check found", async () => {
    const { fake, push } = gateway(view());
    renderUpdates(fake);

    fireEvent.click(await screen.findByRole("switch", { name: /Update automatically/ }));

    await waitFor(() => expect(fake.setAutomatic).toHaveBeenCalledWith(false));
    await waitFor(() => {
      expect(screen.getByRole("switch", { name: /Update automatically/ }).getAttribute("aria-checked")).toBe("false");
    });

    push({ answer: "newer", latest: later });
    await screen.findByText("Version alpha.10 is available.");
    fireEvent.click(screen.getByRole("button", { name: "Download" }));
    await waitFor(() => expect(fake.download).toHaveBeenCalledTimes(1));
  });

  it("asks to sign in before a check, and says when there is nothing for the account", async () => {
    const { fake, push } = gateway(view({ signedIn: false, answer: null }));
    renderUpdates(fake);

    await screen.findByText("Sign in to check for updates.");
    expect(screen.getByText("Version 0.1.0-alpha.9")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Check now" }) as HTMLButtonElement).disabled).toBe(true);

    push({ signedIn: true, answer: "nothing" });
    await screen.findByText("Version 0.1.0-alpha.9 · No updates available");
    expect(document.querySelector(".settings-update-problem")).toBeNull();
  });

  it("shows the download with its progress, and that it waits for game downloads", async () => {
    const { fake, push } = gateway(view({ answer: "newer", latest: later, waiting: true }));
    renderUpdates(fake);

    await screen.findByText("Waiting for your downloads to finish.");

    push({ waiting: false, download: { received: 118 * MIB, total: 190 * MIB } });

    await screen.findByText("Downloading alpha.10");
    expect(row().textContent).toContain("118 MiB of 190 MiB");
    expect(row().querySelector(".app-progress")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Install" })).toBeNull();
  });

  it("offers Install for a ready update, and holds it while a game or a task runs", async () => {
    const { fake, push } = gateway(ready({ notice: false }));
    renderUpdates(fake);

    await screen.findByText("Update ready");
    expect(row().textContent).toContain("Version alpha.10");
    const install = screen.getByRole("button", { name: "Install" }) as HTMLButtonElement;
    expect(install.className).toContain("is-primary");
    expect(install.disabled).toBe(false);

    push({ blocked: "game" });
    await screen.findByText("A game is running");
    expect(row().textContent).toContain("Close it to install the update.");
    expect((screen.getByRole("button", { name: "Install" }) as HTMLButtonElement).disabled).toBe(true);

    push({ blocked: "files" });
    await screen.findByText("A task is running");
    expect((screen.getByRole("button", { name: "Install" }) as HTMLButtonElement).disabled).toBe(true);

    push({ blocked: null });
    fireEvent.click(await screen.findByRole("button", { name: "Install" }));

    await screen.findByText("Installer opened");
    expect(row().textContent).toContain("Restart the launcher when it is done.");
    expect(fake.install).toHaveBeenCalledTimes(1);
  });

  it("says in one short line what went wrong", async () => {
    const { fake, push } = gateway(view({ problem: "check" }));
    renderUpdates(fake);

    await screen.findByText("Could not check for updates.");
    push({ problem: "verify", answer: "newer", latest: later });
    await screen.findByText("The update could not be verified.");
    push({ problem: "disk_space" });
    await screen.findByText("Not enough disk space for the update.");
  });
});

describe("SettingsPage", () => {
  it("shows the Updates block on the General tab where the launcher updates itself", async () => {
    const { fake } = gateway(view());
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <PresentationProvider>
          <KeyBindingsProvider>
            <SettingsPage tab="general" updateGateway={fake} />
          </KeyBindingsProvider>
        </PresentationProvider>
      </QueryClientProvider>,
    );

    expect(await screen.findByRole("heading", { name: "Updates" })).toBeTruthy();
    expect(screen.getByRole("switch", { name: /Update automatically/ })).toBeTruthy();
  });
});

describe("LauncherUpdateNotice", () => {
  it("shows once for a ready version and leaves a dot on Settings after Later", async () => {
    const { fake } = gateway(ready());
    renderUpdates(fake, { section: false, notice: true });

    const notice = await screen.findByRole("status");
    expect(notice.querySelector("strong")?.textContent).toBe("Update ready");
    expect(notice.textContent).toContain("Version alpha.10");
    expect(screen.queryByTestId("settings-dot")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Later" }));

    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
    expect(fake.later).toHaveBeenCalledWith(later);
    expect(screen.getByTestId("settings-dot")).toBeTruthy();
  });

  it("stays until it is answered", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { fake } = gateway(ready());
    renderUpdates(fake, { section: false, notice: true });

    await screen.findByRole("status");
    act(() => {
      vi.advanceTimersByTime(60_000);
    });

    expect(screen.getByRole("status")).toBeTruthy();
    expect(fake.later).not.toHaveBeenCalled();
  });

  it("counts closing the notice as Later", async () => {
    const { fake } = gateway(ready());
    renderUpdates(fake, { section: false, notice: true });

    await screen.findByRole("status");
    fireEvent.click(screen.getByRole("button", { name: "Close" }));

    await waitFor(() => expect(fake.later).toHaveBeenCalledWith(later));
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
  });

  it("does not show again for a version already answered, and installs from the notice", async () => {
    const answered = gateway(ready({ notice: false }));
    const first = renderUpdates(answered.fake, { section: false, notice: true });

    await waitFor(() => expect(answered.fake.read).toHaveBeenCalled());
    expect(screen.queryByRole("status")).toBeNull();
    expect(await screen.findByTestId("settings-dot")).toBeTruthy();
    first.unmount();

    const fresh = gateway(ready());
    renderUpdates(fresh.fake, { section: false, notice: true });
    await screen.findByRole("status");
    fireEvent.click(screen.getByRole("button", { name: "Install" }));

    await waitFor(() => expect(fresh.fake.install).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
    expect(screen.queryByTestId("settings-dot")).toBeTruthy();
  });

  it("says a running game holds the install", async () => {
    const { fake } = gateway(ready({ blocked: "game" }));
    renderUpdates(fake, { section: false, notice: true });

    const notice = await screen.findByRole("status");
    expect(notice.textContent).toContain("Close it to install the update.");
  });

  it("says briefly that a cancelled install left the update ready, and offers it again", async () => {
    const { fake } = gateway(ready({ notice: false, notInstalled: "cancelled" }));
    renderUpdates(fake, { section: false, notice: true });

    const notice = await screen.findByRole("status");
    expect(notice.querySelector("strong")?.textContent).toBe("Update not installed");
    expect(notice.textContent).toContain("Version alpha.10");
    expect(screen.queryByRole("button", { name: "Later" })).toBeNull();
    expect(screen.getByTestId("settings-dot")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Install" }));

    await waitFor(() => expect(fake.install).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
  });

  it("turns into a short notice when the administrator prompt was declined, and passes by itself", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { fake, answer } = gateway(ready());
    fake.install.mockImplementationOnce(() => answer({ notice: false, notInstalled: "cancelled" }));
    renderUpdates(fake, { notice: true });

    fireEvent.click(within(await screen.findByRole("status")).getByRole("button", { name: "Install" }));

    await waitFor(() =>
      expect(screen.getByRole("status").querySelector("strong")?.textContent).toBe("Update not installed"),
    );
    const notice = screen.getByRole("status");
    expect(notice.textContent).toContain("Version alpha.10");
    expect(within(notice).getByRole("button", { name: "Install" })).toBeTruthy();
    expect(within(notice).queryByRole("button", { name: "Later" })).toBeNull();
    expect(within(row()).getByRole("button", { name: "Install" })).toBeTruthy();
    expect(row().textContent).not.toContain("The update could not be installed.");
    expect(screen.getByTestId("settings-dot")).toBeTruthy();

    act(() => {
      vi.advanceTimersByTime(10_000);
    });

    await waitFor(() => expect(fake.later).toHaveBeenCalledWith(later));
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
    expect(fake.install).toHaveBeenCalledTimes(1);
  });

  it("says a failed install failed, offers Install again, and passes by itself", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { fake } = gateway(ready({ notice: false, notInstalled: "failed", problem: "install" }));
    renderUpdates(fake, { notice: true });

    const notice = await screen.findByRole("alert");
    expect(notice.querySelector("strong")?.textContent).toBe("Update failed");
    expect(within(notice).getByRole("button", { name: "Install" })).toBeTruthy();
    expect(row().textContent).toContain("The update could not be installed.");

    act(() => {
      vi.advanceTimersByTime(10_000);
    });

    await waitFor(() => expect(fake.later).toHaveBeenCalledWith(later));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
    expect(screen.getByTestId("settings-dot")).toBeTruthy();
    expect(fake.install).not.toHaveBeenCalled();
  });
});

describe("Notice", () => {
  it("closes by itself unless told to stay", () => {
    vi.useFakeTimers();
    const passing = vi.fn();
    const staying = vi.fn();
    render(
      <PresentationProvider>
        <Notice title="Saved" onClose={passing} />
        <Notice title="Ready" stay onClose={staying} />
      </PresentationProvider>,
    );

    act(() => {
      vi.advanceTimersByTime(10_000);
    });

    expect(passing).toHaveBeenCalledTimes(1);
    expect(staying).not.toHaveBeenCalled();
  });
});

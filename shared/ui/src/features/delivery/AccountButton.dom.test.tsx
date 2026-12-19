// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  createMemoryHistory,
  createRootRoute,
  createRoute,
  createRouter,
  RouterProvider,
} from "@tanstack/react-router";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { AppShell } from "../../app/AppShell";
import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { DownloadsPage } from "./DownloadsPage";
import type { DeliveryGateway, DeliveryView } from "./types";
import { WorkInstall } from "./WorkInstall";

afterEach(cleanup);

const ACCOUNT = "member-account";
const PASSWORD = "correct-horse-7319";

function deliveryView(change: Partial<DeliveryView> = {}): DeliveryView {
  return {
    revision: 1,
    available: true,
    account: ACCOUNT,
    installFolder: "/games",
    jobs: [],
    progress: null,
    ...change,
  };
}

function deliveryGateway(view: DeliveryView) {
  return {
    read: vi.fn().mockResolvedValue(view),
    subscribe: () => () => undefined,
    signIn: vi.fn().mockResolvedValue(deliveryView({ revision: 2 })),
    signOut: vi.fn().mockResolvedValue(deliveryView({ revision: 2, account: null })),
    chooseInstallFolder: vi.fn(),
    install: vi.fn().mockResolvedValue(deliveryView({ revision: 3 })),
  } as unknown as DeliveryGateway & {
    signIn: ReturnType<typeof vi.fn>;
    signOut: ReturnType<typeof vi.fn>;
    install: ReturnType<typeof vi.fn>;
  };
}

function renderShell(gateway: DeliveryGateway | undefined, page: (gateway: DeliveryGateway) => ReactNode = () => null) {
  const rootRoute = createRootRoute({
    component: () => (
      <AppShell
        candidate="Tauri 2 candidate"
        navigation={[]}
        launchIndicator={<span>Game running</span>}
        delivery={gateway ? { gateway } : undefined}
      />
    ),
  });
  const indexRoute = createRoute({
    getParentRoute: () => rootRoute,
    path: "/",
    component: () => (gateway ? page(gateway) : null),
  });
  const router = createRouter({
    routeTree: rootRoute.addChildren([indexRoute]),
    history: createMemoryHistory({ initialEntries: ["/"] }),
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <RouterProvider router={router as never} />
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
}

const corner = () => document.querySelector(".app-topbar-actions") as HTMLElement;
const findCorner = () => waitFor(() => {
  expect(corner()).toBeTruthy();
  return corner();
});

function signIn(dialog: HTMLElement) {
  fireEvent.change(within(dialog).getByLabelText("Username"), { target: { value: ACCOUNT } });
  fireEvent.change(within(dialog).getByLabelText("Password"), { target: { value: PASSWORD } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Sign in" }));
}

describe("the account in the top bar", () => {
  it("offers Sign in while signed out, right of the search, opening the sign-in window", async () => {
    const gateway = deliveryGateway(deliveryView({ account: null, canStaySignedIn: true }));
    renderShell(gateway);

    const button = await within(await findCorner()).findByRole("button", { name: "Sign in" });
    expect(button.className).toContain("is-primary");
    expect(button.getAttribute("aria-haspopup")).toBeNull();
    fireEvent.click(button);

    const dialog = await screen.findByRole("dialog", { name: "Sign in to the Archive" });
    expect(within(dialog).getByRole("checkbox", { name: "Stay signed in" })).toBeTruthy();
    signIn(dialog);

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(gateway.signIn).toHaveBeenCalledWith(ACCOUNT, PASSWORD, false);
    expect(await within(await findCorner()).findByRole("button", { name: `Signed in as ${ACCOUNT}` })).toBeTruthy();
  });

  it("shows the account signed in, with a menu that says until when a remembered sign-in lasts", async () => {
    renderShell(deliveryGateway(deliveryView({ signedInUntil: "2026-12-28T09:30:00Z" })));

    const button = await within(await findCorner()).findByRole("button", { name: `Signed in as ${ACCOUNT}` });
    expect(button.textContent).toContain(ACCOUNT);
    expect(button.getAttribute("title")).toBe(`Signed in as ${ACCOUNT}`);
    expect(button.getAttribute("aria-haspopup")).toBe("menu");
    expect(button.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(button);

    const menu = screen.getByRole("menu", { name: `Signed in as ${ACCOUNT}` });
    expect(button.getAttribute("aria-expanded")).toBe("true");
    expect(button.getAttribute("aria-controls")).toBe(menu.id);
    expect(menu.textContent).toContain(ACCOUNT);
    expect(menu.textContent).toContain("Signed in until Dec 28");
    expect(within(menu).getAllByRole("menuitem").map((item) => item.textContent)).toEqual(["Sign out"]);
  });

  it("leaves the until line out without a remembered sign-in", async () => {
    renderShell(deliveryGateway(deliveryView({ signedInUntil: null })));

    fireEvent.click(await within(await findCorner()).findByRole("button", { name: `Signed in as ${ACCOUNT}` }));

    const menu = screen.getByRole("menu");
    expect(menu.textContent).toContain(ACCOUNT);
    expect(menu.textContent).not.toContain("Signed in until");
  });

  it("signs out from the menu and turns back into Sign in", async () => {
    const gateway = deliveryGateway(deliveryView());
    renderShell(gateway);

    fireEvent.click(await within(await findCorner()).findByRole("button", { name: `Signed in as ${ACCOUNT}` }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Sign out" }));

    expect(gateway.signOut).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("menu")).toBeNull();
    expect(await within(await findCorner()).findByRole("button", { name: "Sign in" })).toBeTruthy();
  });

  it("offers Sign out of all devices only where DLA keeps sign-ins", async () => {
    const gateway = Object.assign(deliveryGateway(deliveryView({ canSignOutEverywhere: false })), {
      signOutEverywhere: vi.fn(),
    });
    const { unmount } = renderShell(gateway);
    fireEvent.click(await within(await findCorner()).findByRole("button", { name: `Signed in as ${ACCOUNT}` }));
    expect(within(screen.getByRole("menu")).getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
      "Sign out",
    ]);
    unmount();

    renderShell(deliveryGateway(deliveryView({ canSignOutEverywhere: true })));
    fireEvent.click(await within(await findCorner()).findByRole("button", { name: `Signed in as ${ACCOUNT}` }));
    expect(within(screen.getByRole("menu")).getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
      "Sign out",
    ]);
  });

  it("asks before signing out of all devices, and Cancel changes nothing", async () => {
    const gateway = Object.assign(deliveryGateway(deliveryView({ canSignOutEverywhere: true })), {
      signOutEverywhere: vi.fn().mockResolvedValue(deliveryView({ revision: 2, account: null })),
    });
    renderShell(gateway);
    const button = await within(await findCorner()).findByRole("button", { name: `Signed in as ${ACCOUNT}` });

    fireEvent.click(button);
    expect(within(screen.getByRole("menu")).getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
      "Sign out",
      "Sign out of all devices",
    ]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Sign out of all devices" }));
    expect(screen.queryByRole("menu")).toBeNull();
    let dialog = await screen.findByRole("alertdialog", { name: "Sign out of all devices?" });
    expect(dialog.textContent).toContain("DLA Downloader and DLA Collab will ask for your password again");
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(gateway.signOutEverywhere).not.toHaveBeenCalled();
    expect(gateway.signOut).not.toHaveBeenCalled();
    await waitFor(() => expect(document.activeElement).toBe(button));

    fireEvent.click(button);
    fireEvent.click(screen.getByRole("menuitem", { name: "Sign out of all devices" }));
    dialog = await screen.findByRole("alertdialog", { name: "Sign out of all devices?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Sign out everywhere" }));

    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(gateway.signOutEverywhere).toHaveBeenCalledTimes(1);
    expect(await within(await findCorner()).findByRole("button", { name: "Sign in" })).toBeTruthy();
  });

  it("says so and stays signed in when DLA does not answer", async () => {
    const gateway = Object.assign(deliveryGateway(deliveryView({ canSignOutEverywhere: true })), {
      signOutEverywhere: vi.fn().mockRejectedValue({ problem: "unreachable", detail: "no route" }),
    });
    renderShell(gateway);

    fireEvent.click(await within(await findCorner()).findByRole("button", { name: `Signed in as ${ACCOUNT}` }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Sign out of all devices" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Sign out of all devices?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Sign out everywhere" }));

    expect((await within(dialog).findByRole("alert")).textContent).toBe(
      "DLA can't be reached right now. Check the connection and try again.",
    );
    expect(screen.getByRole("alertdialog")).toBe(dialog);
    expect(within(corner()).getByRole("button", { name: `Signed in as ${ACCOUNT}` })).toBeTruthy();
  });

  it("is not there where the launcher cannot reach DLA", async () => {
    const { unmount } = renderShell(deliveryGateway(deliveryView({ available: false })));
    expect(await within(await findCorner()).findByText("Game running")).toBeTruthy();
    expect(within(corner()).queryByRole("button")).toBeNull();
    unmount();

    renderShell(undefined);
    expect(await within(await findCorner()).findByText("Game running")).toBeTruthy();
    expect(within(corner()).queryByRole("button")).toBeNull();
  });

  it("opens with the keyboard, moves with the arrows and gives focus back on Escape and Tab", async () => {
    renderShell(deliveryGateway(deliveryView()));
    const button = await within(await findCorner()).findByRole("button", { name: `Signed in as ${ACCOUNT}` });

    button.focus();
    fireEvent.keyDown(button, { key: "ArrowDown" });
    const signOut = screen.getByRole("menuitem", { name: "Sign out" });
    await waitFor(() => expect(document.activeElement).toBe(signOut));
    fireEvent.keyDown(signOut, { key: "ArrowDown" });
    expect(document.activeElement).toBe(signOut);
    fireEvent.keyDown(signOut, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(button);

    fireEvent.keyDown(button, { key: "ArrowUp" });
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "Sign out" })));
    fireEvent.keyDown(document.activeElement!, { key: "Tab" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(button);
  });

  it("keeps a long account name in one cut-short label with the whole name in its title", async () => {
    const long = "a-member-account-name-that-is-far-too-long-for-the-top-bar";
    renderShell(deliveryGateway(deliveryView({ account: long })));

    const button = await within(await findCorner()).findByRole("button", { name: `Signed in as ${long}` });
    expect(button.querySelector(".app-account-label")?.textContent).toBe(long);
    expect(button.getAttribute("title")).toBe(`Signed in as ${long}`);
  });
});

describe("the launcher's one sign-in window", () => {
  it("is the same window from the Downloads sign, the Signed out notice and Install", async () => {
    const gateway = deliveryGateway(deliveryView({ account: null, signedOutNotice: true }));
    renderShell(gateway, (shared) => (
      <>
        <DownloadsPage
          gateway={shared}
          catalogGateway={{ readWorks: vi.fn().mockResolvedValue([]) }}
          onOpenWork={() => undefined}
          onOpenInstallation={() => undefined}
        />
        <WorkInstall workCode="RJ00000001" gateway={shared} hasLocalCopy={false} onOpenInstallation={() => undefined} />
      </>
    ));

    const notice = (await screen.findByText("Signed out")).closest('[role="status"]') as HTMLElement;
    const sign = (await screen.findByText("Sign in to download")).closest("section") as HTMLElement;
    // One Sign in on the page is enough: the corner leaves it to the sign.
    expect(within(await findCorner()).queryByRole("button", { name: "Sign in" })).toBeNull();
    const openers = [
      within(sign).getByRole("button", { name: "Sign in" }),
      within(notice).getByRole("button", { name: "Sign in" }),
      screen.getByRole("button", { name: /Download from the Archive/ }),
    ];
    for (const opener of openers) {
      fireEvent.click(opener);
      expect(await screen.findAllByRole("dialog", { name: "Sign in to the Archive" })).toHaveLength(1);
    }
    expect(document.querySelectorAll(".delivery-dialog")).toHaveLength(1);
  });

  it("goes on with the Install it was opened for once signed in", async () => {
    const gateway = deliveryGateway(deliveryView({ account: null }));
    renderShell(gateway, (shared) => (
      <WorkInstall workCode="RJ00000001" gateway={shared} hasLocalCopy={false} onOpenInstallation={() => undefined} />
    ));

    fireEvent.click(await screen.findByRole("button", { name: /Download from the Archive/ }));
    signIn(await screen.findByRole("dialog", { name: "Sign in to the Archive" }));

    await waitFor(() => expect(gateway.install).toHaveBeenCalledWith("RJ00000001"));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("forgets what it was opened for when closed without signing in", async () => {
    const gateway = deliveryGateway(deliveryView({ account: null }));
    renderShell(gateway, (shared) => (
      <WorkInstall workCode="RJ00000001" gateway={shared} hasLocalCopy={false} onOpenInstallation={() => undefined} />
    ));

    fireEvent.click(await screen.findByRole("button", { name: /Download from the Archive/ }));
    fireEvent.keyDown(await screen.findByRole("dialog", { name: "Sign in to the Archive" }), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    fireEvent.click(within(corner()).getByRole("button", { name: "Sign in" }));
    signIn(await screen.findByRole("dialog", { name: "Sign in to the Archive" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(gateway.install).not.toHaveBeenCalled();
  });
});

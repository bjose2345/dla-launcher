// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { DeliverySignInProvider } from "./DeliverySignInProvider";
import { SignedOutNotice } from "./SignedOutNotice";
import type { DeliveryEvents, DeliveryGateway, DeliveryView } from "./types";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function deliveryView(signedOutNotice: boolean, account: string | null = null, revision = 0): DeliveryView {
  return {
    revision,
    available: true,
    account,
    installFolder: null,
    jobs: [],
    progress: null,
    canStaySignedIn: true,
    signedOutNotice,
  };
}

function renderNotice(initial: DeliveryView) {
  let events: DeliveryEvents | null = null;
  const dismissSignedOut = vi.fn().mockResolvedValue(deliveryView(false, null, initial.revision + 1));
  const gateway = {
    read: vi.fn().mockResolvedValue(initial),
    subscribe: (next: DeliveryEvents) => {
      events = next;
      return () => undefined;
    },
    dismissSignedOut,
    signIn: vi.fn(),
  } as unknown as DeliveryGateway;
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <DeliverySignInProvider gateway={gateway}>
          <SignedOutNotice gateway={gateway} />
        </DeliverySignInProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
  return {
    dismissSignedOut,
    loaded: () => waitFor(() => expect(client.getQueryData(["delivery"])).toBeDefined()),
    emit: (next: DeliveryView) => act(() => events!.onChange(next)),
  };
}

describe("SignedOutNotice", () => {
  it("says once that the remembered sign-in ended", async () => {
    const { dismissSignedOut, emit } = renderNotice(deliveryView(true));

    const notice = await screen.findByRole("status");
    expect(notice.textContent).toContain("Signed out");
    expect(notice.textContent).toContain("Sign in again to download from the Archive.");
    expect(notice.classList.contains("is-info")).toBe(true);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByRole("dialog")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Close" }));

    expect(screen.queryByText("Signed out")).toBeNull();
    await waitFor(() => expect(dismissSignedOut).toHaveBeenCalledTimes(1));
    await emit(deliveryView(false, null, 5));
    expect(screen.queryByText("Signed out")).toBeNull();
  });

  it("stays until it is answered", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { dismissSignedOut } = renderNotice(deliveryView(true));

    await screen.findByRole("status");
    act(() => {
      vi.advanceTimersByTime(60_000);
    });

    expect(screen.getByRole("status").textContent).toContain("Signed out");
    expect(dismissSignedOut).not.toHaveBeenCalled();
  });

  it("opens the sign-in window from its Sign in button", async () => {
    const { dismissSignedOut } = renderNotice(deliveryView(true));

    fireEvent.click(await screen.findByRole("button", { name: "Sign in" }));

    expect(await screen.findByRole("dialog", { name: "Sign in to the Archive" })).toBeTruthy();
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    expect(screen.queryByText("Signed out")).toBeNull();
    expect(dismissSignedOut).toHaveBeenCalledTimes(1);
  });

  it("stays away while signed in or when nothing ended", async () => {
    const signedIn = renderNotice(deliveryView(true, "member"));
    await signedIn.loaded();
    expect(screen.queryByText("Signed out")).toBeNull();
    cleanup();

    const nothing = renderNotice(deliveryView(false));
    await nothing.loaded();
    expect(screen.queryByText("Signed out")).toBeNull();
  });
});

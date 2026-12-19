// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { DeliverySignIn } from "./DeliverySignIn";
import type { DeliveryGateway, DeliveryView } from "./types";

afterEach(cleanup);

const PASSWORD = "correct-horse-7319";

function deliveryView(canStaySignedIn: boolean | undefined, account: string | null = null): DeliveryView {
  return {
    revision: 0,
    available: true,
    account,
    installFolder: null,
    jobs: [],
    progress: null,
    ...(canStaySignedIn === undefined ? {} : { canStaySignedIn }),
  };
}

function renderSignIn(canStaySignedIn: boolean | undefined) {
  const signIn = vi.fn().mockResolvedValue(deliveryView(canStaySignedIn, "member"));
  const gateway = {
    read: vi.fn().mockResolvedValue(deliveryView(canStaySignedIn)),
    subscribe: () => () => undefined,
    signIn,
  } as unknown as DeliveryGateway;
  const onSignedIn = vi.fn();
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <DeliverySignIn gateway={gateway} onSignedIn={onSignedIn} onClose={() => undefined} />
      </PresentationProvider>
    </QueryClientProvider>,
  );
  const loaded = () => waitFor(() => expect(client.getQueryData(["delivery"])).toBeDefined());
  const submit = () => {
    fireEvent.change(document.querySelector('input[autocomplete="username"]')!, { target: { value: " member " } });
    fireEvent.change(document.querySelector('input[autocomplete="current-password"]')!, { target: { value: PASSWORD } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  };
  return { signIn, onSignedIn, loaded, submit };
}

describe("DeliverySignIn", () => {
  it("offers to stay signed in, unticked, below the password", async () => {
    const { signIn, onSignedIn, submit } = renderSignIn(true);

    const box = await screen.findByRole("checkbox", { name: "Stay signed in" });
    expect((box as HTMLInputElement).checked).toBe(false);
    expect(screen.getByText("For 2 weeks on this computer")).toBeTruthy();
    const password = document.querySelector('input[autocomplete="current-password"]')!;
    expect(password.compareDocumentPosition(box) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    submit();

    await waitFor(() => expect(onSignedIn).toHaveBeenCalled());
    expect(signIn).toHaveBeenCalledWith("member", PASSWORD, false);
  });

  it("keeps the sign-in only when the box is ticked", async () => {
    const { signIn, submit } = renderSignIn(true);

    fireEvent.click(await screen.findByRole("checkbox", { name: "Stay signed in" }));
    submit();

    await waitFor(() => expect(signIn).toHaveBeenCalledWith("member", PASSWORD, true));
  });

  it("hides the choice when no password store can keep a sign-in", async () => {
    for (const canStaySignedIn of [false, undefined]) {
      const { signIn, loaded, submit } = renderSignIn(canStaySignedIn);
      await loaded();

      expect(screen.queryByRole("checkbox")).toBeNull();
      expect(screen.queryByText("For 2 weeks on this computer")).toBeNull();
      submit();
      await waitFor(() => expect(signIn).toHaveBeenCalledWith("member", PASSWORD, false));
      cleanup();
    }
  });
});

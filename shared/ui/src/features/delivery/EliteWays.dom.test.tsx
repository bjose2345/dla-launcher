// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { EliteWays } from "./EliteWays";

afterEach(() => {
  cleanup();
});

describe("EliteWays", () => {
  it("offers Patreon and the website's plans as two buttons, each opened in the browser", () => {
    const onOpen = vi.fn();
    render(
      <PresentationProvider>
        <EliteWays layout="buttons" onOpen={onOpen} patreonUrl="https://www.patreon.com/example" />
      </PresentationProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: /Join on Patreon.*Monthly, by card or PayPal/ }));
    expect(onOpen).toHaveBeenLastCalledWith("https://www.patreon.com/example");
    fireEvent.click(screen.getByRole("button", { name: /Pay with crypto.*If you prefer more privacy/ }));
    expect(onOpen).toHaveBeenLastCalledWith("https://dlsitearchive.com/en-US/patron/plans");
  });

  it("offers both on one line under a notice", () => {
    const onOpen = vi.fn();
    render(
      <PresentationProvider>
        <EliteWays layout="line" onOpen={onOpen} patreonUrl="https://www.patreon.com/example" />
      </PresentationProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Join on Patreon" }));
    expect(onOpen).toHaveBeenLastCalledWith("https://www.patreon.com/example");
    expect(screen.getByRole("button", { name: "Pay with crypto" })).toBeTruthy();
  });

  it("leaves Patreon out while its page has no address", () => {
    const { unmount } = render(
      <PresentationProvider>
        <EliteWays layout="buttons" onOpen={vi.fn()} patreonUrl="" />
      </PresentationProvider>,
    );
    expect(screen.queryByRole("button", { name: /Patreon/ })).toBeNull();
    expect(screen.getByRole("button", { name: /Pay with crypto/ })).toBeTruthy();
    unmount();

    render(
      <PresentationProvider>
        <EliteWays layout="line" onOpen={vi.fn()} patreonUrl="" />
      </PresentationProvider>,
    );
    expect(screen.queryByRole("button", { name: /Patreon/ })).toBeNull();
    expect(screen.getAllByRole("button")).toHaveLength(1);
  });
});

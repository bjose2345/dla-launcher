// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { MissingRuntimeNotice } from "./MissingRuntimeNotice";
import type { MissingRuntime } from "./types";

afterEach(() => {
  cleanup();
});

const vxAce: MissingRuntime = { runtime: "rpg_maker_vx_ace", downloadBytes: 194718847 };

function Providers({ children }: { children: ReactNode }) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return (
    <QueryClientProvider client={client}>
      <PresentationProvider>{children}</PresentationProvider>
    </QueryClientProvider>
  );
}

describe("MissingRuntimeNotice", () => {
  it("names the runtime a game lacks and installs it when asked", async () => {
    const gateway = {
      readMissingRuntime: vi.fn().mockResolvedValue(vxAce),
      installMissingRuntime: vi.fn().mockResolvedValue(null),
    };
    render(<Providers><MissingRuntimeNotice installationId="installation-1" gateway={gateway} /></Providers>);

    expect(await screen.findByText("This game needs the RPG Maker VX Ace runtime")).toBeTruthy();
    expect(screen.getByText(/free download from its maker \(186 MiB\)/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Install it" }));

    await waitFor(() => expect(gateway.installMissingRuntime).toHaveBeenCalledWith("installation-1"));
    await waitFor(() => expect(screen.queryByText(/needs the RPG Maker VX Ace runtime/)).toBeNull());
  });

  it("stays and says why when the install failed", async () => {
    const gateway = {
      readMissingRuntime: vi.fn().mockResolvedValue(vxAce),
      installMissingRuntime: vi.fn().mockRejectedValue("the runtime could not be downloaded: timeout"),
    };
    render(<Providers><MissingRuntimeNotice installationId="installation-1" gateway={gateway} /></Providers>);

    fireEvent.click(await screen.findByRole("button", { name: "Install it" }));

    expect((await screen.findByRole("alert")).textContent).toContain("could not be downloaded");
    expect(screen.getByRole("button", { name: "Install it" })).toBeTruthy();
  });

  it("draws nothing for a game that lacks none, or where the launcher cannot tell", async () => {
    const gateway = { readMissingRuntime: vi.fn().mockResolvedValue(null) };
    const first = render(<Providers><MissingRuntimeNotice installationId="installation-1" gateway={gateway} /></Providers>);
    await waitFor(() => expect(gateway.readMissingRuntime).toHaveBeenCalled());
    expect(first.container.textContent).toBe("");
    first.unmount();

    const none = render(<Providers><MissingRuntimeNotice installationId="installation-1" gateway={{}} /></Providers>);
    expect(none.container.textContent).toBe("");
  });
});

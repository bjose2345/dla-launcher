// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { WindowsOnlyChip, WindowsOnlyNotice } from "./WindowsOnlyNotice";

afterEach(() => {
  cleanup();
});

type Gateway = Parameters<typeof WindowsOnlyNotice>[0]["gateway"];

function both(gateway: Gateway) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const view = render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <WindowsOnlyChip installationId="installation-1" gateway={gateway} />
        <WindowsOnlyNotice installationId="installation-1" gateway={gateway} />
      </PresentationProvider>
    </QueryClientProvider>,
  );
  const answered = () => waitFor(() => {
    expect(client.getQueryState(["library", "windows-only", "installation-1"])?.status).not.toBe("pending");
  });
  return { view, answered };
}

describe("WindowsOnlyNotice and WindowsOnlyChip", () => {
  it("say that the game runs only on Windows, with nothing to press", async () => {
    const gateway = { readWindowsOnly: vi.fn().mockResolvedValue(true) };
    both(gateway);

    const notice = await screen.findByRole("status");
    expect(notice.querySelector("strong")?.textContent).toBe("Not supported on Linux");
    expect(notice.querySelector("p")?.textContent).toBe("This game runs only on Windows.");
    expect(notice.querySelector("button")).toBeNull();
    expect(screen.getByText("Windows only").className).toBe("work-system-chip");
    expect(gateway.readWindowsOnly).toHaveBeenCalledTimes(1);
    expect(gateway.readWindowsOnly).toHaveBeenCalledWith("installation-1");
  });

  it("draw nothing for a game that runs here, when the read fails, or where the launcher cannot tell", async () => {
    for (const readWindowsOnly of [vi.fn().mockResolvedValue(false), vi.fn().mockRejectedValue("unreadable")]) {
      const { view, answered } = both({ readWindowsOnly });
      await answered();
      expect(readWindowsOnly).toHaveBeenCalledWith("installation-1");
      expect(view.container.textContent).toBe("");
      view.unmount();
    }

    const { view } = both({});
    expect(view.container.textContent).toBe("");
  });

  it("ask again each time the page shows and follow a changed answer, under the app's cache rules", async () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Number.POSITIVE_INFINITY } } });
    const readWindowsOnly = vi.fn().mockResolvedValueOnce(true).mockResolvedValueOnce(false);
    const page = () => (
      <QueryClientProvider client={client}>
        <PresentationProvider>
          <WindowsOnlyChip installationId="installation-1" gateway={{ readWindowsOnly }} />
          <WindowsOnlyNotice installationId="installation-1" gateway={{ readWindowsOnly }} />
        </PresentationProvider>
      </QueryClientProvider>
    );

    const first = render(page());
    expect(await screen.findByText("Not supported on Linux")).toBeTruthy();
    expect(readWindowsOnly).toHaveBeenCalledTimes(1);
    first.unmount();

    const again = render(page());
    await waitFor(() => expect(readWindowsOnly).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(again.container.textContent).toBe(""));
  });

  it("ask nothing for a work Play does not start as a game", () => {
    const gateway = { readWindowsOnly: vi.fn().mockResolvedValue(true) };
    render(
      <QueryClientProvider client={new QueryClient()}>
        <PresentationProvider>
          <WindowsOnlyChip installationId={null} gateway={gateway} />
        </PresentationProvider>
      </QueryClientProvider>,
    );

    expect(gateway.readWindowsOnly).not.toHaveBeenCalled();
  });
});

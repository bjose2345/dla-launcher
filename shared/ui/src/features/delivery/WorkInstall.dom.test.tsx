// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import type { DeliveryEvents, DeliveryGateway, DeliveryJob, DeliveryView } from "./types";
import { WorkInstall } from "./WorkInstall";

afterEach(cleanup);

function job(receivedBytes: number): DeliveryJob {
  return {
    id: "job",
    workCode: "RJ01000001",
    releaseDate: "2018-11-30",
    version: "",
    updateDate: "",
    archives: [{ fileName: "RJ01000001.zip", size: 1_000_000, sha256: "a".repeat(64), remotePath: null, complete: false }],
    installFolder: "/games",
    status: "paused",
    receivedBytes,
    problem: null,
    detail: null,
    installationId: null,
    createdAt: "2026-10-08T09:00:00Z",
    updatedAt: "2026-10-08T09:00:00Z",
  };
}

function renderWorkInstall(receivedBytes: number) {
  const view: DeliveryView = {
    revision: 0,
    available: true,
    account: "demo",
    installFolder: "/games",
    jobs: [job(receivedBytes)],
    progress: null,
  };
  const gateway = {
    read: vi.fn().mockResolvedValue(view),
    subscribe: () => () => undefined,
    cancel: vi.fn().mockResolvedValue({ ...view, revision: 1, jobs: [] }),
  } as unknown as DeliveryGateway & { cancel: ReturnType<typeof vi.fn> };
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PresentationProvider>
        <WorkInstall workCode="RJ01000001" gateway={gateway} hasLocalCopy={false} onOpenInstallation={() => undefined} />
      </PresentationProvider>
    </QueryClientProvider>,
  );
  return gateway;
}

function renderOffer(overrides: Partial<DeliveryView>) {
  const first: DeliveryView = {
    revision: 0,
    available: true,
    account: null,
    installFolder: "/games",
    jobs: [],
    progress: null,
    ...overrides,
  };
  let events: DeliveryEvents | undefined;
  const gateway = {
    read: vi.fn().mockResolvedValue(first),
    subscribe: (next: DeliveryEvents) => {
      events = next;
      return () => undefined;
    },
  } as unknown as DeliveryGateway;
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PresentationProvider>
        <WorkInstall workCode="RJ01000002" gateway={gateway} hasLocalCopy={false} onOpenInstallation={() => undefined} />
      </PresentationProvider>
    </QueryClientProvider>,
  );
  return (next: Partial<DeliveryView>) => act(() => events!.onChange({ ...first, ...next }));
}

describe("WorkInstall", () => {
  it("says an Elite account is needed only while signed out", async () => {
    const emit = renderOffer({ account: null });

    const button = await screen.findByRole("button", { name: /Download from the Archive/ });
    expect(within(button).getByText("(requires an Elite account)")).toBeTruthy();

    await emit({ revision: 1, account: "demo" });
    await waitFor(() => expect(within(button).queryByText("(requires an Elite account)")).toBeNull());
    expect(screen.getByRole("button", { name: "Download from the Archive" })).toBe(button);
  });

  it.each(["restoring", "retrying"] as const)("leaves the Elite line out while a kept sign-in is %s", async (pendingSignIn) => {
    renderOffer({ account: null, pendingSignIn });

    const button = await screen.findByRole("button", { name: /Download from the Archive/ });
    expect(within(button).queryByText("(requires an Elite account)")).toBeNull();
  });

  it("asks on the work page too before deleting what a download received", async () => {
    const gateway = renderWorkInstall(250_000);

    fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    const dialog = screen.getByRole("alertdialog", { name: "Cancel this download?" });
    expect(gateway.cancel).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel download" }));

    await waitFor(() => expect(gateway.cancel).toHaveBeenCalledWith("job"));
    // Gone: the page offers the download again, as before it was started.
    expect(await screen.findByRole("button", { name: /Download from the Archive/ })).toBeTruthy();
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("cancels at once a download that received nothing", async () => {
    const gateway = renderWorkInstall(0);

    fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));

    await waitFor(() => expect(gateway.cancel).toHaveBeenCalledWith("job"));
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });
});

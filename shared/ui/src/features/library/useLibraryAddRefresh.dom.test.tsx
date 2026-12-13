// @vitest-environment jsdom

import { QueryClient, QueryClientProvider, QueryObserver } from "@tanstack/react-query";
import { act, cleanup, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { LibraryAddGateway, LibraryAddJobState, LibraryAddView } from "./libraryAdd";
import { useLibraryAddRefresh } from "./useLibraryAddRefresh";

afterEach(() => {
  cleanup();
});

describe("useLibraryAddRefresh", () => {
  it("refreshes the Library each time a job brings a work in, with the sheet and the Library closed", async () => {
    let publish: (view: LibraryAddView) => void = () => undefined;
    const gateway = {
      subscribeLibraryAdd: vi.fn(async (listener: (view: LibraryAddView) => void) => {
        publish = listener;
        return () => undefined;
      }),
    } as unknown as LibraryAddGateway;
    const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Number.POSITIVE_INFINITY } } });
    const readShelves = vi.fn().mockResolvedValue({});
    const stop = new QueryObserver(client, { queryKey: ["library", "shelves"], queryFn: readShelves })
      .subscribe(() => undefined);
    await waitFor(() => expect(client.getQueryState(["library", "shelves"])?.status).toBe("success"));
    function Shell() {
      useLibraryAddRefresh(gateway);
      return null;
    }
    render(
      <QueryClientProvider client={client}>
        <Shell />
      </QueryClientProvider>,
    );
    await waitFor(() => expect(gateway.subscribeLibraryAdd).toHaveBeenCalled());

    act(() => publish(addView("batch-1", 1, ["running", "queued"])));
    act(() => publish(addView("batch-1", 2, ["done", "running"])));
    await waitFor(() => expect(readShelves).toHaveBeenCalledTimes(2));

    act(() => publish(addView("batch-1", 3, ["done", "failed"])));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(readShelves).toHaveBeenCalledTimes(2);

    act(() => publish(addView("batch-2", 1, ["done"])));
    await waitFor(() => expect(readShelves).toHaveBeenCalledTimes(3));
    stop();
  });
});

function addView(batchId: string, revision: number, states: LibraryAddJobState[]): LibraryAddView {
  return {
    batchId,
    revision,
    phase: "adding",
    installFolder: null,
    deleteArchives: false,
    sources: [],
    findings: [],
    jobs: states.map((state, index) => ({
      sourceId: "source-1",
      key: `work-${index}`,
      kind: "move",
      state,
      installationId: state === "done" ? `installation-${index}` : null,
      error: null,
      warning: null,
      doneBytes: null,
      totalBytes: null,
    })),
  };
}

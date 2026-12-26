// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";

import type { Installation, PreparedPackageInstallation, WorkSize } from "./types";
import { useWorkSizes, workTotals } from "./workSizes";

const work = (packageInspection: object | null) => ({
  id: "work",
  detection: { packageInspection, contentItems: [{ sizeBytes: 30 }, { sizeBytes: null }] },
}) as unknown as Installation;
const prepared = { installedFileCount: 7, installedBytes: 700 } as PreparedPackageInstallation;
const size = (bytes: number): WorkSize => ({
  installationId: "work", bytes, files: 9, measuredAt: "2026-12-24T00:00:00Z",
});

function wrapper({ children }: { children: ReactNode }) {
  return <QueryClientProvider client={new QueryClient()}>{children}</QueryClientProvider>;
}

describe("work sizes", () => {
  it("shows the launcher's measurement alone, and nothing until there is one", () => {
    const none = { measured: true, byInstallation: new Map<string, WorkSize>() };
    const one = { measured: true, byInstallation: new Map([["work", size(900)]]) };
    expect(workTotals(work({}), prepared, none)).toBeNull();
    expect(workTotals(work(null), null, none)).toBeNull();
    expect(workTotals(work({}), prepared, one)).toMatchObject({ files: 9, bytes: 900 });
  });

  it("counts an archive still to unpack, and every work where nothing is measured, as before", () => {
    const measured = { measured: true, byInstallation: new Map<string, WorkSize>() };
    const elsewhere = { ...measured, measured: false };
    expect(workTotals(work({}), null, measured)).toEqual({ files: 2, bytes: 30 });
    expect(workTotals(work({}), prepared, elsewhere)).toEqual({ files: 7, bytes: 700 });
    expect(workTotals(work(null), null, elsewhere)).toEqual({ files: 2, bytes: 30 });
  });

  it("takes in each work as it is measured, without reading them all again", async () => {
    let tell: (size: WorkSize) => void = () => undefined;
    const gateway = {
      readWorkSizes: vi.fn().mockResolvedValue([size(1), { ...size(5), installationId: "other" }]),
      subscribeWorkSizes: vi.fn((listener: (size: WorkSize) => void) => {
        tell = listener;
        return Promise.resolve(() => undefined);
      }),
    };
    const client = new QueryClient();
    const { result } = renderHook(() => useWorkSizes(gateway), {
      wrapper: ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });
    await waitFor(() => expect(result.current.byInstallation.size).toBe(2));
    act(() => tell(size(2)));
    await waitFor(() => expect(result.current.byInstallation.get("work")?.bytes).toBe(2));
    expect(result.current.byInstallation.get("other")?.bytes).toBe(5);
    expect(gateway.readWorkSizes).toHaveBeenCalledTimes(1);

    const { result: without } = renderHook(() => useWorkSizes({}), { wrapper });
    expect(without.current.measured).toBe(false);
  });
});

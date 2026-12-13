// @vitest-environment jsdom

import { QueryClient, QueryClientProvider, QueryObserver } from "@tanstack/react-query";
import {
  createMemoryHistory,
  createRootRoute,
  createRoute,
  createRouter,
  Outlet,
  RouterProvider,
  useMatch,
} from "@tanstack/react-router";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { ScanInstallActivity } from "./ScanInstallActivity";
import type { ScanInstall, ScanInstallGateway, ScanInstallView } from "./types";
import { acceptScanInstallView } from "./useScanInstalls";

afterEach(() => {
  cleanup();
});

describe("ScanInstallActivity", () => {
  it("shows the running install and announces it once it is installed", async () => {
    let publish: (view: ScanInstallView) => void = () => undefined;
    const gateway: ScanInstallGateway = {
      readInstalls: vi.fn().mockResolvedValue(view(1, [install("installing"), install("queued", "installation-2")])),
      subscribeInstalls: vi.fn(async (listener) => {
        publish = listener;
        return () => undefined;
      }),
      selectInstallFolder: vi.fn(),
      installArchive: vi.fn(),
      cancelInstall: vi.fn(),
    };
    const onShowInLibrary = vi.fn();
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <PresentationProvider>
          <ScanInstallActivity
            gateway={gateway}
            progressGateway={{
              readPackagePreparationProgress: vi.fn().mockResolvedValue({
                operationId: "operation-1",
                installationId: "installation-1",
                stage: "extracting",
                counters: { totalBytes: 100, processedBytes: 40, totalFiles: 10, processedFiles: 2 },
                currentPath: null,
                detail: "",
              }),
              subscribePackagePreparationProgress: vi.fn().mockResolvedValue(() => undefined),
            }}
            catalogGateway={{ readWorks: vi.fn().mockResolvedValue([]) }}
            onOpenScanner={() => undefined}
            onShowInLibrary={onShowInLibrary}
          />
        </PresentationProvider>
      </QueryClientProvider>,
    );

    expect(await screen.findByRole("button", { name: "SiNiSistar is installing. Open the Scanner." })).toBeTruthy();
    expect(await screen.findByText("Installing · 40%")).toBeTruthy();
    expect(screen.getByText("1 more waiting")).toBeTruthy();

    act(() => publish(view(2, [install("installed"), install("queued", "installation-2")])));

    expect(await screen.findByText("SiNiSistar is installed and in your Library")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Open in Library" }));
    expect(onShowInLibrary).toHaveBeenCalledWith("installation-1");
    await waitFor(() => expect(screen.queryByText("SiNiSistar is installed and in your Library")).toBeNull());
  });

  it("offers to keep both when the install folder already has the work's folder", async () => {
    let publish: (view: ScanInstallView) => void = () => undefined;
    const gateway: ScanInstallGateway = {
      readInstalls: vi.fn().mockResolvedValue(view(1, [install("installing")])),
      subscribeInstalls: vi.fn(async (listener) => {
        publish = listener;
        return () => undefined;
      }),
      selectInstallFolder: vi.fn(),
      installArchive: vi.fn().mockResolvedValue(view(3, [install("queued")])),
      cancelInstall: vi.fn(),
    };
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <PresentationProvider>
          <ScanInstallActivity
            gateway={gateway}
            progressGateway={{
              readPackagePreparationProgress: vi.fn().mockResolvedValue(null),
              subscribePackagePreparationProgress: vi.fn().mockResolvedValue(() => undefined),
            }}
            catalogGateway={{ readWorks: vi.fn().mockResolvedValue([]) }}
            onOpenScanner={() => undefined}
            onShowInLibrary={() => undefined}
          />
        </PresentationProvider>
      </QueryClientProvider>,
    );
    await screen.findByRole("button", { name: "SiNiSistar is installing. Open the Scanner." });

    act(() => publish(view(2, [{
      ...install("failed"),
      detail: "the install folder already has a folder named RJ137267",
      conflict: { folderName: "RJ137267", keepBothName: "RJ137267 (2)", replaceable: true },
    }])));

    expect(await screen.findByText("Your install folder already has a folder named RJ137267.")).toBeTruthy();
    expect(screen.queryByText(/Technical detail/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Keep both" }));
    await waitFor(() => expect(gateway.installArchive).toHaveBeenCalledWith("installation-1", "keep_both"));
  });

  it("steps aside in the sidebar on the Scanner page and comes back on every other page", async () => {
    const gateway: ScanInstallGateway = {
      readInstalls: vi.fn().mockResolvedValue(view(1, [install("installing")])),
      subscribeInstalls: vi.fn().mockResolvedValue(() => undefined),
      selectInstallFolder: vi.fn(),
      installArchive: vi.fn(),
      cancelInstall: vi.fn(),
    };
    const rootRoute = createRootRoute({
      component: function Root() {
        const scannerOnScreen = Boolean(useMatch({ from: "/scanner", shouldThrow: false }));
        return (
          <>
            <ScanInstallActivity
              gateway={gateway}
              progressGateway={{
                readPackagePreparationProgress: vi.fn().mockResolvedValue(null),
                subscribePackagePreparationProgress: vi.fn().mockResolvedValue(() => undefined),
              }}
              catalogGateway={{ readWorks: vi.fn().mockResolvedValue([]) }}
              scannerOnScreen={scannerOnScreen}
              onOpenScanner={() => undefined}
              onShowInLibrary={() => undefined}
            />
            <Outlet />
          </>
        );
      },
    });
    const page = (path: string) => createRoute({ getParentRoute: () => rootRoute, path, component: () => null });
    const router = createRouter({
      routeTree: rootRoute.addChildren([page("/scanner"), page("/library")]),
      history: createMemoryHistory({ initialEntries: ["/scanner"] }),
    });
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <PresentationProvider>
          <RouterProvider router={router as never} />
        </PresentationProvider>
      </QueryClientProvider>,
    );
    const label = "SiNiSistar is installing. Open the Scanner.";

    const entry = await screen.findByRole("button", { name: label, hidden: true });
    const reveal = entry.closest(".sidebar-activity-reveal");
    expect(reveal?.classList.contains("is-hidden")).toBe(true);
    expect(reveal?.hasAttribute("inert")).toBe(true);
    expect(reveal?.getAttribute("aria-hidden")).toBe("true");
    expect(screen.queryByRole("button", { name: label })).toBeNull();

    await act(() => router.navigate({ to: "/library" }));

    expect(await screen.findByRole("button", { name: label })).toBe(entry);
    expect(reveal?.classList.contains("is-hidden")).toBe(false);
    expect(reveal?.hasAttribute("inert")).toBe(false);
    expect(reveal?.hasAttribute("aria-hidden")).toBe(false);

    await act(() => router.navigate({ to: "/scanner" }));

    await waitFor(() => expect(screen.queryByRole("button", { name: label })).toBeNull());
    expect(reveal?.hasAttribute("inert")).toBe(true);
  });

  it("refreshes the Library once when a reply brings the end of an install before the event", async () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Number.POSITIVE_INFINITY } } });
    const readShelves = vi.fn().mockResolvedValue({});
    const stop = new QueryObserver(client, { queryKey: ["library", "shelves"], queryFn: readShelves })
      .subscribe(() => undefined);
    await waitFor(() => expect(client.getQueryState(["library", "shelves"])?.status).toBe("success"));

    acceptScanInstallView(client, view(1, [install("installing")]));
    acceptScanInstallView(client, view(2, [install("installed")]));
    acceptScanInstallView(client, view(2, [install("installed")]));

    await waitFor(() => expect(readShelves).toHaveBeenCalledTimes(2));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(readShelves).toHaveBeenCalledTimes(2);
    stop();
  });
});

function view(revision: number, installs: ScanInstall[]): ScanInstallView {
  return { revision, installFolder: "/home/developer/DLA Library", installs };
}

function install(status: ScanInstall["status"], installationId = "installation-1"): ScanInstall {
  return {
    installationId,
    rootId: "root-1",
    key: `package:entry:${installationId}`,
    name: "SiNiSistar.zip",
    workCode: null,
    status,
    detail: null,
    conflict: null,
  };
}

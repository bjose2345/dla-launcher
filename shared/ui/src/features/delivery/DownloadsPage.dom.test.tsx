// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import type { CatalogWork } from "../catalog/types";
import { DownloadsPage } from "./DownloadsPage";
import type { DeliveryGateway, DeliveryJob, DeliveryView } from "./types";

afterEach(cleanup);

function job(id: string, workCode: string, status: DeliveryJob["status"]): DeliveryJob {
  return {
    id,
    workCode,
    releaseDate: "2018-11-30",
    version: "",
    updateDate: "",
    archives: [{ fileName: `${workCode}.zip`, size: 1000, sha256: "a".repeat(64), remotePath: null, complete: false }],
    installFolder: "C:\\Works",
    status,
    receivedBytes: status === "downloading" ? 250 : 0,
    problem: null,
    detail: null,
    installationId: status === "installed" ? `installation-${id}` : null,
    createdAt: "2026-10-08T09:00:00Z",
    updatedAt: "2026-10-08T09:00:00Z",
  };
}

function renderDownloads(jobs: DeliveryJob[], pictures: Record<string, string[]>) {
  const view: DeliveryView = {
    revision: 0,
    available: true,
    account: "demo",
    installFolder: "C:\\Works",
    jobs,
    progress: null,
  };
  const gateway = {
    read: vi.fn().mockResolvedValue(view),
    subscribe: () => () => undefined,
  } as unknown as DeliveryGateway;
  const catalogGateway = {
    readWorks: vi.fn(async (codes: string[]) => codes.map((code) => ({
      code,
      title: `Title ${code}`,
      mainImageUrls: pictures[code] ?? [],
      thumbnailUrls: [],
    }) as unknown as CatalogWork)),
  };
  // What carries the cover's name at the moment the page is asked for.
  const named: Array<string | null> = [];
  const onOpenWork = vi.fn(() => {
    named.push(
      document.querySelector('[style*="view-transition-name"]')?.querySelector("img")?.getAttribute("alt") ?? null,
    );
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <DownloadsPage
          gateway={gateway}
          catalogGateway={catalogGateway}
          onOpenWork={onOpenWork}
          onOpenInstallation={() => undefined}
        />
      </PresentationProvider>
    </QueryClientProvider>,
  );
  return { onOpenWork, named };
}

describe("DownloadsPage", () => {
  it("shows each job's cover and opens the work from its title with that row's cover named", async () => {
    const { onOpenWork, named } = renderDownloads(
      [job("1", "RJ01000001", "installed"), job("2", "RJ01000002", "downloading")],
      { RJ01000001: ["https://img.example/1.jpg"], RJ01000002: ["https://img.example/2.jpg"] },
    );

    const title = await screen.findByRole("button", { name: "Title RJ01000001" });
    // The row shows two lines of a long title; the whole of it is the tooltip.
    expect(title.getAttribute("title")).toBe("Title RJ01000001");
    expect(await screen.findByAltText("Title RJ01000001")).toBeTruthy();
    expect(screen.getByAltText("Title RJ01000002")).toBeTruthy();
    fireEvent.click(title);

    expect(onOpenWork).toHaveBeenCalledWith("RJ01000001");
    expect(named).toEqual(["Title RJ01000001"]);
  });

  it("opens the work from the cover too, which the keyboard and screen readers pass over", async () => {
    const { onOpenWork } = renderDownloads(
      [job("1", "RJ01000001", "installed")],
      { RJ01000001: ["https://img.example/1.jpg"] },
    );

    const cover = (await screen.findByAltText("Title RJ01000001")).closest("button")!;
    expect(cover.getAttribute("aria-hidden")).toBe("true");
    expect(cover.tabIndex).toBe(-1);
    fireEvent.click(cover);

    expect(onOpenWork).toHaveBeenCalledWith("RJ01000001");
  });

  it("puts the way into the Library beside the job's own actions", async () => {
    renderDownloads([job("1", "RJ01000001", "installed")], {});

    const library = await screen.findByRole("button", { name: "Open in Library" });
    expect(library.parentElement).toBe(screen.getByRole("button", { name: "Remove from list" }).parentElement);
  });

  it("shows the no-cover picture for a work without one and names nothing when it opens", async () => {
    const { onOpenWork, named } = renderDownloads([job("1", "RJ01000001", "installed")], {});

    fireEvent.click(await screen.findByRole("button", { name: "Title RJ01000001" }));

    expect(document.querySelector(".downloads-cover .work-card-image-missing")).toBeTruthy();
    expect(onOpenWork).toHaveBeenCalledWith("RJ01000001");
    expect(named).toEqual([null]);
  });
});

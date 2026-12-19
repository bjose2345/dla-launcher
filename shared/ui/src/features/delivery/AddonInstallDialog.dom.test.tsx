// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import type { AddonInstallQuestion, DeliveryGateway, DeliveryJob, DeliveryView } from "./types";
import { WorkInstall } from "./WorkInstall";

afterEach(cleanup);

function renderAddonInstall(question: AddonInstallQuestion | null, jobs: DeliveryJob[] = []) {
  const view: DeliveryView = {
    revision: 0,
    available: true,
    account: "demo",
    installFolder: "/games",
    jobs,
    progress: null,
  };
  const installed: string[] = [];
  const gateway = {
    read: vi.fn().mockResolvedValue(view),
    subscribe: () => () => undefined,
    install: vi.fn(async (workCode: string) => {
      installed.push(workCode);
      return { ...view, revision: installed.length };
    }),
    resume: vi.fn(async (jobId: string) => {
      installed.push(`resumed ${jobId}`);
      return { ...view, revision: installed.length, jobs: [] };
    }),
    readAddonInstallQuestion: vi.fn().mockResolvedValue(question),
  } as unknown as DeliveryGateway;
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PresentationProvider>
        <WorkInstall
          workCode="RJ09000002"
          workTitle="Sample Add-on"
          gateway={gateway}
          hasLocalCopy={false}
          onOpenInstallation={() => undefined}
        />
      </PresentationProvider>
    </QueryClientProvider>,
  );
  return installed;
}

function stoppedJob(status: "paused" | "failed"): DeliveryJob {
  return {
    id: "base-job",
    workCode: "RJ09000001",
    releaseDate: "2020-01-01",
    version: "",
    updateDate: "",
    archives: [],
    installFolder: "/games",
    status,
    receivedBytes: 0,
    problem: status === "failed" ? "unreachable" : null,
    detail: null,
    installationId: null,
    createdAt: "2026-12-18T09:00:00Z",
    updatedAt: "2026-12-18T09:00:00Z",
  };
}

const base = {
  code: "RJ09000001",
  title: "本編",
  titleEnglish: "Sample Base",
  relationType: "dlc" as const,
  thumbnailUrls: [],
};

describe("WorkInstall of an add-on", () => {
  it("installs the base first, then the add-on, each from where the window says", async () => {
    const installed = renderAddonInstall({ base, baseAvailable: true, baseSource: "archive", baseState: "missing" });

    fireEvent.click(await screen.findByRole("button", { name: /Download from the Archive/ }));
    const dialog = await screen.findByRole("dialog", { name: "This add-on needs Sample Base" });
    expect(within(dialog).getByText("Install Sample Base too?")).toBeTruthy();
    const works = within(dialog).getAllByRole("listitem").map((item) => item.textContent);
    expect(works).toEqual(["Sample BaseFrom the Archive", "Sample Add-onFrom the Archive"]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Install both" }));

    await waitFor(() => expect(installed).toEqual(["RJ09000001", "RJ09000002"]));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("offers only Cancel and Install both, and Cancel installs nothing", async () => {
    const installed = renderAddonInstall({ base, baseAvailable: true, baseSource: "archive" });

    fireEvent.click(await screen.findByRole("button", { name: /Download from the Archive/ }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getAllByRole("button").map((button) => button.textContent)).toEqual(["Cancel", "Install both"]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));

    expect(screen.queryByRole("dialog")).toBeNull();
    expect(installed).toEqual([]);
  });

  it.each(["paused", "failed"] as const)("goes on with the base's %s download rather than starting another", async (status) => {
    const installed = renderAddonInstall({ base, baseAvailable: true, baseSource: "archive" }, [stoppedJob(status)]);

    fireEvent.click(await screen.findByRole("button", { name: /Download from the Archive/ }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Install both" }));

    await waitFor(() => expect(installed).toEqual(["resumed base-job", "RJ09000002"]));
  });

  it("says the base must be added first when it can come from nowhere, and installs nothing", async () => {
    const installed = renderAddonInstall({ base, baseAvailable: false, baseSource: "nowhere" });

    fireEvent.click(await screen.findByRole("button", { name: /Download from the Archive/ }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText("Add Sample Base to your Library first.")).toBeTruthy();
    expect(within(dialog).queryByRole("list")).toBeNull();
    expect(within(dialog).getAllByRole("button").map((button) => button.textContent)).toEqual(["Cancel"]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(installed).toEqual([]);
  });

  it("installs at once when there is nothing to ask", async () => {
    const installed = renderAddonInstall(null);

    fireEvent.click(await screen.findByRole("button", { name: /Download from the Archive/ }));

    await waitFor(() => expect(installed).toEqual(["RJ09000002"]));
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

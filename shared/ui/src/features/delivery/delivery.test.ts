import { QueryClient, QueryObserver } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";

import { translate } from "../../preferences";
import { PATIENCE_MS } from "../../test/patience";
import { jobProgressFraction, jobStatusText, problemText, remainingText } from "./deliveryText";
import { deliveryFailure, latestJob, receivedBytes, type DeliveryJob, type DeliveryView } from "./types";
import { acceptDeliveryView, DELIVERY_QUERY_KEY } from "./useDelivery";

const t = (key: Parameters<typeof translate>[1], values?: Record<string, string | number>) =>
  translate("en-US", key, values);

function job(id: string, status: DeliveryJob["status"], extra: Partial<DeliveryJob> = {}): DeliveryJob {
  return {
    id,
    workCode: "RJ00000101",
    releaseDate: "2025-11-07",
    version: "",
    updateDate: "",
    archives: [
      { fileName: "RJ00000101.part1.exe", size: 600, sha256: "a".repeat(64), remotePath: null, complete: true },
      { fileName: "RJ00000101.part2.rar", size: 400, sha256: "b".repeat(64), remotePath: null, complete: false },
    ],
    installFolder: "/games",
    status,
    receivedBytes: 600,
    problem: null,
    detail: null,
    installationId: null,
    createdAt: "2026-10-07T20:00:00Z",
    updatedAt: "2026-10-07T20:00:00Z",
    ...extra,
  };
}

describe("Install from DLA", () => {
  it("reads refusals from Rust and anything else as unavailable", () => {
    expect(deliveryFailure({ problem: "allowance", detail: "spent" })).toEqual({ problem: "allowance", detail: "spent" });
    expect(deliveryFailure({ problem: "made_up", detail: "x" }).problem).toBe("unavailable");
    expect(deliveryFailure(new Error("boom"))).toEqual({ problem: "unavailable", detail: "boom" });
  });

  it("follows the newest job of a work, whatever the code's case", () => {
    const view: DeliveryView = {
      revision: 3,
      available: true,
      account: null,
      installFolder: null,
      progress: null,
      jobs: [
        job("old", "installed", { createdAt: "2026-10-07T19:00:00Z" }),
        job("new", "paused", { workCode: "rj00000101" }),
        job("other", "queued", { workCode: "RJ999" }),
      ],
    };
    expect(latestJob(view, "RJ00000101")?.id).toBe("new");
    expect(latestJob(view, "RJ0000")).toBeNull();
    expect(latestJob(undefined, "RJ00000101")).toBeNull();
  });

  it("keeps the newest view when a reply arrives after a later change", () => {
    const client = new QueryClient();
    const view = (revision: number, status: DeliveryJob["status"]): DeliveryView => ({
      revision, available: true, account: "demo", installFolder: "/games", progress: null, jobs: [job("1", status)],
    });
    acceptDeliveryView(client, view(2, "installed"));
    acceptDeliveryView(client, view(1, "queued"));
    expect(client.getQueryData<DeliveryView>(DELIVERY_QUERY_KEY)?.jobs[0]?.status).toBe("installed");
    acceptDeliveryView(client, view(2, "needs_review"));
    expect(client.getQueryData<DeliveryView>(DELIVERY_QUERY_KEY)?.jobs[0]?.status).toBe("needs_review");
  });

  it("refreshes the Library once when a reply brings the finished install before the event", async () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Number.POSITIVE_INFINITY } } });
    const readShelves = vi.fn().mockResolvedValue({});
    const stop = new QueryObserver(client, { queryKey: ["library", "shelves"], queryFn: readShelves })
      .subscribe(() => undefined);
    await vi.waitFor(() => expect(client.getQueryState(["library", "shelves"])?.status).toBe("success"), { timeout: PATIENCE_MS });
    const view = (revision: number, status: DeliveryJob["status"]): DeliveryView => ({
      revision, available: true, account: "demo", installFolder: "/games", progress: null, jobs: [job("1", status)],
    });

    acceptDeliveryView(client, view(1, "installing"));
    acceptDeliveryView(client, view(2, "installed"));
    acceptDeliveryView(client, view(2, "installed"));

    await vi.waitFor(() => expect(readShelves).toHaveBeenCalledTimes(2), { timeout: PATIENCE_MS });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(readShelves).toHaveBeenCalledTimes(2);
    stop();
  });

  it("shows live progress for the running job only", () => {
    const running = job("running", "downloading");
    const progress = { jobId: "running", workCode: "RJ00000101", phase: "receiving" as const, receivedBytes: 750, totalBytes: 1000 };
    expect(receivedBytes(running, progress)).toBe(750);
    expect(receivedBytes(job("other", "paused"), progress)).toBe(600);
    expect(jobProgressFraction(running, progress)).toBe(0.75);
    expect(jobProgressFraction(job("x", "installing"), null)).toBe(1);
    expect(jobStatusText(t, "en-US", running, progress)).toBe("Downloading 75% · 750 B of 1,000 B");
    expect(jobStatusText(t, "en-US", running, { ...progress, phase: "locating" })).toBe("Finding the files on DLA…");
    expect(jobStatusText(t, "en-US", job("p", "paused"), null)).toBe("Paused · 600 B of 1,000 B");
  });

  it("shows unpacking progress and the time left", () => {
    const installing = job("i", "installing");
    const unpacking = { jobId: "i", workCode: "RJ00000101", phase: "unpacking" as const, receivedBytes: 300, totalBytes: 1200 };
    expect(jobStatusText(t, "en-US", installing, unpacking)).toBe("Unpacking 25%");
    expect(jobProgressFraction(installing, unpacking)).toBe(0.25);
    expect(jobStatusText(t, "en-US", installing, null)).toBe("Installing…");
    expect(remainingText(t, 1000, 0)).toBeNull();
    expect(remainingText(t, 0, 50)).toBeNull();
    expect(remainingText(t, 30 * 1024, 1024)).toBe("less than a minute left");
    expect(remainingText(t, 12 * 60 * 1024, 1024)).toBe("about 12 min left");
    expect(remainingText(t, 125 * 60 * 1024, 1024)).toBe("about 2 h 5 min left");
  });

  it("unpacks again after the check when the package's installer is unpacked", () => {
    const installing = job("i", "installing");
    const at = (phase: "unpacking" | "installing", receivedBytes: number, totalBytes: number) => (
      { jobId: "i", workCode: "RJ00000101", phase, receivedBytes, totalBytes }
    );
    const steps = [
      at("unpacking", 1200, 1200),
      at("installing", 1200, 1200),
      at("unpacking", 150, 1500),
      at("installing", 1500, 1500),
    ];
    expect(steps.map((progress) => jobStatusText(t, "en-US", installing, progress)))
      .toEqual(["Unpacking 100%", "Installing…", "Unpacking 10%", "Installing…"]);
    expect(steps.map((progress) => jobProgressFraction(installing, progress))).toEqual([1, 1, 0.1, 1]);
  });

  it("phrases every problem in every state", () => {
    expect(jobStatusText(t, "en-US", job("f", "failed", { problem: "busy" }), null))
      .toBe("Stopped: This account is already downloading on another device.");
    for (const problem of [
      "sign_in_required", "credentials", "too_many_attempts", "unreachable", "not_in_archive", "forbidden",
      "allowance", "busy", "disk_space", "corrupt", "install_folder", "install", "unavailable",
    ] as const) {
      expect(problemText(t, problem)).not.toContain("delivery.problem");
    }
    for (const status of ["queued", "installing", "installed", "needs_review"] as const) {
      expect(jobStatusText(t, "en-US", job("s", status), null)).not.toContain("delivery.status");
    }
  });
});

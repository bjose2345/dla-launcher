import { QueryClient } from "@tanstack/react-query";
import { describe, expect, it } from "vitest";

import { TransferHistory, transferHistory, transferStats } from "./transferHistory";
import type { DeliveryProgress } from "./types";

const T0 = 1_000_000;

function sample(receivedBytes: number, jobId = "job", phase: DeliveryProgress["phase"] = "receiving"): DeliveryProgress {
  return { jobId, workCode: "RJ01000001", phase, receivedBytes, totalBytes: 10_000_000 };
}

/** One sample every quarter second at `rate` bytes per second, as the launcher sends them. */
function feed(history: TransferHistory, from: number, seconds: number, rate: number, startBytes = 0): number {
  let bytes = startBytes;
  for (let at = from; at <= from + seconds * 1000; at += 250) {
    bytes = startBytes + Math.round(((at - from) / 1000) * rate);
    history.record(sample(bytes), at);
  }
  return bytes;
}

describe("transfer history", () => {
  it("measures the speed now, over fifteen seconds, and the fastest point", () => {
    const history = new TransferHistory();
    feed(history, T0, 5, 1000);
    const end = T0 + 5000;
    feed(history, end + 250, 5, 3000, 5000);

    const stats = transferStats(history.track("job", "receiving"), T0 + 10_250);

    expect(stats.now).toBeCloseTo(3000, -1);
    expect(stats.fastest).toBeCloseTo(3000, -1);
    expect(stats.average).toBeGreaterThan(1000);
    expect(stats.average).toBeLessThan(3000);
    expect(stats.points.length).toBeGreaterThanOrEqual(9);
  });

  it("drops a sample that adds nothing, so one event fed by several readers counts once", () => {
    const history = new TransferHistory();
    history.record(sample(100), T0);
    const first = history.track("job", "receiving");
    history.record(sample(100), T0 + 10);

    expect(history.track("job", "receiving")).toBe(first);
  });

  it("shows a stall as nothing arriving, and a pause as a gap without points", () => {
    const history = new TransferHistory();
    const bytes = feed(history, T0, 4, 2000);
    const track = history.track("job", "receiving");

    expect(transferStats(track, T0 + 4_200).now).toBeGreaterThan(0);
    expect(transferStats(track, T0 + 8_000).now).toBe(0);

    feed(history, T0 + 60_000, 4, 2000, bytes);
    const points = history.track("job", "receiving")!.points;
    const gaps = points.slice(1).filter((point, index) => point.at - points[index]!.at > 2_500);
    expect(gaps).toHaveLength(1);
  });

  it("knows nothing until a second has been measured", () => {
    const history = new TransferHistory();
    history.record(sample(100), T0);

    const stats = transferStats(history.track("job", "receiving"), T0 + 200);
    expect(stats.now).toBeNull();
    expect(stats.average).toBe(0);
    expect(stats.points).toEqual([]);
    expect(transferStats(undefined, T0).now).toBeNull();
  });

  it("keeps phases apart and starts over when fewer bytes arrive", () => {
    const history = new TransferHistory();
    feed(history, T0, 3, 1000);
    history.record(sample(10, "job", "unpacking"), T0 + 3_100);
    expect(history.track("job", "unpacking")!.samples).toHaveLength(1);

    history.record(sample(5), T0 + 3_250);
    const track = history.track("job", "receiving")!;
    expect(track.samples).toEqual([{ at: T0 + 3_250, bytes: 5 }]);
    expect(track.points.length).toBeGreaterThan(0);
  });

  it("keeps a long download in a bounded graph by merging old points", () => {
    const history = new TransferHistory();
    feed(history, T0, 600, 1000);
    const track = history.track("job", "receiving")!;

    expect(track.points.length).toBeLessThanOrEqual(240);
    expect(track.step).toBeGreaterThan(1000);
    expect(track.points[0]!.at - T0).toBeLessThan(10_000);
  });

  it("forgets the oldest jobs past eight", () => {
    const history = new TransferHistory();
    for (let job = 0; job < 9; job += 1) history.record(sample(1, `job-${job}`), T0 + job);

    expect(history.track("job-0", "receiving")).toBeUndefined();
    expect(history.track("job-8", "receiving")).toBeDefined();
  });

  it("is one per app", () => {
    const client = new QueryClient();

    expect(transferHistory(client)).toBe(transferHistory(client));
    expect(transferHistory(new QueryClient())).not.toBe(transferHistory(client));
  });
});

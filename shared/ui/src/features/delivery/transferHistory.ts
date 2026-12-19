import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { useEffect, useState, useSyncExternalStore } from "react";

import type { DeliveryPhase, DeliveryProgress } from "./types";

/** Bytes per second measured up to `at`. */
export interface RatePoint {
  at: number;
  rate: number;
}

interface Sample {
  at: number;
  bytes: number;
}

/** What was measured of one job in one phase while the launcher runs. */
export interface TransferTrack {
  samples: readonly Sample[];
  points: readonly RatePoint[];
  /** Milliseconds between points; it doubles each time old points are merged. */
  step: number;
  fastest: number;
}

export interface TransferStats {
  /** Over the last few seconds; 0 while nothing arrives; null while too little is measured. */
  now: number | null;
  /** Over the last fifteen seconds, for the time left; 0 while unknown. */
  average: number;
  fastest: number;
  points: readonly RatePoint[];
  step: number;
}

const KEPT_MS = 15_000;
const NOW_MS = 3_000;
const POINT_MS = 1_000;
const MAX_POINTS = 240;
const MAX_TRACKS = 8;

function trackKey(jobId: string, phase: DeliveryPhase): string {
  return `${jobId}:${phase}`;
}

/**
 * Real progress samples per job and phase, kept for as long as the launcher
 * runs so a page that opens later still has them. Every place that reads
 * the downloads view feeds the same events; a sample that adds nothing is
 * dropped, so feeding one event twice changes nothing.
 */
export class TransferHistory {
  private tracks = new Map<string, TransferTrack>();
  private listeners = new Set<() => void>();

  record(progress: DeliveryProgress, at = Date.now()): void {
    const key = trackKey(progress.jobId, progress.phase);
    const track = this.tracks.get(key);
    const last = track?.samples.at(-1);
    if (last && (progress.receivedBytes === last.bytes || at < last.at)) return;
    // Fewer bytes than before means the phase started over.
    const kept = last && progress.receivedBytes > last.bytes
      ? (track?.samples ?? []).filter((sample) => at - sample.at <= KEPT_MS)
      : [];
    const samples = [...kept, { at, bytes: progress.receivedBytes }];
    let points = track?.points ?? [];
    let step = track?.step ?? POINT_MS;
    let fastest = track?.fastest ?? 0;
    const previous = points.at(-1);
    if (!previous || at - previous.at >= step) {
      const window = Math.max(NOW_MS, step);
      const base = samples.find((sample) => at - sample.at <= window);
      if (base && at - base.at >= POINT_MS * 0.9) {
        const rate = (progress.receivedBytes - base.bytes) / ((at - base.at) / 1000);
        fastest = Math.max(fastest, rate);
        points = [...points, { at, rate }];
        if (points.length > MAX_POINTS) {
          points = merged(points);
          step *= 2;
        }
      }
    }
    this.tracks.delete(key);
    this.tracks.set(key, { samples, points, step, fastest });
    while (this.tracks.size > MAX_TRACKS) {
      this.tracks.delete(this.tracks.keys().next().value!);
    }
    for (const listener of this.listeners) listener();
  }

  track(jobId: string, phase: DeliveryPhase): TransferTrack | undefined {
    return this.tracks.get(trackKey(jobId, phase));
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
}

function merged(points: readonly RatePoint[]): RatePoint[] {
  const next: RatePoint[] = [];
  for (let index = 0; index < points.length; index += 2) {
    const first = points[index]!;
    const second = points[index + 1];
    next.push(second ? { at: second.at, rate: (first.rate + second.rate) / 2 } : first);
  }
  return next;
}

export function transferStats(track: TransferTrack | undefined, at: number): TransferStats {
  const samples = track?.samples ?? [];
  const last = samples.at(-1);
  const recent = samples.filter((sample) => at - sample.at <= NOW_MS);
  const first = recent[0];
  let now: number | null = null;
  if (last && at - last.at > NOW_MS) now = 0;
  else if (first && last && at - first.at >= POINT_MS) now = (last.bytes - first.bytes) / ((at - first.at) / 1000);
  const oldest = samples.find((sample) => at - sample.at <= KEPT_MS);
  const average = oldest && last && at - oldest.at >= 2_000
    ? Math.max(last.bytes - oldest.bytes, 0) / ((at - oldest.at) / 1000)
    : 0;
  return {
    now,
    average,
    fastest: track?.fastest ?? 0,
    points: track?.points ?? [],
    step: track?.step ?? POINT_MS,
  };
}

const histories = new WeakMap<QueryClient, TransferHistory>();

/** The one history of the app that owns `queryClient`. */
export function transferHistory(queryClient: QueryClient): TransferHistory {
  let history = histories.get(queryClient);
  if (!history) {
    history = new TransferHistory();
    histories.set(queryClient, history);
  }
  return history;
}

/**
 * What was measured of a job's phase, read again every second while it runs
 * so a stall shows as a stall even though no event arrives.
 */
export function useTransferStats(jobId: string | null, phase: DeliveryPhase | null): TransferStats | null {
  const history = transferHistory(useQueryClient());
  const track = useSyncExternalStore(
    history.subscribe,
    () => (jobId && phase ? history.track(jobId, phase) : undefined),
  );
  const [clock, setClock] = useState(() => Date.now());
  const active = jobId !== null && phase !== null;
  useEffect(() => {
    if (!active) return undefined;
    const timer = window.setInterval(() => setClock(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [active]);
  if (!active) return null;
  return transferStats(track, Math.max(clock, track?.samples.at(-1)?.at ?? 0));
}

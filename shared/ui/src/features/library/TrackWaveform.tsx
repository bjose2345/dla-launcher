import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState, type PointerEvent } from "react";

import { useResizeObserver } from "../../app/useResizeObserver";
import { usePresentation } from "../../preferences/PresentationProvider";
import { formatPlaybackTime } from "./audioPlayer";
import { TrackPicture } from "./AudioVisualCanvas";
import type { VisualColor, VisualStyle } from "./audioVisual";
import { useMediaPlayback } from "./MediaPlaybackProvider";
import type { LibraryGateway, MediaResume, MediaSessionItem } from "./types";

const BAR_PITCH_PX = 7;
const MIN_BUCKETS = 32;
const MAX_BUCKETS = 256;
const SOURCE_BUCKETS = 256;

export function waveformBucketCount(width: number): number {
  if (!Number.isFinite(width) || width <= 0) return MIN_BUCKETS;
  return Math.max(MIN_BUCKETS, Math.min(MAX_BUCKETS, Math.round(width / BAR_PITCH_PX)));
}

export function seekPositionFromPointer(
  clientX: number,
  left: number,
  width: number,
  durationSeconds: number,
): number {
  if (!Number.isFinite(width) || width <= 0 || !Number.isFinite(durationSeconds)) return 0;
  const fraction = Math.max(0, Math.min(1, (clientX - left) / width));
  return fraction * Math.max(0, durationSeconds);
}

export function resampleWaveformPeaks(peaks: number[], targetCount: number): number[] {
  if (targetCount <= 0) return [];
  if (peaks.length === 0) return Array.from({ length: targetCount }, () => 0);
  return Array.from({ length: targetCount }, (_, bucket) => {
    const start = Math.floor((bucket / targetCount) * peaks.length);
    const end = Math.max(start + 1, Math.ceil(((bucket + 1) / targetCount) * peaks.length));
    return Math.max(...peaks.slice(start, end));
  });
}

type WaveformGateway = Pick<LibraryGateway, "readAudioWaveform">;

type WaveformTrack = Pick<MediaSessionItem, "ordinal" | "installationId" | "relativePath">;

/**
 * A session's track's waveform as the player page reads and keeps it; the
 * mini player reads the same. Kept by the file, which other sessions may
 * play under another number.
 */
export function trackWaveformQuery(gateway: WaveformGateway, sessionId: string, track: WaveformTrack) {
  return {
    queryKey: ["library", "waveform", track.installationId, track.relativePath, SOURCE_BUCKETS],
    queryFn: () => gateway.readAudioWaveform(sessionId, track.ordinal, SOURCE_BUCKETS),
    staleTime: Infinity,
    gcTime: 30 * 60_000,
  };
}

/**
 * Reads the waveforms of the tracks to come, one at a time and in the order
 * given, so each is there when its track starts: a first reading decodes the
 * whole file, seconds for a long track.
 */
export function useWarmWaveforms(gateway: WaveformGateway, sessionId: string, tracks: WaveformTrack[]) {
  const queryClient = useQueryClient();
  const tracksRef = useRef(tracks);
  tracksRef.current = tracks;
  // Each saved position brings new items; the same tracks in the same order are not read anew.
  const order = JSON.stringify(tracks.map((track) => [track.ordinal, track.installationId, track.relativePath]));
  useEffect(() => {
    let stopped = false;
    void (async () => {
      for (const track of tracksRef.current) {
        if (stopped) return;
        await queryClient.prefetchQuery(trackWaveformQuery(gateway, sessionId, track));
      }
    })();
    return () => { stopped = true; };
  }, [gateway, order, queryClient, sessionId]);
}

export function TrackWaveform({
  gateway,
  sessionId,
  track,
  resume,
  visualStyle,
  visualColor,
  coverColor,
  onStart,
}: {
  gateway: WaveformGateway;
  sessionId: string;
  track: WaveformTrack;
  resume: MediaResume | null;
  visualStyle: VisualStyle;
  visualColor: VisualColor;
  coverColor: string | null;
  onStart: (ordinal: number, positionSeconds: number) => Promise<void>;
}) {
  const { t } = usePresentation();
  const playback = useMediaPlayback();
  const rootRef = useRef<HTMLDivElement>(null);
  const [bucketCount, setBucketCount] = useState(MIN_BUCKETS);
  const [dragPosition, setDragPosition] = useState<number | null>(null);
  const current = playback.session?.id === sessionId
    && playback.item?.ordinal === track.ordinal;
  const waveform = useQuery(trackWaveformQuery(gateway, sessionId, track));
  const duration = current
    ? playback.durationSeconds ?? (waveform.data?.durationMs ?? 0) / 1_000
    : (waveform.data?.durationMs ?? resume?.durationMs ?? 0) / 1_000;
  const position = dragPosition ?? (current
    ? playback.positionSeconds
    : resume?.positionMs ? resume.positionMs / 1_000 : 0);
  const progress = duration > 0 ? Math.max(0, Math.min(1, position / duration)) : 0;
  const measured = waveform.data?.peaks;
  const peaks = useMemo(() => measured ? resampleWaveformPeaks(measured, bucketCount) : null, [bucketCount, measured]);

  useResizeObserver(rootRef, (root, entry) => {
    setBucketCount(waveformBucketCount(entry?.contentRect.width ?? root.clientWidth));
  });

  const pointerPosition = (event: PointerEvent<HTMLDivElement>) => {
    const bounds = event.currentTarget.getBoundingClientRect();
    return seekPositionFromPointer(event.clientX, bounds.left, bounds.width, duration);
  };
  const commit = (next: number) => {
    setDragPosition(null);
    if (current) playback.seek(next);
    else void onStart(track.ordinal, next);
  };

  return (
    <div
      className={`track-waveform${waveform.isPending ? " is-loading" : ""}`}
      ref={rootRef}
      role="slider"
      tabIndex={duration > 0 ? 0 : -1}
      aria-label={t("media.seek")}
      aria-valuemin={0}
      aria-valuemax={Math.round(duration)}
      aria-valuenow={Math.round(position)}
      aria-valuetext={formatPlaybackTime(position)}
      onPointerDown={(event) => {
        if (duration <= 0) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        const next = pointerPosition(event);
        setDragPosition(next);
      }}
      onPointerMove={(event) => {
        if (event.currentTarget.hasPointerCapture(event.pointerId)) {
          const next = pointerPosition(event);
          setDragPosition(next);
        }
      }}
      onPointerUp={(event) => {
        if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
        event.currentTarget.releasePointerCapture(event.pointerId);
        commit(pointerPosition(event));
      }}
      onPointerCancel={() => setDragPosition(null)}
      onKeyDown={(event) => {
        if (duration <= 0) return;
        const step = event.shiftKey ? 30 : 5;
        if (event.key === "ArrowLeft" || event.key === "ArrowDown") {
          event.preventDefault();
          commit(Math.max(0, position - step));
        } else if (event.key === "ArrowRight" || event.key === "ArrowUp") {
          event.preventDefault();
          commit(Math.min(duration, position + step));
        } else if (event.key === "Home") {
          event.preventDefault();
          commit(0);
        } else if (event.key === "End") {
          event.preventDefault();
          commit(duration);
        }
      }}
    >
      <span className="track-waveform-picture" aria-hidden="true">
        <TrackPicture
          levels={peaks}
          count={bucketCount}
          progress={progress}
          style={visualStyle}
          color={visualColor}
          cover={coverColor}
        />
      </span>
      {current ? null : (
        <span className="track-waveform-times" aria-hidden="true">
          <span>{formatPlaybackTime(position)}</span>
          <span>{formatPlaybackTime(duration > 0 ? duration : null)}</span>
        </span>
      )}
    </div>
  );
}

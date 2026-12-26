import type { AudioSource } from "./types";

/**
 * The largest track offered where a whole track is loaded into memory before
 * it plays (blob delivery): more than an hour of MP3 at 320 kbps, and about
 * 17 minutes of WAV.
 */
export const LARGEST_LOADED_TRACK_BYTES = 200 * 1024 * 1024;

export function isTooLargeToPlay(bytes: number | null, limited: boolean): boolean {
  return limited && (bytes === null || bytes > LARGEST_LOADED_TRACK_BYTES);
}

export function sameAudioSource(left: AudioSource, right: AudioSource): boolean {
  if (left.kind === "version" && right.kind === "version") {
    return left.of.folder === right.of.folder
      && left.of.format === right.of.format
      && left.of.plain === right.of.plain
      && left.of.quality === right.of.quality
      && left.of.trial === right.of.trial;
  }
  if (left.kind === "folder" && right.kind === "folder") return left.of === right.of;
  if (left.kind === "picked" && right.kind === "picked") {
    return left.of.length === right.of.length && left.of.every((path, at) => path === right.of[at]);
  }
  return left.kind === right.kind;
}

/** Paths from another window, or null for anything else. */
export function readAudioPaths(value: unknown): string[] | null {
  return Array.isArray(value) && value.every((path) => typeof path === "string" && path !== "")
    ? value as string[]
    : null;
}

/** A source from another window, or null for anything else. */
export function readAudioSource(value: unknown): AudioSource | null {
  if (typeof value !== "object" || value === null) return null;
  const { kind, of } = value as { kind?: unknown; of?: unknown };
  switch (kind) {
    case "automatic":
    case "topFolder":
    case "list":
      return { kind };
    case "folder":
      return typeof of === "string" ? { kind, of } : null;
    case "picked": {
      const paths = readAudioPaths(of);
      return paths && { kind, of: paths };
    }
    case "version": {
      if (typeof of !== "object" || of === null) return null;
      const { folder, format, plain, quality, trial } = of as Record<string, unknown>;
      return (folder === null || typeof folder === "string")
        && typeof format === "string" && typeof plain === "boolean"
        && typeof quality === "string" && typeof trial === "boolean"
        ? { kind, of: { folder, format, plain, quality, trial } }
        : null;
    }
    default:
      return null;
  }
}

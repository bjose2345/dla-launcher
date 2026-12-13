import { useSyncExternalStore } from "react";

import { readStoredText, writeStoredJson } from "../../preferences/browserStorage";
import type { ScanFinding, ScanSessionView } from "./types";

const STORAGE_KEY = "dla-launcher:scanner:v1";
const AUTOMATIC_KEPT = 8;
const FOLDERS_KEPT = 4;

/**
 * What the Scanner keeps on this device between visits and restarts. Losing
 * it loses only the New marks and the list kept on screen during a look, so it
 * stays with the screen's own state and out of the library database.
 */
export interface ScannerMemory {
  /** Scans the launcher started by itself, newest last. */
  automatic: string[];
  /** The newest complete scan, whose list stays on screen while a look runs. */
  listed: ScanSessionView | null;
  /** By scanned folder, the findings the user has had on screen. */
  seen: Record<string, string[]>;
}

const emptyMemory: ScannerMemory = { automatic: [], listed: null, seen: {} };
let cached: { text: string | null; memory: ScannerMemory } | null = null;
const listeners = new Set<() => void>();

export function readScannerMemory(): ScannerMemory {
  const text = readStoredText(STORAGE_KEY);
  if (!cached || cached.text !== text) cached = { text, memory: parseMemory(text) };
  return cached.memory;
}

export function useScannerMemory(): ScannerMemory {
  return useSyncExternalStore(subscribe, readScannerMemory, () => emptyMemory);
}

export function markAutomaticScan(sessionId: string): void {
  update((memory) => ({
    ...memory,
    automatic: [...memory.automatic.filter((id) => id !== sessionId), sessionId].slice(-AUTOMATIC_KEPT),
  }));
}

export function rememberListed(view: ScanSessionView): void {
  if (view.session.status !== "completed" || view.session.options.purpose === "install") return;
  if (readScannerMemory().listed?.session.id === view.session.id) return;
  update((memory) => ({ ...memory, listed: view }));
}

/** Drops the kept list when it can no longer be read, as after its session was pruned. */
export function forgetListed(sessionId: string): void {
  if (readScannerMemory().listed?.session.id !== sessionId) return;
  update((memory) => ({ ...memory, listed: null }));
}

export function rememberSeen(rootId: string, keys: string[]): void {
  const before = readScannerMemory().seen[rootId];
  if (before && before.length === keys.length && before.every((key, index) => key === keys[index])) return;
  update((memory) => {
    const others = Object.entries(memory.seen).filter(([id]) => id !== rootId).slice(-(FOLDERS_KEPT - 1));
    return { ...memory, seen: Object.fromEntries([...others, [rootId, keys]]) };
  });
}

/**
 * Findings of a folder that the user has not had on screen, is not keeping in
 * the Library and did not ignore. Before anything of that folder was seen,
 * none: the first list marks nothing as new.
 */
export function unseenFindings(findings: ScanFinding[], seen: readonly string[] | undefined): ScanFinding[] {
  if (!seen) return [];
  const known = new Set(seen);
  return findings.filter((finding) => !known.has(finding.key) && !finding.inLibrary && !finding.ignored);
}

function update(change: (memory: ScannerMemory) => ScannerMemory): void {
  const next = change(readScannerMemory());
  writeStoredJson(STORAGE_KEY, next);
  cached = { text: readStoredText(STORAGE_KEY), memory: next };
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function parseMemory(text: string | null): ScannerMemory {
  if (text === null) return emptyMemory;
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return emptyMemory;
  }
  if (!isRecord(value)) return emptyMemory;
  return {
    automatic: Array.isArray(value.automatic)
      ? value.automatic.filter((id): id is string => typeof id === "string").slice(-AUTOMATIC_KEPT)
      : [],
    listed: isSessionView(value.listed) ? value.listed : null,
    seen: isRecord(value.seen)
      ? Object.fromEntries(Object.entries(value.seen).filter((entry): entry is [string, string[]] => (
        Array.isArray(entry[1]) && entry[1].every((key) => typeof key === "string")
      )))
      : {},
  };
}

function isSessionView(value: unknown): value is ScanSessionView {
  return isRecord(value)
    && isRecord(value.root) && typeof value.root.id === "string" && typeof value.root.displayPath === "string"
    && isRecord(value.session) && typeof value.session.id === "string"
    && typeof value.session.status === "string" && isRecord(value.session.counters);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

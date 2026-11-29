import { basename } from "../../basename";
import type { ScanFinding, ScanMatchConfidence } from "./types";

export type FindingSection = "update" | "ready" | "choose" | "unknown" | "blocked" | "library" | "ignored";

export const findingSections: FindingSection[] = [
  "update",
  "ready",
  "choose",
  "unknown",
  "blocked",
  "library",
  "ignored",
];

/**
 * Where a finding is listed. A finding the user just acted on stays where it
 * was, so its row can confirm the result and offer Undo. `updating` is set
 * for an archive that is updating, or has updated, the work in the Library.
 */
export function findingSection(finding: ScanFinding, stays: boolean, updating = false): FindingSection {
  if (updating) return "update";
  if (finding.ignored && !stays) return "ignored";
  if (finding.inLibrary?.update && !stays) return "update";
  if (finding.inLibrary && !stays) return "library";
  switch (finding.state) {
    case "ready": return "ready";
    case "choose": return "choose";
    case "unknown": return "unknown";
    case "mixed":
    case "incomplete": return "blocked";
  }
}

export function groupFindings(
  findings: ScanFinding[],
  staying: ReadonlySet<string>,
  updating: ReadonlySet<string> = new Set(),
): Record<FindingSection, ScanFinding[]> {
  const groups = Object.fromEntries(
    findingSections.map((section) => [section, [] as ScanFinding[]]),
  ) as Record<FindingSection, ScanFinding[]>;
  for (const finding of findings) {
    groups[findingSection(finding, staying.has(finding.key), updating.has(finding.key))].push(finding);
  }
  return groups;
}

/** Every catalog work a list of findings names, for one titles request. */
export function findingWorkCodes(findings: ScanFinding[]): string[] {
  const codes = new Set<string>();
  for (const finding of findings) {
    if (finding.workCode) codes.add(finding.workCode);
    if (finding.inLibrary?.workCode) codes.add(finding.inLibrary.workCode);
    for (const candidate of finding.candidates) codes.add(candidate.workCode);
  }
  return [...codes].sort();
}

/**
 * How the release an archive holds stands to the version in the Library,
 * when the launcher knows both.
 */
export function findingRelease(finding: ScanFinding): "newer" | "older" | "same" | null {
  const found = finding.release?.day;
  const installed = finding.inLibrary?.installed?.day;
  if (!found || !installed) return null;
  return found > installed ? "newer" : found < installed ? "older" : "same";
}

export function findingConfidence(finding: ScanFinding): ScanMatchConfidence | null {
  return finding.candidates.find((candidate) => candidate.workCode === finding.workCode)?.confidence
    ?? null;
}

/** The finding's own name: its folder or file name, or the scanned folder's. */
export function findingName(finding: ScanFinding, rootPath: string): string {
  const path = finding.relativePath || rootPath;
  return basename(path);
}

const workCodePattern = /^[A-Z]{2}\d{5,10}$/i;

export function looksLikeWorkCode(text: string): boolean {
  return workCodePattern.test(text.trim());
}

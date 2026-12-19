import { basename } from "../../basename";
import { formatByteSize } from "../../formatByteSize";
import type { MessageKey } from "../../i18n/catalogs";
import { pluralText } from "../../i18n/pluralText";
import type { ScanFinding, ScanFindingRefusal, ScanMatchConfidence } from "./types";

type Translate = (key: MessageKey, values?: Record<string, string | number>) => string;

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

/** What a finding is and how big, such as "Archive · 31.1 MiB". */
export function findingSizeText(
  t: Translate,
  locale: string,
  finding: Pick<ScanFinding, "kind" | "sizeBytes" | "fileCount" | "volumeCount">,
): string {
  const size = formatByteSize(finding.sizeBytes, locale);
  if (finding.kind === "archive") {
    return finding.volumeCount > 1
      ? t("scanner.kind.archiveParts", { count: finding.volumeCount.toLocaleString(locale), size })
      : t("scanner.kind.archive", { size });
  }
  if (finding.kind === "file") return t("scanner.kind.file", { size });
  return pluralText(t, locale, finding.fileCount, "scanner.kind.folderOne", "scanner.kind.folder", { size });
}

export function refusalKey(refusal: ScanFindingRefusal): MessageKey {
  switch (refusal) {
    case "choose_work": return "scanner.refused.chooseWork";
    case "not_found": return "scanner.refused.notFound";
    case "mixed": return "scanner.mixedHelp";
    case "incomplete": return "scanner.incompleteHelp";
    case "failed": return "scanner.refused.failed";
    case "needs_base": return "scanner.refused.needsBase";
  }
}

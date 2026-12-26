import { basename } from "../../basename";
import type { MessageKey } from "../../i18n/catalogs";
import { readStoredText, writeStoredText } from "../../preferences/browserStorage";
import type { CatalogWork } from "../catalog";
import { localizedName, workTitle } from "../catalog/localizedNames";
import { effectiveIdentity, installationTitle } from "./libraryPresentation";
import type {
  Installation,
  LaunchActionKind,
  LibraryLaunchTotals,
  LibraryShelves,
  MediaResume,
  OwnWorkDetails,
} from "./types";

export type LibraryContentKind = "audio" | "images" | "video" | "documents" | "apps" | "other";

export function libraryContentKindLabel(
  kind: LibraryContentKind,
  t: (key: MessageKey) => string,
): string {
  switch (kind) {
    case "audio": return t("library.home.filterAudio");
    case "images": return t("library.home.filterImages");
    case "video": return t("library.home.filterVideo");
    case "documents": return t("library.home.filterDocuments");
    case "apps": return t("library.home.filterApps");
    default: return t("domain.media.unknown");
  }
}

export const libraryLenses = ["all", "audio", "apps", "images", "video", "documents", "other"] as const;

export type LibraryLens = (typeof libraryLenses)[number];

export const libraryViews = ["shelves", "grid", "list"] as const;

export type LibraryView = (typeof libraryViews)[number];

const VIEW_STORAGE_KEY = "dla-launcher:library-view:v1";

/** The view kept from last time; one this version does not have reads as the shelves. */
export function readLibraryView(): LibraryView {
  const stored = readStoredText(VIEW_STORAGE_KEY);
  return libraryViews.find((view) => view === stored) ?? "shelves";
}

export function writeLibraryView(view: LibraryView): void {
  writeStoredText(VIEW_STORAGE_KEY, view);
}

/** How many entries each tab has; "all" is the sum of the others. */
export function libraryLensCounts(kinds: LibraryContentKind[]): Map<LibraryLens, number> {
  const counts = new Map<LibraryLens, number>([["all", kinds.length]]);
  for (const kind of kinds) counts.set(kind, (counts.get(kind) ?? 0) + 1);
  return counts;
}

export function matchesLibraryLens(lens: LibraryLens, kind: LibraryContentKind): boolean {
  return lens === "all" || lens === kind;
}

export function launchTotalsByInstallation(
  totals: LibraryLaunchTotals[],
): Map<string, LibraryLaunchTotals> {
  return new Map(totals.map((entry) => [entry.installationId, entry]));
}

/** Whether a work was last started today or yesterday by the calendar here; null for an earlier day. */
export function lastPlayedDay(lastStartedAt: string, now: Date): "today" | "yesterday" | null {
  const day = (date: Date) => Date.UTC(date.getFullYear(), date.getMonth(), date.getDate());
  const days = Math.round((day(now) - day(new Date(lastStartedAt))) / 86_400_000);
  if (days <= 0) return "today";
  return days === 1 ? "yesterday" : null;
}

/** When each work was last started, played or read, as far as the shelves say. */
export function lastOpenedByInstallation(
  shelves: Pick<LibraryShelves, "recent" | "continueItems" | "unfinished" | "launchTotals" | "lastOpened">,
): Map<string, string> {
  const last = new Map<string, string>();
  const see = (installationId: string, openedAt: string) => {
    const time = Date.parse(openedAt);
    const before = last.get(installationId);
    if (Number.isFinite(time) && (before === undefined || time > Date.parse(before))) last.set(installationId, openedAt);
  };
  for (const item of shelves.lastOpened ?? []) see(item.installationId, item.openedAt);
  for (const item of shelves.recent) see(item.installationId, item.occurredAt);
  for (const item of [...shelves.continueItems, ...shelves.unfinished]) see(item.installationId, item.updatedAt);
  for (const item of shelves.launchTotals) see(item.installationId, item.lastStartedAt);
  return last;
}

/** A day as a few letters: "Today", "Yesterday", else its date. */
export function dayLabel(
  at: string,
  locale: string,
  t: (key: MessageKey, values?: Record<string, string | number>) => string,
): string {
  const day = lastPlayedDay(at, new Date());
  if (day) return t(day === "today" ? "detail.playedToday" : "detail.playedYesterday");
  return shortDate(at, locale);
}

export function shortDate(at: string, locale: string): string {
  return new Date(at).toLocaleDateString(locale, { day: "numeric", month: "short", year: "numeric" });
}

export function resumePercent(resume: Pick<MediaResume, "positionMs" | "durationMs"> | null): number | null {
  if (!resume || resume.durationMs === null || resume.durationMs <= 0) return null;
  return Math.round(Math.max(0, Math.min(100, (resume.positionMs / resume.durationMs) * 100)));
}

export function playTimeParts(totalDurationMs: number): { hours: number; minutes: number } {
  const totalMinutes = Math.max(0, Math.floor(totalDurationMs / 60_000));
  return { hours: Math.floor(totalMinutes / 60), minutes: totalMinutes % 60 };
}

const actionKinds: Partial<Record<LaunchActionKind, LibraryContentKind>> = {
  launch_executable: "apps",
  play_audio: "audio",
  read_images: "images",
  open_document: "documents",
  play_video: "video",
  open_android_package: "apps",
};

const catalogKinds: Record<string, LibraryContentKind> = {
  ACN: "apps", ADV: "apps", DNV: "apps", ETC: "apps", PZL: "apps", QIZ: "apps", RPG: "apps", SLN: "apps",
  STG: "apps", TBL: "apps", TOL: "apps", TYP: "apps",
  AMT: "audio", MUS: "audio", SOU: "audio",
  ICG: "images", IMT: "images", MDC: "images", MNG: "images",
  MOV: "video",
  NRE: "documents",
};

/** What the catalog's work type says a work is, or null where it does not say. */
export function catalogContentKind(work: CatalogWork | undefined): LibraryContentKind | null {
  for (const { code } of work?.categories ?? []) {
    const kind = catalogKinds[code.toUpperCase()];
    if (kind) return kind;
  }
  return null;
}

export function libraryContentKind(
  installation: Installation,
  action: LaunchActionKind | null,
): LibraryContentKind {
  if (action && actionKinds[action]) return actionKinds[action];

  const packageKind = installation.detection.packageInspection?.classification.contentKind;
  if (packageKind === "audio_collection") return "audio";
  if (packageKind === "image_collection") return "images";
  if (packageKind === "video_collection") return "video";
  if (
    packageKind === "windows_game"
    || packageKind === "windows_application"
    || packageKind === "android_application"
  ) return "apps";

  const counts = new Map<LibraryContentKind, number>();
  for (const item of installation.detection.contentItems) {
    const kind = item.mediaType === "audio"
      ? "audio"
      : item.mediaType === "image"
        ? "images"
        : item.mediaType === "video"
          ? "video"
          : item.mediaType === "pdf"
            ? "documents"
            : item.mediaType === "executable" || item.mediaType === "android_package"
              ? "apps"
              : null;
    if (kind) counts.set(kind, (counts.get(kind) ?? 0) + 1);
  }

  const priority: LibraryContentKind[] = ["audio", "images", "video", "documents", "apps"];
  return priority.reduce<LibraryContentKind>((selected, candidate) => (
    (counts.get(candidate) ?? 0) > (counts.get(selected) ?? 0) ? candidate : selected
  ), "other");
}

export function featuredInstallationId(
  shelves: LibraryShelves,
  eligibleInstallationIds?: ReadonlySet<string>,
): string | null {
  const eligible = (installationId: string) => (
    eligibleInstallationIds === undefined || eligibleInstallationIds.has(installationId)
  );
  const newestActivity = [
    ...shelves.continueItems.map((item) => ({
      installationId: item.installationId,
      occurredAt: item.updatedAt,
      recentLaunch: false,
    })),
    ...shelves.recent.map((item) => ({
      installationId: item.installationId,
      occurredAt: item.occurredAt,
      recentLaunch: true,
    })),
  ].filter((item) => eligible(item.installationId)).reduce<{
    installationId: string;
    occurredAt: string;
    recentLaunch: boolean;
  } | null>((selected, candidate) => {
    if (!selected) return candidate;
    const selectedTime = Date.parse(selected.occurredAt);
    const candidateTime = Date.parse(candidate.occurredAt);
    if (!Number.isFinite(selectedTime)) return candidate;
    if (!Number.isFinite(candidateTime)) return selected;
    if (candidateTime !== selectedTime) return candidateTime > selectedTime ? candidate : selected;
    return candidate.recentLaunch && !selected.recentLaunch ? candidate : selected;
  }, null);

  return newestActivity?.installationId
    ?? shelves.neverLaunched.find(eligible)
    ?? shelves.installations.find((item) => eligible(item.id))?.id
    ?? null;
}

export function resumeForInstallation(
  shelves: LibraryShelves,
  installationId: string,
): MediaResume | null {
  return shelves.continueItems.find((resume) => resume.installationId === installationId)
    ?? shelves.unfinished.find((resume) => resume.installationId === installationId)
    ?? null;
}

export function libraryDisplayTitle(
  installation: Installation,
  work: CatalogWork | undefined,
  preferEnglish: boolean,
): string {
  if (!work || installation.overrides.customTitle?.trim()) return installationTitle(installation);
  return workTitle(work, preferEnglish);
}

export type FeatureTitleSize = "shortest" | "short" | "medium" | "long" | "longest";

/**
 * How large the featured work's title is set: the longer the title, the
 * smaller, so that it shows whole. A full-width character (kana, kanji,
 * full-width punctuation) takes the room of two Latin letters.
 */
export function featureTitleSize(title: string): FeatureTitleSize {
  let room = 0;
  for (const character of title) room += (character.codePointAt(0) ?? 0) > 0x2e7f ? 2 : 1;
  if (room <= 14) return "shortest";
  if (room <= 28) return "short";
  if (room <= 56) return "medium";
  if (room <= 110) return "long";
  return "longest";
}

/** The circle the catalog, or else the user, gives the work; nothing when neither does. */
export function libraryDisplayCreator(
  work: CatalogWork | undefined,
  preferEnglish: boolean,
  own?: OwnWorkDetails,
): string {
  const circle = work?.circles[0];
  if (circle) return localizedName(circle.name, circle.nameEnglish, preferEnglish);
  return work ? "" : own?.circle ?? "";
}

/** The code the work is known by: its catalog code, or the one the user gave it. */
export function libraryDisplayCode(installation: Installation, own?: OwnWorkDetails): string | null {
  return effectiveIdentity(installation) ?? own?.code ?? null;
}

export function libraryReleaseDate(work: CatalogWork | undefined, own?: OwnWorkDetails): string | null {
  return work ? work.releaseDate ?? null : own?.releaseDate ?? null;
}

/** Where a reading or playback stands, without the folders the file sits in. */
export function resumePlaceLabel(
  action: LaunchActionKind | null,
  relativePath: string,
  positionMs: number,
  durationMs: number | null,
  t: (key: MessageKey, values?: Record<string, string | number>) => string,
): string {
  if (action === "read_images" && durationMs) return t("viewer.imageOf", { image: positionMs, total: durationMs });
  if (action === "open_document" && durationMs) return t("reader.pageOf", { page: positionMs, total: durationMs });
  const name = basename(relativePath);
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(0, dot) : name;
}

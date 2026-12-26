import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";

import type { MessageKey } from "../../i18n/catalogs";
import { scanInstallIsActive, type ScanInstall } from "../scanner/types";
import type {
  AddonBaseState,
  AddonNeed,
  AddonRelationType,
  Installation,
  LaunchActionKind,
  LibraryAddon,
  LibraryGateway,
  WorkAddons,
} from "./types";

export const workAddonsKey = (workCode: string | null) => (
  ["library", "work-addons", workCode?.toLocaleLowerCase() ?? null] as const
);
export const libraryAddonsKey = ["library", "addons"] as const;
export const installationReadmeKey = (installationId: string | null) => (
  ["library", "readme", installationId] as const
);
/** Under the Library's keys, so a change in the Library asks again. */
export const addonNeedsKey = (workCodes: readonly string[]) => ["library", "addon-needs", workCodes] as const;

const noAddons: WorkAddons = { base: null, installedAddons: [], installedRelated: [] };

/** What the catalog says a work needs and offers as add-ons (ADR 0106); nothing until the launcher answers. */
export function useWorkAddons(
  gateway: Pick<LibraryGateway, "readWorkAddons">,
  workCode: string | null | undefined,
): WorkAddons {
  const answer = useQuery({
    queryKey: workAddonsKey(workCode ?? null),
    queryFn: () => gateway.readWorkAddons!(workCode!),
    enabled: Boolean(gateway.readWorkAddons) && Boolean(workCode),
    staleTime: 30_000,
  });
  return answer.data ?? noAddons;
}

/** The Library's entries whose work is an add-on, by installation. */
export function useLibraryAddons(gateway: Pick<LibraryGateway, "readLibraryAddons">): ReadonlyMap<string, LibraryAddon> {
  const answer = useQuery({
    queryKey: libraryAddonsKey,
    queryFn: () => gateway.readLibraryAddons!(),
    enabled: Boolean(gateway.readLibraryAddons),
    staleTime: 30_000,
  });
  return useMemo(
    () => new Map((answer.data ?? []).map((addon) => [addon.installationId, addon])),
    [answer.data],
  );
}

/**
 * Which of these works are add-ons, by their codes in lower case, with the
 * base each needs and whether the Library holds it. `answered` is false
 * until the launcher first answers; the last answer stays while a new list
 * of works is asked about, and one that fails names no add-on.
 */
export function useAddonNeeds(
  gateway: Pick<LibraryGateway, "readAddonNeeds">,
  workCodes: readonly string[],
): { needs: ReadonlyMap<string, AddonNeed>; answered: boolean } {
  const enabled = Boolean(gateway.readAddonNeeds) && workCodes.length > 0;
  const answer = useQuery({
    queryKey: addonNeedsKey(workCodes),
    queryFn: () => gateway.readAddonNeeds!([...workCodes]),
    enabled,
    staleTime: 30_000,
    placeholderData: (previous) => previous,
  });
  const needs = useMemo(
    () => new Map((answer.data ?? []).map((need) => [need.workCode.toLocaleLowerCase(), need])),
    [answer.data],
  );
  return { needs, answered: !enabled || !answer.isPending };
}

/**
 * The works the Library would add together: every one but an add-on whose
 * base is neither installed nor among the works added with it, directly or
 * through a chain of such bases (ADR 0106). The launcher adds such bases
 * first and holds each add-on until its base is installed, so both go in one
 * click. `follows` says whether an add-on can wait for that base; in the
 * Scanner only an archive waits in the install queue, behind a base that is
 * itself an archive.
 */
export function withTheirBases<T>(
  works: readonly T[],
  workCodeOf: (work: T) => string | null,
  needs: ReadonlyMap<string, AddonNeed>,
  follows: (addon: T, base: T) => boolean = () => true,
): T[] {
  const code = (work: T) => workCodeOf(work)?.toLocaleLowerCase() ?? null;
  const needOf = (work: T) => {
    const workCode = code(work);
    return workCode ? needs.get(workCode) : undefined;
  };
  const kept = new Set(works.filter((work) => {
    const need = needOf(work);
    return !need || need.baseState === "installed";
  }));
  for (let grew = true; grew;) {
    grew = false;
    for (const work of works) {
      const base = needOf(work)?.base.code.toLocaleLowerCase();
      if (kept.has(work) || !base) continue;
      if (![...kept].some((other) => code(other) === base && follows(work, other))) continue;
      kept.add(work);
      grew = true;
    }
  }
  return works.filter((work) => kept.has(work));
}

/** Where a row shows an add-on's base: as the Library says, or queued in the Scanner's install queue. */
export type AddonBaseShown = AddonBaseState | "queued";

/**
 * Where a row shows the base of an add-on: what the Library says, made more
 * precise by the Scanner's install queue (waiting or installing now) and by
 * the works listed on the same screen, where a base that was found but not
 * added reads as not installed yet.
 */
export function addonBaseShown(
  need: AddonNeed,
  installs: readonly ScanInstall[] | undefined,
  listed: ReadonlySet<string>,
): AddonBaseShown {
  if (need.baseState === "installed") return "installed";
  const base = need.base.code.toLocaleLowerCase();
  const install = installs?.find((install) => (
    install.workCode?.toLocaleLowerCase() === base && scanInstallIsActive(install.status)
  ));
  if (install) return install.status === "queued" ? "queued" : "installing";
  if (need.baseState === "missing" && listed.has(base)) return "not_installed";
  return need.baseState;
}

/** The short name of what an add-on is, as its tag and chip say it. */
export function addonTypeKey(relationType: AddonRelationType): MessageKey {
  switch (relationType) {
    case "dlc": return "addon.type.dlc";
    case "patch": return "addon.type.patch";
    case "live2d_patch": return "addon.type.live2dPatch";
    case "ai_translation": return "addon.type.aiTranslation";
  }
}

/** "<type> for <base>", the line that says what an add-on belongs to. */
export function addonForKey(relationType: AddonRelationType): MessageKey {
  switch (relationType) {
    case "dlc": return "addon.for.dlc";
    case "patch": return "addon.for.patch";
    case "live2d_patch": return "addon.for.live2dPatch";
    case "ai_translation": return "addon.for.aiTranslation";
  }
}

/** Whether a readme was found among the work's files; false until the launcher answers. */
export function useInstallationReadme(
  gateway: Pick<LibraryGateway, "hasInstallationReadme">,
  installationId: string | null,
): boolean {
  const answer = useQuery({
    queryKey: installationReadmeKey(installationId),
    queryFn: () => gateway.hasInstallationReadme!(installationId!),
    enabled: Boolean(gateway.hasInstallationReadme) && installationId !== null,
    staleTime: 30_000,
  });
  return answer.data === true;
}

/**
 * What an add-on's entry starts: an add-on starts nothing by itself, so
 * only a program the player chose in its details.
 */
export function addonPrimaryAction(installation: Installation): LaunchActionKind | null {
  if (installation.status !== "ready" || installation.overrides.reviewedAt === null) return null;
  const chosen = installation.overrides.preferredAction;
  return chosen?.chosenBy === "player" ? chosen.action : null;
}

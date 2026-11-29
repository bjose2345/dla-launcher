import type { CatalogWorkUpdate } from "../catalog/types";
import type { GameVersion, Installation, PreparedPackageInstallation } from "./types";

export interface AvailableUpdate {
  installed: GameVersion;
  newest: GameVersion;
}

const day = (date: string) => date.trim().slice(0, 10);

function installedVersion(
  installation: Pick<Installation, "detection">,
  prepared: Pick<PreparedPackageInstallation, "version">,
): GameVersion | null {
  if (prepared.version) return prepared.version;
  const release = installation.detection.packageInspection?.catalogRelease;
  if (!release) return null;
  const number = release.version.trim();
  return { day: day(release.updateDate), ...(number ? { version: number } : {}) };
}

/**
 * The newer release the catalog has for an installed work. The work must be
 * unpacked into a folder of its own, from archives that say which release
 * they are: the launcher's own download, or the user's own files.
 */
export function availableUpdate(
  installation: Pick<Installation, "detection"> | null | undefined,
  prepared: Pick<PreparedPackageInstallation, "version"> | null | undefined,
  latest: CatalogWorkUpdate | null | undefined,
): AvailableUpdate | null {
  if (!installation || !prepared || !latest) return null;
  const installed = installedVersion(installation, prepared);
  const newest = day(latest.date);
  if (!installed || installed.day.length !== 10 || newest.length !== 10 || newest <= installed.day) return null;
  return {
    installed,
    newest: { day: newest, ...(latest.version ? { version: latest.version } : {}) },
  };
}

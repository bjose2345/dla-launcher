import { useQuery } from "@tanstack/react-query";
import { AlertTriangle } from "lucide-react";

import { usePresentation } from "../../preferences/PresentationProvider";
import type { LibraryGateway } from "./types";

type WindowsOnlyGateway = Pick<LibraryGateway, "readWindowsOnly">;

/** Every answer, of one work and of the list: a change to one work can change both. */
export const windowsOnlyKeys = ["library", "windows-only"] as const;
export const windowsOnlyKey = (installationId: string | null) => [...windowsOnlyKeys, installationId] as const;

const noWorks: ReadonlySet<string> = new Set();
const setOf = (installationIds: string[]) => new Set(installationIds);

/** Those of the installations whose game runs only on Windows; none until the launcher has answered. */
export function useWindowsOnlyWorks(
  gateway: Pick<LibraryGateway, "readWindowsOnlyWorks">,
  installationIds: string[],
): ReadonlySet<string> {
  const answer = useQuery({
    queryKey: [...windowsOnlyKeys, "works", installationIds],
    queryFn: () => gateway.readWindowsOnlyWorks!(installationIds),
    enabled: Boolean(gateway.readWindowsOnlyWorks) && installationIds.length > 0,
    staleTime: 0,
    select: setOf,
  });
  return answer.data ?? noWorks;
}

/**
 * Whether the game Play starts runs only on Windows: false until the launcher
 * has answered and when the read failed. `settled` is false only while an
 * answer is still to come.
 */
export function useWindowsOnly(gateway: WindowsOnlyGateway, installationId: string | null) {
  const enabled = Boolean(gateway.readWindowsOnly) && installationId !== null;
  // Read again each time the page shows: an update, another start program or
  // a repair can change the program since the last answer.
  const answer = useQuery({
    queryKey: windowsOnlyKey(installationId),
    queryFn: () => gateway.readWindowsOnly!(installationId!),
    enabled,
    staleTime: 0,
  });
  return { windowsOnly: answer.data === true, settled: !enabled || answer.status !== "pending" };
}

/** Says by Play that this system cannot start the game; Play stays as it is. */
export function WindowsOnlyNotice({ installationId, gateway }: { installationId: string; gateway: WindowsOnlyGateway }) {
  const { windowsOnly } = useWindowsOnly(gateway, installationId);
  return windowsOnly ? <WindowsOnlyMessage /> : null;
}

/** The notice itself, for a screen that holds the answer already. */
export function WindowsOnlyMessage() {
  const { t } = usePresentation();
  return (
    <div className="runtime-notice" role="status">
      <AlertTriangle aria-hidden="true" />
      <div>
        <strong>{t("runtime.windowsOnly.title")}</strong>
        <p>{t("runtime.windowsOnly.help")}</p>
      </div>
    </div>
  );
}

/** "Windows only" among a work's chips, for the same games. */
export function WindowsOnlyChip({ installationId, gateway }: { installationId: string | null; gateway: WindowsOnlyGateway }) {
  const { t } = usePresentation();
  const { windowsOnly } = useWindowsOnly(gateway, installationId);
  if (!windowsOnly) return null;
  return <span className="work-system-chip">{t("runtime.windowsOnly.chip")}</span>;
}

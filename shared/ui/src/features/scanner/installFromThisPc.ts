import type { QueryClient } from "@tanstack/react-query";

import { acceptScanInstallView } from "./useScanInstalls";
import {
  scanInstallsKey,
  type ScanFindingRefusal,
  type ScanInstallGateway,
  type ScanInstallView,
  type WorkOnThisPc,
} from "./types";

export type ThisPcInstall =
  /** An archive queued to be unpacked into the install folder. */
  | { kind: "installing"; installationId: string }
  /** A folder or file added where it is. */
  | { kind: "added"; installationId: string }
  | { kind: "stopped" }
  | { kind: "refused"; refusal: ScanFindingRefusal | null };

/**
 * Installs a work from the player's own files the way the Scanner does
 * (ADR 0107): the Library's entry that waits to be unpacked, or the copy
 * the last scan found, added and, for an archive, queued. The files stay
 * where they are, and nothing goes through the downloads. An archive needs
 * the install folder first; closing its picker stops here.
 */
export async function installFromThisPc(
  installs: ScanInstallGateway,
  here: WorkOnThisPc,
  queryClient: QueryClient,
): Promise<ThisPcInstall> {
  const pending = here.pending?.present ? here.pending : null;
  const copy = pending ? null : here.copy;
  if (!pending && !(copy && installs.addFindings)) return { kind: "stopped" };
  if (pending || copy?.kind === "archive") {
    const held = queryClient.getQueryData<ScanInstallView>(scanInstallsKey) ?? await installs.readInstalls();
    if (!held.installFolder) {
      const chosen = await installs.selectInstallFolder();
      if (!chosen?.installFolder) return { kind: "stopped" };
      acceptScanInstallView(queryClient, chosen);
    }
  }
  if (pending) {
    acceptScanInstallView(queryClient, await installs.installArchive(pending.installationId));
    return { kind: "installing", installationId: pending.installationId };
  }
  const response = await installs.addFindings!(copy!.sessionId, [{ key: copy!.key }]);
  acceptScanInstallView(queryClient, response.installs);
  void queryClient.invalidateQueries({ queryKey: ["library"] });
  void queryClient.invalidateQueries({ queryKey: ["scanner", "findings"] });
  const result = response.results[0];
  if (result?.installationId && result.outcome === "installing") {
    return { kind: "installing", installationId: result.installationId };
  }
  if (result?.installationId && (result.outcome === "added" || result.outcome === "already_in_library")) {
    return { kind: "added", installationId: result.installationId };
  }
  return { kind: "refused", refusal: result?.refusal ?? null };
}

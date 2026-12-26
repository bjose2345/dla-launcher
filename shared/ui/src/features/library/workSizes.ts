import { useQuery, useQueryClient } from "@tanstack/react-query";

import { useGatewaySubscription } from "../../app/useGatewaySubscription";
import type { Installation, LibraryGateway, PreparedPackageInstallation, WorkSize } from "./types";

type WorkSizeGateway = Pick<LibraryGateway, "readWorkSizes" | "subscribeWorkSizes">;

const workSizesKey = ["library", "work-sizes"] as const;

export interface WorkSizes {
  /** Whether the launcher measures works here: then only its measurements are shown. */
  measured: boolean;
  byInstallation: ReadonlyMap<string, WorkSize>;
}

/** What each work takes on the disk, with those measured while the page is open (ADR 0124). */
export function useWorkSizes(gateway: WorkSizeGateway): WorkSizes {
  const queryClient = useQueryClient();
  const measured = Boolean(gateway.readWorkSizes);
  const answer = useQuery({
    queryKey: workSizesKey,
    queryFn: () => gateway.readWorkSizes!(),
    enabled: measured,
    staleTime: 30_000,
    select: byInstallation,
  });
  useGatewaySubscription(gateway.subscribeWorkSizes?.bind(gateway), (size) => {
    queryClient.setQueryData<WorkSize[]>(workSizesKey, (sizes) => (
      sizes && [...sizes.filter((other) => other.installationId !== size.installationId), size]
    ));
  }, [gateway]);
  return { measured, byInstallation: answer.data ?? noSizes };
}

const noSizes: ReadonlyMap<string, WorkSize> = new Map();
const byInstallation = (sizes: WorkSize[]) => new Map(sizes.map((size) => [size.installationId, size]));

/**
 * How many files a work has and what they take. Nothing until the launcher
 * has measured it; an archive still to unpack is counted as the scan found it.
 */
export function workTotals(
  installation: Installation,
  prepared: PreparedPackageInstallation | null,
  sizes: WorkSizes,
): { files: number; bytes: number } | null {
  if (sizes.measured && (prepared || installation.detection.packageInspection === null)) {
    return sizes.byInstallation.get(installation.id) ?? null;
  }
  if (prepared) return { files: prepared.installedFileCount, bytes: prepared.installedBytes };
  const items = installation.detection.contentItems;
  return { files: items.length, bytes: items.reduce((total, item) => total + (item.sizeBytes ?? 0), 0) };
}

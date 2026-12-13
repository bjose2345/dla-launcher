import { useQuery, useQueryClient } from "@tanstack/react-query";

import { useGatewaySubscription } from "../../app/useGatewaySubscription";
import { operationIsTerminal } from "../../app/operationStage";
import type { MessageKey } from "../../i18n/catalogs";
import {
  mergePackagePreparationProgress,
  type LibraryGateway,
  type PackagePreparationProgress,
} from "./types";

export const packagePreparationProgressKey = ["library", "package-preparation", "progress"] as const;

export type PackagePreparationProgressGateway = Pick<
  LibraryGateway,
  "readPackagePreparationProgress" | "subscribePackagePreparationProgress"
>;

/** The newest unpacking progress of any work, from events and a light poll. */
export function usePackagePreparationProgress(gateway: PackagePreparationProgressGateway | undefined) {
  const queryClient = useQueryClient();
  const progress = useQuery({
    queryKey: packagePreparationProgressKey,
    queryFn: async () => mergePackagePreparationProgress(
      queryClient.getQueryData<PackagePreparationProgress | null>(packagePreparationProgressKey),
      await gateway!.readPackagePreparationProgress(),
    ),
    enabled: gateway !== undefined,
    refetchInterval: (query) => {
      const value = query.state.data;
      return value && !operationIsTerminal(value.stage) ? 650 : false;
    },
  });

  useGatewaySubscription(
    gateway?.subscribePackagePreparationProgress.bind(gateway),
    (value) => {
      queryClient.setQueryData<PackagePreparationProgress | null>(
        packagePreparationProgressKey,
        (current) => mergePackagePreparationProgress(current, value),
      );
    },
    [gateway],
  );

  return progress;
}

/**
 * The line for a work being installed while the installer its package held is
 * unpacked; `null` in every other stage, which reads as installing.
 */
export function unpackingSetupText(
  t: (key: MessageKey, values?: Record<string, string | number>) => string,
  progress: PackagePreparationProgress | null | undefined,
  percent: number | null,
): string | null {
  if (progress?.stage !== "unpacking_setup") return null;
  return percent === null
    ? t("scanner.status.unpackingSetup")
    : t("scanner.status.unpackingSetupPercent", { percent });
}

export function packagePreparationPercent(progress: PackagePreparationProgress): number | null {
  if (progress.stage === "completed") return 100;
  const { processedBytes, totalBytes, processedFiles, totalFiles } = progress.counters;
  const bytes = totalBytes > 0 ? processedBytes / totalBytes : 0;
  const files = totalFiles > 0 ? processedFiles / totalFiles : 0;
  const fraction = Math.max(bytes, files);
  return fraction > 0 ? Math.min(100, Math.round(fraction * 100)) : null;
}

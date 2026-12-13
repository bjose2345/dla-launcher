import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";

import { useGatewaySubscription } from "../../app/useGatewaySubscription";

import { newestView } from "../../app/revisionedView";
import {
  scanInstallIsActive,
  scanInstallsKey,
  type ScanInstallGateway,
  type ScanInstallView,
} from "./types";

/**
 * Stores a view from a command or event unless a newer one is already held.
 * A finished install changes what the Library and the scan show, so they are
 * refreshed by whichever view brings the end first: a command's reply can
 * arrive before the event.
 */
export function acceptScanInstallView(queryClient: QueryClient, next: ScanInstallView) {
  const before = queryClient.getQueryData<ScanInstallView>(scanInstallsKey);
  queryClient.setQueryData<ScanInstallView>(scanInstallsKey, (current) => newestView(current, next));
  const after = queryClient.getQueryData<ScanInstallView>(scanInstallsKey);
  const settled = after?.installs.some((install) => (
    !scanInstallIsActive(install.status)
      && before?.installs.find((earlier) => earlier.installationId === install.installationId)?.status
        !== install.status
  ));
  if (settled) {
    void queryClient.invalidateQueries({ queryKey: ["library"] });
    void queryClient.invalidateQueries({ queryKey: ["scanner", "findings"] });
  }
}

/** Archives the scanner is installing, kept current by the gateway's events. */
export function useScanInstalls(gateway: ScanInstallGateway | undefined) {
  const queryClient = useQueryClient();
  const query = useQuery({
    queryKey: scanInstallsKey,
    queryFn: async () => {
      const read = await gateway!.readInstalls();
      return newestView(queryClient.getQueryData(scanInstallsKey), read);
    },
    enabled: gateway !== undefined,
  });
  useGatewaySubscription(
    gateway?.subscribeInstalls.bind(gateway),
    (view) => acceptScanInstallView(queryClient, view),
    [gateway],
  );
  return query;
}

import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { useEffect } from "react";

import { newestView } from "../../app/revisionedView";
import { archiveTranslationKey } from "../translation/archiveKeys";
import { transferHistory } from "./transferHistory";
import type { DeliveryGateway, DeliveryView } from "./types";

export const DELIVERY_QUERY_KEY = ["delivery"] as const;

/** Stores a view from a command or event unless a newer one is already held. */
export function acceptDeliveryView(queryClient: QueryClient, next: DeliveryView) {
  const before = queryClient.getQueryData<DeliveryView>(DELIVERY_QUERY_KEY);
  queryClient.setQueryData<DeliveryView>(DELIVERY_QUERY_KEY, (current) => newestView(current, next));
  const after = queryClient.getQueryData<DeliveryView>(DELIVERY_QUERY_KEY);
  // What the Archive offers depends on who is signed in.
  if ((before?.account ?? null) !== (after?.account ?? null)) {
    void queryClient.invalidateQueries({ queryKey: archiveTranslationKey });
  }
  // A finished install changes what the work and the Library show, whichever
  // view brings it first: a command's reply can arrive before the event.
  const finished = after?.jobs.some((job) => (
    (job.status === "installed" || job.status === "needs_review")
      && before?.jobs.find((earlier) => earlier.id === job.id)?.status !== job.status
  ));
  if (finished) void queryClient.invalidateQueries({ queryKey: ["library"] });
}

/** The downloads view, kept current by the gateway's change and progress events. */
export function useDelivery(gateway: DeliveryGateway | undefined) {
  const queryClient = useQueryClient();
  const query = useQuery({
    queryKey: DELIVERY_QUERY_KEY,
    queryFn: async () => {
      const read = await gateway!.read();
      return newestView(queryClient.getQueryData(DELIVERY_QUERY_KEY), read);
    },
    enabled: gateway !== undefined,
    // A download that stopped for a review shows as installed once it is set
    // up in the Library, which no delivery event tells: each place that
    // shows the downloads reads them again when it opens.
    refetchOnMount: "always",
  });
  useEffect(() => {
    if (!gateway) return undefined;
    return gateway.subscribe({
      onChange: (view) => acceptDeliveryView(queryClient, view),
      onProgress: (progress) => {
        transferHistory(queryClient).record(progress);
        queryClient.setQueryData<DeliveryView>(DELIVERY_QUERY_KEY, (current) => (
          current ? { ...current, progress } : current
        ));
      },
    });
  }, [gateway, queryClient]);
  return query;
}

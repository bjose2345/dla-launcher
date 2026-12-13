import { useQueryClient } from "@tanstack/react-query";
import { useRef } from "react";

import { useGatewaySubscription } from "../../app/useGatewaySubscription";
import type { LibraryAddGateway } from "./libraryAdd";

/**
 * Refreshes what the Library shows each time a "+ Add" job brings a work in.
 * It is mounted with the app shell: by the time a copy or a move ends, the
 * sheet and the Library may both be closed.
 */
export function useLibraryAddRefresh(gateway: LibraryAddGateway | undefined) {
  const queryClient = useQueryClient();
  const done = useRef<{ batchId: string; count: number } | null>(null);
  useGatewaySubscription(
    gateway?.subscribeLibraryAdd.bind(gateway),
    (view) => {
      const count = view.jobs.filter((job) => job.state === "done").length;
      const before = done.current?.batchId === view.batchId ? done.current.count : 0;
      done.current = { batchId: view.batchId, count };
      if (count > before) void queryClient.invalidateQueries({ queryKey: ["library"] });
    },
    [gateway],
  );
}

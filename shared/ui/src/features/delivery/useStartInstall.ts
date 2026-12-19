import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";

import { useDeliverySignIn } from "./DeliverySignInProvider";
import { acceptDeliveryView } from "./useDelivery";
import { deliveryFailure, latestJob, type DeliveryFailure, type DeliveryGateway, type DeliveryView } from "./types";

/**
 * Install from DLA as one action: sign in through the launcher's sign-in
 * window when needed, choose the install folder the first time, then queue
 * the work. A work whose download stopped goes on with that download.
 */
export function useStartInstall(gateway: DeliveryGateway | undefined, view: DeliveryView | undefined) {
  const queryClient = useQueryClient();
  const requestSignIn = useDeliverySignIn();
  const [pending, setPending] = useState(false);
  const [failure, setFailure] = useState<DeliveryFailure | null>(null);

  const accept = (next: DeliveryView) => acceptDeliveryView(queryClient, next);

  const queue = async (workCodes: string[], current: DeliveryView): Promise<boolean> => {
    if (!gateway) return false;
    setPending(true);
    setFailure(null);
    try {
      let ready = current;
      if (!ready.installFolder) {
        const chosen = await gateway.chooseInstallFolder();
        if (!chosen) return false;
        accept(chosen);
        ready = chosen;
      }
      for (const workCode of workCodes) {
        const stopped = latestJob(ready, workCode);
        ready = stopped && (stopped.status === "paused" || stopped.status === "failed")
          ? await gateway.resume(stopped.id)
          : await gateway.install(workCode);
        accept(ready);
      }
      return true;
    } catch (error) {
      setFailure(deliveryFailure(error));
      return false;
    } finally {
      setPending(false);
    }
  };

  /**
   * Queues the work, after `first` when the member asked for that work too.
   * Resolves true once queued; a sign-in window closed without signing in
   * leaves it unresolved.
   */
  const start = (workCode: string, first?: string): Promise<boolean> => {
    if (!gateway || !view) return Promise.resolve(false);
    const workCodes = first ? [first, workCode] : [workCode];
    if (!view.account) {
      if (!requestSignIn) return Promise.resolve(false);
      return new Promise((resolve) => requestSignIn((next) => void queue(workCodes, next).then(resolve)));
    }
    return queue(workCodes, view);
  };

  return { start, pending, failure };
}

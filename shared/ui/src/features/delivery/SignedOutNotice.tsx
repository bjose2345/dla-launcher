import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";

import { Notice } from "../../app/Notice";
import { usePresentation } from "../../preferences/PresentationProvider";
import { useDeliverySignIn } from "./DeliverySignInProvider";
import type { DeliveryGateway } from "./types";
import { acceptDeliveryView, useDelivery } from "./useDelivery";

/**
 * Says once that a remembered sign-in ended, because its two weeks are over
 * or the archive refused it (ADR 0101). It stays until Sign in or its close
 * button answers it; no sign-in window opens by itself.
 */
export function SignedOutNotice({ gateway }: { gateway: DeliveryGateway }) {
  const { t } = usePresentation();
  const queryClient = useQueryClient();
  const view = useDelivery(gateway).data;
  const requestSignIn = useDeliverySignIn();
  const [seen, setSeen] = useState(false);
  // Ready for a later end once the launcher knows this one was seen.
  if (seen && view?.signedOutNotice === false) setSeen(false);

  const dismiss = () => {
    setSeen(true);
    void gateway.dismissSignedOut?.()
      .then((next) => acceptDeliveryView(queryClient, next))
      .catch(() => undefined);
  };

  return !seen && view?.available && view.signedOutNotice && !view.account ? (
    <Notice
      tone="info"
      title={t("delivery.signedOutNotice")}
      detail={t("delivery.signedOutNoticeDetail")}
      actions={requestSignIn
        ? [{
          label: t("delivery.signIn"),
          primary: true,
          onClick: () => {
            dismiss();
            requestSignIn();
          },
        }]
        : []}
      stay
      onClose={dismiss}
    />
  ) : null;
}

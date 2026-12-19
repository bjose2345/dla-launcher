import { useMutation, useQueryClient } from "@tanstack/react-query";
import { LoaderCircle } from "lucide-react";
import { useId, useRef } from "react";
import { createPortal } from "react-dom";

import { useModalDialog } from "../../app/useModalDialog";
import { usePresentation } from "../../preferences/PresentationProvider";
import { problemText } from "./deliveryText";
import { deliveryFailure, type DeliveryGateway } from "./types";
import { acceptDeliveryView, DELIVERY_QUERY_KEY } from "./useDelivery";

/**
 * Asks before every sign-in of the account ends, here and on other devices.
 * When DLA does not answer it says so and nothing changes.
 */
export function SignOutEverywhereDialog({
  gateway,
  onClose,
}: {
  gateway: DeliveryGateway;
  onClose: () => void;
}) {
  const { t } = usePresentation();
  const queryClient = useQueryClient();
  const dialogRef = useRef<HTMLElement>(null);
  const cancelButton = useRef<HTMLButtonElement>(null);
  const titleId = useId();
  const textId = useId();
  const signOut = useMutation({
    mutationFn: () => gateway.signOutEverywhere!(),
    onSuccess: (next) => {
      acceptDeliveryView(queryClient, next);
      onClose();
    },
    onError: () => queryClient.invalidateQueries({ queryKey: DELIVERY_QUERY_KEY }),
  });
  const pending = signOut.isPending;
  useModalDialog({
    dialog: dialogRef,
    onClose: pending ? undefined : onClose,
    initialFocus: () => cancelButton.current,
  });
  const failure = signOut.error ? deliveryFailure(signOut.error) : null;

  return createPortal(
    <div className="delivery-dialog-backdrop">
      <section
        ref={dialogRef}
        className="delivery-dialog"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={textId}
        tabIndex={-1}
      >
        <div className="delivery-dialog-body">
          <h2 id={titleId}>{t("delivery.signOutEverywhereTitle")}</h2>
          <p className="delivery-dialog-lead" id={textId}>{t("delivery.signOutEverywhereText")}</p>
          {failure ? (
            <p className="delivery-problem" role="alert">{problemText(t, failure.problem)}</p>
          ) : null}
          <div className="delivery-dialog-actions">
            <button ref={cancelButton} className="app-button is-quiet" type="button" disabled={pending} onClick={onClose}>
              {t("common.cancel")}
            </button>
            <button className="app-button is-danger" type="button" disabled={pending} onClick={() => signOut.mutate()}>
              {pending ? <LoaderCircle className="app-spin" aria-hidden="true" /> : null}
              {t(pending ? "delivery.signingOut" : "delivery.signOutEverywhereConfirm")}
            </button>
          </div>
        </div>
      </section>
    </div>,
    document.body,
  );
}

import { useId, useRef } from "react";
import { createPortal } from "react-dom";

import { useModalDialog } from "../../app/useModalDialog";
import { usePresentation } from "../../preferences/PresentationProvider";

/**
 * Asks before a download that already received something is cancelled,
 * since cancelling deletes what arrived. Keeping it is the default: it has
 * the focus, and Escape answers it.
 */
export function CancelDownloadDialog({ onKeep, onCancel }: { onKeep: () => void; onCancel: () => void }) {
  const { t } = usePresentation();
  const dialogRef = useRef<HTMLElement>(null);
  const keepButton = useRef<HTMLButtonElement>(null);
  const titleId = useId();
  const textId = useId();
  useModalDialog({ dialog: dialogRef, onClose: onKeep, initialFocus: () => keepButton.current });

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
          <h2 id={titleId}>{t("delivery.cancelQuestion.title")}</h2>
          <p className="delivery-dialog-lead" id={textId}>{t("delivery.cancelQuestion.text")}</p>
          <div className="delivery-dialog-actions">
            <button ref={keepButton} className="app-button is-quiet" type="button" onClick={onKeep}>
              {t("delivery.cancelQuestion.keep")}
            </button>
            <button className="app-button is-danger" type="button" onClick={onCancel}>
              {t("delivery.cancelQuestion.confirm")}
            </button>
          </div>
        </div>
      </section>
    </div>,
    document.body,
  );
}

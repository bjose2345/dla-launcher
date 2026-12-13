import { useMutation, useQuery } from "@tanstack/react-query";
import { LoaderCircle } from "lucide-react";
import { useId, useRef, useState } from "react";
import { createPortal } from "react-dom";

import { errorMessage } from "../../app/errorMessage";
import { useGatewaySubscription } from "../../app/useGatewaySubscription";
import { useModalDialog } from "../../app/useModalDialog";
import { pluralText } from "../../i18n/pluralText";
import { usePresentation } from "../../preferences/PresentationProvider";
import { installationTitle } from "./libraryPresentation";
import type { LauncherCloseRequest, LibraryGateway } from "./types";

export type CloseLauncherGateway = Pick<
  LibraryGateway,
  "subscribeCloseRequest" | "acknowledgeCloseRequest" | "closeLauncherAndGames" | "readInstallation"
>;

/**
 * Asks before the launcher closes; with a game it started still running, it
 * says that closing ends the game too. Cancel leaves everything as it is.
 * With the question turned off in Settings, the launcher closes at once.
 */
export function CloseLauncherDialog({ gateway }: { gateway: CloseLauncherGateway }) {
  const { confirmClose } = usePresentation();
  const [request, setRequest] = useState<LauncherCloseRequest | null>(null);
  useGatewaySubscription(
    gateway.subscribeCloseRequest?.bind(gateway),
    (asked) => {
      // The launcher closes by itself when the screen does not take the request up.
      void gateway.acknowledgeCloseRequest?.().catch(() => undefined);
      if (confirmClose || !gateway.closeLauncherAndGames) {
        setRequest(asked);
        return;
      }
      // Could not close: the question, so the player sees it is still open.
      gateway.closeLauncherAndGames().catch(() => setRequest(asked));
    },
    [gateway],
  );
  if (!request || !gateway.closeLauncherAndGames) return null;
  return <CloseQuestion gateway={gateway} request={request} onCancel={() => setRequest(null)} />;
}

function CloseQuestion({
  gateway,
  request,
  onCancel,
}: {
  gateway: CloseLauncherGateway;
  request: LauncherCloseRequest;
  onCancel: () => void;
}) {
  const { locale, t } = usePresentation();
  const dialogRef = useRef<HTMLElement | null>(null);
  const cancelButton = useRef<HTMLButtonElement | null>(null);
  const titleId = useId();
  const textId = useId();
  const count = request.installationIds.length;
  const only = count === 1 ? request.installationIds[0] : null;
  const installation = useQuery({
    queryKey: ["library", "installation", only],
    queryFn: () => gateway.readInstallation(only!),
    enabled: only !== null,
  });
  const close = useMutation({ mutationFn: () => gateway.closeLauncherAndGames!() });
  // The launcher is on its way out once the request is made.
  const closing = close.isPending || close.isSuccess;
  useModalDialog({
    dialog: dialogRef,
    onClose: closing ? undefined : onCancel,
    initialFocus: () => cancelButton.current,
  });

  const text = count === 0
    ? t("library.closeLauncher.text")
    : only === null
      ? pluralText(t, locale, count, "library.closeRunning.oneUnnamed", "library.closeRunning.many")
      : installation.data
        ? t("library.closeRunning.one", { title: installationTitle(installation.data) })
        : t("library.closeRunning.oneUnnamed");
  const confirm = count === 0 ? "library.closeLauncher.confirm" : "library.closeRunning.confirm";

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
          <h2 id={titleId}>{t("library.closeRunning.title")}</h2>
          <p className="delivery-dialog-lead" id={textId}>{text}</p>
          {close.error ? (
            <p className="delivery-problem" role="alert">
              {t("common.requestFailed", { error: errorMessage(close.error) })}
            </p>
          ) : null}
          <div className="delivery-dialog-actions">
            <button ref={cancelButton} className="app-button is-quiet" type="button" disabled={closing} onClick={onCancel}>
              {t("common.cancel")}
            </button>
            <button className="app-button is-danger" type="button" disabled={closing} onClick={() => close.mutate()}>
              {closing ? <LoaderCircle className="app-spin" aria-hidden="true" /> : null}
              {t(closing ? "library.closeRunning.closing" : confirm)}
            </button>
          </div>
        </div>
      </section>
    </div>,
    document.body,
  );
}

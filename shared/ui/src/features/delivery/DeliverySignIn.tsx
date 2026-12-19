import { Archive, ArrowRight, CircleAlert, Eye, EyeOff, KeyRound, LoaderCircle, UserRound, X } from "lucide-react";
import { useRef, useState, type FormEvent } from "react";
import { createPortal } from "react-dom";

import { useModalDialog } from "../../app/useModalDialog";
import { usePresentation } from "../../preferences/PresentationProvider";
import { problemText } from "./deliveryText";
import { EliteWays } from "./EliteWays";
import { deliveryFailure, type DeliveryGateway, type DeliveryProblem, type DeliveryView } from "./types";
import { useDelivery } from "./useDelivery";

/**
 * Signs in to the archive with the subscriber's FTP (SFTPGo) account. The
 * password goes to the launcher's Rust side and is kept there only while it
 * runs, unless "Stay signed in" keeps it in the system's password store for
 * two weeks (ADR 0101). That choice is offered only while such a store can
 * be used.
 */
export function DeliverySignIn({
  gateway,
  onSignedIn,
  onClose,
  onOpenExternal,
}: {
  gateway: DeliveryGateway;
  onSignedIn: (view: DeliveryView) => void;
  onClose: () => void;
  onOpenExternal?: (url: string) => Promise<void>;
}) {
  const { t } = usePresentation();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [pending, setPending] = useState(false);
  const [showPassword, setShowPassword] = useState(false);
  const [staySignedIn, setStaySignedIn] = useState(false);
  const [problem, setProblem] = useState<DeliveryProblem | null>(null);
  const canStaySignedIn = useDelivery(gateway).data?.canStaySignedIn === true;
  const usernameField = useRef<HTMLInputElement>(null);
  const dialogRef = useRef<HTMLElement>(null);
  useModalDialog({ dialog: dialogRef, onClose, initialFocus: () => usernameField.current });

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!username.trim() || !password) {
      setProblem("credentials");
      return;
    }
    setPending(true);
    setProblem(null);
    try {
      const view = await gateway.signIn(username.trim(), password, canStaySignedIn && staySignedIn);
      setPassword("");
      onSignedIn(view);
    } catch (error) {
      setProblem(deliveryFailure(error).problem);
    } finally {
      setPending(false);
    }
  };

  return createPortal(
    <div className="delivery-dialog-backdrop">
      <section
        ref={dialogRef}
        className="delivery-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="delivery-sign-in-title"
        aria-describedby="delivery-sign-in-lead"
      >
        <div className="delivery-dialog-banner" aria-hidden="true">
          <span className="delivery-dialog-emblem"><Archive /></span>
          <span className="delivery-dialog-tab">DLA <small>アーカイブ</small></span>
        </div>
        <button
          className="delivery-icon-button delivery-dialog-close"
          type="button"
          onClick={onClose}
          aria-label={t("common.cancel")}
        >
          <X aria-hidden="true" />
        </button>
        <div className="delivery-dialog-body">
          <h2 id="delivery-sign-in-title">{t("delivery.signInTitle")}</h2>
          <p className="delivery-dialog-lead" id="delivery-sign-in-lead">{t("delivery.signInLead")}</p>
          <form className="delivery-form" onSubmit={submit} noValidate>
            <label>
              <span>{t("delivery.username")}</span>
              <span className="delivery-field">
                <UserRound aria-hidden="true" />
                <input
                  ref={usernameField}
                  autoComplete="username"
                  spellCheck={false}
                  maxLength={80}
                  disabled={pending}
                  value={username}
                  onChange={(event) => setUsername(event.target.value)}
                />
              </span>
            </label>
            <label>
              <span>{t("delivery.password")}</span>
              <span className="delivery-field">
                <KeyRound aria-hidden="true" />
                <input
                  type={showPassword ? "text" : "password"}
                  autoComplete="current-password"
                  maxLength={200}
                  disabled={pending}
                  value={password}
                  onChange={(event) => setPassword(event.target.value)}
                />
                <button
                  className="delivery-field-reveal"
                  type="button"
                  aria-pressed={showPassword}
                  aria-label={showPassword ? t("delivery.hidePassword") : t("delivery.showPassword")}
                  title={showPassword ? t("delivery.hidePassword") : t("delivery.showPassword")}
                  onClick={() => setShowPassword((shown) => !shown)}
                >
                  {showPassword ? <EyeOff aria-hidden="true" /> : <Eye aria-hidden="true" />}
                </button>
              </span>
            </label>
            {canStaySignedIn && (
              <label className="delivery-stay">
                <input
                  type="checkbox"
                  checked={staySignedIn}
                  disabled={pending}
                  aria-labelledby="delivery-stay-label"
                  aria-describedby="delivery-stay-help"
                  onChange={(event) => setStaySignedIn(event.currentTarget.checked)}
                />
                <span className="delivery-stay-copy">
                  <span id="delivery-stay-label">{t("delivery.staySignedIn")}</span>
                  <small id="delivery-stay-help">{t("delivery.staySignedInHelp")}</small>
                </span>
              </label>
            )}
            {problem && (
              <p className="delivery-problem delivery-sign-in-problem" role="alert">
                <CircleAlert aria-hidden="true" />
                {problemText(t, problem)}
              </p>
            )}
            <div className="delivery-dialog-actions">
              <button className="app-button is-quiet" type="button" onClick={onClose} disabled={pending}>
                {t("common.cancel")}
              </button>
              <button className="delivery-sign-in-submit" type="submit" disabled={pending}>
                {pending && <LoaderCircle className="app-spin delivery-spin" aria-hidden="true" />}
                {pending ? t("delivery.signingIn") : t("delivery.signIn")}
                {!pending && <ArrowRight className="delivery-sign-in-arrow" aria-hidden="true" />}
              </button>
            </div>
          </form>
          {onOpenExternal && (
            <div className="delivery-dialog-plans">
              <span>{t("delivery.plansPrompt")}</span>
              <EliteWays layout="buttons" onOpen={(url) => void onOpenExternal(url)} />
            </div>
          )}
        </div>
      </section>
    </div>,
    document.body,
  );
}

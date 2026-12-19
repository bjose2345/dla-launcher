import { useId, useRef } from "react";
import { createPortal } from "react-dom";

import { useModalDialog } from "../../app/useModalDialog";
import { usePresentation } from "../../preferences/PresentationProvider";
import { localizedName } from "../catalog/localizedNames";
import type { AddonInstallQuestion } from "./types";

/** Where a work is installed from: the player's own files, or a download. */
export type InstallSource = "this_pc" | "archive";

/**
 * Asks before an add-on is installed while its base is not, nor being
 * installed (ADR 0107): both, base first, each from where it comes. A base
 * that can come from nowhere is said in one line, with nothing to install.
 */
export function AddonInstallDialog({
  question,
  addon,
  onCancel,
  onBoth,
}: {
  question: AddonInstallQuestion;
  addon: { title: string; source: InstallSource };
  onCancel: () => void;
  onBoth: () => void;
}) {
  const { locale, t } = usePresentation();
  const dialogRef = useRef<HTMLElement>(null);
  const firstChoice = useRef<HTMLButtonElement>(null);
  const titleId = useId();
  const textId = useId();
  useModalDialog({ dialog: dialogRef, onClose: onCancel, initialFocus: () => firstChoice.current });
  const { base } = question;
  const title = localizedName(base.title || base.code, base.titleEnglish, locale !== "ja-JP");
  const baseSource = question.baseSource ?? (question.baseAvailable ? "archive" : "nowhere");
  const sourceText = (source: InstallSource) => t(source === "this_pc" ? "addon.install.fromThisPc" : "addon.install.fromArchive");

  return createPortal(
    <div className="delivery-dialog-backdrop">
      <section
        ref={dialogRef}
        className="delivery-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={textId}
        tabIndex={-1}
      >
        <div className="delivery-dialog-body">
          <h2 id={titleId}>{t("addon.install.title", { base: title })}</h2>
          <p className="delivery-dialog-lead" id={textId}>
            {baseSource === "nowhere"
              ? t("addon.install.unavailable", { base: title })
              : baseSource === "this_pc"
                ? t("addon.install.onThisPc")
                : t("addon.install.text", { base: title })}
          </p>
          {baseSource === "nowhere" ? null : (
            <ol className="addon-install-works">
              <li>
                <span>{title}</span>
                <small className={`is-${baseSource}`}>{sourceText(baseSource)}</small>
              </li>
              <li>
                <span>{addon.title}</span>
                <small className={`is-${addon.source}`}>{sourceText(addon.source)}</small>
              </li>
            </ol>
          )}
          <div className="delivery-dialog-actions">
            <button
              ref={baseSource === "nowhere" ? firstChoice : undefined}
              className={`app-button${baseSource === "nowhere" ? " is-primary" : " is-quiet"}`}
              type="button"
              onClick={onCancel}
            >
              {t("common.cancel")}
            </button>
            {baseSource === "nowhere" ? null : (
              <button ref={firstChoice} className="app-button is-primary" type="button" onClick={onBoth}>
                {t("addon.install.both")}
              </button>
            )}
          </div>
        </div>
      </section>
    </div>,
    document.body,
  );
}

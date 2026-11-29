import { Check, LoaderCircle, X } from "lucide-react";
import { useId, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { useModalDialog } from "../../app/useModalDialog";
import { usePresentation } from "../../preferences/PresentationProvider";

export type GameUpdateSourceId = "file" | "archive";

/** A place the new version of a game can come from. */
export interface GameUpdateSource {
  id: GameUpdateSourceId;
  icon: ReactNode;
  title: string;
  detail: string;
  /**
   * Set for a source that is not at hand yet: what gets it, such as a scan
   * of the user's folder. Such a source cannot be chosen in the window.
   */
  onGet?: () => void;
}

/**
 * Asks before a game is updated, the same wherever the update is started:
 * where the new version comes from, what is kept, and what happens to the
 * version in use.
 */
export function GameUpdateDialog({
  workTitle,
  newest,
  installed,
  sources,
  pending,
  problem,
  onClose,
  onConfirm,
}: {
  workTitle?: string;
  /** The version the game is brought to, as it is shown. */
  newest: string;
  /** The version in use, as it is shown. */
  installed: string;
  /** The first one that is at hand is chosen on opening. */
  sources: GameUpdateSource[];
  pending: boolean;
  problem?: string | null;
  onClose: () => void;
  onConfirm: (source: GameUpdateSourceId, keepOld: boolean) => void;
}) {
  const { t } = usePresentation();
  const [picked, setPicked] = useState<GameUpdateSourceId | null>(null);
  const [keepOld, setKeepOld] = useState(true);
  const dialogRef = useRef<HTMLElement>(null);
  const confirmButton = useRef<HTMLButtonElement>(null);
  const titleId = useId();
  const leadId = useId();
  const oldVersion = useId();
  useModalDialog({ dialog: dialogRef, onClose, initialFocus: () => confirmButton.current });

  const atHand = sources.filter((source) => !source.onGet);
  const chosen = atHand.find((source) => source.id === picked)?.id ?? atHand[0]?.id ?? null;

  return createPortal(
    <div className="delivery-dialog-backdrop">
      <section
        ref={dialogRef}
        className="delivery-dialog game-update-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={leadId}
        tabIndex={-1}
      >
        <button
          className="delivery-icon-button delivery-dialog-close"
          type="button"
          disabled={pending}
          onClick={onClose}
          aria-label={t("common.cancel")}
        >
          <X aria-hidden="true" />
        </button>
        <div className="delivery-dialog-body">
          <h2 id={titleId}>{t("update.toVersion", { version: newest })}</h2>
          <p className="delivery-dialog-lead" id={leadId}>
            {workTitle
              ? t("update.youHaveOf", { title: workTitle, version: installed })
              : t("update.youHave", { version: installed })}
          </p>

          <h3>{t("update.from")}</h3>
          <div className="delivery-ways">
            {sources.map((source) => (
              <button
                className={`delivery-way${chosen === source.id && !source.onGet ? " is-selected" : ""}`}
                type="button"
                aria-pressed={source.onGet ? undefined : chosen === source.id}
                disabled={pending}
                key={source.id}
                onClick={source.onGet ?? (() => setPicked(source.id))}
              >
                <strong>{source.icon}{source.title}</strong>
                <span>{source.detail}</span>
              </button>
            ))}
          </div>

          <h3>{t("update.keptTitle")}</h3>
          <ul className="game-update-kept">
            <li><Check aria-hidden="true" />{t("update.keptSaves")}</li>
            <li><Check aria-hidden="true" />{t("update.keptChanges")}</li>
            <li><Check aria-hidden="true" />{t("update.keptRecord")}</li>
          </ul>

          <fieldset className="game-update-old">
            <legend>{t("update.oldVersion", { version: installed })}</legend>
            <label>
              <input type="radio" name={oldVersion} checked={keepOld} disabled={pending} onChange={() => setKeepOld(true)} />
              {t("update.keepOld")}
            </label>
            <label>
              <input type="radio" name={oldVersion} checked={!keepOld} disabled={pending} onChange={() => setKeepOld(false)} />
              {t("update.deleteOld")}
            </label>
          </fieldset>

          {problem ? <p className="delivery-problem" role="alert">{problem}</p> : null}
          <div className="delivery-dialog-actions">
            <button className="app-button is-quiet" type="button" disabled={pending} onClick={onClose}>
              {t("common.cancel")}
            </button>
            <button
              ref={confirmButton}
              className="app-button is-primary"
              type="button"
              disabled={pending || chosen === null}
              onClick={() => chosen && onConfirm(chosen, keepOld)}
            >
              {pending ? <LoaderCircle className="app-spin" aria-hidden="true" /> : null}
              {t("update.update")}
            </button>
          </div>
        </div>
      </section>
    </div>,
    document.body,
  );
}

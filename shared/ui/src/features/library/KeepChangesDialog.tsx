import { useCallback, useId, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { useModalDialog } from "../../app/useModalDialog";
import { pluralText } from "../../i18n/pluralText";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { CorrectionsAnswer } from "./types";

type Start = (corrections: CorrectionsAnswer | null) => void;

/**
 * Asks once, before new subtitles are got or made, what happens to the
 * lines the player corrected (ADR 0118); without any, it starts at once.
 */
export function useKeepChangesQuestion(count: number): { ask: (start: Start) => void; question: ReactNode } {
  const [start, setStart] = useState<Start | null>(null);
  const ask = useCallback((next: Start) => {
    if (count > 0) setStart(() => next);
    else next(null);
  }, [count]);
  const question = start ? (
    <KeepChangesDialog
      count={count}
      onAnswer={(answer) => {
        setStart(null);
        start(answer);
      }}
      onClose={() => setStart(null)}
    />
  ) : null;
  return { ask, question };
}

function KeepChangesDialog({ count, onAnswer, onClose }: {
  count: number;
  onAnswer: (answer: CorrectionsAnswer) => void;
  /** Escape: nothing starts and nothing changes. */
  onClose: () => void;
}) {
  const { locale, t } = usePresentation();
  const dialogRef = useRef<HTMLElement>(null);
  const keepButton = useRef<HTMLButtonElement>(null);
  const titleId = useId();
  const textId = useId();
  useModalDialog({ dialog: dialogRef, onClose, initialFocus: () => keepButton.current });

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
          <h2 id={titleId}>{t("media.subtitles.keep.title")}</h2>
          <p className="delivery-dialog-lead" id={textId}>
            {pluralText(t, locale, count, "media.subtitles.keep.textOne", "media.subtitles.keep.text")}
          </p>
          <div className="delivery-dialog-actions">
            <button className="app-button is-quiet" type="button" onClick={() => onAnswer("replace")}>
              {t("media.subtitles.keep.replace")}
            </button>
            <button ref={keepButton} className="app-button is-primary" type="button" onClick={() => onAnswer("keep")}>
              {t("media.subtitles.keep.keep")}
            </button>
          </div>
        </div>
      </section>
    </div>,
    // A page in full screen shows nothing outside its own element.
    document.fullscreenElement ?? document.body,
  );
}

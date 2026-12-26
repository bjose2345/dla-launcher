import { useId, useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";

import { usePresentation } from "../../preferences/PresentationProvider";
import { correctedTexts, type TextLine } from "./audioSubtitles";
import type { LineLanguage, SubtitleLineChange } from "./types";

const LABELS = { ja: "media.subtitles.japanese", en: "media.subtitles.english" } as const;
const LONGEST_TEXT = 1_000;

/**
 * A line of the Text tab being corrected (ADR 0118): its Japanese and its
 * English, empty where it has none yet. Enter saves, Shift+Enter breaks the
 * line and Escape leaves it as it was.
 */
export function AudioTextLineForm({ line, time, saving, failed, onSave, onCancel }: {
  line: TextLine;
  time: string;
  saving: boolean;
  failed: boolean;
  /** No changes when nothing was changed. */
  onSave: (changes: SubtitleLineChange[]) => void;
  onCancel: () => void;
}) {
  const { t } = usePresentation();
  const id = useId();
  const formRef = useRef<HTMLFormElement>(null);
  const languages: LineLanguage[] = line.texts?.ja ? ["ja", "en"] : ["en"];
  const [written, setWritten] = useState<Partial<Record<LineLanguage, string>>>(
    () => Object.fromEntries(languages.map((language) => [language, line.texts?.[language]?.text ?? ""])),
  );
  const changes = correctedTexts(line, written);

  useLayoutEffect(() => {
    const form = formRef.current;
    const main = line.rows.find((row) => !row.small)?.lang === "en" ? "en" : "ja";
    const field = form?.querySelector<HTMLTextAreaElement>(`textarea[lang="${main}"]`) ?? form?.querySelector("textarea");
    field?.focus({ preventScroll: true });
    field?.setSelectionRange(field.value.length, field.value.length);
    form?.scrollIntoView?.({ block: "nearest" });
    // Only as the form opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const save = () => {
    if (!saving && changes) onSave(changes);
  };
  const onKeyDown = (event: ReactKeyboardEvent<HTMLFormElement>) => {
    // An input method takes Enter and Escape for the word it is composing.
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (event.key === "Escape") {
      event.preventDefault();
      if (!saving) onCancel();
    } else if (event.key === "Enter" && !event.shiftKey && event.target instanceof HTMLTextAreaElement) {
      event.preventDefault();
      save();
    }
  };

  return (
    <form
      ref={formRef}
      className="audio-text-form"
      aria-label={t("media.subtitles.edit.line", { time })}
      onKeyDown={onKeyDown}
      onSubmit={(event) => {
        event.preventDefault();
        save();
      }}
    >
      <time>{time}</time>
      {languages.map((language) => (
        <label key={language} htmlFor={`${id}-${language}`}>
          <span>{t(LABELS[language])}</span>
          <textarea
            id={`${id}-${language}`}
            lang={language}
            rows={Math.max(1, (written[language] ?? "").split("\n").length)}
            maxLength={LONGEST_TEXT}
            readOnly={saving}
            value={written[language] ?? ""}
            onChange={(event) => {
              const text = event.target.value;
              setWritten((current) => ({ ...current, [language]: text }));
            }}
          />
        </label>
      ))}
      {failed ? <p role="alert">{t("media.subtitles.edit.failed")}</p> : null}
      <div className="audio-text-form-actions">
        <button type="button" className="app-button is-quiet" disabled={saving} onClick={onCancel}>
          {t("common.cancel")}
        </button>
        <button type="submit" className="app-button is-primary" disabled={saving || !changes}>
          {t("media.subtitles.edit.save")}
        </button>
      </div>
    </form>
  );
}

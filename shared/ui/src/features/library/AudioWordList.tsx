import { ArrowLeft, ArrowRight, Plus, X } from "lucide-react";
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type FocusEvent as ReactFocusEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
  type Ref,
} from "react";

import { usePresentation } from "../../preferences/PresentationProvider";
import { LONGEST_WORD, MOST_WORDS, withWord } from "./subtitleWords";
import type { SubtitleWord } from "./types";

const EMPTY: SubtitleWord = { japanese: "", english: "" };

/**
 * The work's word list in the Text tab (ADR 0119). A row is corrected in
 * place and kept with Enter or on leaving it; a row left with an empty side
 * goes back to what it was. Escape takes back what is being typed, then
 * leaves the list.
 */
export function AudioWordList({ words, failed, onSave, onBack, children }: {
  words: SubtitleWord[];
  failed: boolean;
  onSave: (words: SubtitleWord[]) => void;
  onBack: () => void;
  /** The job's progress and Translate again. */
  children?: ReactNode;
}) {
  const { t } = usePresentation();
  const rootRef = useRef<HTMLElement>(null);
  const addRef = useRef<HTMLInputElement>(null);
  const [added, setAdded] = useState(EMPTY);
  // A row left by a press on another row's button is kept first: both are
  // changes of the newest list, not of the one last rendered.
  const latest = useRef(words);
  useEffect(() => {
    latest.current = words;
  }, [words]);

  useLayoutEffect(() => {
    rootRef.current?.closest<HTMLElement>(".audio-player-panel")?.scrollTo?.({ top: 0 });
    addRef.current?.focus({ preventScroll: true });
  }, []);

  const save = (next: SubtitleWord[]) => {
    latest.current = next;
    onSave(next);
  };
  const add = (): boolean => {
    const next = withWord(latest.current, null, added);
    if (!next) return false;
    save(next);
    setAdded(EMPTY);
    return true;
  };

  const full = words.length >= MOST_WORDS;
  const addable = withWord(words, null, added) !== null;
  return (
    <section ref={rootRef} className="audio-words" aria-label={t("media.subtitles.words.title")}>
      <header>
        <button
          type="button"
          className="audio-words-icon"
          aria-label={t("common.back")}
          title={t("common.back")}
          onClick={() => {
            add();
            onBack();
          }}
          onKeyDown={(event) => {
            if (event.key !== "Escape") return;
            event.preventDefault();
            onBack();
          }}
        >
          <ArrowLeft aria-hidden="true" />
        </button>
        <h3>{t("media.subtitles.words.title")}</h3>
      </header>
      <p>{t("media.subtitles.words.help")}</p>
      <ul>
        {words.map((word, index) => (
          <WordRow
            key={index}
            word={word}
            onKeep={(written) => {
              const at = latest.current.findIndex((entry) => entry.japanese === word.japanese);
              const next = withWord(latest.current, at < 0 ? null : at, written);
              if (next) save(next);
              return next !== null;
            }}
            onRemove={() => {
              save(latest.current.filter((entry) => entry.japanese !== word.japanese));
              addRef.current?.focus({ preventScroll: true });
            }}
            onBack={onBack}
          />
        ))}
        <li className="audio-words-row is-new">
          <WordFields
            word={added}
            japaneseRef={addRef}
            onWrite={setAdded}
            onKeyDown={(event) => {
              if (event.key === "Enter") {
                event.preventDefault();
                if (add()) addRef.current?.focus();
              } else if (event.key === "Escape") {
                event.preventDefault();
                if (added.japanese || added.english) setAdded(EMPTY);
                else onBack();
              }
            }}
          />
          <button
            type="button"
            className="audio-words-icon"
            aria-label={t("media.subtitles.words.add")}
            title={t("media.subtitles.words.add")}
            disabled={!addable}
            onClick={() => {
              add();
              addRef.current?.focus();
            }}
          >
            <Plus aria-hidden="true" />
          </button>
        </li>
      </ul>
      {full ? <p role="status">{t("media.subtitles.words.full", { count: MOST_WORDS })}</p> : null}
      {failed ? <p role="alert">{t("media.subtitles.words.failed")}</p> : null}
      {children}
    </section>
  );
}

function WordRow({ word, onKeep, onRemove, onBack }: {
  word: SubtitleWord;
  /** False when what was written cannot be kept. */
  onKeep: (written: SubtitleWord) => boolean;
  onRemove: () => void;
  onBack: () => void;
}) {
  const { t } = usePresentation();
  const { japanese, english } = word;
  const [written, setWritten] = useState(word);
  useEffect(() => setWritten({ japanese, english }), [english, japanese]);
  const changed = written.japanese !== japanese || written.english !== english;

  const keep = () => {
    if (changed && !onKeep(written)) setWritten(word);
  };
  const remove = t("media.subtitles.words.remove", { word: japanese });
  return (
    <li
      className="audio-words-row"
      onBlur={(event: ReactFocusEvent<HTMLLIElement>) => {
        const next = event.relatedTarget;
        if (!(next instanceof Node && event.currentTarget.contains(next))) keep();
      }}
    >
      <WordFields
        word={written}
        onWrite={setWritten}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            keep();
          } else if (event.key === "Escape") {
            event.preventDefault();
            if (changed) setWritten(word);
            else onBack();
          }
        }}
      />
      <button type="button" className="audio-words-icon" aria-label={remove} title={remove} onClick={onRemove}>
        <X aria-hidden="true" />
      </button>
    </li>
  );
}

function WordFields({ word, japaneseRef, onWrite, onKeyDown }: {
  word: SubtitleWord;
  japaneseRef?: Ref<HTMLInputElement>;
  onWrite: (word: SubtitleWord) => void;
  onKeyDown: (event: ReactKeyboardEvent<HTMLInputElement>) => void;
}) {
  const { t } = usePresentation();
  const onKey = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    // An input method takes Enter and Escape for the word it is composing.
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    onKeyDown(event);
  };
  return (
    <>
      <input
        ref={japaneseRef}
        type="text"
        lang="ja"
        aria-label={t("media.subtitles.japanese")}
        placeholder={t("media.subtitles.japanese")}
        maxLength={LONGEST_WORD}
        autoComplete="off"
        spellCheck={false}
        value={word.japanese}
        onChange={(event) => onWrite({ ...word, japanese: event.target.value })}
        onKeyDown={onKey}
      />
      <ArrowRight aria-hidden="true" />
      <input
        type="text"
        lang="en"
        aria-label={t("media.subtitles.english")}
        placeholder={t("media.subtitles.english")}
        maxLength={LONGEST_WORD}
        autoComplete="off"
        spellCheck={false}
        value={word.english}
        onChange={(event) => onWrite({ ...word, english: event.target.value })}
        onKeyDown={onKey}
      />
    </>
  );
}

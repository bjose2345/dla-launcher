import { Cpu, Download, FileText, LoaderCircle, Pencil } from "lucide-react";
import { Fragment, memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";

import type { MessageKey } from "../../i18n/catalogs";
import { pluralText } from "../../i18n/pluralText";
import { usePresentation } from "../../preferences/PresentationProvider";
import { AudioTextLineForm } from "./AudioTextLineForm";
import { AudioWordList } from "./AudioWordList";
import { lineEdited, undoneTexts, type SubtitleSource, type TextLine } from "./audioSubtitles";
import { formatPlaybackTime } from "./audioPlayer";
import { useKeepChangesQuestion } from "./KeepChangesDialog";
import { scrollBehavior } from "./readerControls";
import type { CorrectionsAnswer, MadeSubtitlesView, MakingProblem, SubtitleLineChange, SubtitleWord } from "./types";
import type { LineCorrection, LineCorrections, SubtitlePackOffer, SubtitleWords } from "./useAudioSubtitles";

/** How long a scroll by hand keeps the list from following the voice. */
export const FOLLOW_PAUSE_MS = 4_000;
const SCROLL_KEYS = new Set(["ArrowDown", "ArrowUp", "PageDown", "PageUp", "Home", "End", " "]);

const PACK_FAILURES = {
  unavailable: "media.subtitles.pack.unavailable",
  refused: "media.subtitles.pack.forElite",
  signedOut: "media.subtitles.pack.signIn",
} as const;

const MAKING_FAILURES: Record<MakingProblem, MessageKey> = {
  no_speech_server: "media.subtitles.made.speechUnreachable",
  speech_unreachable: "media.subtitles.made.speechUnreachable",
  speech_reply: "media.subtitles.made.speechReply",
  translator: "media.subtitles.made.translatorUnreachable",
  files: "media.subtitles.made.failed",
  other: "media.subtitles.made.failed",
};

/** The Text tab's part in making subtitles with the player's AI (ADR 0112). */
export interface MadeSubtitlesPanel {
  view: MadeSubtitlesView | null;
  /** Make is offered: a speech server is set, and the track has no subtitles and no pack to get. */
  offer: boolean;
  /** A request failed before the job could tell why. */
  failed: boolean;
  onMake: () => void;
  onPause: () => void;
  onResume: () => void;
  onCancel: () => void;
  onTranslateAgain: () => void;
}

/** A line in the player's hands: the lines stay as they were when it opened. */
interface EditedLine {
  index: number;
  lines: TextLine[];
  track: LineCorrections["track"];
  /** The correction asked for, until it is answered. */
  asked: string | null;
}

let correctionsAsked = 0;

/**
 * The Text tab (ADR 0110): every line of the track with its time. The line
 * showing is marked and kept in view, unless the listener has just scrolled
 * the list; a line pressed starts the track from it. Above the lines, the
 * work's subtitle pack when it can be got (ADR 0111), and making subtitles
 * with the player's AI (ADR 0112). A line can be corrected in place, which
 * holds the list still until it is saved or left (ADR 0118). The word list
 * for the player's AI takes the lines' place while it is open (ADR 0119).
 */
export function AudioTextPanel({
  lines,
  showing,
  disabled,
  onSeek,
  otherVersion = false,
  pack = null,
  onGetPack,
  made = null,
  source = null,
  corrections = null,
  onCorrect,
  onCloseNote,
  words = null,
  onSaveWords,
}: {
  lines: TextLine[];
  showing: number;
  disabled: boolean;
  onSeek: (startMs: number) => void;
  /** The work's subtitle pack is kept but is for another version of this track. */
  otherVersion?: boolean;
  pack?: SubtitlePackOffer | null;
  onGetPack?: (corrections: CorrectionsAnswer | null) => void;
  made?: MadeSubtitlesPanel | null;
  /** Where the lines come from. */
  source?: SubtitleSource | null;
  /** The player's corrections; without them lines cannot be corrected. */
  corrections?: LineCorrections | null;
  onCorrect?: (request: LineCorrection) => void;
  onCloseNote?: () => void;
  /** The work's word list (ADR 0119), for subtitles made on this PC. */
  words?: SubtitleWords | null;
  onSaveWords?: (words: SubtitleWord[]) => void;
}) {
  const { locale, t } = usePresentation();
  const listRef = useRef<HTMLOListElement>(null);
  const pausedUntilRef = useRef(0);
  const [resumed, setResumed] = useState(0);
  const { ask: askKeepChanges, question: keepChanges } = useKeepChangesQuestion(corrections?.count ?? 0);
  const track = corrections?.track ?? null;

  const [opened, setOpened] = useState<EditedLine | null>(null);
  const editing = opened && opened.track.sessionId === track?.sessionId ? opened : null;
  const answer = corrections?.answer ?? null;
  const answered = editing?.asked != null && answer?.id === editing.asked;
  const failed = answered && !answer?.saved;
  const shown = editing?.lines ?? lines;
  const active = editing && editing.lines !== lines ? -1 : showing;
  const edited = useMemo(() => shown.filter(lineEdited).length, [shown]);

  const leave = useCallback(() => {
    pausedUntilRef.current = 0;
    setOpened(null);
  }, []);
  useEffect(() => {
    if (answered && !failed) leave();
  }, [answered, failed, leave]);

  // The list is opened for a work and changes only what is made here: lines
  // of a pack or a file bring the lines back.
  const work = made?.view?.installationId ?? null;
  const [listOf, setListOf] = useState<string | null>(null);
  const listing = words !== null && work !== null && listOf === work && (source === null || source.origin === "made");
  const wordsRef = useRef<HTMLButtonElement>(null);
  const listedRef = useRef(false);
  useLayoutEffect(() => {
    if (listedRef.current && !listing) wordsRef.current?.focus({ preventScroll: true });
    listedRef.current = listing;
  }, [listing]);
  const wordsButton = words && work !== null ? (
    <button
      ref={wordsRef}
      type="button"
      className="audio-text-words"
      disabled={editing !== null}
      onClick={() => {
        pausedUntilRef.current = 0;
        setListOf(work);
      }}
    >
      {words.entries.length > 0
        ? t("media.subtitles.words.openCount", { count: words.entries.length })
        : t("media.subtitles.words.open")}
    </button>
  ) : null;

  // Out of the form, the focus goes back to the line it was opened on.
  const leftRef = useRef<EditedLine | null>(null);
  useLayoutEffect(() => {
    const left = leftRef.current;
    leftRef.current = editing;
    if (!left || editing || left.track.ordinal !== track?.ordinal) return;
    if (document.activeElement && document.activeElement !== document.body) return;
    listRef.current?.children[left.index]?.querySelector<HTMLElement>(".audio-text-pencil")?.focus({ preventScroll: true });
  }, [editing, track]);

  const correct = (at: LineCorrections["track"], changes: SubtitleLineChange[]): string => {
    correctionsAsked += 1;
    const id = `${Date.now()}-${correctionsAsked}`;
    onCorrect?.({ id, sessionId: at.sessionId, ordinal: at.ordinal, changes });
    return id;
  };

  const actions: RowActions = {
    seek: onSeek,
    moveFocus: (event, index) => {
      const next = event.key === "ArrowDown" ? index + 1 : event.key === "ArrowUp" ? index - 1 : null;
      if (next === null || next < 0 || next >= shown.length) return;
      event.preventDefault();
      listRef.current?.children[next]?.querySelector<HTMLElement>(".audio-text-line")?.focus();
    },
    edit: (index) => {
      if (track) setOpened({ index, lines: shown, track, asked: null });
    },
    undo: (line) => {
      if (track) correct(track, undoneTexts(line));
    },
  };
  const actionsRef = useRef(actions);
  actionsRef.current = actions;

  useEffect(() => {
    const container = listRef.current?.closest<HTMLElement>(".audio-player-panel");
    if (!container) return;
    let timer: number | undefined;
    const pause = () => {
      pausedUntilRef.current = Date.now() + FOLLOW_PAUSE_MS;
      window.clearTimeout(timer);
      timer = window.setTimeout(() => setResumed((count) => count + 1), FOLLOW_PAUSE_MS);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (SCROLL_KEYS.has(event.key)) pause();
    };
    const onPointerDown = (event: PointerEvent) => {
      if (event.target === container) pause();
    };
    container.addEventListener("wheel", pause, { passive: true });
    container.addEventListener("touchmove", pause, { passive: true });
    container.addEventListener("keydown", onKeyDown);
    container.addEventListener("pointerdown", onPointerDown);
    return () => {
      window.clearTimeout(timer);
      container.removeEventListener("wheel", pause);
      container.removeEventListener("touchmove", pause);
      container.removeEventListener("keydown", onKeyDown);
      container.removeEventListener("pointerdown", onPointerDown);
    };
  }, []);

  useEffect(() => {
    if (editing || showing < 0 || Date.now() < pausedUntilRef.current) return;
    const container = listRef.current?.closest<HTMLElement>(".audio-player-panel");
    const row = listRef.current?.children[showing];
    if (!container || !(row instanceof HTMLElement)) return;
    const box = container.getBoundingClientRect();
    const line = row.getBoundingClientRect();
    const offset = line.top - box.top - (box.height - line.height) / 2;
    if (Math.abs(offset) < 1) return;
    container.scrollTo?.({ top: container.scrollTop + offset, behavior: scrollBehavior() });
  }, [editing, lines, listing, resumed, showing]);

  const offer = pack ? (
    <div className="audio-text-pack" aria-live="polite">
      {pack === "getting" ? (
        <p role="status"><LoaderCircle className="app-spin" aria-hidden="true" />{t("media.subtitles.pack.getting")}</p>
      ) : (
        <>
          <p role={pack === "offer" ? undefined : "alert"}>
            {t(
              pack !== "offer"
                ? PACK_FAILURES[pack]
                : made?.view?.state
                  ? "media.subtitles.made.better"
                  : "media.subtitles.pack.available",
            )}
          </p>
          {pack === "offer" || pack === "unavailable" ? (
            <button type="button" className="app-button is-primary" onClick={() => onGetPack && askKeepChanges(onGetPack)}>
              {t("media.subtitles.pack.get")}
            </button>
          ) : null}
        </>
      )}
    </div>
  ) : null;

  const making = made ? <MadeSubtitlesBlock made={made} words={wordsButton} /> : null;
  const makingShown = Boolean(made && (made.offer || made.failed || (made.view?.state ?? "ready") !== "ready"));

  const lost = corrections?.lost ?? 0;
  const note = lost > 0 ? (
    <div className="audio-text-pack">
      <p role="status">{pluralText(t, locale, lost, "media.subtitles.keep.lostOne", "media.subtitles.keep.lost")}</p>
      <button type="button" className="app-button is-quiet" onClick={onCloseNote}>{t("notice.close")}</button>
    </div>
  ) : null;

  if (listing) {
    return (
      <>
        {keepChanges}
        {note}
        <AudioWordList
          words={words.entries}
          failed={words.failed}
          onSave={(next) => onSaveWords?.(next)}
          onBack={() => setListOf(null)}
        >
          {made && !made.offer ? making : null}
          {made ? <TranslateAgain made={made} /> : null}
        </AudioWordList>
      </>
    );
  }

  if (shown.length === 0) {
    return (
      <>
        {keepChanges}
        {note}
        {offer}
        {making}
        {(offer || makingShown) && !otherVersion ? null : (
          <p className="audio-text-empty">{t(otherVersion ? "media.subtitles.otherVersion" : "media.subtitles.none")}</p>
        )}
      </>
    );
  }

  return (
    <>
      {keepChanges}
      {note}
      {offer}
      {making}
      {source ? (
        <SourceLine
          source={source}
          edited={edited}
          addsEnglish={source.origin === "made" && made?.view?.japaneseOnly === true && !made.view.translatorReady}
          words={source.origin === "made" ? wordsButton : null}
        />
      ) : null}
      <ol ref={listRef} className="audio-text-lines">
        {shown.map((line, index) => (
          <AudioTextRow
            key={`${line.startMs}:${index}`}
            line={line}
            index={index}
            active={index === active}
            disabled={disabled}
            correctable={track !== null}
            undoable={!disabled && editing === null}
            form={editing?.index === index ? (
              <AudioTextLineForm
                line={line}
                time={formatPlaybackTime(line.startMs / 1_000)}
                saving={editing.asked !== null && !answered}
                failed={failed}
                onCancel={leave}
                onSave={(changes) => {
                  if (changes.length === 0) leave();
                  else setOpened({ ...editing, asked: correct(editing.track, changes) });
                }}
              />
            ) : null}
            actionsRef={actionsRef}
          />
        ))}
      </ol>
    </>
  );
}

interface RowActions {
  seek: (startMs: number) => void;
  moveFocus: (event: ReactKeyboardEvent<HTMLButtonElement>, index: number) => void;
  edit: (index: number) => void;
  undo: (line: TextLine) => void;
}

/** Memoised: `showing` moves several times a second over thousands of lines. */
const AudioTextRow = memo(function AudioTextRow({
  line,
  index,
  active,
  disabled,
  correctable,
  undoable,
  form,
  actionsRef,
}: {
  line: TextLine;
  index: number;
  active: boolean;
  disabled: boolean;
  correctable: boolean;
  undoable: boolean;
  /** The line in the player's hands, in place of its text. */
  form: ReactNode;
  actionsRef: { readonly current: RowActions };
}) {
  const { t } = usePresentation();
  if (form) return <li>{form}</li>;
  const time = formatPlaybackTime(line.startMs / 1_000);
  const editLabel = t("media.subtitles.edit.line", { time });
  return (
    <li className={line.texts && correctable ? "is-editable" : undefined}>
      <button
        type="button"
        className={active ? "audio-text-line is-active" : "audio-text-line"}
        aria-current={active ? "true" : undefined}
        disabled={disabled}
        onClick={() => actionsRef.current.seek(line.startMs)}
        onKeyDown={(event) => actionsRef.current.moveFocus(event, index)}
      >
        <time>{time}</time>
        <span>
          {line.rows.map((row, at) => {
            const Text = row.small ? "small" : "span";
            return (
              <Fragment key={at}>
                <Text lang={row.lang ?? undefined}>{row.text}</Text>
                {row.reading ? <small lang="ja-Latn">{row.reading}</small> : null}
              </Fragment>
            );
          })}
        </span>
      </button>
      {line.texts && correctable ? (
        <button
          type="button"
          className="audio-text-pencil"
          aria-label={editLabel}
          title={editLabel}
          disabled={disabled}
          onClick={() => actionsRef.current.edit(index)}
        >
          <Pencil aria-hidden="true" />
        </button>
      ) : null}
      {correctable && lineEdited(line) ? (
        <p className="audio-text-edited">
          <span>{t("media.subtitles.edit.edited")}</span>
          <button
            type="button"
            className="audio-text-undo"
            aria-label={t("media.subtitles.edit.undoLine", { time })}
            disabled={!undoable}
            onClick={() => actionsRef.current.undo(line)}
          >
            {t("media.subtitles.edit.undo")}
          </button>
        </p>
      ) : null}
    </li>
  );
});

const SOURCE_ICONS = { made: Cpu, pack: Download, file: FileText } as const;

/** Where the lines come from, how many the player corrected, and the way to the word list. */
function SourceLine({ source, edited, addsEnglish, words }: {
  source: SubtitleSource;
  edited: number;
  /** Only the Japanese was made: no translator was set. */
  addsEnglish: boolean;
  words: ReactNode;
}) {
  const { locale, t } = usePresentation();
  const Icon = SOURCE_ICONS[source.origin];
  const from = source.origin === "pack"
    ? t("media.subtitles.source.pack")
    : source.origin === "file"
      ? t("media.subtitles.source.file")
      : source.name
        ? t("media.subtitles.source.madeWith", { name: source.name })
        : t("media.subtitles.source.made");
  return (
    <div className="audio-text-source">
      <Icon aria-hidden="true" />
      <p>
        {from}
        {edited > 0
          ? ` · ${pluralText(t, locale, edited, "media.subtitles.source.editedOne", "media.subtitles.source.edited")}`
          : null}
        {addsEnglish ? <small>{t("media.subtitles.source.addsEnglish")}</small> : null}
      </p>
      {words}
    </div>
  );
}

/** Translate again, once the work is not being made; off without a translator. */
function TranslateAgain({ made }: { made: MadeSubtitlesPanel }) {
  const { t } = usePresentation();
  const { view } = made;
  const rests = view?.state === "ready" || ((view?.state === "paused" || view?.state === "failed") && !view.pausing);
  if (!view || !rests || (view.done === 0 && !view.japaneseOnly && !view.translatingAgain)) return null;
  return (
    <div className="audio-words-again">
      <button
        type="button"
        className="app-button is-quiet"
        disabled={!view.translatorReady}
        onClick={made.onTranslateAgain}
      >
        {t("media.subtitles.words.again")}
      </button>
      <small>{t(view.translatorReady ? "media.subtitles.words.againHelp" : "translation.needsTranslatorTitle")}</small>
    </div>
  );
}

/**
 * Make, the job's progress with Pause and Cancel, or a failure with Try
 * again; nothing once the subtitles are made.
 */
function MadeSubtitlesBlock({ made, words }: { made: MadeSubtitlesPanel; words: ReactNode }) {
  const { t } = usePresentation();
  const { view } = made;
  const state = view?.state ?? null;

  if (made.failed || state === "failed") {
    const problem = made.failed ? "other" : view?.problem ?? "other";
    return (
      <div className="audio-text-made" aria-live="polite">
        <p role="alert">{t(MAKING_FAILURES[problem])}</p>
        <div className="audio-text-made-actions">
          <button
            type="button"
            className="app-button is-primary"
            onClick={state === null || made.offer ? made.onMake : made.onResume}
          >
            {t("media.subtitles.made.tryAgain")}
          </button>
          {state !== null && !made.offer ? (
            <button type="button" className="app-button is-quiet" onClick={made.onCancel}>
              {t("media.subtitles.made.cancel")}
            </button>
          ) : null}
        </div>
      </div>
    );
  }

  if (state === null || (state === "ready" && made.offer)) {
    if (!made.offer || !view) return null;
    return (
      <div className="audio-text-made" aria-live="polite">
        <p>{t("media.subtitles.made.offer")}</p>
        <small>{t(view.translatorReady ? "media.subtitles.made.offerHelp" : "media.subtitles.made.offerJapanese")}</small>
        <div className="audio-text-made-actions">
          <button type="button" className="app-button is-primary" onClick={made.onMake}>
            {t("media.subtitles.made.make")}
          </button>
          {words}
        </div>
      </div>
    );
  }

  if (state === "ready") return null;

  const tracks = view?.tracks ?? 0;
  const done = Math.min(view?.done ?? 0, tracks);
  const paused = state === "paused";
  const pausing = view?.pausing === true;
  const heading = paused
    ? t("media.subtitles.made.paused", { done, tracks })
    : pausing
      ? t("media.subtitles.made.pausing")
      : state === "waiting"
        ? t(view?.speechBusy ? "media.subtitles.made.busy" : "media.subtitles.made.waiting")
        : view && view.track > 0
          ? t(view.translatingAgain ? "media.subtitles.made.translatingAgain" : "media.subtitles.made.making", {
              track: view.track,
              tracks,
            })
          : t("media.subtitles.made.makingStart");
  return (
    <div className="audio-text-made" aria-live="polite">
      <p role="status">
        {paused ? null : <LoaderCircle className="app-spin" aria-hidden="true" />}
        {heading}
      </p>
      <div
        className="audio-text-made-bar"
        role="progressbar"
        aria-label={t("media.subtitles.made.progress")}
        aria-valuemin={0}
        aria-valuemax={tracks}
        aria-valuenow={done}
      >
        <span style={{ width: tracks > 0 ? `${(done / tracks) * 100}%` : "0%" }} />
      </div>
      {state === "making" && view?.step && !pausing && !view.translatingAgain ? (
        <small>{t(view.step === "listening" ? "media.subtitles.made.listening" : "media.subtitles.made.translating")}</small>
      ) : null}
      <div className="audio-text-made-actions">
        {paused ? (
          <button type="button" className="app-button is-primary" onClick={made.onResume}>
            {t("media.subtitles.made.resume")}
          </button>
        ) : (
          <button type="button" className="app-button is-quiet" disabled={pausing} onClick={made.onPause}>
            {t("media.subtitles.made.pause")}
          </button>
        )}
        <button type="button" className="app-button is-quiet" onClick={made.onCancel}>
          {t("media.subtitles.made.cancel")}
        </button>
      </div>
    </div>
  );
}

import {
  browserStorage,
  readStoredRecord,
  writeStoredJson,
  type PreferenceStorage,
} from "../../preferences/browserStorage";
import type { LineLanguage, SubtitleCue, SubtitleLineChange, SubtitleTrack } from "./types";

/**
 * The audio page's subtitles (ADR 0110). A choice is "off", "both", or one
 * track by its key: its language, or `label:<label>` for a track whose
 * language is not known. One setting for every work.
 */
export type SubtitleChoice = string;

/** How a Japanese line is written: as in the track, in romaji, or both. */
export type JapaneseScript = "kanji" | "romaji" | "kanjiRomaji";

const LINE_LANGUAGES: readonly LineLanguage[] = ["ja", "en"];
export const JAPANESE_SCRIPTS: readonly JapaneseScript[] = ["kanji", "romaji", "kanjiRomaji"];

export interface AudioSubtitleSetting {
  /** What the listener last picked; null until they pick. */
  choice: SubtitleChoice | null;
  /** The language under the Japanese with "Both": the last other one picked. */
  other: string | null;
  script: JapaneseScript;
}

export interface SubtitleView {
  choice: SubtitleChoice;
  /** The line's text: the one language picked, or the other one with "Both". */
  main: SubtitleTrack | null;
  /** The Japanese shown small above, with "Both". */
  japanese: SubtitleTrack | null;
}

const STORAGE_KEY = "dla-launcher:audio-subtitles:v1";
/** How many earlier cues may still be showing when a later one starts. */
const OVERLAP_LOOKBACK = 16;
const NOTHING: SubtitleView = { choice: "off", main: null, japanese: null };

export function readAudioSubtitleSetting(
  storage: PreferenceStorage | undefined = browserStorage(),
): AudioSubtitleSetting {
  const stored = readStoredRecord(STORAGE_KEY, storage);
  const text = (value: unknown) => (typeof value === "string" && value.length > 0 ? value : null);
  const script = JAPANESE_SCRIPTS.find((candidate) => candidate === stored.script) ?? "kanji";
  return { choice: text(stored.choice), other: text(stored.other), script };
}

export function writeAudioSubtitleSetting(
  setting: AudioSubtitleSetting,
  storage: PreferenceStorage | undefined = browserStorage(),
): void {
  writeStoredJson(STORAGE_KEY, setting, storage);
}

export function subtitleKey(track: SubtitleTrack): string {
  return track.language ?? `label:${track.label.toLowerCase()}`;
}

/** Off, then Japanese, English and any other language the track has, then Both. */
export function subtitleChoices(tracks: readonly SubtitleTrack[]): SubtitleChoice[] {
  if (tracks.length === 0) return [];
  const keys = tracks.map(subtitleKey);
  const languages = [
    ...keys.filter((key) => key === "ja"),
    ...keys.filter((key) => key === "en"),
    ...keys.filter((key) => key !== "ja" && key !== "en"),
  ];
  const both = keys.includes("ja") && keys.some((key) => key !== "ja");
  return ["off", ...languages, ...(both ? ["both"] : [])];
}

/**
 * What a track shows for the setting. A language the track does not have
 * falls back to English, then to its first language; nothing turns them off
 * but the listener's own choice.
 */
export function subtitleView(setting: AudioSubtitleSetting, tracks: readonly SubtitleTrack[]): SubtitleView {
  if (tracks.length === 0 || setting.choice === "off") return NOTHING;
  const byKey = new Map(tracks.map((track) => [subtitleKey(track), track]));
  const japanese = byKey.get("ja") ?? null;
  const fallback = byKey.get("en") ?? tracks[0] ?? null;
  if (setting.choice === "both" && japanese) {
    const other = (setting.other !== "ja" && setting.other ? byKey.get(setting.other) : undefined)
      ?? byKey.get("en")
      ?? tracks.find((track) => track !== japanese);
    if (other) return { choice: "both", main: other, japanese };
  }
  const picked = setting.choice && setting.choice !== "both" ? byKey.get(setting.choice) : undefined;
  const shown = picked ?? fallback;
  return shown ? { choice: subtitleKey(shown), main: shown, japanese: null } : NOTHING;
}

/** The Text tab's lines follow the choice; while it is off, the language it would show. */
export function textView(setting: AudioSubtitleSetting, tracks: readonly SubtitleTrack[]): SubtitleView {
  const view = subtitleView(setting, tracks);
  return view.choice === "off" ? subtitleView({ ...setting, choice: setting.other }, tracks) : view;
}

/** Where the lines shown come from; `name` is the model that heard them, when it is known. */
export interface SubtitleSource {
  origin: SubtitleTrack["origin"];
  name: string | null;
}

/** The source of the lines of a view: of several, the one that says most. */
export function subtitleSource(view: SubtitleView, madeWith: string | null): SubtitleSource | null {
  const origins = [view.main?.origin, view.japanese?.origin];
  const origin = (["made", "pack", "file"] as const).find((candidate) => origins.includes(candidate));
  return origin ? { origin, name: origin === "made" ? madeWith : null } : null;
}

export function chooseSubtitles(setting: AudioSubtitleSetting, choice: SubtitleChoice): AudioSubtitleSetting {
  const language = choice !== "off" && choice !== "both" && choice !== "ja";
  return { ...setting, choice, other: language ? choice : setting.other };
}

/** Whether the tracks have Japanese with romaji, so how it is written is a choice. */
export function hasRomaji(tracks: readonly SubtitleTrack[]): boolean {
  return tracks.some((track) => track.language === "ja" && track.cues.some((cue) => Boolean(cue.romaji)));
}

export function nextSubtitleChoice(choices: readonly SubtitleChoice[], current: SubtitleChoice): SubtitleChoice {
  if (choices.length === 0) return current;
  return choices[(Math.max(0, choices.indexOf(current)) + 1) % choices.length] ?? current;
}

export type CueTime = Pick<SubtitleCue, "startMs" | "endMs">;

/** The index of the last cue started at or before `milliseconds`, or -1. */
export function startedCueIndex(cues: readonly CueTime[], milliseconds: number): number {
  let low = 0;
  let high = cues.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if ((cues[middle]?.startMs ?? 0) <= milliseconds) low = middle + 1;
    else high = middle;
  }
  return low - 1;
}

/** The cue showing at `milliseconds`: of those started and not ended, the one started last; -1 when none. */
export function activeCueIndex(cues: readonly CueTime[], milliseconds: number): number {
  const started = startedCueIndex(cues, milliseconds);
  for (let index = started; index >= 0 && started - index < OVERLAP_LOOKBACK; index -= 1) {
    if ((cues[index]?.endMs ?? 0) > milliseconds) return index;
  }
  return -1;
}

/** One text of a line: its Japanese small above the main text with "Both", or the main text. */
export interface SubtitleRow {
  text: string;
  lang: string | null;
  small: boolean;
  /** With "Kanji + romaji": the romaji, small under the text. */
  reading: string | null;
}

/**
 * The rows of a line for the cues showing: with "Both" the Japanese small
 * above the other language, else the one language. A Japanese text is
 * written as the setting says; a cue with no romaji stays as written. A line
 * not translated yet is its Japanese alone.
 */
export function subtitleRows(
  view: SubtitleView,
  script: JapaneseScript,
  main: SubtitleCue | null | undefined,
  japanese: SubtitleCue | null | undefined,
): SubtitleRow[] {
  if (main?.untranslated) return [japaneseRow(main, script, false)];
  const rows: SubtitleRow[] = [];
  if (view.japanese && japanese) rows.push(japaneseRow(japanese, script, true));
  if (main) {
    const language = view.main?.language ?? null;
    rows.push(language === "ja" ? japaneseRow(main, script, false) : { text: main.text, lang: language, small: false, reading: null });
  }
  return rows;
}

function japaneseRow(cue: SubtitleCue, script: JapaneseScript, small: boolean): SubtitleRow {
  const romaji = cue.romaji || null;
  if (script === "romaji" && romaji) return { text: romaji, lang: "ja-Latn", small, reading: null };
  return { text: cue.text, lang: "ja", small, reading: script === "kanjiRomaji" ? romaji : null };
}

/** One text of a line as the player can correct it (ADR 0118). */
export interface LineText {
  startMs: number;
  text: string;
  edited: boolean;
}

export interface TextLine {
  startMs: number;
  endMs: number;
  rows: SubtitleRow[];
  /** What can be corrected in it, whatever language shows; absent where nothing can. */
  texts?: Partial<Record<LineLanguage, LineText>>;
}

/**
 * The Text tab's lines: those of the main track and, with "Both", the
 * Japanese ones it has nothing for. Of the tracks given, each line carries
 * its Japanese and English to correct.
 */
export function textLines(
  view: SubtitleView,
  script: JapaneseScript,
  tracks: readonly SubtitleTrack[],
): TextLine[] {
  const cues = view.main?.cues ?? [];
  const small = view.japanese?.cues ?? [];
  const language = view.main?.language;
  const correctable = language === "ja" || language === "en";
  const japanese = correctable ? tracks.find((track) => track.language === "ja")?.cues ?? [] : [];
  const english = correctable ? tracks.find((track) => track.language === "en")?.cues ?? [] : [];
  const line = (cue: SubtitleCue, rows: SubtitleRow[], textLanguage = language): TextLine => {
    const spoken = textLanguage === "ja" ? cue : mostOverlapping(japanese, cue);
    // Of English timed apart from the Japanese, only the line's own.
    const near = spoken && textLanguage === "ja" ? mostOverlapping(english, spoken) : null;
    const own = textLanguage === "en" ? cue : near && mostOverlapping(japanese, near) === spoken ? near : null;
    const translated = own?.untranslated ? null : own;
    const texts = correctable && (spoken || translated)
      ? { ...(spoken ? { ja: lineText(spoken) } : {}), ...(translated ? { en: lineText(translated) } : {}) }
      : undefined;
    return { startMs: cue.startMs, endMs: cue.endMs, rows, ...(texts ? { texts } : {}) };
  };
  const lines = cues.map((cue) => line(cue, subtitleRows(view, script, cue, mostOverlapping(small, cue))));
  const alone = small.filter((cue) => mostOverlapping(cues, cue) === null);
  if (alone.length === 0) return lines;
  return [...lines, ...alone.map((cue) => line(cue, [japaneseRow(cue, script, false)], "ja"))]
    .sort((left, right) => left.startMs - right.startMs);
}

function lineText({ startMs, text, edited }: SubtitleCue): LineText {
  return { startMs, text, edited: edited === true };
}

export function lineEdited(line: TextLine): boolean {
  return line.texts?.ja?.edited === true || line.texts?.en?.edited === true;
}

/** The changes that bring the originals of a corrected line back. */
export function undoneTexts({ texts = {} }: TextLine): SubtitleLineChange[] {
  return LINE_LANGUAGES.flatMap((language) => {
    const text = texts[language];
    return text?.edited ? [{ language, startMs: text.startMs, was: text.text, text: null }] : [];
  });
}

/**
 * The changes from a line to what the player wrote for it, or null where a
 * text was emptied that has an original to show. Emptying a corrected text
 * brings its original back.
 */
export function correctedTexts(
  { texts = {} }: TextLine,
  written: Partial<Record<LineLanguage, string>>,
): SubtitleLineChange[] | null {
  const changes: SubtitleLineChange[] = [];
  for (const language of LINE_LANGUAGES) {
    const text = texts[language];
    const now = written[language]?.trim();
    if (now === undefined || now === (text?.text.trim() ?? "")) continue;
    if (now === "" && !text?.edited) return null;
    const startMs = text?.startMs ?? texts.ja?.startMs;
    if (startMs === undefined) continue;
    changes.push({ language, startMs, was: text?.text ?? null, text: now === "" ? null : now });
  }
  return changes;
}

function mostOverlapping(cues: readonly SubtitleCue[], target: SubtitleCue): SubtitleCue | null {
  let best: SubtitleCue | null = null;
  let bestOverlap = 0;
  for (let index = Math.max(0, startedCueIndex(cues, target.startMs) - OVERLAP_LOOKBACK); index < cues.length; index += 1) {
    const cue = cues[index];
    if (!cue || cue.startMs >= target.endMs) break;
    const overlap = Math.min(cue.endMs, target.endMs) - Math.max(cue.startMs, target.startMs);
    if (overlap > bestOverlap) {
      best = cue;
      bestOverlap = overlap;
    }
  }
  return best;
}

import type { SubtitleWord } from "./types";

/** As the backend keeps the list (ADR 0119). */
export const MOST_WORDS = 100;
export const LONGEST_WORD = 60;

const oneLine = (text: string) => text.replace(/\s+/gu, " ").trim();

/**
 * The list with a word added, or written over the one at `index`; null when
 * a side is empty or the list is full. A Japanese word stands once: the one
 * written last takes the place of the other.
 */
export function withWord(words: SubtitleWord[], index: number | null, written: SubtitleWord): SubtitleWord[] | null {
  const word = { japanese: oneLine(written.japanese), english: oneLine(written.english) };
  if (!word.japanese || !word.english) return null;
  const at = index ?? words.findIndex((entry) => entry.japanese === word.japanese);
  if (at < 0) return words.length < MOST_WORDS ? [...words, word] : null;
  return words
    .map((entry, place) => (place === at ? word : entry))
    .filter((entry, place) => place === at || entry.japanese !== word.japanese);
}

/** A word list from the drawer's window, or null for anything else. */
export function readSubtitleWords(value: unknown): SubtitleWord[] | null {
  if (!Array.isArray(value) || value.length > MOST_WORDS) return null;
  const words: SubtitleWord[] = [];
  for (const entry of value as unknown[]) {
    if (typeof entry !== "object" || entry === null) return null;
    const { japanese, english } = entry as Record<string, unknown>;
    if (typeof japanese !== "string" || typeof english !== "string") return null;
    if (japanese.length > LONGEST_WORD * 2 || english.length > LONGEST_WORD * 2) return null;
    words.push({ japanese, english });
  }
  return words;
}

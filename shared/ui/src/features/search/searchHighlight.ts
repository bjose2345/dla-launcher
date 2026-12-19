export interface HighlightPart {
  text: string;
  marked: boolean;
}

/**
 * Splits a shown name into parts, marking every place a typed word occurs.
 * Case, full-width letters and katakana against hiragana are ignored, the
 * same folding the suggestions match with; one folded character stands for
 * each shown one, so marks land on the original letters.
 */
export function highlightParts(label: string, typed: string): HighlightPart[] {
  const characters = Array.from(label);
  const folded = characters.map(foldCharacter);
  const marked = characters.map(() => false);
  const words = typed.split(/\s+/u).filter(Boolean).map((word) => Array.from(word).map(foldCharacter));
  for (const word of words) {
    for (let start = 0; start + word.length <= folded.length; start += 1) {
      if (word.every((character, offset) => folded[start + offset] === character)) {
        marked.fill(true, start, start + word.length);
      }
    }
  }

  const parts: HighlightPart[] = [];
  characters.forEach((character, index) => {
    const last = parts.at(-1);
    if (last && last.marked === marked[index]) last.text += character;
    else parts.push({ text: character, marked: marked[index] ?? false });
  });
  return parts;
}

function foldCharacter(character: string): string {
  const lower = Array.from(character.toLowerCase())[0] ?? character;
  const code = lower.codePointAt(0) ?? 0;
  if (code >= 0xff01 && code <= 0xff5e) {
    return foldCharacter(String.fromCodePoint(code - 0xfee0));
  }
  if (code >= 0x30a1 && code <= 0x30f6) return String.fromCodePoint(code - 0x60);
  return lower;
}

import { describe, expect, it } from "vitest";

import { highlightParts } from "./searchHighlight";

function marks(label: string, typed: string): string {
  return highlightParts(label, typed)
    .map((part) => (part.marked ? `[${part.text}]` : part.text))
    .join("");
}

describe("highlightParts", () => {
  it("marks each typed word wherever it occurs, whatever the case", () => {
    expect(marks("PuniPuniFantasy", "fantasy")).toBe("PuniPuni[Fantasy]");
    expect(marks("FANTASY FARM", "fa")).toBe("[FA]NTASY [FA]RM");
    expect(marks("Velvet Fantasy Lanterns", "lant  velvet")).toBe("[Velvet] Fantasy [Lant]erns");
  });

  it("meets katakana with hiragana and full-width letters with plain ones", () => {
    expect(marks("ファンタジー", "ふぁんた")).toBe("[ファンタ]ジー");
    expect(marks("ＡＢＣ studio", "abc")).toBe("[ＡＢＣ] studio");
  });

  it("leaves a name unmarked when it matched only by its Latin spelling", () => {
    expect(marks("星野さき", "hoshino")).toBe("星野さき");
    expect(highlightParts("星野さき", "hoshino")).toEqual([{ text: "星野さき", marked: false }]);
  });

  it("joins overlapping words into one mark and keeps characters outside the basic plane whole", () => {
    expect(marks("abcdef", "bcd cde")).toBe("a[bcde]f");
    expect(marks("𠮷野さき", "野")).toBe("𠮷[野]さき");
    expect(highlightParts("", "a")).toEqual([]);
    expect(marks("Tag", "")).toBe("Tag");
  });
});

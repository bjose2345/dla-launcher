import { describe, expect, it } from "vitest";

import {
  activeCueIndex,
  chooseSubtitles,
  correctedTexts,
  hasRomaji,
  lineEdited,
  nextSubtitleChoice,
  readAudioSubtitleSetting,
  startedCueIndex,
  subtitleChoices,
  subtitleRows,
  subtitleSource,
  subtitleView,
  textLines,
  textView,
  undoneTexts,
  writeAudioSubtitleSetting,
  type AudioSubtitleSetting,
  type JapaneseScript,
  type TextLine,
} from "./audioSubtitles";
import type { SubtitleCue, SubtitleTrack } from "./types";

function cue(startMs: number, endMs: number, text = `${startMs}`, romaji?: string): SubtitleCue {
  return romaji === undefined ? { startMs, endMs, text } : { startMs, endMs, text, romaji };
}

function track(language: string | null, cues: SubtitleCue[] = [cue(0, 1_000)], label = language ?? "VTT"): SubtitleTrack {
  return { id: `file-${label}`, origin: "file", language, label, cues };
}

const UNSET: AudioSubtitleSetting = { choice: null, other: null, script: "kanji" };

function set(choice: string | null, other: string | null, script: JapaneseScript = "kanji"): AudioSubtitleSetting {
  return { choice, other, script };
}

function memoryStorage() {
  const values = new Map<string, string>();
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => void values.set(key, value),
  };
}

describe("the cue showing", () => {
  const cues = [cue(1_000, 2_000), cue(2_000, 3_000), cue(5_000, 9_000), cue(6_000, 7_000), cue(8_000, 8_500)];

  it("finds none before the first cue, in a gap and after the last", () => {
    expect(activeCueIndex(cues, 0)).toBe(-1);
    expect(activeCueIndex(cues, 999)).toBe(-1);
    expect(activeCueIndex(cues, 3_000)).toBe(-1);
    expect(activeCueIndex(cues, 4_999)).toBe(-1);
    expect(activeCueIndex(cues, 9_000)).toBe(-1);
    expect(activeCueIndex([], 1_000)).toBe(-1);
  });

  it("starts a cue on its first millisecond and hands over on the next cue's", () => {
    expect(activeCueIndex(cues, 1_000)).toBe(0);
    expect(activeCueIndex(cues, 1_999)).toBe(0);
    expect(activeCueIndex(cues, 2_000)).toBe(1);
    expect(startedCueIndex(cues, 2_000)).toBe(1);
  });

  it("shows the cue started last while cues overlap, and the longer one again once the short one ends", () => {
    expect(activeCueIndex(cues, 5_500)).toBe(2);
    expect(activeCueIndex(cues, 6_500)).toBe(3);
    expect(activeCueIndex(cues, 7_500)).toBe(2);
    expect(activeCueIndex(cues, 8_200)).toBe(4);
    expect(activeCueIndex(cues, 8_700)).toBe(2);
  });
});

describe("the subtitle choice", () => {
  const japanese = track("ja", [cue(0, 1_000, "一行目"), cue(1_000, 2_000, "二行目")]);
  const english = track("en", [cue(0, 900, "First line"), cue(950, 2_100, "Second line")]);
  const korean = track("ko");

  it("offers Off, the languages Japanese and English first, and Both when there is Japanese and another", () => {
    expect(subtitleChoices([korean, english, japanese])).toEqual(["off", "ja", "en", "ko", "both"]);
    expect(subtitleChoices([english])).toEqual(["off", "en"]);
    expect(subtitleChoices([japanese])).toEqual(["off", "ja"]);
    expect(subtitleChoices([track(null, undefined, "Commentary")])).toEqual(["off", "label:commentary"]);
    expect(subtitleChoices([])).toEqual([]);
  });

  it("shows English until the listener picks, else the first language, and never turns itself off", () => {
    expect(subtitleView(UNSET, [japanese, english]).main).toBe(english);
    expect(subtitleView(UNSET, [korean, japanese]).main).toBe(korean);
    expect(subtitleView(set("ko", "ko"), [japanese, english]).main).toBe(english);
    expect(subtitleView(set("off", "en"), [japanese, english])).toEqual({
      choice: "off",
      main: null,
      japanese: null,
    });
    expect(subtitleView(set("ja", null), [japanese, english])).toEqual({
      choice: "ja",
      main: japanese,
      japanese: null,
    });
  });

  it("shows with Both the Japanese above the other language last picked", () => {
    expect(subtitleView(set("both", null), [japanese, english, korean])).toEqual({
      choice: "both",
      main: english,
      japanese,
    });
    expect(subtitleView(set("both", "ko"), [japanese, english, korean]).main).toBe(korean);
    expect(subtitleView(set("both", "en"), [english]).choice).toBe("en");
  });

  it("remembers the other language through Japanese and Off, and cycles in the offered order", () => {
    let setting = chooseSubtitles(UNSET, "ko");
    setting = chooseSubtitles(setting, "ja");
    setting = chooseSubtitles(setting, "off");
    expect(setting).toEqual(set("off", "ko"));
    expect(textView(setting, [japanese, english, korean]).main).toBe(korean);

    const choices = subtitleChoices([japanese, english]);
    expect(nextSubtitleChoice(choices, "off")).toBe("ja");
    expect(nextSubtitleChoice(choices, "en")).toBe("both");
    expect(nextSubtitleChoice(choices, "both")).toBe("off");
    expect(nextSubtitleChoice(choices, "ko")).toBe("ja");
  });

  it("keeps the setting in page storage", () => {
    const storage = memoryStorage();
    expect(readAudioSubtitleSetting(storage)).toEqual(UNSET);

    writeAudioSubtitleSetting(set("both", "en", "kanjiRomaji"), storage);

    expect(readAudioSubtitleSetting(storage)).toEqual(set("both", "en", "kanjiRomaji"));
    storage.setItem("dla-launcher:audio-subtitles:v1", "{\"choice\":3,\"script\":\"hiragana\"}");
    expect(readAudioSubtitleSetting(storage)).toEqual(UNSET);
    storage.setItem("dla-launcher:audio-subtitles:v1", "{\"choice\":\"ja\",\"other\":\"en\"}");
    expect(readAudioSubtitleSetting(storage)).toEqual(set("ja", "en"));
  });

  it("lists the lines of the language shown, each with the Japanese line it overlaps most under Both", () => {
    const row = (text: string, lang: string | null, small = false) => ({ text, lang, small, reading: null });
    const text = (startMs: number, value: string) => ({ startMs, text: value, edited: false });
    const tracks = [japanese, english];
    expect(textLines(subtitleView(set("both", "en"), tracks), "kanji", tracks)).toEqual([
      {
        startMs: 0,
        endMs: 900,
        rows: [row("一行目", "ja", true), row("First line", "en")],
        texts: { ja: text(0, "一行目"), en: text(0, "First line") },
      },
      {
        startMs: 950,
        endMs: 2_100,
        rows: [row("二行目", "ja", true), row("Second line", "en")],
        texts: { ja: text(1_000, "二行目"), en: text(950, "Second line") },
      },
    ]);
    expect(textLines(subtitleView(set("ja", null), tracks), "kanji", tracks)[1]).toEqual({
      startMs: 1_000,
      endMs: 2_000,
      rows: [row("二行目", "ja")],
      texts: { ja: text(1_000, "二行目"), en: text(950, "Second line") },
    });
    expect(textLines(subtitleView(set("ko", null), [japanese, korean]), "kanji", [japanese, korean])[0]?.texts)
      .toBeUndefined();
  });

  it("lists a Japanese line without English under Both, and gives no line another one's English", () => {
    const spoken = track("ja", [cue(0, 2_000, "一"), cue(2_000, 4_000, "二"), cue(5_000, 6_000, "三")]);
    const partly = track("en", [cue(1_800, 4_000, "Two")]);
    const tracks = [spoken, partly];
    const both = textLines(subtitleView(set("both", "en"), tracks), "kanji", tracks);
    expect(both.map((line) => line.rows.map(({ text }) => text))).toEqual([["二", "Two"], ["三"]]);
    const alone = textLines(subtitleView(set("ja", null), tracks), "kanji", tracks);
    expect(alone.map((line) => line.texts?.en?.text)).toEqual([undefined, "Two", undefined]);
  });

  it("shows a line not translated yet as its Japanese alone, with no English to correct", () => {
    const spoken = track("ja", [cue(0, 2_000, "一")]);
    const waiting = track("en", [{ ...cue(0, 2_000, "一"), untranslated: true }]);
    const tracks = [spoken, waiting];
    const [line] = textLines(subtitleView(set("both", "en"), tracks), "kanji", tracks);
    expect(line?.rows).toEqual([{ text: "一", lang: "ja", small: false, reading: null }]);
    expect(line?.texts?.en).toBeUndefined();
  });
});

describe("a line the player corrects", () => {
  const line: TextLine = {
    startMs: 0,
    endMs: 1_000,
    rows: [],
    texts: { ja: { startMs: 0, text: "一", edited: true }, en: { startMs: 40, text: "One", edited: false } },
  };

  it("changes only the texts that differ, and nothing where none does", () => {
    expect(correctedTexts(line, { ja: "一", en: " One " })).toEqual([]);
    expect(correctedTexts(line, { ja: "壱", en: "One" })).toEqual([{ language: "ja", startMs: 0, was: "一", text: "壱" }]);
    expect(correctedTexts({ ...line, texts: { ja: line.texts!.ja! } }, { ja: "一", en: "One" }))
      .toEqual([{ language: "en", startMs: 0, was: null, text: "One" }]);
  });

  it("takes no emptied original, and brings it back for an emptied correction", () => {
    expect(correctedTexts(line, { ja: "一", en: "" })).toBeNull();
    expect(correctedTexts(line, { ja: " ", en: "One" })).toEqual([{ language: "ja", startMs: 0, was: "一", text: null }]);
    expect(lineEdited(line)).toBe(true);
    expect(undoneTexts(line)).toEqual([{ language: "ja", startMs: 0, was: "一", text: null }]);
  });

  it("names the source that says most of the lines shown", () => {
    const made = { ...track("en"), origin: "made" as const };
    const pack = { ...track("ja"), origin: "pack" as const };
    expect(subtitleSource({ choice: "both", main: made, japanese: pack }, "whisper")).toEqual({ origin: "made", name: "whisper" });
    expect(subtitleSource({ choice: "ja", main: pack, japanese: null }, "whisper")).toEqual({ origin: "pack", name: null });
    expect(subtitleSource({ choice: "off", main: null, japanese: null }, null)).toBeNull();
  });
});

describe("how Japanese is written", () => {
  const japanese = track("ja", [cue(0, 1_000, "見本です", "mihon desu"), cue(1_000, 2_000, "♪")]);
  const english = track("en", [cue(0, 2_000, "A sample")]);
  const [reading, unread] = japanese.cues;

  it("keeps the script through every choice of language and is offered only for Japanese with romaji", () => {
    let setting = chooseSubtitles(set(null, null, "romaji"), "both");
    setting = chooseSubtitles(setting, "en");
    expect(setting).toEqual(set("en", "en", "romaji"));
    expect(textView(set("off", "ja", "romaji"), [japanese]).main).toBe(japanese);

    expect(hasRomaji([japanese, english])).toBe(true);
    expect(hasRomaji([english, track("ja", [cue(0, 1_000, "♪")])])).toBe(false);
    expect(hasRomaji([track("ko", [cue(0, 1_000, "보기", "bogi")])])).toBe(false);
  });

  it("writes the Japanese line as written, in romaji, or with the romaji under it", () => {
    const view = subtitleView(set("ja", null), [japanese, english]);
    expect(subtitleRows(view, "kanji", reading, null)).toEqual([
      { text: "見本です", lang: "ja", small: false, reading: null },
    ]);
    expect(subtitleRows(view, "romaji", reading, null)).toEqual([
      { text: "mihon desu", lang: "ja-Latn", small: false, reading: null },
    ]);
    expect(subtitleRows(view, "kanjiRomaji", reading, null)).toEqual([
      { text: "見本です", lang: "ja", small: false, reading: "mihon desu" },
    ]);
  });

  it("writes the small Japanese of Both the same way and leaves the other language alone", () => {
    const both = subtitleView(set("both", "en"), [japanese, english]);
    const [line] = english.cues;
    expect(subtitleRows(both, "romaji", line, reading)).toEqual([
      { text: "mihon desu", lang: "ja-Latn", small: true, reading: null },
      { text: "A sample", lang: "en", small: false, reading: null },
    ]);
    expect(subtitleRows(both, "kanjiRomaji", line, reading)).toEqual([
      { text: "見本です", lang: "ja", small: true, reading: "mihon desu" },
      { text: "A sample", lang: "en", small: false, reading: null },
    ]);
    expect(subtitleRows(subtitleView(set("en", "en"), [japanese, english]), "romaji", line, null)).toEqual([
      { text: "A sample", lang: "en", small: false, reading: null },
    ]);
  });

  it("leaves a line with no romaji as written", () => {
    const view = subtitleView(set("ja", null), [japanese]);
    expect(subtitleRows(view, "romaji", unread, null)).toEqual([{ text: "♪", lang: "ja", small: false, reading: null }]);
    expect(subtitleRows(view, "kanjiRomaji", unread, null)).toEqual([{ text: "♪", lang: "ja", small: false, reading: null }]);
    expect(textLines(view, "romaji", [japanese, english]).map((line) => line.rows[0]?.text)).toEqual(["mihon desu", "♪"]);
  });
});

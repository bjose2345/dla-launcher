import { describe, expect, it } from "vitest";

import { EMPTY_AUDIO_PANEL, applyAudioPanelPatch, readAudioPanelCommand } from "./audioPanel";

describe("readAudioPanelCommand", () => {
  it("reads each command the drawer's window sends", () => {
    expect(readAudioPanelCommand({ kind: "ready" })).toEqual({ kind: "ready" });
    expect(readAudioPanelCommand({ kind: "dock", extra: 1 })).toEqual({ kind: "dock" });
    expect(readAudioPanelCommand({ kind: "tab", tab: "soundRoom" })).toEqual({ kind: "tab", tab: "soundRoom" });
    expect(readAudioPanelCommand({ kind: "select", ordinal: 3 })).toEqual({ kind: "select", ordinal: 3 });
    expect(readAudioPanelCommand({ kind: "seekLine", startMs: 4_000 })).toEqual({ kind: "seekLine", startMs: 4_000 });
    expect(readAudioPanelCommand({ kind: "step", direction: -1 })).toEqual({ kind: "step", direction: -1 });
    expect(readAudioPanelCommand({ kind: "volume", delta: 5 })).toEqual({ kind: "volume", delta: 1 });
    expect(readAudioPanelCommand({ kind: "playerKey", action: "SkipBack" })).toEqual({ kind: "playerKey", action: "SkipBack" });
    expect(readAudioPanelCommand({ kind: "seekTenth", tenth: 9 })).toEqual({ kind: "seekTenth", tenth: 9 });
    expect(readAudioPanelCommand({ kind: "sound", sound: "breeze", change: { on: true, volume: 0.3, other: 1 } }))
      .toEqual({ kind: "sound", sound: "breeze", change: { on: true, volume: 0.3 } });
    expect(readAudioPanelCommand({ kind: "equalizer", change: { kind: "band", band: 2, gain: -3, other: 1 } }))
      .toEqual({ kind: "equalizer", change: { kind: "band", band: 2, gain: -3 } });
    expect(readAudioPanelCommand({ kind: "sleepTimer", choice: 30 })).toEqual({ kind: "sleepTimer", choice: 30 });
    expect(readAudioPanelCommand({ kind: "picture", choice: null })).toEqual({ kind: "picture", choice: null });
    expect(readAudioPanelCommand({ kind: "onTop", on: true })).toEqual({ kind: "onTop", on: true });
    const wav = { kind: "version", of: { folder: null, format: "wav", plain: false, quality: "", trial: false } };
    for (const source of [{ kind: "automatic" }, { kind: "list" }, { kind: "picked", of: ["wav/01.wav"] }, { kind: "folder", of: "wav/part 1" }, wav]) {
      expect(readAudioPanelCommand({ kind: "source", source: { ...source, extra: 1 } })).toEqual({ kind: "source", source, startAt: null });
    }
    const folder = { kind: "folder", of: "wav" };
    expect(readAudioPanelCommand({ kind: "source", source: folder, startAt: "wav/01.wav" }))
      .toEqual({ kind: "source", source: folder, startAt: "wav/01.wav" });
    expect(readAudioPanelCommand({ kind: "tracksView", view: "list", more: 1 })).toEqual({ kind: "tracksView", view: "list" });
    expect(readAudioPanelCommand({ kind: "saveList", paths: [] })).toEqual({ kind: "saveList", paths: [] });
    expect(readAudioPanelCommand({ kind: "needLengths", paths: ["a.mp3"] })).toEqual({ kind: "needLengths", paths: ["a.mp3"] });
    expect(readAudioPanelCommand({ kind: "expandFolder", folder: "wav", open: false }))
      .toEqual({ kind: "expandFolder", folder: "wav", open: false });
    expect(readAudioPanelCommand({ kind: "make", again: "yes" })).toEqual({ kind: "make", again: false });
    expect(readAudioPanelCommand({ kind: "getPack", corrections: "keep" })).toEqual({ kind: "getPack", corrections: "keep" });
    expect(readAudioPanelCommand({ kind: "getPack", corrections: "drop" })).toEqual({ kind: "getPack", corrections: null });
    const change = { language: "ja", startMs: 4_000, was: "二行目", text: null };
    const request = { id: "1", sessionId: "media-1", ordinal: 2, changes: [change] };
    expect(readAudioPanelCommand({ kind: "correctLine", request })).toEqual({ kind: "correctLine", request });
    for (const wrong of [
      null,
      { ...request, ordinal: "2" },
      { ...request, changes: [] },
      { ...request, changes: [change, change, change] },
      { ...request, changes: [{ ...change, language: "ko" }] },
      { ...request, changes: [{ ...change, startMs: -1 }] },
      { ...request, changes: [{ ...change, text: 4 }] },
    ]) {
      expect(readAudioPanelCommand({ kind: "correctLine", request: wrong })).toBeNull();
    }
  });

  it("leaves out anything else", () => {
    for (const value of [
      null,
      "dock",
      { kind: 1 },
      { kind: "close" },
      { kind: "tab", tab: "settings" },
      { kind: "equalizer" },
      { kind: "equalizer", change: { kind: "choose", choice: "stadium" } },
      { kind: "select", ordinal: 1.5 },
      { kind: "source", source: "wav" },
      { kind: "source", source: { kind: "folder", of: "wav" }, startAt: 2 },
      { kind: "tracksView" },
      { kind: "tracksView", view: "all" },
      { kind: "saveList" },
      { kind: "saveList", paths: ["a.mp3", 1] },
      { kind: "needLengths", paths: "a.mp3" },
      { kind: "source", source: { kind: "picked", of: [""] } },
      { kind: "expandFolder", folder: "", open: true },
      { kind: "expandFolder", folder: 3, open: true },
      { kind: "expandFolder", folder: "wav" },
      { kind: "source", source: { kind: "folder" } },
      { kind: "source", source: { kind: "version", of: { format: "wav" } } },
      { kind: "seekLine", startMs: -1 },
      { kind: "step", direction: 2 },
      { kind: "volume", delta: Number.NaN },
      { kind: "playerKey", action: "Close" },
      { kind: "playerKey" },
      { kind: "seekTenth", tenth: 10 },
      { kind: "seekTenth", tenth: 1.5 },
      { kind: "sound", sound: "thunder", change: { on: true } },
      { kind: "sound", sound: "breeze", change: {} },
      { kind: "sleepTimer", choice: 45 },
      { kind: "picture", choice: 3 },
      { kind: "onTop", on: "yes" },
    ]) {
      expect(readAudioPanelCommand(value)).toBeNull();
    }
  });
});

describe("applyAudioPanelPatch", () => {
  it("takes the parts it knows and keeps the rest of the state", () => {
    const next = applyAudioPanelPatch(EMPTY_AUDIO_PANEL, { line: 4, tab: "text", unknown: true, onTop: undefined });

    expect(next).toEqual({ ...EMPTY_AUDIO_PANEL, line: 4, tab: "text" });
    expect(next).not.toHaveProperty("unknown");
    expect(applyAudioPanelPatch(EMPTY_AUDIO_PANEL, { unknown: true })).toBe(EMPTY_AUDIO_PANEL);
    expect(applyAudioPanelPatch(EMPTY_AUDIO_PANEL, "line")).toBe(EMPTY_AUDIO_PANEL);
  });

  it("reads a word list of whole words only", () => {
    const words = [{ japanese: "鈴", english: "Suzu" }];
    expect(readAudioPanelCommand({ kind: "saveWords", words })).toEqual({ kind: "saveWords", words });
    expect(readAudioPanelCommand({ kind: "translateAgain", extra: 1 })).toEqual({ kind: "translateAgain" });
    for (const wrong of [null, "鈴", [null], [{ japanese: "鈴" }], [{ japanese: "鈴", english: 1 }], Array(101).fill(words[0])]) {
      expect(readAudioPanelCommand({ kind: "saveWords", words: wrong })).toBeNull();
    }
  });
});

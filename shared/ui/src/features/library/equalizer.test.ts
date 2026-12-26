import { describe, expect, it } from "vitest";

import {
  DEFAULT_EQUALIZER,
  EQUALIZER_BANDS,
  EQUALIZER_FILTERS,
  EQUALIZER_GROUPS,
  EQUALIZER_LABELS,
  EQUALIZER_PRESETS,
  EQUALIZER_RANGE_DB,
  EQUALIZER_STEP_DB,
  FLAT_GAINS,
  changeEqualizer,
  choiceGains,
  equalizerDb,
  equalizerPath,
  equalizerSounds,
  filterDb,
  heardGains,
  readEqualizer,
  readEqualizerChange,
  type EqualizerPreset,
  type EqualizerSettings,
} from "./equalizer";
import { DEFAULT_SOUND_ROOM, equalizerPreGain, toneShelfDb, toneTrim } from "./soundRoom";

const TONE_SHELF = { type: "highshelf", hz: 3_000, q: 0.7 } as const;
const MINE = [-2, 0, 1, 3, 1, 0, 2, 4, -2, -5];
const MINE_ON: EqualizerSettings = { on: true, choice: "custom", custom: MINE };

/** The loudest any frequency leaves the equalizer and Tone, in dB, on a finer grid than the player's. */
function loudest(equalizer: EqualizerSettings, tone: number, sampleRate: number): number {
  const gains = heardGains(equalizer);
  let peak = -Infinity;
  for (let point = 0; point <= 3_000; point += 1) {
    const hz = 20 * 1_000 ** (point / 3_000);
    if (hz >= sampleRate / 2) break;
    peak = Math.max(peak, equalizerDb(gains, hz, sampleRate) + filterDb(TONE_SHELF, toneShelfDb(tone), hz, sampleRate));
  }
  return peak + 20 * Math.log10(toneTrim(tone) * equalizerPreGain({ ...DEFAULT_SOUND_ROOM, tone, equalizer }, sampleRate));
}

describe("equalizer presets", () => {
  it("lists every preset once, in one of the two groups, with a name", () => {
    expect(EQUALIZER_GROUPS.flatMap((group) => group.presets)).toEqual(EQUALIZER_PRESETS);
    expect(EQUALIZER_GROUPS.map((group) => group.presets.length)).toEqual([4, 7]);
    for (const preset of EQUALIZER_PRESETS) expect(EQUALIZER_LABELS[preset]).toBe(`media.equalizer.preset.${preset}`);
  });

  it.each(EQUALIZER_PRESETS)("keeps %s on the sliders' range and grid, and not flat", (preset) => {
    const gains = choiceGains(DEFAULT_EQUALIZER, preset);

    expect(gains).toHaveLength(EQUALIZER_BANDS.length);
    for (const gain of gains) {
      expect(Math.abs(gain)).toBeLessThanOrEqual(EQUALIZER_RANGE_DB);
      expect(Number.isInteger(gain / EQUALIZER_STEP_DB)).toBe(true);
    }
    expect(gains.some((gain) => gain !== 0)).toBe(true);
  });

  // The classic presets' shape by frequency, as their own bands draw it. Their numbers copied
  // onto our bands, or a boost without its cut at the other end, fail here (ADR 0126).
  it("keeps the classic presets' shape at the frequencies they were made for", () => {
    const at = (preset: EqualizerPreset, hz: number) => equalizerDb(choiceGains(DEFAULT_EQUALIZER, preset), hz);
    const extreme = (preset: EqualizerPreset, side: 1 | -1) => {
      const hz = Array.from({ length: 301 }, (_, point) => 20 * 1_000 ** (point / 300));
      return hz.reduce((best, next) => (side * at(preset, next) > side * at(preset, best) ? next : best));
    };
    const between = (value: number, low: number, high: number) => {
      expect(value).toBeGreaterThan(low);
      expect(value).toBeLessThan(high);
    };

    for (const hz of [60, 170, 310]) {
      between(at("fullBass", hz), 4, 7);
      between(at("fullTreble", hz), -8, -5);
    }
    for (const hz of [6_000, 12_000, 16_000]) {
      between(at("fullBass", hz), -9, -4);
      between(at("fullTreble", hz), 9, 13);
    }

    between(extreme("fullBassTreble", -1), 450, 1_100);
    between(at("fullBassTreble", 600), -7, -3);
    between(at("fullBassTreble", 14_000), 8, 13);
    between(extreme("headphones", -1), 600, 1_300);
    between(at("headphones", 170), 3, 7);
    between(at("headphones", 14_000), 7, 13);

    for (const hz of [310, 600]) between(at("largeHall", hz), 2, 5);
    for (const hz of [3_000, 6_000]) between(at("largeHall", hz), -5, -2);

    between(extreme("club", 1), 600, 3_000);
    expect(Math.abs(at("club", 125))).toBeLessThan(1);
    between(at("club", 3_000), 2, 5);

    between(at("dance", 60), 4, 7);
    between(extreme("dance", -1), 3_000, 13_000);
    between(at("dance", 12_000), -6, -2);
  });
});

describe("equalizer curve", () => {
  it("gives each band its slider's gain at its own frequency when it is the only one moved", () => {
    EQUALIZER_BANDS.forEach((hz, band) => {
      const gains = FLAT_GAINS.map((_, index) => (index === band ? 6 : 0));
      const end = band === 0 || band === EQUALIZER_BANDS.length - 1;
      expect(Math.abs(equalizerDb(gains, hz) - 6)).toBeLessThan(end ? 1.5 : 0.001);
    });
  });

  it("is flat at 0 dB and stays inside its drawing", () => {
    expect(equalizerDb(FLAT_GAINS, 1_000)).toBe(0);
    expect(new Set(equalizerPath(FLAT_GAINS, 60, 20, 9).match(/ [\d.]+/g))).toEqual(new Set([" 10.0"]));
    const heights = equalizerPath(FLAT_GAINS.map(() => 12), 60, 20, 9).match(/ [\d.]+/g)!.map(Number);
    expect(Math.min(...heights)).toBeGreaterThanOrEqual(1);
  });

  it.each([44_100, 48_000, 96_000])("turns down before the filters by exactly the peak with Tone, at %i Hz", (sampleRate) => {
    for (const tone of [-1, 0, 0.5, 1]) {
      for (const choice of EQUALIZER_PRESETS) {
        const equalizer = { on: true, choice, custom: null };
        const peak = loudest(equalizer, tone, sampleRate);
        expect(peak).toBeLessThan(0.05);
        if (equalizerPreGain({ ...DEFAULT_SOUND_ROOM, tone, equalizer }, sampleRate) < 1) expect(peak).toBeGreaterThan(-0.05);
      }
      expect(loudest({ on: true, choice: "custom", custom: FLAT_GAINS.map(() => 12) }, tone, sampleRate)).toBeLessThan(0.05);
    }
  });

  it("never turns the voice up, and leaves Tone alone while the equalizer is off or flat", () => {
    const lowered = { on: true, choice: "custom", custom: FLAT_GAINS.map(() => -12) } as const;
    expect(equalizerPreGain({ ...DEFAULT_SOUND_ROOM, equalizer: lowered }, 48_000)).toBe(1);
    expect(equalizerPreGain({ ...DEFAULT_SOUND_ROOM, tone: 1 }, 48_000)).toBe(1);
    const flat = { on: true, choice: "custom", custom: FLAT_GAINS } as const;
    expect(equalizerPreGain({ ...DEFAULT_SOUND_ROOM, tone: 1, equalizer: flat }, 48_000)).toBe(1);
  });

  it("has ten filters, a shelf at each end", () => {
    expect(EQUALIZER_FILTERS.map((shape) => shape.type)).toEqual(["lowshelf", ...Array(8).fill("peaking"), "highshelf"]);
  });
});

describe("equalizer setting", () => {
  it("reads what was stored, and anything older or damaged as off", () => {
    expect(readEqualizer(MINE_ON)).toEqual(MINE_ON);
    expect(readEqualizer({ on: false, choice: "night", custom: null })).toEqual({ on: false, choice: "night", custom: null });
    for (const value of [undefined, null, "night", 4, []]) expect(readEqualizer(value)).toEqual(DEFAULT_EQUALIZER);
    expect(readEqualizer({ on: true, choice: "stadium", custom: MINE })).toEqual({ on: false, choice: null, custom: MINE });
    expect(readEqualizer({ on: true, choice: "custom", custom: [1, 2] })).toEqual(DEFAULT_EQUALIZER);
    expect(readEqualizer({ on: "yes", choice: "club" })).toEqual({ on: false, choice: "club", custom: null });
    expect(readEqualizer({ on: true, choice: "custom", custom: [99, -99, 0.26, "loud", null, 0, 0, 0, 0, -0.1] }).custom)
      .toEqual([12, -12, 0.5, 0, 0, 0, 0, 0, 0, 0]);
  });

  it("keeps the choice and the listener's curve while off", () => {
    const off = changeEqualizer({ on: true, choice: "night", custom: MINE }, { kind: "choose", choice: "off" });

    expect(off).toEqual({ on: false, choice: "night", custom: MINE });
    expect(heardGains(off)).toEqual(FLAT_GAINS);
    expect(equalizerSounds(off)).toBe(false);
  });

  it("starts Custom from the curve heard, and comes back to the listener's own after that", () => {
    const night: EqualizerSettings = { on: true, choice: "night", custom: null };
    const first = changeEqualizer(night, { kind: "choose", choice: "custom" });
    expect(first.custom).toEqual(heardGains(night));
    expect(changeEqualizer(DEFAULT_EQUALIZER, { kind: "choose", choice: "custom" }).custom).toEqual(FLAT_GAINS);

    const away = changeEqualizer(MINE_ON, { kind: "choose", choice: "club" });
    expect(away.custom).toEqual(MINE);
    expect(changeEqualizer(away, { kind: "choose", choice: "custom" })).toEqual(MINE_ON);
  });

  it("makes a moved slider Custom, and Reset a flat Custom", () => {
    const moved = changeEqualizer({ on: true, choice: "lessHiss", custom: null }, { kind: "band", band: 0, gain: 40 });
    expect(moved).toEqual({ on: true, choice: "custom", custom: [12, 0, 0, 0, 0, 0, -1, -3, -6, -6] });

    const reset = changeEqualizer(moved, { kind: "reset" });
    expect(reset).toEqual({ on: true, choice: "custom", custom: FLAT_GAINS });
    expect(equalizerSounds(reset)).toBe(false);
  });

  it("reads a change from another window and leaves out anything else", () => {
    for (const change of [
      { kind: "choose", choice: "off" }, { kind: "choose", choice: "custom" }, { kind: "choose", choice: "largeHall" },
      { kind: "band", band: 9, gain: -4.5 }, { kind: "reset" },
    ]) expect(readEqualizerChange({ ...change, extra: 1 })).toEqual(change);
    for (const value of [
      null, "reset", {}, { kind: "choose", choice: "stadium" }, { kind: "choose" },
      { kind: "band", band: 10, gain: 1 }, { kind: "band", band: 1.5, gain: 1 }, { kind: "band", band: -1, gain: 1 },
      { kind: "band", band: 1, gain: Number.NaN }, { kind: "band", band: 1, gain: "3" },
    ]) expect(readEqualizerChange(value)).toBeNull();
  });
});

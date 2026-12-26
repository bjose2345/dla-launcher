import type { MessageKey } from "../../preferences/preferences";

/** The equalizer's ten bands in Hz (ADR 0126), as its sliders name them. */
export const EQUALIZER_BANDS = [31, 62, 125, 250, 500, 1_000, 2_000, 4_000, 8_000, 16_000] as const;
/** How far a slider lifts or lowers its band, in dB. */
export const EQUALIZER_RANGE_DB = 12;
export const EQUALIZER_STEP_DB = 0.5;

/** One number for each band, in dB. */
export type EqualizerGains = readonly number[];

/**
 * Every preset's sound, from 31 Hz to 16 kHz in dB: the only place their
 * numbers are, and the drawn curves and the headroom follow from it. The first
 * four are our own. The other seven are fitted to the classic ten-band presets
 * (ADR 0126), whose published numbers belong to other bands (60, 170, 310, 600
 * Hz, 1, 3, 6, 12, 14 and 16 kHz): copied here as they are, they would sound at
 * the wrong frequencies.
 */
const PRESET_GAINS = {
  clearVoice: [-3, -2, -1, -1, 0, 1, 3, 3, 1, 0],
  warmVoice: [0, 1, 2, 3, 2, 0, -1, -2, -2, -3],
  lessHiss: [0, 0, 0, 0, 0, 0, -1, -3, -6, -6],
  night: [-6, -4, -2, 0, 1, 1, 0, -2, -4, -5],
  fullBass: [5, 4, 3.5, 4, 3, 0.5, -1, -3, -5, -6.5],
  fullTreble: [-4.5, -4.5, -4.5, -4.5, -3.5, 0, 4, 7, 8, 11.5],
  fullBassTreble: [3.5, 2, 2, 0.5, -3, -4, -1, 3.5, 7.5, 9.5],
  headphones: [1.5, 2.5, 3.5, 3, 0.5, -1.5, -1, 2, 6, 9.5],
  largeHall: [5.5, 4.5, 4, 2.5, 2.5, 0, -1.5, -2.5, -3, 0],
  club: [0, 0, -0.5, 0.5, 2, 2.5, 2.5, 2, 0.5, -0.5],
  dance: [5, 4.5, 3, 1, -0.5, 0, -1.5, -3.5, -4.5, -0.5],
} as const satisfies Record<string, EqualizerGains>;

export type EqualizerPreset = keyof typeof PRESET_GAINS;
export type EqualizerChoice = EqualizerPreset | "custom";

export const EQUALIZER_PRESETS = Object.keys(PRESET_GAINS) as EqualizerPreset[];

export const EQUALIZER_GROUPS: readonly { label: MessageKey; presets: readonly EqualizerPreset[] }[] = [
  { label: "media.equalizer.group.voices", presets: ["clearVoice", "warmVoice", "lessHiss", "night"] },
  {
    label: "media.equalizer.group.classic",
    presets: ["fullBass", "fullTreble", "fullBassTreble", "headphones", "largeHall", "club", "dance"],
  },
];

export const EQUALIZER_LABELS: Record<EqualizerChoice, MessageKey> = {
  clearVoice: "media.equalizer.preset.clearVoice",
  warmVoice: "media.equalizer.preset.warmVoice",
  lessHiss: "media.equalizer.preset.lessHiss",
  night: "media.equalizer.preset.night",
  fullBass: "media.equalizer.preset.fullBass",
  fullTreble: "media.equalizer.preset.fullTreble",
  fullBassTreble: "media.equalizer.preset.fullBassTreble",
  headphones: "media.equalizer.preset.headphones",
  largeHall: "media.equalizer.preset.largeHall",
  club: "media.equalizer.preset.club",
  dance: "media.equalizer.preset.dance",
  custom: "media.equalizer.custom",
};

export interface EqualizerSettings {
  on: boolean;
  /** The last choice, kept while the equalizer is off; null before the first. */
  choice: EqualizerChoice | null;
  /** The listener's own curve; null until one is made. */
  custom: EqualizerGains | null;
}

export const DEFAULT_EQUALIZER: EqualizerSettings = { on: false, choice: null, custom: null };

export const FLAT_GAINS: EqualizerGains = EQUALIZER_BANDS.map(() => 0);

/** A gain on the sliders' grid, inside their range; anything else is 0. */
export function clampBandGain(value: unknown): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return 0;
  const bounded = Math.max(-EQUALIZER_RANGE_DB, Math.min(EQUALIZER_RANGE_DB, value));
  return Math.round(bounded / EQUALIZER_STEP_DB) * EQUALIZER_STEP_DB || 0;
}

function isChoice(value: unknown): value is EqualizerChoice {
  return value === "custom" || EQUALIZER_PRESETS.includes(value as EqualizerPreset);
}

/** The equalizer from a stored entry; one from before it, or a damaged one, reads as off. */
export function readEqualizer(value: unknown): EqualizerSettings {
  if (typeof value !== "object" || value === null) return DEFAULT_EQUALIZER;
  const stored = value as Record<string, unknown>;
  const custom = Array.isArray(stored.custom) && stored.custom.length === EQUALIZER_BANDS.length
    ? stored.custom.map(clampBandGain)
    : null;
  const choice = isChoice(stored.choice) && (stored.choice !== "custom" || custom) ? stored.choice : null;
  return { on: stored.on === true && choice !== null, choice, custom };
}

/** The curve of a choice, on or off. */
export function choiceGains(settings: EqualizerSettings, choice: EqualizerChoice | null): EqualizerGains {
  if (choice === null) return FLAT_GAINS;
  return choice === "custom" ? settings.custom ?? FLAT_GAINS : PRESET_GAINS[choice];
}

/** The curve heard now: flat while the equalizer is off. */
export function heardGains(settings: EqualizerSettings): EqualizerGains {
  return settings.on ? choiceGains(settings, settings.choice) : FLAT_GAINS;
}

/** Whether the equalizer changes the sound; a flat curve does not. */
export function equalizerSounds(settings: EqualizerSettings): boolean {
  return heardGains(settings).some((gain) => gain !== 0);
}

export type EqualizerChange =
  | { kind: "choose"; choice: EqualizerChoice | "off" }
  | { kind: "band"; band: number; gain: number }
  | { kind: "reset" };

/** A change from another window, or null for anything else. */
export function readEqualizerChange(value: unknown): EqualizerChange | null {
  if (typeof value !== "object" || value === null) return null;
  const { kind, choice, band, gain } = value as Record<string, unknown>;
  if (kind === "reset") return { kind };
  if (kind === "choose") return choice === "off" || isChoice(choice) ? { kind, choice } : null;
  if (kind !== "band" || typeof gain !== "number" || !Number.isFinite(gain)) return null;
  return Number.isInteger(band) && (band as number) >= 0 && (band as number) < EQUALIZER_BANDS.length
    ? { kind, band: band as number, gain }
    : null;
}

/**
 * Custom starts from the curve heard now, so choosing it for the first time
 * changes nothing; after that it is the listener's own curve.
 */
export function changeEqualizer(settings: EqualizerSettings, change: EqualizerChange): EqualizerSettings {
  switch (change.kind) {
    case "choose":
      if (change.choice === "off") return { ...settings, on: false };
      return {
        on: true,
        choice: change.choice,
        custom: change.choice === "custom" ? settings.custom ?? heardGains(settings) : settings.custom,
      };
    case "band":
      return {
        on: true,
        choice: "custom",
        custom: heardGains(settings).map((gain, band) => (band === change.band ? clampBandGain(change.gain) : gain)),
      };
    case "reset":
      return { on: true, choice: "custom", custom: FLAT_GAINS };
  }
}

export interface FilterShape {
  type: "lowshelf" | "peaking" | "highshelf";
  hz: number;
  q: number;
}

/**
 * The filter of each band. The end bands are shelves that turn half way to
 * their neighbour, so 31 Hz and 16 kHz get all of their slider.
 */
export const EQUALIZER_FILTERS: readonly FilterShape[] = EQUALIZER_BANDS.map((hz, band) => {
  if (band === 0) return { type: "lowshelf", hz: 44, q: 1 };
  if (band === EQUALIZER_BANDS.length - 1) return { type: "highshelf", hz: 11_300, q: 1 };
  return { type: "peaking", hz, q: 1 };
});

/** What one filter does at `hz`, in dB, by the formulas of the Web Audio specification. */
export function filterDb(shape: FilterShape, gainDb: number, hz: number, sampleRate: number): number {
  if (gainDb === 0) return 0;
  const amplitude = 10 ** (gainDb / 40);
  const corner = 2 * Math.PI * Math.min(shape.hz / sampleRate, 0.5);
  const cos = Math.cos(corner);
  const sin = Math.sin(corner);
  let top: [number, number, number];
  let bottom: [number, number, number];
  if (shape.type === "peaking") {
    const alpha = sin / (2 * shape.q);
    top = [1 + alpha * amplitude, -2 * cos, 1 - alpha * amplitude];
    bottom = [1 + alpha / amplitude, -2 * cos, 1 - alpha / amplitude];
  } else {
    const side = shape.type === "lowshelf" ? 1 : -1;
    const slope = Math.SQRT2 * sin * Math.sqrt(amplitude);
    const up = amplitude + 1;
    const down = amplitude - 1;
    top = [
      amplitude * (up - side * down * cos + slope),
      2 * side * amplitude * (down - side * up * cos),
      amplitude * (up - side * down * cos - slope),
    ];
    bottom = [up + side * down * cos + slope, -2 * side * (down + side * up * cos), up + side * down * cos - slope];
  }
  const angle = (2 * Math.PI * hz) / sampleRate;
  const size = ([b0, b1, b2]: [number, number, number]) => Math.hypot(
    b0 + b1 * Math.cos(angle) + b2 * Math.cos(2 * angle),
    b1 * Math.sin(angle) + b2 * Math.sin(2 * angle),
  );
  return 20 * Math.log10(size(top) / size(bottom));
}

const LOWEST_HZ = 20;
const HIGHEST_HZ = 20_000;
const PEAK_POINTS = 240;
const DRAWN_SAMPLE_RATE = 48_000;

export function equalizerDb(gains: EqualizerGains, hz: number, sampleRate: number = DRAWN_SAMPLE_RATE): number {
  return EQUALIZER_FILTERS.reduce((sum, shape, band) => sum + filterDb(shape, gains[band] ?? 0, hz, sampleRate), 0);
}

/** A frequency along the hearing range: 0 is 20 Hz and 1 is 20 kHz, every octave as wide as the next. */
function hzAt(place: number): number {
  return LOWEST_HZ * (HIGHEST_HZ / LOWEST_HZ) ** place;
}

/**
 * The gain before the filters, in dB: as far down as the highest point of the
 * equalizer with what follows it (Tone), never up.
 */
export function equalizerHeadroomDb(
  gains: EqualizerGains,
  afterDb: (hz: number) => number,
  sampleRate: number,
): number {
  let peak = 0;
  for (let point = 0; point <= PEAK_POINTS; point += 1) {
    const hz = hzAt(point / PEAK_POINTS);
    if (hz >= sampleRate / 2) break;
    peak = Math.max(peak, equalizerDb(gains, hz, sampleRate) + afterDb(hz));
  }
  return peak === 0 ? 0 : -peak;
}

/** The curve as an SVG path in a box of `width` by `height`, 0 dB in its middle. */
export function equalizerPath(gains: EqualizerGains, width: number, height: number, rangeDb: number): string {
  const points = Math.max(60, Math.round(width / 3));
  const middle = height / 2;
  return Array.from({ length: points + 1 }, (_, point) => {
    const db = Math.max(-rangeDb, Math.min(rangeDb, equalizerDb(gains, hzAt(point / points))));
    const x = ((point / points) * width).toFixed(1);
    return `${point === 0 ? "M" : "L"}${x} ${(middle - (db / rangeDb) * (middle - 1)).toFixed(1)}`;
  }).join("");
}

import {
  browserStorage,
  readStoredRecord,
  writeStoredJson,
  type PreferenceStorage,
} from "../../preferences/browserStorage";
import type { MessageKey } from "../../preferences/preferences";
import {
  DEFAULT_EQUALIZER,
  equalizerHeadroomDb,
  equalizerSounds,
  filterDb,
  heardGains,
  readEqualizer,
  type EqualizerSettings,
  type FilterShape,
} from "./equalizer";

/**
 * The audio player's sound room (ADR 0108): background sounds under the
 * voice, the voice's balance and tone, the equalizer (ADR 0126) and a sleep
 * timer. The settings are kept for every work; the sleep timer is not kept.
 */
export const BACKGROUND_SOUNDS = [
  "softRain",
  "windowRain",
  "heavyRain",
  "breeze",
  "gusts",
  "whiteNoise",
  "deepNoise",
] as const;
export type BackgroundSound = (typeof BACKGROUND_SOUNDS)[number];

export interface SoundGroup {
  label: MessageKey;
  sounds: readonly BackgroundSound[];
}

/** The sounds as the room lists them: every sound once, in `BACKGROUND_SOUNDS` order. */
export const SOUND_GROUPS: readonly SoundGroup[] = [
  { label: "media.soundRoom.group.rain", sounds: ["softRain", "windowRain", "heavyRain"] },
  { label: "media.soundRoom.group.wind", sounds: ["breeze", "gusts"] },
  { label: "media.soundRoom.group.noise", sounds: ["whiteNoise", "deepNoise"] },
];

export interface BackgroundSoundSetting {
  on: boolean;
  /** 0 to 1, as the slider shows it. */
  volume: number;
}

export interface SoundRoomSettings {
  sounds: Record<BackgroundSound, BackgroundSoundSetting>;
  /** -1 is all left, 1 all right, 0 the centre. */
  balance: number;
  /** -1 is the softest, 1 the brightest, 0 the voice as recorded. */
  tone: number;
  equalizer: EqualizerSettings;
}

export const DEFAULT_SOUND_VOLUME = 0.5;

export const DEFAULT_SOUND_ROOM: SoundRoomSettings = {
  sounds: Object.fromEntries(BACKGROUND_SOUNDS.map((sound) => [
    sound,
    { on: false, volume: DEFAULT_SOUND_VOLUME },
  ])) as Record<BackgroundSound, BackgroundSoundSetting>,
  balance: 0,
  tone: 0,
  equalizer: DEFAULT_EQUALIZER,
};

export const SOUND_LABELS: Record<BackgroundSound, MessageKey> = {
  softRain: "media.soundRoom.sound.softRain",
  windowRain: "media.soundRoom.sound.windowRain",
  heavyRain: "media.soundRoom.sound.heavyRain",
  breeze: "media.soundRoom.sound.breeze",
  gusts: "media.soundRoom.sound.gusts",
  whiteNoise: "media.soundRoom.sound.whiteNoise",
  deepNoise: "media.soundRoom.sound.deepNoise",
};

const STORAGE_KEY = "dla.library.audio-sound-room";

/** A slider's value on its 0.01 grid, inside its range; anything else is the fallback. */
function settingValue(value: unknown, min: number, max: number, fallback: number): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
  const rounded = Math.round(Math.max(min, Math.min(max, value)) * 100) / 100;
  return rounded === 0 ? 0 : rounded;
}

export function clampSoundVolume(value: unknown): number {
  return settingValue(value, 0, 1, DEFAULT_SOUND_VOLUME);
}

/** Balance and tone: -1 to 1, with the centre exactly 0. */
export function clampVoiceSetting(value: unknown): number {
  return settingValue(value, -1, 1, 0);
}

export function readSoundRoom(storage: PreferenceStorage | undefined = browserStorage()): SoundRoomSettings {
  const stored = readStoredRecord(STORAGE_KEY, storage);
  const storedSounds = typeof stored.sounds === "object" && stored.sounds !== null
    ? stored.sounds as Record<string, unknown>
    : {};
  const sounds = Object.fromEntries(BACKGROUND_SOUNDS.map((sound) => {
    const entry = typeof storedSounds[sound] === "object" && storedSounds[sound] !== null
      ? storedSounds[sound] as Record<string, unknown>
      : {};
    return [sound, { on: entry.on === true, volume: clampSoundVolume(entry.volume) }];
  })) as Record<BackgroundSound, BackgroundSoundSetting>;
  return {
    sounds,
    balance: clampVoiceSetting(stored.balance),
    tone: clampVoiceSetting(stored.tone),
    equalizer: readEqualizer(stored.equalizer),
  };
}

export function writeSoundRoom(
  settings: SoundRoomSettings,
  storage: PreferenceStorage | undefined = browserStorage(),
): void {
  writeStoredJson(STORAGE_KEY, settings, storage);
}

export function voiceIsNeutral(settings: SoundRoomSettings): boolean {
  return settings.balance === 0 && settings.tone === 0 && !equalizerSounds(settings.equalizer);
}

export function anySoundOn(settings: SoundRoomSettings): boolean {
  return BACKGROUND_SOUNDS.some((sound) => settings.sounds[sound].on);
}

/** Whether anything in the sound room differs from what a new listener gets. */
export function soundRoomInUse(settings: SoundRoomSettings): boolean {
  return anySoundOn(settings) || settings.equalizer.on || !voiceIsNeutral(settings);
}

/** A sound's slider as a gain: squared, so the slider's middle sounds like the middle. */
export function soundGain(volume: number): number {
  const bounded = clampSoundVolume(volume);
  return bounded * bounded;
}

/** True balance: the far side is turned down, never moved over. */
export function balanceGains(balance: number): { left: number; right: number } {
  const bounded = clampVoiceSetting(balance);
  return {
    left: bounded > 0 ? 1 - bounded : 1,
    right: bounded < 0 ? 1 + bounded : 1,
  };
}

const TONE_SHELF: FilterShape = { type: "highshelf", hz: 3_000, q: 0.7 };
export const TONE_SHELF_HZ = TONE_SHELF.hz;
const TONE_RANGE_DB = 8;
const BRIGHT_HEADROOM_DB = 4;

/** The high shelf's gain for a tone: softer cuts the highs, brighter lifts them. */
export function toneShelfDb(tone: number): number {
  return clampVoiceSetting(tone) * TONE_RANGE_DB;
}

/**
 * The voice's gain after the shelf: a brighter voice is turned down a little
 * so its lifted highs do not clip at full volume.
 */
export function toneTrim(tone: number): number {
  const bounded = clampVoiceSetting(tone);
  return bounded > 0 ? 10 ** ((-bounded * BRIGHT_HEADROOM_DB) / 20) : 1;
}

/**
 * The gain before the equalizer's filters: with it, neither the equalizer nor
 * Tone after it lifts any frequency above the recording. 1 while the equalizer
 * changes nothing, so Balance and Tone alone sound as they always did.
 */
export function equalizerPreGain(settings: SoundRoomSettings, sampleRate: number): number {
  if (!equalizerSounds(settings.equalizer)) return 1;
  const shelf = toneShelfDb(settings.tone);
  const trim = 20 * Math.log10(toneTrim(settings.tone));
  const headroom = equalizerHeadroomDb(
    heardGains(settings.equalizer),
    (hz) => filterDb(TONE_SHELF, shelf, hz, sampleRate) + trim,
    sampleRate,
  );
  return 10 ** (headroom / 20);
}

export const SLEEP_TIMER_CHOICES = ["off", 15, 30, 60, "endOfTrack"] as const;
export type SleepTimerChoice = (typeof SLEEP_TIMER_CHOICES)[number];

/** How long before the end the sleep timer starts turning everything down. */
export const SLEEP_FADE_SECONDS = 30;

export function sleepTimerMilliseconds(choice: SleepTimerChoice): number | null {
  return typeof choice === "number" ? choice * 60_000 : null;
}

/**
 * The level the sleep timer leaves: full until the last 30 seconds, then a
 * slow fade that starts gently and reaches silence at the end.
 */
export function sleepFadeGain(remainingSeconds: number | null): number {
  if (remainingSeconds === null || !Number.isFinite(remainingSeconds)) return 1;
  if (remainingSeconds >= SLEEP_FADE_SECONDS) return 1;
  if (remainingSeconds <= 0) return 0;
  const shape = Math.sin((Math.PI / 2) * (remainingSeconds / SLEEP_FADE_SECONDS));
  return shape * shape;
}

/** Playing time left of the current track, or null while its length is unknown. */
export function trackRemainingSeconds(
  positionSeconds: number,
  durationSeconds: number | null,
  playbackRate: number,
): number | null {
  if (durationSeconds === null || !Number.isFinite(durationSeconds) || durationSeconds <= 0) return null;
  const position = Number.isFinite(positionSeconds) ? Math.max(0, positionSeconds) : 0;
  const rate = Number.isFinite(playbackRate) && playbackRate > 0 ? playbackRate : 1;
  return Math.max(0, durationSeconds - position) / rate;
}

/** A minutes timer after `playedMilliseconds` more of playing; never below zero. */
export function countDownSleepTimer(remainingMilliseconds: number, playedMilliseconds: number): number {
  const played = Number.isFinite(playedMilliseconds) ? Math.max(0, playedMilliseconds) : 0;
  return Math.max(0, remainingMilliseconds - played);
}

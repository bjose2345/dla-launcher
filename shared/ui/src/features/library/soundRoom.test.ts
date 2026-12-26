import { describe, expect, it } from "vitest";

import type { PreferenceStorage } from "../../preferences/browserStorage";
import {
  BACKGROUND_SOUNDS,
  DEFAULT_SOUND_ROOM,
  SLEEP_FADE_SECONDS,
  SOUND_GROUPS,
  anySoundOn,
  balanceGains,
  clampSoundVolume,
  clampVoiceSetting,
  countDownSleepTimer,
  readSoundRoom,
  sleepFadeGain,
  sleepTimerMilliseconds,
  soundGain,
  soundRoomInUse,
  toneShelfDb,
  toneTrim,
  trackRemainingSeconds,
  voiceIsNeutral,
  writeSoundRoom,
} from "./soundRoom";

function createMemoryStorage(): PreferenceStorage {
  const values = new Map<string, string>();
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value);
    },
  };
}

describe("sound room settings", () => {
  it("starts at the defaults: everything off, the voice as recorded", () => {
    const settings = readSoundRoom(createMemoryStorage());

    expect(settings).toEqual(DEFAULT_SOUND_ROOM);
    expect(soundRoomInUse(settings)).toBe(false);
    expect(voiceIsNeutral(settings)).toBe(true);
    expect(anySoundOn(settings)).toBe(false);
  });

  it("keeps what the listener set and reads it back", () => {
    const storage = createMemoryStorage();
    const settings = {
      sounds: {
        softRain: { on: true, volume: 0.35 },
        windowRain: { on: false, volume: 0.8 },
        heavyRain: { on: false, volume: 0.5 },
        breeze: { on: true, volume: 0.65 },
        gusts: { on: false, volume: 0.5 },
        whiteNoise: { on: true, volume: 0 },
        deepNoise: { on: false, volume: 1 },
      },
      balance: -0.25,
      tone: 0.6,
      equalizer: { on: true, choice: "custom" as const, custom: [-2, 0, 1, 3, 1, 0, 2, 4, -2, -5] },
    };

    writeSoundRoom(settings, storage);

    expect(readSoundRoom(storage)).toEqual(settings);
    expect(soundRoomInUse(settings)).toBe(true);
  });

  it("falls back field by field when the stored form is damaged", () => {
    const storage = createMemoryStorage();
    storage.setItem("dla.library.audio-sound-room", JSON.stringify({
      sounds: { softRain: { on: "yes", volume: 7 }, gusts: null, deepNoise: { on: true, volume: Number.NaN } },
      balance: "left",
      tone: -3,
    }));

    expect(readSoundRoom(storage)).toEqual({
      sounds: {
        ...DEFAULT_SOUND_ROOM.sounds,
        softRain: { on: false, volume: 1 },
        deepNoise: { on: true, volume: 0.5 },
      },
      balance: 0,
      tone: -1,
      equalizer: DEFAULT_SOUND_ROOM.equalizer,
    });
  });

  it("reads an entry from before the equalizer with everything in it and the equalizer off", () => {
    const storage = createMemoryStorage();
    storage.setItem("dla.library.audio-sound-room", JSON.stringify({
      sounds: { gusts: { on: true, volume: 0.4 } }, balance: 0.2, tone: -0.1,
    }));

    const settings = readSoundRoom(storage);

    expect([settings.sounds.gusts, settings.balance, settings.tone]).toEqual([{ on: true, volume: 0.4 }, 0.2, -0.1]);
    expect(settings.equalizer).toEqual({ on: false, choice: null, custom: null });
  });

  it("counts the equalizer as in use while on, and as neutral for the voice while flat", () => {
    const flat = { on: true, choice: "custom", custom: Array<number>(10).fill(0) } as const;
    expect(voiceIsNeutral({ ...DEFAULT_SOUND_ROOM, equalizer: flat })).toBe(true);
    expect(soundRoomInUse({ ...DEFAULT_SOUND_ROOM, equalizer: flat })).toBe(true);
    expect(voiceIsNeutral({ ...DEFAULT_SOUND_ROOM, equalizer: { on: true, choice: "club", custom: null } })).toBe(false);
    expect(voiceIsNeutral({ ...DEFAULT_SOUND_ROOM, equalizer: { on: false, choice: "club", custom: null } })).toBe(true);
  });

  it("ignores sounds it does not know and starts every sound off", () => {
    const storage = createMemoryStorage();
    storage.setItem("dla.library.audio-sound-room", JSON.stringify({
      sounds: { rain: { on: true, volume: 0.9 }, wind: { on: true, volume: 0.2 }, softNoise: { on: true, volume: 1 } },
    }));

    const settings = readSoundRoom(storage);

    expect(Object.keys(settings.sounds)).toEqual([...BACKGROUND_SOUNDS]);
    expect(settings).toEqual(DEFAULT_SOUND_ROOM);
    expect(anySoundOn(settings)).toBe(false);
  });

  it("lists every sound once, in its group, in the sounds' order", () => {
    expect(SOUND_GROUPS.flatMap((group) => group.sounds)).toEqual([...BACKGROUND_SOUNDS]);
    expect(SOUND_GROUPS.map((group) => group.sounds.length)).toEqual([3, 2, 2]);
  });

  it("reads a stored form that is not JSON as the defaults", () => {
    const storage = createMemoryStorage();
    storage.setItem("dla.library.audio-sound-room", "{not json");

    expect(readSoundRoom(storage)).toEqual(DEFAULT_SOUND_ROOM);
  });

  it("keeps the centre exactly 0 and every value on the slider's grid", () => {
    expect(clampVoiceSetting(-0.0001)).toBe(0);
    expect(Object.is(clampVoiceSetting(-0.001), 0)).toBe(true);
    expect(clampVoiceSetting(0.333333)).toBe(0.33);
    expect(clampVoiceSetting(4)).toBe(1);
    expect(clampSoundVolume(-1)).toBe(0);
    expect(clampSoundVolume("loud")).toBe(0.5);
  });
});

describe("sound room levels", () => {
  it("turns a sound's slider into a gain that sounds even", () => {
    expect(soundGain(0)).toBe(0);
    expect(soundGain(0.5)).toBe(0.25);
    expect(soundGain(1)).toBe(1);
  });

  it("turns the far side down for balance and never moves it over", () => {
    expect(balanceGains(0)).toEqual({ left: 1, right: 1 });
    expect(balanceGains(-1)).toEqual({ left: 1, right: 0 });
    expect(balanceGains(1)).toEqual({ left: 0, right: 1 });
    expect(balanceGains(0.25)).toEqual({ left: 0.75, right: 1 });
  });

  it("cuts or lifts the highs for tone and keeps headroom when brighter", () => {
    expect(toneShelfDb(0)).toBe(0);
    expect(toneShelfDb(-1)).toBe(-8);
    expect(toneShelfDb(1)).toBe(8);
    expect(toneTrim(0)).toBe(1);
    expect(toneTrim(-1)).toBe(1);
    expect(toneTrim(1)).toBeCloseTo(0.631, 3);
  });
});

describe("sleep timer", () => {
  it("lasts the minutes chosen and has no length for end of track", () => {
    expect(sleepTimerMilliseconds("off")).toBeNull();
    expect(sleepTimerMilliseconds(15)).toBe(900_000);
    expect(sleepTimerMilliseconds(60)).toBe(3_600_000);
    expect(sleepTimerMilliseconds("endOfTrack")).toBeNull();
  });

  it("counts playing time only and never goes below zero", () => {
    expect(countDownSleepTimer(900_000, 250)).toBe(899_750);
    expect(countDownSleepTimer(100, 250)).toBe(0);
    expect(countDownSleepTimer(1_000, -50)).toBe(1_000);
    expect(countDownSleepTimer(1_000, Number.NaN)).toBe(1_000);
  });

  it("keeps the full level until the last 30 seconds, then fades slowly to silence", () => {
    expect(SLEEP_FADE_SECONDS).toBe(30);
    expect(sleepFadeGain(null)).toBe(1);
    expect(sleepFadeGain(600)).toBe(1);
    expect(sleepFadeGain(30)).toBe(1);
    expect(sleepFadeGain(15)).toBeCloseTo(0.5, 6);
    expect(sleepFadeGain(0)).toBe(0);
    expect(sleepFadeGain(-2)).toBe(0);

    const steps = Array.from({ length: 31 }, (_, second) => sleepFadeGain(30 - second));
    for (let index = 1; index < steps.length; index += 1) {
      expect(steps[index]!).toBeLessThan(steps[index - 1]!);
    }
    expect(1 - steps[1]!).toBeLessThan(0.01);
  });

  it("measures the track's time left at the playing speed", () => {
    expect(trackRemainingSeconds(30, 90, 1)).toBe(60);
    expect(trackRemainingSeconds(30, 90, 2)).toBe(30);
    expect(trackRemainingSeconds(100, 90, 1)).toBe(0);
    expect(trackRemainingSeconds(10, null, 1)).toBeNull();
    expect(trackRemainingSeconds(10, Number.POSITIVE_INFINITY, 1)).toBeNull();
    expect(trackRemainingSeconds(Number.NaN, 90, 0)).toBe(90);
  });
});

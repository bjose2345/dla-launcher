import { describe, expect, it } from "vitest";

import { FakeAudioContext, type FakeNode } from "../../test/fakeAudioContext";
import { aWeighting, biquadPower, graphPower } from "../../test/soundLoudness";
import { BACKGROUND_SOUNDS, DEFAULT_SOUND_ROOM, type BackgroundSound } from "./soundRoom";
import { openSoundRoomAudio, type SoundRoomContext } from "./soundRoomAudio";

/**
 * Each sound alone at the default slider, A-weighted, in dB of a mean square
 * of 1 (a full-scale sine at 1 kHz is −3 dB), as calculated at 48 kHz from the
 * levels the owner picked by ear (ADR 0108). A change that moves a sound by
 * more than a decibel has to come with a new pick.
 */
const PICKED_LEVELS_DB: Record<BackgroundSound, number> = {
  softRain: -35.7,
  windowRain: -31.4,
  heavyRain: -28.7,
  breeze: -32.2,
  gusts: -34.7,
  whiteNoise: -32.7,
  deepNoise: -30.6,
};

function weightedLevel(sound: BackgroundSound): number {
  const context = new FakeAudioContext();
  context.sampleRate = 48_000;
  const audio = openSoundRoomAudio(context as unknown as SoundRoomContext);
  audio.apply(
    { ...DEFAULT_SOUND_ROOM, sounds: { ...DEFAULT_SOUND_ROOM.sounds, [sound]: { on: true, volume: 0.5 } } },
    { bed: true, master: 1 },
  );
  const level = context.ofKind("gain").find((node) => node.connections.some((c) => c.to === context.destination))!;
  const bed = context.ofKind("gain").find((node) => node.connections.some((c) => c.to === level)) as FakeNode;
  return 10 * Math.log10(graphPower(context, bed, aWeighting));
}

describe("sound room loudness", () => {
  it("reads Web Audio's filters as the specification draws them", () => {
    expect(biquadPower("lowpass", 1_000, -3, 1_000, 48_000)).toBeCloseTo(0.5, 2);
    expect(biquadPower("lowpass", 1_000, -6, 1_000, 48_000)).toBeCloseTo(0.25, 2);
    expect(biquadPower("highpass", 400, 0.7, 40, 48_000)).toBeLessThan(1e-3);
    expect(biquadPower("bandpass", 500, 1.2, 500, 48_000)).toBeCloseTo(1, 6);
    expect(10 * Math.log10(aWeighting(1_000))).toBeCloseTo(0, 1);
    expect(10 * Math.log10(aWeighting(100))).toBeCloseTo(-19.1, 0);
  });

  it.each(BACKGROUND_SOUNDS)("keeps %s within a decibel of the loudness the owner picked", (sound) => {
    const level = weightedLevel(sound);

    expect(level).toBeGreaterThan(PICKED_LEVELS_DB[sound] - 1);
    expect(level).toBeLessThan(PICKED_LEVELS_DB[sound] + 1);
  });
});

import { expect, it } from "vitest";

import { readAudioSource, sameAudioSource } from "./audioSource";
import type { AudioSource } from "./types";

const WAV = { folder: "voice", format: "wav", plain: false, quality: "", trial: false };

it("tells sources apart by everything that names them", () => {
  const sources: AudioSource[] = [
    { kind: "automatic" },
    { kind: "topFolder" },
    { kind: "list" },
    { kind: "folder", of: "voice" },
    { kind: "folder", of: "voice/wav" },
    { kind: "version", of: WAV },
    { kind: "version", of: { ...WAV, folder: null } },
    { kind: "version", of: { ...WAV, trial: true } },
    { kind: "version", of: { ...WAV, plain: true } },
    { kind: "version", of: { ...WAV, quality: "96khz" } },
    { kind: "picked", of: ["a.mp3", "b.mp3"] },
    { kind: "picked", of: ["b.mp3", "a.mp3"] },
  ];
  sources.forEach((left, at) => sources.forEach((right, other) => {
    expect(sameAudioSource(left, right)).toBe(at === other);
    expect(sameAudioSource(left, structuredClone(right))).toBe(at === other);
  }));
  for (const source of sources) expect(readAudioSource({ ...source, more: 1 })).toEqual(source);
});

it("reads nothing else as a source", () => {
  for (const value of [
    null, "list", {}, { kind: "bonus" }, { kind: "folder" }, { kind: "picked", of: "a.mp3" }, { kind: "picked", of: [1] },
    { kind: "version", of: { ...WAV, folder: 1 } }, { kind: "version", of: { ...WAV, trial: undefined } },
  ]) {
    expect(readAudioSource(value)).toBeNull();
  }
});

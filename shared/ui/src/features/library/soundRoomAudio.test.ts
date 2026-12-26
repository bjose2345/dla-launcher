import { describe, expect, it } from "vitest";

import {
  FakeAudioContext,
  FakeBuffer,
  FakeFilter,
  FakeGain,
  FakeParam,
  FakeNode,
  FakeScheduledSource,
  reachable,
  straightPath,
} from "../../test/fakeAudioContext";
import { BACKGROUND_SOUNDS, DEFAULT_SOUND_ROOM, equalizerPreGain, type BackgroundSound, type SoundRoomSettings } from "./soundRoom";
import {
  brownNoise,
  fillLoop,
  openSoundRoomAudio,
  patterNoise,
  pinkNoise,
  randomSequence,
  shapePatter,
  type SoundRoomContext,
} from "./soundRoomAudio";

const ELEMENT = { id: "player-element" } as unknown as HTMLMediaElement;

function open() {
  const context = new FakeAudioContext();
  const audio = openSoundRoomAudio(context as unknown as SoundRoomContext);
  return { context, audio };
}

function withSound(sound: BackgroundSound, on = true, volume = 0.5): SoundRoomSettings {
  return {
    ...DEFAULT_SOUND_ROOM,
    sounds: { ...DEFAULT_SOUND_ROOM.sounds, [sound]: { on, volume } },
  };
}

/**
 * The picked recipes (ADR 0108): filters as "type Hz Q", noises as "noise
 * rate", slow waves in Hz, and the sound's own gains (mixes, layers, drop
 * gates and every depth), the output's level aside.
 */
const RECIPES: Record<BackgroundSound, { filters: string[]; noises: string[]; waves: number[]; gains: number[] }> = {
  softRain: {
    filters: ["highpass 800 0.7", "lowpass 4500 0.7", "bandpass 4000 0.8", "highpass 2000 0.7"],
    noises: ["pink 1", "pink 0.83", "white 1", "patter 1"],
    waves: [0.09],
    gains: [0.38, 0.038, 0, 0.16],
  },
  windowRain: {
    filters: ["highpass 400 0.7", "lowpass 6500 0.7", "bandpass 3200 0.8", "highpass 1500 0.7"],
    noises: ["pink 1", "pink 0.83", "white 1", "patter 1"],
    waves: [0.09],
    gains: [0.6, 0.06, 0, 0.5],
  },
  heavyRain: {
    filters: [
      "highpass 300 0.7",
      "lowpass 7000 0.7",
      "bandpass 2200 0.8",
      "highpass 900 0.7",
      "bandpass 5000 0.8",
      "highpass 2500 0.7",
      "lowpass 180 0.7",
    ],
    noises: ["pink 1", "pink 0.83", "white 1", "quickPatter 1", "white 1", "patter 1", "brown 1"],
    waves: [0.09],
    gains: [0.8, 0.08, 0, 0.8, 0, 0.5, 0.55],
  },
  breeze: {
    filters: ["bandpass 320 0.6"],
    noises: ["brown 1"],
    waves: [0.06, 0.043],
    gains: [1.6, 140, 0.6],
  },
  gusts: {
    filters: ["bandpass 500 1.2", "lowpass 1200 0.7"],
    noises: ["pink 1"],
    waves: [0.11, 0.07],
    gains: [1.4, 260, 0.7],
  },
  whiteNoise: {
    filters: [],
    noises: ["white 1"],
    waves: [],
    gains: [],
  },
  deepNoise: {
    filters: ["highpass 40 -3", "lowpass 1000 -6"],
    noises: ["brown 1", "brown 0.91"],
    waves: [],
    gains: [1],
  },
};

const LOUDNESSES = ["patter", "quickPatter"];

function describeFilter(node: FakeFilter): string {
  return `${node.type} ${node.frequency.value} ${node.Q.value}`;
}

/** Which of the five noises a buffer holds, from its length at the fake's rate and its values. */
function noiseOf(buffer: FakeBuffer): string {
  const seconds = buffer.length / buffer.sampleRate;
  if (seconds === 5) return "quickPatter";
  if (seconds === 6) return "white";
  if (seconds === 8) return "brown";
  return Math.min(...buffer.getChannelData(0)) >= 0 ? "patter" : "pink";
}

function bothChannels(buffer: FakeBuffer): number[] {
  return [...buffer.getChannelData(0), ...buffer.getChannelData(1)];
}

/** The node a setting belongs to, so a way into a setting counts as a way into its node. */
function ownerOf(context: FakeAudioContext, param: FakeParam): FakeNode | undefined {
  return context.nodes.find((node) =>
    (node instanceof FakeGain && node.gain === param)
    || (node instanceof FakeFilter && (node.frequency === param || node.Q === param || node.gain === param)));
}

/** Whether a signal can come back to a node it left, through sounds or settings. */
function hasLoop(context: FakeAudioContext): boolean {
  const state = new Map<FakeNode, "open" | "done">();
  const visit = (node: FakeNode): boolean => {
    if (state.get(node) === "open") return true;
    if (state.get(node) === "done") return false;
    state.set(node, "open");
    for (const { to } of node.connections) {
      const next = to instanceof FakeNode ? to : ownerOf(context, to);
      if (next && visit(next)) return true;
    }
    state.set(node, "done");
    return false;
  };
  return context.nodes.some(visit);
}

/**
 * How far down the slow waves and noises moving a setting can take it: a wave
 * swings by its depth both ways, a noise by its depth times its own values.
 */
function lowestPush(context: FakeAudioContext, param: FakeParam): number | null {
  const pushes = context.nodes.flatMap((node) => {
    if (!(node instanceof FakeGain) || !node.connections.some((connection) => connection.to === param)) return [];
    const input = context.nodes.find((other) => other.connections.some((connection) => connection.to === node));
    const depth = node.gain.value;
    if (input instanceof FakeScheduledSource && input.buffer) {
      const data = bothChannels(input.buffer);
      return [Math.min(depth * Math.min(...data), depth * Math.max(...data))];
    }
    return [-Math.abs(depth)];
  });
  return pushes.length > 0 ? pushes.reduce((sum, push) => sum + push, 0) : null;
}

function elementSource(context: FakeAudioContext): FakeNode {
  const entry = context.elementSources[0];
  if (!entry) throw new Error("the element was not captured");
  return entry.node;
}

describe("sound room graph", () => {
  it("makes nothing that sounds while everything is at its default", () => {
    const { context, audio } = open();

    audio.apply(DEFAULT_SOUND_ROOM, { bed: true, master: 1 });

    expect(context.sources()).toEqual([]);
    expect(context.elementSources).toEqual([]);
    expect(context.ofKind("filter")).toEqual([]);
    expect(audio.captured()).toBe(false);
    expect(audio.analyser).toBeNull();
  });

  it("joins a captured voice straight to the analyser while balance and tone are neutral", () => {
    const { context, audio } = open();
    audio.apply(DEFAULT_SOUND_ROOM, { bed: false, master: 1 });

    audio.capture(ELEMENT);

    expect(context.elementSources[0]?.element).toBe(ELEMENT);
    expect(straightPath(elementSource(context))).toEqual(["element-source", "analyser", "destination"]);
    expect(context.ofKind("splitter")).toEqual([]);
  });

  it("puts tone and balance between the voice and the analyser, and sets the far side down", () => {
    const { context, audio } = open();
    const settings = { ...DEFAULT_SOUND_ROOM, balance: -0.4, tone: -1 };
    audio.apply(settings, { bed: false, master: 1 });

    audio.capture(ELEMENT);

    const source = elementSource(context);
    const [analyser] = context.ofKind("analyser");
    expect(source.connections.map((connection) => (connection.to as FakeNode).kind)).toEqual(["filter"]);
    expect(reachable(source).has(analyser!)).toBe(true);
    expect(reachable(source).has(context.destination)).toBe(true);
    const [splitter] = context.ofKind("splitter");
    const [merger] = context.ofKind("merger");
    const sides = splitter!.connections.map((connection) => connection.to as FakeGain);
    expect(splitter!.connections.map((connection) => connection.output)).toEqual([0, 1]);
    expect(sides.map((side) => side.connections[0]?.input)).toEqual([0, 1]);
    expect(sides.every((side) => side.connections[0]?.to === merger)).toBe(true);
    expect(sides[0]!.gain.value).toBe(1);
    expect(sides[1]!.gain.value).toBeCloseTo(0.6, 6);
    const shelf = source.connections[0]!.to as FakeFilter;
    expect(shelf.type).toBe("highshelf");
    expect(shelf.gain.value).toBe(-8);
    const upmix = context.ofKind("gain").find((node) => node.channelCountMode === "explicit");
    expect(upmix?.channelCount).toBe(2);
  });

  it("adds the voice chain when a setting moves while captured, and settles back when neutral again", () => {
    const { context, audio } = open();
    audio.apply(DEFAULT_SOUND_ROOM, { bed: false, master: 1 });
    audio.capture(ELEMENT);
    const source = elementSource(context);

    audio.apply({ ...DEFAULT_SOUND_ROOM, balance: 0.5 }, { bed: false, master: 1 });
    expect(straightPath(source)[1]).toBe("filter");

    audio.apply(DEFAULT_SOUND_ROOM, { bed: false, master: 1 });
    expect(straightPath(source)[1]).toBe("filter");
    audio.settle();
    expect(straightPath(source)).toEqual(["element-source", "analyser", "destination"]);
  });

  describe("equalizer", () => {
    const night = { ...DEFAULT_SOUND_ROOM, equalizer: { on: true, choice: "night", custom: null } } as const;
    const bands = (context: FakeAudioContext) => context.ofKind("filter").slice(1) as FakeFilter[];

    it("puts the headroom and ten filters before Tone", () => {
      const { context, audio } = open();
      const settings = { ...night, tone: 0.5 };
      audio.apply(settings, { bed: false, master: 1 });
      audio.capture(ELEMENT);

      const source = elementSource(context);
      expect(straightPath(source).slice(0, 13))
        .toEqual(["element-source", "gain", ...Array<string>(10).fill("filter"), "filter"]);
      const shelf = context.ofKind("filter")[0] as FakeFilter;
      expect(bands(context).map((band) => `${band.type} ${band.frequency.value}`)).toEqual([
        "lowshelf 44", "peaking 62", "peaking 125", "peaking 250", "peaking 500", "peaking 1000", "peaking 2000",
        "peaking 4000", "peaking 8000", "highshelf 11300",
      ]);
      expect(bands(context).map((band) => band.gain.value)).toEqual([-6, -4, -2, 0, 1, 1, 0, -2, -4, -5]);
      expect(bands(context)[9]!.connections.map((connection) => connection.to)).toEqual([shelf]);
      expect((source.connections[0]!.to as FakeGain).gain.value).toBe(equalizerPreGain(settings, context.sampleRate));
    });

    it("joins and leaves a playing voice flat, with one path at every moment", () => {
      const { context, audio } = open();
      audio.apply(DEFAULT_SOUND_ROOM, { bed: false, master: 1 });
      audio.capture(ELEMENT);
      const source = elementSource(context);

      audio.apply(night, { bed: false, master: 1 });
      expect(source.connections).toHaveLength(1);
      expect(bands(context)[0]!.gain.targets.at(-1)).toMatchObject({ value: -6, constant: 0.04 });

      audio.apply(DEFAULT_SOUND_ROOM, { bed: false, master: 1 });
      expect(bands(context).every((band) => band.gain.value === 0)).toBe(true);
      expect((source.connections[0]!.to as FakeGain).gain.value).toBe(1);
      audio.settle();
      expect(straightPath(source)).toEqual(["element-source", "analyser", "destination"]);
    });

    it("leaves at the next track while Tone stays, and comes back into the same chain", () => {
      const { context, audio } = open();
      audio.apply({ ...night, tone: -1 }, { bed: false, master: 1 });
      audio.capture(ELEMENT);
      const source = elementSource(context);
      const shelf = context.ofKind("filter")[0];

      audio.apply({ ...DEFAULT_SOUND_ROOM, tone: -1 }, { bed: false, master: 1 });
      audio.settle();
      expect(source.connections.map((connection) => connection.to)).toEqual([shelf]);

      audio.apply({ ...night, tone: -1 }, { bed: false, master: 1 });
      expect(straightPath(source).slice(0, 13).filter((kind) => kind === "filter")).toHaveLength(11);
      expect(source.connections).toHaveLength(1);
      expect(reachable(source).has(shelf!)).toBe(true);
    });

    it("stays out of the path for Balance and Tone alone, and never touches the background", () => {
      const { context, audio } = open();
      audio.apply({ ...withSound("whiteNoise"), balance: 0.5 }, { bed: true, master: 1 });
      audio.capture(ELEMENT);
      expect(context.ofKind("filter")).toHaveLength(1);

      audio.apply({ ...night, sounds: withSound("whiteNoise").sounds }, { bed: true, master: 1 });
      for (const sound of context.sources()) {
        expect(bands(context).some((band) => reachable(sound).has(band))).toBe(false);
      }
    });
  });

  it("never sends the background through the voice's balance and tone", () => {
    const { context, audio } = open();
    const settings = { ...withSound("softRain"), balance: 1, tone: 1 };
    audio.apply(settings, { bed: true, master: 1 });
    audio.capture(ELEMENT);

    const [shelf] = context.ofKind("filter").filter((node) => (node as FakeFilter).type === "highshelf");
    for (const source of context.sources()) {
      expect(reachable(source).has(shelf!)).toBe(false);
      expect(reachable(source).has(context.ofKind("analyser")[0]!)).toBe(false);
    }
  });

  it.each(BACKGROUND_SOUNDS)("plays %s as looped noise through the play gate and the level", (sound) => {
    const { context, audio } = open();

    audio.apply(withSound(sound, true, 0.5), { bed: true, master: 0.8 });

    const buffers = context.sources().filter((source) => source.kind === "buffer-source");
    expect(buffers.length).toBeGreaterThanOrEqual(1);
    expect(buffers.every((source) => source.loop && source.started !== null)).toBe(true);
    for (const source of buffers) {
      const setting = [...reachable(source)]
        .flatMap((node) => node.connections.map((connection) => connection.to))
        .find((to): to is FakeParam => to instanceof FakeParam);
      const heard = setting ? context.nodes.find((node) => node instanceof FakeGain && node.gain === setting) : source;
      expect(heard && reachable(heard).has(context.destination)).toBe(true);
    }
    const gates = context.ofKind("gain").filter((node) => node.connections.some((c) => c.to === context.destination));
    expect(gates).toHaveLength(1);
    expect((gates[0] as FakeGain).gain.value).toBe(0.8);
  });

  it.each(Object.entries(RECIPES))("builds %s by its recipe", (sound, recipe) => {
    const { context, audio } = open();

    audio.apply(withSound(sound as BackgroundSound), { bed: true, master: 1 });

    expect(context.ofKind("filter").map((node) => describeFilter(node as FakeFilter)).sort())
      .toEqual([...recipe.filters].sort());
    expect(context.sources().filter((source) => source.kind === "buffer-source")
      .map((source) => `${noiseOf(source.buffer!)} ${source.playbackRate.value}`).sort())
      .toEqual([...recipe.noises].sort());
    expect(context.sources().filter((source) => source.kind === "oscillator")
      .map((source) => source.frequency.value).sort())
      .toEqual([...recipe.waves].sort());
    const [, , output, ...own] = context.ofKind("gain") as FakeGain[];
    expect(output!.connections.map((connection) => connection.to)).toEqual([context.ofKind("gain")[0]]);
    expect(own.map((node) => Number(node.gain.value.toFixed(6))).sort()).toEqual([...recipe.gains].sort());
  });

  it.each(BACKGROUND_SOUNDS)("never takes %s's gains below zero or a filter below 0 Hz, and never feeds back", (sound) => {
    const { context, audio } = open();
    audio.apply(withSound(sound), { bed: true, master: 1 });

    const lowest: number[] = [];
    for (const node of context.nodes) {
      const params = [
        node instanceof FakeGain ? node.gain : null,
        node instanceof FakeFilter ? node.frequency : null,
      ].filter((param): param is FakeParam => param !== null);
      for (const param of params) {
        const push = lowestPush(context, param);
        if (push !== null) lowest.push(param.value + push);
      }
    }

    const drops = RECIPES[sound].noises.filter((noise) => LOUDNESSES.includes(noise.split(" ")[0]!)).length;
    expect(lowest.length).toBe(RECIPES[sound].waves.length + drops);
    for (const value of lowest) expect(value).toBeGreaterThanOrEqual(0);
    for (const source of context.sources()) {
      if (!source.buffer || !LOUDNESSES.includes(noiseOf(source.buffer))) continue;
      const data = bothChannels(source.buffer);
      expect(Math.min(...data)).toBeGreaterThanOrEqual(0);
      expect(Math.max(...data)).toBeLessThanOrEqual(1);
    }
    expect(hasLoop(context)).toBe(false);
  });

  it("shares five noises between all seven sounds, makes each once, and never plays one in step with itself", () => {
    const { context, audio } = open();
    const everything = {
      ...DEFAULT_SOUND_ROOM,
      sounds: Object.fromEntries(BACKGROUND_SOUNDS.map((sound) => [sound, { on: true, volume: 0.5 }])),
    } as SoundRoomSettings;

    audio.apply(everything, { bed: true, master: 1 });

    const buffers = new Set(context.sources().flatMap((source) => (source.buffer ? [source.buffer] : [])));
    expect([...buffers].map(noiseOf).sort()).toEqual(["brown", "patter", "pink", "quickPatter", "white"]);
    const sameNoiseSameRate = new Map<string, { seconds: number; offsets: number[] }>();
    for (const source of context.sources().filter((node) => node.buffer)) {
      const key = `${noiseOf(source.buffer!)} ${source.playbackRate.value}`;
      const entry = sameNoiseSameRate.get(key) ?? { seconds: source.buffer!.length / source.buffer!.sampleRate, offsets: [] };
      entry.offsets.push(source.started!.offset);
      sameNoiseSameRate.set(key, entry);
    }
    expect(sameNoiseSameRate.get("white 1")?.offsets).toHaveLength(5);
    for (const { seconds, offsets } of sameNoiseSameRate.values()) {
      for (const [index, first] of offsets.entries()) {
        for (const second of offsets.slice(index + 1)) {
          const apart = Math.abs(first - second);
          expect(Math.min(apart, seconds - apart)).toBeGreaterThanOrEqual(0.35);
        }
      }
    }
  });

  it("makes the seven sounds from different graphs", () => {
    const shapes = BACKGROUND_SOUNDS.map((sound) => {
      const { context, audio } = open();
      audio.apply(withSound(sound), { bed: true, master: 1 });
      return context.ofKind("filter").map((node) => describeFilter(node as FakeFilter)).sort().join(",")
        + `|${context.sources().length}`;
    });

    expect(new Set(shapes).size).toBe(BACKGROUND_SOUNDS.length);
  });

  it("follows playback with the play gate and fades instead of jumping", () => {
    const { context, audio } = open();
    audio.apply(withSound("gusts"), { bed: true, master: 1 });
    const gate = context.ofKind("gain").find((node) =>
      node.connections.some((c) => c.to instanceof FakeGain && c.to.connections.some((d) => d.to === context.destination)))! as FakeGain;

    audio.apply(withSound("gusts"), { bed: false, master: 1 });

    expect(gate.gain.targets.map((target) => target.value)).toEqual([1, 0]);
    expect(gate.gain.targets.every((target) => target.constant > 0)).toBe(true);
  });

  it("fades a sound switched off and stops its sources after the fade", () => {
    const { context, audio } = open();
    audio.apply(withSound("whiteNoise"), { bed: true, master: 1 });
    const sources = context.sources();
    context.currentTime = 12;

    audio.apply(withSound("whiteNoise", false), { bed: true, master: 1 });

    expect(sources.every((source) => source.stoppedAt !== null && source.stoppedAt > 12)).toBe(true);
    const output = context.ofKind("gain").find((node) =>
      node instanceof FakeGain && node.gain.targets.at(-1)?.value === 0 && node.gain.targets.length >= 2) as FakeGain;
    expect(output).toBeDefined();
    sources[0]!.onended?.();
    expect(output.connections).toEqual([]);
  });

  it("builds a sound once and changes only its level when its slider moves", () => {
    const { context, audio } = open();
    audio.apply(withSound("windowRain", true, 0.5), { bed: true, master: 1 });
    const count = context.nodes.length;

    audio.apply(withSound("windowRain", true, 1), { bed: true, master: 1 });

    expect(context.nodes.length).toBe(count);
  });

  it("lets go of the element and closes the context when disposed", () => {
    const { context, audio } = open();
    audio.apply({ ...withSound("heavyRain"), tone: 0.5 }, { bed: true, master: 1 });
    audio.capture(ELEMENT);
    const source = elementSource(context);

    audio.releaseElement();
    expect(audio.captured()).toBe(false);
    expect(audio.analyser).toBeNull();
    expect(source.connections).toEqual([]);

    audio.dispose();
    expect(context.state).toBe("closed");
    expect(context.destination.connections).toEqual([]);
    expect(context.nodes.filter((node) => node.connections.some((c) => c.to === context.destination))).toEqual([]);
  });

  it("does not call stop when disposing, so no source is stopped twice", () => {
    const { context, audio } = open();
    audio.apply(withSound("breeze"), { bed: true, master: 1 });

    audio.dispose();

    expect(context.sources().every((source: FakeScheduledSource) => source.stoppedAt === null)).toBe(true);
  });
});

describe("generated sounds", () => {
  it("repeats the same random sequence for the same seed", () => {
    const first = randomSequence(7);
    const second = randomSequence(7);
    const values = Array.from({ length: 5 }, () => first());

    expect(Array.from({ length: 5 }, () => second())).toEqual(values);
    expect(values.every((value) => value >= 0 && value < 1)).toBe(true);
  });

  it("continues a loop at its start with the sample the noise would have made next", () => {
    const channel = new Float32Array(8);
    let count = 0;

    fillLoop(channel, () => count++, 4);

    expect(channel[0]).toBe(8);
    expect(Array.from(channel.slice(4))).toEqual([4, 5, 6, 7]);
    expect(channel[2]).toBeCloseTo(2 * Math.SQRT1_2 + 10 * Math.SQRT1_2, 5);
    expect(count).toBe(12);
  });

  it("has no step at any noise's loop point that the noise itself would not make", () => {
    const { context, audio } = open();
    const everything = {
      ...DEFAULT_SOUND_ROOM,
      sounds: Object.fromEntries(BACKGROUND_SOUNDS.map((sound) => [sound, { on: true, volume: 0.5 }])),
    } as SoundRoomSettings;
    audio.apply(everything, { bed: true, master: 1 });

    const buffers = new Set(context.sources().flatMap((source) => (source.buffer ? [source.buffer] : [])));
    expect(buffers.size).toBe(5);
    for (const buffer of buffers) {
      for (const channel of [0, 1]) {
        const data = buffer.getChannelData(channel);
        let largest = 0;
        let squares = 0;
        for (let index = 1; index < data.length; index += 1) {
          const step = Math.abs(data[index]! - data[index - 1]!);
          largest = Math.max(largest, step);
          squares += step * step;
        }
        const wrap = Math.abs(data[0]! - data[data.length - 1]!);
        expect(wrap).toBeLessThanOrEqual(largest);
        expect(wrap).toBeLessThanOrEqual(4 * Math.sqrt(squares / (data.length - 1)));
      }
      expect(buffer.getChannelData(0)).not.toEqual(buffer.getChannelData(1));
    }
  });

  it("makes the noises with the picked recipes' numbers", () => {
    const one = () => 1;

    expect(brownNoise(one)()).toBeCloseTo((3.5 * 0.02) / 1.02, 9);
    expect(pinkNoise(one)()).toBeCloseTo(0.11 * (0.0555179 + 0.0750759 + 0.153852 + 0.3104856 + 0.5329522 - 0.016898 + 0.5362), 9);
    expect(patterNoise(one, 48_000, 9)()).toBeCloseTo((2 * Math.PI * 9) / 48_000, 9);
    expect(patterNoise(one, 48_000, 24)()).toBeCloseTo((2 * Math.PI * 24) / 48_000, 9);
  });

  it("shapes the patter into a loudness from 0 to 1 that peaks once in a while", () => {
    const channel = Float32Array.from([0.5, -1, 0.25, 0]);

    shapePatter(channel);

    expect(Array.from(channel)).toEqual([0.5 ** 1.4, 1, 0.25 ** 1.4, 0].map(Math.fround));
  });
});

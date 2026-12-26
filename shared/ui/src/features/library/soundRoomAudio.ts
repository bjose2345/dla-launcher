import { EQUALIZER_FILTERS, equalizerSounds, heardGains } from "./equalizer";
import {
  BACKGROUND_SOUNDS,
  TONE_SHELF_HZ,
  balanceGains,
  equalizerPreGain,
  soundGain,
  toneShelfDb,
  toneTrim,
  voiceIsNeutral,
  type BackgroundSound,
  type SoundRoomSettings,
} from "./soundRoom";

/**
 * The part of the Web Audio API the sound room uses. Only nodes every engine
 * the launcher runs on has had for years: no `StereoPannerNode`, no
 * `AudioWorklet`, no `ScriptProcessorNode`.
 */
export type SoundRoomContext = Pick<
  AudioContext,
  | "createAnalyser"
  | "createBiquadFilter"
  | "createBuffer"
  | "createBufferSource"
  | "createChannelMerger"
  | "createChannelSplitter"
  | "createGain"
  | "createMediaElementSource"
  | "createOscillator"
  | "currentTime"
  | "destination"
  | "sampleRate"
  | "state"
  | "resume"
  | "suspend"
  | "close"
>;

/** How fast the background follows play and pause: about 0.4 seconds. */
const BED_FADE_SECONDS = 0.12;
/** How fast a slider's change is heard: quick, but never a click. */
const SETTING_SECONDS = 0.04;
/** How fast the level follows the volume and the sleep timer's fade. */
const LEVEL_SECONDS = 0.08;
/** A sound switched off stops once its fade has gone quiet. */
const STOP_AFTER_SECONDS = 0.8;

/**
 * Each sound's gain with its slider at the top: the levels the owner picked
 * by ear on 2026-12-20 (ADR 0108). `soundRoomLoudness.test.ts` keeps each
 * sound's calculated loudness where these levels put it.
 */
const SOUND_LEVELS: Record<BackgroundSound, number> = {
  softRain: 1,
  windowRain: 1,
  heavyRain: 1,
  breeze: 1,
  gusts: 1,
  whiteNoise: 0.22,
  deepNoise: 1.45,
};

/**
 * The five noises every sound is made from, at the picked recipes' lengths.
 * Each is made once, the first time a sound needs it, from a fixed seed, with
 * different noise in its two channels. The two patters are loudnesses, not
 * sounds: they open the gains of the rains' drops, slowly and quickly.
 */
const NOISES = {
  white: { seconds: 6, seed: 0x3c6e },
  pink: { seconds: 7, seed: 0x9e37 },
  brown: { seconds: 8, seed: 0x7f4a },
  patter: { seconds: 7, seed: 0x2d51, patterHz: 9 },
  quickPatter: { seconds: 5, seed: 0x6b13, patterHz: 24 },
} as const;
type NoiseKind = keyof typeof NOISES;
const NOISE_KINDS = Object.keys(NOISES) as NoiseKind[];

/** Long enough for the slowest filter in a noise to forget where it started. */
const SETTLE_SECONDS = 0.2;
/** The stretch at a buffer's start that the noise made past its end fades into. */
const SEAM_SECONDS = 0.25;
const PATTER_CURVE = 1.4;

/** A repeatable random sequence (mulberry32), so a sound is the same on every start. */
export function randomSequence(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let value = state;
    value = Math.imul(value ^ (value >>> 15), value | 1);
    value ^= value + Math.imul(value ^ (value >>> 7), value | 61);
    return ((value ^ (value >>> 14)) >>> 0) / 4_294_967_296;
  };
}

function whiteNoise(random: () => number): () => number {
  return () => random() * 2 - 1;
}

/** Paul Kellet's pink filter over white noise. */
export function pinkNoise(random: () => number): () => number {
  let b0 = 0;
  let b1 = 0;
  let b2 = 0;
  let b3 = 0;
  let b4 = 0;
  let b5 = 0;
  let b6 = 0;
  return () => {
    const white = random() * 2 - 1;
    b0 = 0.99886 * b0 + white * 0.0555179;
    b1 = 0.99332 * b1 + white * 0.0750759;
    b2 = 0.969 * b2 + white * 0.153852;
    b3 = 0.8665 * b3 + white * 0.3104856;
    b4 = 0.55 * b4 + white * 0.5329522;
    b5 = -0.7616 * b5 - white * 0.016898;
    const value = (b0 + b1 + b2 + b3 + b4 + b5 + b6 + white * 0.5362) * 0.11;
    b6 = white * 0.115926;
    return value;
  };
}

/** White noise through a leaky integrator. */
export function brownNoise(random: () => number): () => number {
  let level = 0;
  return () => {
    level = (level + 0.02 * (random() * 2 - 1)) / 1.02;
    return level * 3.5;
  };
}

/**
 * White noise through a one-pole low-pass: the patter's loudness changes
 * below `cutoffHz`. `shapePatter` makes it a loudness.
 */
export function patterNoise(random: () => number, sampleRate: number, cutoffHz: number): () => number {
  const step = (2 * Math.PI * cutoffHz) / sampleRate;
  let level = 0;
  return () => {
    level += step * (random() * 2 - 1 - level);
    return level;
  };
}

/**
 * Fills a channel to be played as a loop. The noise made past the channel's
 * end fades into its start, so the sample after the last one is the one the
 * noise would have made next and the loop point has no step. The fade keeps
 * the power even, as two unrelated noises add by power.
 */
export function fillLoop(channel: Float32Array, next: () => number, seamLength: number): void {
  for (let index = 0; index < channel.length; index += 1) channel[index] = next();
  const fade = Math.min(Math.max(0, Math.floor(seamLength)), channel.length);
  for (let index = 0; index < fade; index += 1) {
    const angle = (Math.PI / 2) * (index / fade);
    channel[index] = (channel[index] ?? 0) * Math.sin(angle) + next() * Math.cos(angle);
  }
}

/** The patter's loudness: 0 to 1, mostly low with soft peaks. */
export function shapePatter(channel: Float32Array): void {
  let peak = 0;
  for (const value of channel) peak = Math.max(peak, Math.abs(value));
  if (peak <= 0) return;
  for (let index = 0; index < channel.length; index += 1) {
    channel[index] = (Math.abs(channel[index] ?? 0) / peak) ** PATTER_CURVE;
  }
}

function noiseSamples(kind: NoiseKind, random: () => number, sampleRate: number): () => number {
  const noise = NOISES[kind];
  if ("patterHz" in noise) return patterNoise(random, sampleRate, noise.patterHz);
  if (kind === "white") return whiteNoise(random);
  if (kind === "pink") return pinkNoise(random);
  return brownNoise(random);
}

function makeNoise(context: SoundRoomContext, kind: NoiseKind): AudioBuffer {
  const { seconds, seed } = NOISES[kind];
  const rate = context.sampleRate;
  const buffer = context.createBuffer(2, Math.round(seconds * rate), rate);
  const random = randomSequence(seed);
  for (let channel = 0; channel < 2; channel += 1) {
    const next = noiseSamples(kind, random, rate);
    for (let index = Math.round(SETTLE_SECONDS * rate); index > 0; index -= 1) next();
    const data = buffer.getChannelData(channel);
    fillLoop(data, next, SEAM_SECONDS * rate);
    if ("patterHz" in NOISES[kind]) shapePatter(data);
  }
  return buffer;
}

interface PlayingSound {
  output: GainNode;
  sources: AudioScheduledSourceNode[];
}

type SoundBuffers = Record<NoiseKind, () => AudioBuffer>;

function loopSource(context: SoundRoomContext, buffer: AudioBuffer, rate: number, offsetSeconds: number) {
  const source = context.createBufferSource();
  source.buffer = buffer;
  source.loop = true;
  source.playbackRate.value = rate;
  source.start(0, offsetSeconds);
  return source;
}

function filter(context: SoundRoomContext, type: BiquadFilterType, frequency: number, q: number) {
  const node = context.createBiquadFilter();
  node.type = type;
  node.frequency.value = frequency;
  node.Q.value = q;
  return node;
}

function gain(context: SoundRoomContext, value: number) {
  const node = context.createGain();
  node.gain.value = value;
  return node;
}

// One connect per call: older WebKit's connect returns nothing to chain on.
function chain(...nodes: AudioNode[]): void {
  for (let index = 0; index + 1 < nodes.length; index += 1) nodes[index]!.connect(nodes[index + 1]!);
}

/** A slow wave moving several settings at once, each by its own depth. */
function sway(context: SoundRoomContext, frequency: number, targets: Array<[AudioParam, number]>) {
  const oscillator = context.createOscillator();
  oscillator.frequency.value = frequency;
  for (const [param, depth] of targets) {
    const scaled = gain(context, depth);
    oscillator.connect(scaled);
    scaled.connect(param);
  }
  oscillator.start();
  return oscillator;
}

// Web Audio reads the Q of a low-pass or high-pass in dB: -3 is the flat
// (Butterworth) knee, -6 the softest, two one-pole slopes meeting there.
const FLAT_Q_DB = -3;
const SOFT_Q_DB = -6;

/** How many times one sound may play the same noise at the same rate. */
const PLACES_PER_SOUND = 2;

/**
 * Where a source starts in its buffer. The buffer is cut into evenly spaced
 * places, a few for each sound, so two sources playing the same noise at the
 * same rate, in one sound or in two, start at least a fourteenth of the
 * buffer apart and are never in step.
 */
function startPlace(sound: BackgroundSound, turn: number, length: number): number {
  const place = BACKGROUND_SOUNDS.indexOf(sound) * PLACES_PER_SOUND + turn;
  return Math.floor((place * length) / (BACKGROUND_SOUNDS.length * PLACES_PER_SOUND));
}

/**
 * The seven sounds, from looped noise through filters, each as the owner
 * picked it by ear on 2026-12-20 (ADR 0108), with the numbers kept.
 */
function buildSound(context: SoundRoomContext, sound: BackgroundSound, buffers: SoundBuffers): PlayingSound {
  const output = gain(context, 0);
  const sources: AudioScheduledSourceNode[] = [];
  const turns = new Map<string, number>();
  const play = (kind: NoiseKind, rate: number) => {
    const buffer = buffers[kind]();
    const turn = turns.get(`${kind} ${rate}`) ?? 0;
    turns.set(`${kind} ${rate}`, turn + 1);
    const source = loopSource(context, buffer, rate, startPlace(sound, turn, buffer.length) / buffer.sampleRate);
    sources.push(source);
    return source;
  };
  const swing = (frequency: number, targets: Array<[AudioParam, number]>) => {
    sources.push(sway(context, frequency, targets));
  };
  const rainBed = (level: number, lowest: number, highest: number) => {
    const mix = gain(context, level);
    chain(play("pink", 1), mix);
    chain(play("pink", 0.83), mix);
    chain(mix, filter(context, "highpass", lowest, 0.7), filter(context, "lowpass", highest, 0.7), output);
    swing(0.09, [[mix.gain, level * 0.1]]);
  };
  const drops = (band: number, lowest: number, loudness: NoiseKind, depth: number) => {
    const opened = gain(context, 0);
    const opening = gain(context, depth);
    chain(play("white", 1), filter(context, "bandpass", band, 0.8), filter(context, "highpass", lowest, 0.7), opened, output);
    chain(play(loudness, 1), opening);
    opening.connect(opened.gain);
  };

  switch (sound) {
    case "softRain":
      rainBed(0.38, 800, 4_500);
      drops(4_000, 2_000, "patter", 0.16);
      break;
    case "windowRain":
      rainBed(0.6, 400, 6_500);
      drops(3_200, 1_500, "patter", 0.5);
      break;
    case "heavyRain":
      rainBed(0.8, 300, 7_000);
      drops(2_200, 900, "quickPatter", 0.8);
      drops(5_000, 2_500, "patter", 0.5);
      chain(play("brown", 1), filter(context, "lowpass", 180, 0.7), gain(context, 0.55), output);
      break;
    case "breeze": {
      const band = filter(context, "bandpass", 320, 0.6);
      const level = gain(context, 1.6);
      chain(play("brown", 1), band, level, output);
      swing(0.06, [[band.frequency, 140]]);
      swing(0.043, [[level.gain, 0.6]]);
      break;
    }
    case "gusts": {
      const band = filter(context, "bandpass", 500, 1.2);
      const level = gain(context, 1.4);
      chain(play("pink", 1), band, filter(context, "lowpass", 1_200, 0.7), level, output);
      swing(0.11, [[band.frequency, 260]]);
      swing(0.07, [[level.gain, 0.7]]);
      break;
    }
    case "whiteNoise":
      chain(play("white", 1), output);
      break;
    case "deepNoise": {
      const mix = gain(context, 1);
      chain(play("brown", 1), mix);
      chain(play("brown", 0.91), mix);
      chain(mix, filter(context, "highpass", 40, FLAT_Q_DB), filter(context, "lowpass", 1_000, SOFT_Q_DB), output);
      break;
    }
  }
  return { output, sources };
}

interface VoiceChain {
  input: AudioNode;
  output: AudioNode;
  tone: BiquadFilterNode;
  trim: GainNode;
  left: GainNode;
  right: GainNode;
}

/**
 * Tone, then balance. The voice is made two channels first, so a mono
 * recording plays on both sides before one side is turned down.
 */
function buildVoiceChain(context: SoundRoomContext): VoiceChain {
  const tone = filter(context, "highshelf", TONE_SHELF_HZ, 0.7);
  tone.gain.value = 0;
  const trim = gain(context, 1);
  const upmix = gain(context, 1);
  upmix.channelCount = 2;
  upmix.channelCountMode = "explicit";
  upmix.channelInterpretation = "speakers";
  const splitter = context.createChannelSplitter(2);
  const left = gain(context, 1);
  const right = gain(context, 1);
  const merger = context.createChannelMerger(2);
  chain(tone, trim, upmix, splitter);
  splitter.connect(left, 0);
  splitter.connect(right, 1);
  left.connect(merger, 0, 0);
  right.connect(merger, 0, 1);
  return { input: tone, output: merger, tone, trim, left, right };
}

interface EqualizerChain {
  input: GainNode;
  bands: BiquadFilterNode[];
  output: AudioNode;
}

/** The headroom, then one filter for each band. As built it leaves the sound as it is. */
function buildEqualizer(context: SoundRoomContext): EqualizerChain {
  const input = gain(context, 1);
  const bands = EQUALIZER_FILTERS.map((shape) => {
    const node = filter(context, shape.type, shape.hz, shape.q);
    node.gain.value = 0;
    return node;
  });
  chain(input, ...bands);
  return { input, bands, output: bands[bands.length - 1]! };
}

export interface SoundRoomLevel {
  /** Whether the background plays: it follows playback. */
  bed: boolean;
  /** The player's volume times the sleep timer's fade, for the background. */
  master: number;
}

/**
 * The launcher's one Web Audio graph. The voice reaches it only once
 * `capture` takes the player's element; until then the element plays on its
 * own and only the background runs here.
 *
 * ```text
 * element → source → [[pre-gain → ten bands] → tone → trim → 2 ch → split → L/R → merge] → analyser → destination
 * sounds → each sound's gain → bed (play/pause) → level (volume, sleep fade) → destination
 * ```
 *
 * The voice's volume stays the element's own: Chromium applies it before the
 * element's sound enters the graph.
 */
export interface SoundRoomAudio {
  readonly context: SoundRoomContext;
  readonly analyser: AnalyserNode | null;
  captured(): boolean;
  capture(element: HTMLMediaElement): void;
  apply(settings: SoundRoomSettings, level: SoundRoomLevel): void;
  setMaster(level: number): void;
  /** Takes the equalizer, and the balance and tone, out of the voice's path while they change nothing. */
  settle(): void;
  /** Lets go of the element; it stays routed here, so the caller replaces it. */
  releaseElement(): void;
  dispose(): void;
}

export function openSoundRoomAudio(context: SoundRoomContext): SoundRoomAudio {
  const bed = gain(context, 0);
  const level = gain(context, 1);
  bed.connect(level);
  level.connect(context.destination);
  const sounds = new Map<BackgroundSound, PlayingSound>();
  const fading = new Set<PlayingSound>();
  const noises = new Map<NoiseKind, AudioBuffer>();
  let source: MediaElementAudioSourceNode | null = null;
  let analyser: AnalyserNode | null = null;
  let voice: VoiceChain | null = null;
  let equalizer: EqualizerChain | null = null;
  let latest: SoundRoomSettings | null = null;

  const noise = (kind: NoiseKind) => {
    let buffer = noises.get(kind);
    if (!buffer) {
      buffer = makeNoise(context, kind);
      noises.set(kind, buffer);
    }
    return buffer;
  };
  const buffers = Object.fromEntries(NOISE_KINDS.map((kind) => [kind, () => noise(kind)])) as SoundBuffers;

  const target = (param: AudioParam, value: number, seconds: number) => {
    param.setTargetAtTime(value, context.currentTime, seconds);
  };

  const setVoice = (settings: SoundRoomSettings) => {
    if (!voice) return;
    const sides = balanceGains(settings.balance);
    target(voice.tone.gain, toneShelfDb(settings.tone), SETTING_SECONDS);
    target(voice.trim.gain, toneTrim(settings.tone), SETTING_SECONDS);
    target(voice.left.gain, sides.left, SETTING_SECONDS);
    target(voice.right.gain, sides.right, SETTING_SECONDS);
    if (!equalizer) return;
    const gains = heardGains(settings.equalizer);
    target(equalizer.input.gain, equalizerPreGain(settings, context.sampleRate), SETTING_SECONDS);
    equalizer.bands.forEach((band, index) => target(band.gain, gains[index] ?? 0, SETTING_SECONDS));
  };

  // The new path is joined before the old one is cut, so the voice is never
  // without a path for a render quantum; the chain starts neutral, which is
  // the same sound as the direct path.
  const insertVoiceChain = () => {
    if (!source || !analyser || voice) return;
    voice = buildVoiceChain(context);
    voice.output.connect(analyser);
    source.connect(voice.input);
    source.disconnect(analyser);
  };

  const removeVoiceChain = () => {
    if (!source || !analyser || !voice) return;
    source.connect(analyser);
    source.disconnect(equalizer?.input ?? voice.input);
    equalizer?.output.disconnect();
    voice.output.disconnect();
    equalizer = null;
    voice = null;
  };

  const insertEqualizer = () => {
    if (!source || !voice || equalizer) return;
    equalizer = buildEqualizer(context);
    equalizer.output.connect(voice.input);
    source.connect(equalizer.input);
    source.disconnect(voice.input);
  };

  const removeEqualizer = () => {
    if (!source || !voice || !equalizer) return;
    source.connect(voice.input);
    source.disconnect(equalizer.input);
    equalizer.output.disconnect();
    equalizer = null;
  };

  const placeVoice = (settings: SoundRoomSettings) => {
    if (!voiceIsNeutral(settings)) insertVoiceChain();
    if (equalizerSounds(settings.equalizer)) insertEqualizer();
    setVoice(settings);
  };

  const stopSound = (sound: BackgroundSound) => {
    const playing = sounds.get(sound);
    if (!playing) return;
    sounds.delete(sound);
    fading.add(playing);
    target(playing.output.gain, 0, BED_FADE_SECONDS);
    const [first] = playing.sources;
    if (first) {
      first.onended = () => {
        playing.output.disconnect();
        fading.delete(playing);
      };
    }
    for (const node of playing.sources) node.stop(context.currentTime + STOP_AFTER_SECONDS);
  };

  return {
    context,
    get analyser() {
      return analyser;
    },
    captured: () => source !== null,
    capture(element) {
      if (source) return;
      const node = context.createMediaElementSource(element);
      const tap = context.createAnalyser();
      tap.fftSize = 1024;
      tap.smoothingTimeConstant = 0.55;
      tap.connect(context.destination);
      node.connect(tap);
      source = node;
      analyser = tap;
      if (latest) placeVoice(latest);
    },
    apply(settings, next) {
      latest = settings;
      for (const sound of BACKGROUND_SOUNDS) {
        const setting = settings.sounds[sound];
        if (!setting.on) {
          stopSound(sound);
          continue;
        }
        let playing = sounds.get(sound);
        if (!playing) {
          playing = buildSound(context, sound, buffers);
          playing.output.connect(bed);
          sounds.set(sound, playing);
        }
        target(playing.output.gain, SOUND_LEVELS[sound] * soundGain(setting.volume), SETTING_SECONDS);
      }
      target(bed.gain, next.bed ? 1 : 0, BED_FADE_SECONDS);
      target(level.gain, next.master, LEVEL_SECONDS);
      placeVoice(settings);
    },
    setMaster(next) {
      target(level.gain, next, LEVEL_SECONDS);
    },
    settle() {
      if (!latest) return;
      if (voiceIsNeutral(latest)) removeVoiceChain();
      else if (!equalizerSounds(latest.equalizer)) removeEqualizer();
    },
    releaseElement() {
      equalizer?.output.disconnect();
      voice?.output.disconnect();
      source?.disconnect();
      analyser?.disconnect();
      equalizer = null;
      voice = null;
      source = null;
      analyser = null;
    },
    dispose() {
      for (const playing of [...sounds.values(), ...fading]) playing.output.disconnect();
      sounds.clear();
      fading.clear();
      equalizer?.output.disconnect();
      voice?.output.disconnect();
      source?.disconnect();
      analyser?.disconnect();
      bed.disconnect();
      level.disconnect();
      equalizer = null;
      voice = null;
      source = null;
      analyser = null;
      noises.clear();
      void context.close().catch(() => undefined);
    },
  };
}

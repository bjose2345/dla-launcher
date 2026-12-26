import {
  FakeAudioContext,
  FakeBuffer,
  FakeFilter,
  FakeGain,
  FakeNode,
  FakeParam,
  FakeScheduledSource,
} from "./fakeAudioContext";

/**
 * Loudness of a sound room graph read back from `FakeAudioContext`, by
 * calculation: each looped buffer's measured spectrum, moved by its playback
 * rate, times the power response of every filter and gain on its way out,
 * weighted, summed over the frequencies. The sources are unrelated noises, so
 * their powers add.
 */
const SEGMENT = 4_096;

const TWIDDLE_COS = Float64Array.from({ length: SEGMENT / 2 }, (_, index) => Math.cos((-2 * Math.PI * index) / SEGMENT));
const TWIDDLE_SIN = Float64Array.from({ length: SEGMENT / 2 }, (_, index) => Math.sin((-2 * Math.PI * index) / SEGMENT));
const HANN = Float64Array.from({ length: SEGMENT }, (_, index) => 0.5 - 0.5 * Math.cos((2 * Math.PI * index) / SEGMENT));

function fft(re: Float64Array, im: Float64Array): void {
  for (let index = 1, swap = 0; index < SEGMENT; index += 1) {
    let bit = SEGMENT >> 1;
    for (; swap & bit; bit >>= 1) swap ^= bit;
    swap ^= bit;
    if (index < swap) {
      const realPart = re[index]!;
      re[index] = re[swap]!;
      re[swap] = realPart;
      const imagPart = im[index]!;
      im[index] = im[swap]!;
      im[swap] = imagPart;
    }
  }
  for (let length = 2; length <= SEGMENT; length <<= 1) {
    const half = length >> 1;
    const stride = SEGMENT / length;
    for (let start = 0; start < SEGMENT; start += length) {
      for (let offset = 0; offset < half; offset += 1) {
        const cos = TWIDDLE_COS[offset * stride]!;
        const sin = TWIDDLE_SIN[offset * stride]!;
        const a = start + offset;
        const b = a + half;
        const realPart = re[b]! * cos - im[b]! * sin;
        const imagPart = re[b]! * sin + im[b]! * cos;
        re[b] = re[a]! - realPart;
        im[b] = im[a]! - imagPart;
        re[a] = re[a]! + realPart;
        im[a] = im[a]! + imagPart;
      }
    }
  }
}

/**
 * The buffer's power in each frequency bin, one-sided, bins 0 to SEGMENT / 2
 * (Welch's method, Hann window, half overlap, both channels). The bins add
 * up to the buffer's mean square.
 */
export function bufferSpectrum(buffer: FakeBuffer): Float64Array {
  const windowPower = HANN.reduce((sum, value) => sum + value * value, 0);
  const power = new Float64Array(SEGMENT / 2 + 1);
  const re = new Float64Array(SEGMENT);
  const im = new Float64Array(SEGMENT);
  let segments = 0;
  for (let channel = 0; channel < buffer.numberOfChannels; channel += 1) {
    const data = buffer.getChannelData(channel);
    for (let start = 0; start + SEGMENT <= data.length; start += SEGMENT / 2) {
      for (let index = 0; index < SEGMENT; index += 1) re[index] = data[start + index]! * HANN[index]!;
      im.fill(0);
      fft(re, im);
      for (let bin = 0; bin <= SEGMENT / 2; bin += 1) {
        const both = bin === 0 || bin === SEGMENT / 2 ? 1 : 2;
        power[bin] = power[bin]! + (both * (re[bin]! ** 2 + im[bin]! ** 2)) / (SEGMENT * windowPower);
      }
      segments += 1;
    }
  }
  return power.map((value) => value / segments);
}

/** The power response of a Web Audio biquad, by the specification's formulas. */
export function biquadPower(type: string, frequency: number, q: number, at: number, sampleRate: number): number {
  const w0 = (2 * Math.PI * frequency) / sampleRate;
  const cos = Math.cos(w0);
  // The specification reads a low-pass's or high-pass's Q in dB.
  const alpha = type === "lowpass" || type === "highpass"
    ? Math.sin(w0) / (2 * 10 ** (q / 20))
    : Math.sin(w0) / (2 * q);
  let b: [number, number, number];
  if (type === "lowpass") b = [(1 - cos) / 2, 1 - cos, (1 - cos) / 2];
  else if (type === "highpass") b = [(1 + cos) / 2, -(1 + cos), (1 + cos) / 2];
  else if (type === "bandpass") b = [alpha, 0, -alpha];
  else throw new Error(`no response for a ${type} filter`);
  const a = [1 + alpha, -2 * cos, 1 - alpha];
  const w = (2 * Math.PI * at) / sampleRate;
  const response = (c: number[]) => {
    const re = c[0]! + c[1]! * Math.cos(w) + c[2]! * Math.cos(2 * w);
    const im = -c[1]! * Math.sin(w) - c[2]! * Math.sin(2 * w);
    return re * re + im * im;
  };
  return response(b) / response(a);
}

/** A-weighting (IEC 61672) as a power factor. */
export function aWeighting(frequency: number): number {
  const f2 = frequency * frequency;
  const ra = (12_194 ** 2 * f2 * f2)
    / ((f2 + 20.6 ** 2) * Math.sqrt((f2 + 107.7 ** 2) * (f2 + 737.9 ** 2)) * (f2 + 12_194 ** 2));
  return ra * ra * 10 ** 0.2;
}

interface Swing {
  depth: number;
  mean: number;
  meanSquare: number;
  oscillator: boolean;
}

function feeders(context: FakeAudioContext, param: FakeParam): Swing[] {
  return context.nodes.flatMap((node): Swing[] => {
    if (!(node instanceof FakeGain) || !node.connections.some((connection) => connection.to === param)) return [];
    const input = context.nodes.find((other) => other.connections.some((connection) => connection.to === node));
    if (!(input instanceof FakeScheduledSource)) throw new Error("a setting moved by something unknown");
    if (input.kind === "oscillator") return [{ depth: node.gain.value, mean: 0, meanSquare: 0.5, oscillator: true }];
    // A setting hears its input mixed down to one channel.
    const buffer = input.buffer!;
    const channels = Array.from({ length: buffer.numberOfChannels }, (_, channel) => buffer.getChannelData(channel));
    let sum = 0;
    let squares = 0;
    for (let index = 0; index < buffer.length; index += 1) {
      const value = channels.reduce((total, channel) => total + channel[index]!, 0) / channels.length;
      sum += value;
      squares += value * value;
    }
    return [{ depth: node.gain.value, mean: sum / buffer.length, meanSquare: squares / buffer.length, oscillator: false }];
  });
}

/** E[g²] of a gain whose value other signals move, each unrelated to the others. */
function meanSquareGain(base: number, swings: Swing[]): number {
  const mean = base + swings.reduce((sum, swing) => sum + swing.depth * swing.mean, 0);
  const spread = swings.reduce((sum, swing) => sum + swing.depth ** 2 * (swing.meanSquare - swing.mean ** 2), 0);
  return mean * mean + spread;
}

const PHASES = 64;

/** The filter's power response, averaged over every place a slow wave moves its frequency to. */
function filterPower(context: FakeAudioContext, filter: FakeFilter, bins: number[]): Float64Array {
  const swings = feeders(context, filter.frequency);
  if (swings.some((swing) => !swing.oscillator)) throw new Error("a filter moved by a buffer");
  let frequencies: number[] = [filter.frequency.value];
  for (const swing of swings) {
    frequencies = frequencies.flatMap((frequency) =>
      Array.from({ length: PHASES }, (_, step) => frequency + swing.depth * Math.sin((2 * Math.PI * step) / PHASES)));
  }
  return Float64Array.from(bins, (at) => frequencies.reduce(
    (sum, frequency) => sum + biquadPower(filter.type, frequency, filter.Q.value, at, context.sampleRate),
    0,
  ) / frequencies.length);
}

/**
 * The power a source's signal keeps at each bin on its way from `node` to
 * `end`. Assumes the ways out of one node never meet again, as in the sounds.
 */
function pathPower(context: FakeAudioContext, node: FakeNode, end: FakeNode, bins: number[]): Float64Array | null {
  if (node === end) return Float64Array.from(bins, () => 1);
  let own: Float64Array;
  if (node instanceof FakeGain) {
    const factor = meanSquareGain(node.gain.value, feeders(context, node.gain));
    own = Float64Array.from(bins, () => factor);
  } else if (node instanceof FakeFilter) {
    own = filterPower(context, node, bins);
  } else {
    own = Float64Array.from(bins, () => 1);
  }
  let total: Float64Array | null = null;
  for (const { to } of node.connections) {
    if (!(to instanceof FakeNode)) continue;
    const onward = pathPower(context, to, end, bins);
    if (!onward) continue;
    total ??= new Float64Array(bins.length);
    for (let index = 0; index < bins.length; index += 1) total[index] = total[index]! + own[index]! * onward[index]!;
  }
  return total;
}

/**
 * The weighted power of everything that reaches `end` from a looped buffer.
 * A buffer played at another rate has its spectrum moved and its power spread
 * by that rate, and loses some highs to the engines' linear interpolation.
 */
export function graphPower(
  context: FakeAudioContext,
  end: FakeNode,
  weight: (frequency: number) => number = () => 1,
): number {
  const sampleRate = context.sampleRate;
  const bins = Array.from({ length: SEGMENT / 2 + 1 }, (_, bin) => (bin * sampleRate) / SEGMENT);
  const spectra = new Map<FakeBuffer, Float64Array>();
  let total = 0;
  for (const source of context.sources()) {
    if (source.kind !== "buffer-source" || !source.buffer) continue;
    const path = pathPower(context, source, end, bins);
    if (!path) continue;
    let spectrum = spectra.get(source.buffer);
    if (!spectrum) {
      spectrum = bufferSpectrum(source.buffer);
      spectra.set(source.buffer, spectrum);
    }
    const rate = source.playbackRate.value;
    for (let bin = 1; bin < bins.length - 1; bin += 1) {
      const at = bin / rate;
      const below = Math.floor(at);
      if (below + 1 >= spectrum.length) break;
      const moved = (spectrum[below]! + (spectrum[below + 1]! - spectrum[below]!) * (at - below)) / rate;
      const interpolation = rate === 1 ? 1 : sinc(bins[bin]! / (rate * sampleRate)) ** 4;
      total += moved * interpolation * path[bin]! * weight(bins[bin]!);
    }
  }
  return total;
}

function sinc(x: number): number {
  return x === 0 ? 1 : Math.sin(Math.PI * x) / (Math.PI * x);
}

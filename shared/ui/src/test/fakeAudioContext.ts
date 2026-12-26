/**
 * A recording stand-in for the Web Audio API: every node, connection, start,
 * stop and scheduled value is kept so a test can read the graph back. `connect`
 * returns nothing, as in older WebKit, so code that chains calls fails here.
 */
export class FakeParam {
  value: number;
  readonly targets: Array<{ value: number; time: number; constant: number }> = [];

  constructor(value: number) {
    this.value = value;
  }

  setTargetAtTime(value: number, time: number, constant: number) {
    this.targets.push({ value, time, constant });
    this.value = value;
    return this;
  }
}

interface Connection {
  to: FakeNode | FakeParam;
  output: number;
  input: number;
}

export class FakeNode {
  readonly kind: string;
  readonly connections: Connection[] = [];
  channelCount = 2;
  channelCountMode = "max";
  channelInterpretation = "speakers";

  constructor(kind: string) {
    this.kind = kind;
  }

  connect(to: FakeNode | FakeParam, output = 0, input = 0): void {
    this.connections.push({ to, output, input });
  }

  disconnect(to?: FakeNode | FakeParam): void {
    for (let index = this.connections.length - 1; index >= 0; index -= 1) {
      if (to === undefined || this.connections[index]?.to === to) this.connections.splice(index, 1);
    }
  }
}

export class FakeGain extends FakeNode {
  readonly gain = new FakeParam(1);

  constructor() {
    super("gain");
  }
}

export class FakeFilter extends FakeNode {
  type = "lowpass";
  readonly frequency = new FakeParam(350);
  readonly Q = new FakeParam(1);
  readonly gain = new FakeParam(0);

  constructor() {
    super("filter");
  }
}

export class FakeScheduledSource extends FakeNode {
  buffer: FakeBuffer | null = null;
  loop = false;
  readonly playbackRate = new FakeParam(1);
  readonly frequency = new FakeParam(440);
  started: { when: number; offset: number } | null = null;
  stoppedAt: number | null = null;
  onended: (() => void) | null = null;

  start(when = 0, offset = 0) {
    this.started = { when, offset };
  }

  stop(when = 0) {
    this.stoppedAt = when;
  }
}

export class FakeBuffer {
  readonly numberOfChannels: number;
  readonly length: number;
  readonly sampleRate: number;
  private readonly channels: Float32Array[];

  constructor(channels: number, length: number, sampleRate: number) {
    this.numberOfChannels = channels;
    this.length = length;
    this.sampleRate = sampleRate;
    this.channels = Array.from({ length: channels }, () => new Float32Array(length));
  }

  getChannelData(channel: number) {
    return this.channels[channel]!;
  }
}

export class FakeAudioContext {
  state: "suspended" | "running" | "closed" = "running";
  currentTime = 0;
  /** Low, so the tests fill the sounds' buffers quickly. */
  sampleRate = 8_000;
  readonly destination = new FakeNode("destination");
  readonly nodes: FakeNode[] = [];
  readonly elementSources: Array<{ node: FakeNode; element: unknown }> = [];

  private add<T extends FakeNode>(node: T): T {
    this.nodes.push(node);
    return node;
  }

  createGain() {
    return this.add(new FakeGain());
  }

  createBiquadFilter() {
    return this.add(new FakeFilter());
  }

  createBufferSource() {
    return this.add(new FakeScheduledSource("buffer-source"));
  }

  createOscillator() {
    return this.add(new FakeScheduledSource("oscillator"));
  }

  createChannelSplitter() {
    return this.add(new FakeNode("splitter"));
  }

  createChannelMerger() {
    return this.add(new FakeNode("merger"));
  }

  createAnalyser() {
    return this.add(Object.assign(new FakeNode("analyser"), { fftSize: 2048, smoothingTimeConstant: 0.8 }));
  }

  createMediaElementSource(element: unknown) {
    const node = this.add(new FakeNode("element-source"));
    this.elementSources.push({ node, element });
    return node;
  }

  createBuffer(channels: number, length: number, sampleRate: number) {
    return new FakeBuffer(channels, length, sampleRate);
  }

  resume() {
    if (this.state !== "closed") this.state = "running";
    return Promise.resolve();
  }

  suspend() {
    if (this.state !== "closed") this.state = "suspended";
    return Promise.resolve();
  }

  close() {
    this.state = "closed";
    return Promise.resolve();
  }

  ofKind(kind: string) {
    return this.nodes.filter((node) => node.kind === kind);
  }

  sources() {
    return this.nodes.filter((node): node is FakeScheduledSource => node instanceof FakeScheduledSource);
  }
}

/** The nodes `from` reaches through node-to-node connections, `from` included. */
export function reachable(from: FakeNode): Set<FakeNode> {
  const seen = new Set<FakeNode>([from]);
  const queue = [from];
  while (queue.length > 0) {
    const node = queue.shift()!;
    for (const { to } of node.connections) {
      if (to instanceof FakeNode && !seen.has(to)) {
        seen.add(to);
        queue.push(to);
      }
    }
  }
  return seen;
}

/** The kinds along the one path from `from` while each node has a single way on. */
export function straightPath(from: FakeNode): string[] {
  const kinds = [from.kind];
  let node: FakeNode | undefined = from;
  const seen = new Set<FakeNode>();
  while (node && !seen.has(node)) {
    seen.add(node);
    const next: FakeNode[] = node.connections
      .map((connection) => connection.to)
      .filter((to): to is FakeNode => to instanceof FakeNode);
    if (next.length !== 1) break;
    node = next[0];
    kinds.push(node!.kind);
  }
  return kinds;
}

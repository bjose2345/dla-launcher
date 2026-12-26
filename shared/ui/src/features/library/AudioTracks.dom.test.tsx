// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { clickWithPointer } from "../../test/clickWithPointer";
import { playTo } from "../../test/fakeMediaSessions";
import type { AudioPanelClient, AudioPanelCommand, AudioPanelHost, AudioPanelPatch } from "./audioPanel";
import { AudioPanelWindow } from "./AudioPanelWindow";
import { AudioPlayer } from "./AudioPlayerPage";
import { AudioPlayerStateProvider } from "./AudioPlayerState";
import { sameAudioSource } from "./audioSource";
import { parentFolder } from "./audioFiles";
import { MediaPlaybackProvider, useMediaPlayback } from "./MediaPlaybackProvider";
import type {
  AudioFiles,
  AudioFileSet,
  AudioListEntry,
  AudioSource,
  AudioSubtitles,
  Installation,
  LibraryGateway,
  MadeSubtitlesView,
  MediaDelivery,
  MediaProgress,
  MediaSession,
  SavedAudioList,
} from "./types";

const TITLE = "Test voice work";

beforeEach(() => {
  vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => undefined);
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(800);
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(340);
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({
    ok: true,
    blob: vi.fn().mockResolvedValue(new Blob(["audio"], { type: "audio/mpeg" })),
  }));
  vi.stubGlobal("URL", { ...URL, createObjectURL: vi.fn(() => "blob:audio-track"), revokeObjectURL: vi.fn() });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  window.localStorage.clear();
  Reflect.deleteProperty(Element.prototype, "scrollTo");
});

function installation(): Installation {
  return {
    id: "installation-1",
    scanRootId: null,
    rootPath: "/library/voice-work",
    platform: "linux",
    status: "ready",
    detection: {
      sourceScanSessionId: null,
      catalogIdentity: null,
      suggestedStatus: "ready",
      contentItems: [],
      launchCandidates: [],
      packageInspection: null,
    },
    overrides: {
      catalogIdentity: null,
      customTitle: TITLE,
      preferredAction: null,
      contentItems: [],
      reviewedAt: "2026-12-20T00:00:00Z",
    },
    discoveredAt: "2026-12-20T00:00:00Z",
    updatedAt: "2026-12-20T00:00:00Z",
  };
}

const MIB = 1024 * 1024;
const DISK = {
  "mp3/dawn.mp3": 8 * MIB,
  "mp3/rain.mp3": 9 * MIB,
  "wav/SEなし/dawn.wav": 90 * MIB,
  "wav/dawn.wav": 80 * MIB,
  "wav/rain.wav": 300 * MIB,
  "おまけ/cover.jpg": MIB,
  "おまけ/talk.mp3": 3 * MIB,
  "おまけ/あとがき.txt": 2048,
  "art/1.jpg": MIB,
  "art/2.jpg": MIB,
};


const isAudio = (path: string) => /\.(mp3|wav)$/.test(path);

/** What a folder plays: its own audio, or that of the folders below it. */
function heard(disk: Record<string, number>, folder: string): string[] {
  const audio = Object.keys(disk).filter(isAudio);
  const own = audio.filter((path) => parentFolder(path) === folder);
  return own.length > 0 ? own : audio.filter((path) => path.startsWith(`${folder}/`));
}

function listing(disk: Record<string, number>, sets: AudioFileSet[] = [], automatic: AudioSource | null = null): AudioFiles {
  const paths = Object.keys(disk);
  const folders = new Set([""]);
  for (const path of paths) {
    for (let folder = parentFolder(path); folder !== ""; folder = parentFolder(folder)) folders.add(folder);
  }
  return {
    root: "",
    complete: true,
    sets,
    automatic,
    folders: [...folders].map((path) => {
      const below = paths.filter((file) => path === "" || file.startsWith(`${path}/`));
      const tracks = heard(disk, path);
      return {
        path,
        tracks: tracks.length,
        plays: tracks.some((file) => parentFolder(file) !== path) ? tracks : [],
        sizeBytes: tracks.reduce((sum, file) => sum + disk[file]!, 0),
        largestTrackBytes: Math.max(0, ...tracks.map((file) => disk[file]!)),
        lossless: tracks.some((file) => file.endsWith(".wav")),
        audio: below.filter(isAudio).length,
        files: below.length,
        totalBytes: below.reduce((sum, file) => sum + disk[file]!, 0),
        unlisted: 0,
      };
    }),
    files: paths.map((path) => ({
      path,
      kind: isAudio(path) ? "audio" : path.endsWith(".jpg") ? "picture" : path.endsWith(".txt") ? "text" : "other",
      sizeBytes: disk[path]!,
    })),
  };
}

const AUTOMATIC: AudioSource = { kind: "automatic" };
const LIST: AudioSource = { kind: "list" };
const folder = (of: string): AudioSource => ({ kind: "folder", of });
const version = (of: string | null, format: string, plain = false): AudioSource =>
  ({ kind: "version", of: { folder: of, format, plain, quality: "", trial: false } });

function set(folder: string, source: AudioSource, own: boolean, tracks: string[]): AudioFileSet {
  const lossless = tracks.some((path) => path.endsWith(".wav"));
  return { folder, source, own, tracks, sizeBytes: tracks.length * 10 * MIB, largestTrackBytes: 10 * MIB, lossless };
}

/**
 * A work with these files, as the launcher serves it: a session for each
 * choice, ended by the next one, which opens at the place given. Its session
 * of the player's list changes with the list.
 */
function work(disk: Record<string, number>, {
  picks,
  sets = [],
  automatic = null,
  list = [],
  missing = [],
  lengths = {},
  audioDelivery = "stream",
  opensAt = {},
  subtitles,
  made,
}: {
  /** What Automatic plays. */
  picks: string[];
  sets?: AudioFileSet[];
  automatic?: AudioSource | null;
  list?: string[];
  missing?: string[];
  lengths?: Record<string, number>;
  audioDelivery?: MediaDelivery;
  opensAt?: Record<string, Partial<MediaProgress>>;
  subtitles?: (path: string) => AudioSubtitles;
  made?: MadeSubtitlesView;
}) {
  const files = listing(disk, sets, automatic);
  let chosen: AudioSource = AUTOMATIC;
  let playing: AudioSource = AUTOMATIC;
  let saved = list;
  let opened = 0;
  let open: MediaSession | null = null;
  let nextOrdinal = 0;
  const entries = (): AudioListEntry[] => saved.map((path) => ({ path, missing: missing.includes(path) }));
  const heardOf = (source: AudioSource): string[] => {
    switch (source.kind) {
      case "automatic": return picks;
      case "list": return saved.filter((path) => !missing.includes(path));
      case "picked": return source.of;
      case "folder": return heard(disk, source.of);
      case "topFolder": return heard(disk, "");
      case "version": return sets.find((entry) => sameAudioSource(entry.source, source))!.tracks;
    }
  };
  const itemOf = (relativePath: string, ordinal: number): MediaSession["items"][number] => ({
    ordinal,
    installationId: "installation-1",
    workCode: null,
    relativePath,
    mediaType: "audio",
    sizeBytes: 1024,
    discNumber: null,
    trackNumber: null,
    bonus: false,
  });
  const start = (source: AudioSource) => {
    const tracks = heardOf(source);
    opened += 1;
    playing = source;
    nextOrdinal = tracks.length;
    open = {
      id: `session-${opened}`,
      kind: "work",
      installationId: "installation-1",
      action: "play_audio",
      status: "active",
      repeatMode: "off",
      shuffle: false,
      items: tracks.map(itemOf),
      progress: {
        itemOrdinal: 0,
        positionMs: 0,
        durationMs: null,
        completed: false,
        updatedAt: "2026-12-22T00:00:00Z",
        ...opensAt[tracks[0]!],
      },
      openedAt: "2026-12-22T00:00:00Z",
      updatedAt: "2026-12-22T00:00:00Z",
      endedAt: null,
      error: null,
    };
    return open;
  };
  const current = (id: string) => {
    if (open?.id !== id) throw `media session is not open: ${id}`;
    return open;
  };
  const calls: string[] = [];
  const gateway = {
    audioDelivery,
    openMediaSession: vi.fn(async () => open ?? start(chosen)),
    openPersonalizedVoiceQueue: vi.fn(),
    readAudioSource: vi.fn(async () => (open ? playing : chosen)),
    readAudioFiles: vi.fn(async () => files),
    readAudioList: vi.fn(async () => entries()),
    saveAudioList: vi.fn(async (_id: string, paths: string[], at: string | null): Promise<SavedAudioList> => {
      saved = paths;
      if (!open || playing.kind !== "list") return { list: entries(), session: null };
      const before = open.items;
      const items = heardOf(LIST).map((path) => {
        const kept = before.find((item) => item.relativePath === path);
        if (kept) return kept;
        nextOrdinal += 1;
        return itemOf(path, nextOrdinal - 1);
      });
      const now = before.findIndex((item) => item.relativePath === at);
      if (now >= 0 && !items.includes(before[now]!)) items.splice(Math.min(now, items.length), 0, before[now]!);
      open = { ...open, items };
      return { list: entries(), session: open };
    }),
    readAudioLengths: vi.fn(async (_id: string, paths: string[]) => paths.map((path) => lengths[path] ?? null)),
    openAudioSource: vi.fn(async (_installationId: string, source: AudioSource) => {
      calls.push(`open ${source.kind}`);
      if (source.kind !== "picked") chosen = source;
      return start(source);
    }),
    updateMediaProgress: vi.fn(async ({ sessionId, itemOrdinal, positionMs }: {
      sessionId: string; itemOrdinal: number; positionMs: number;
    }) => {
      calls.push(`save ${sessionId} ${itemOrdinal} ${positionMs}`);
      return current(sessionId);
    }),
    updateMediaQueueSettings: vi.fn(),
    closeMediaSession: vi.fn(async (id: string) => {
      calls.push(`close ${id}`);
      if (open?.id === id) open = null;
    }),
    mediaAssetUrl: vi.fn((sessionId: string, ordinal: number) => `dla-media://localhost/${sessionId}/${ordinal}`),
    readAudioWaveform: vi.fn().mockResolvedValue({ peaks: [0.2, 0.6], durationMs: 60_000 }),
    listInstallationImages: vi.fn().mockResolvedValue([]),
    installationImageUrl: vi.fn(() => ""),
    readAudioSubtitles: subtitles && vi.fn(async (sessionId: string, ordinal: number) =>
      subtitles(current(sessionId).items.find((item) => item.ordinal === ordinal)!.relativePath)),
    readMadeSubtitles: made && vi.fn(async () => made),
    makeAudioSubtitles: made && vi.fn(async () => made),
  };
  return {
    gateway,
    calls,
    saved: () => saved,
    openSession: () => open,
    endOpen: () => {
      open = null;
    },
  };
}

/** Both sides of the drawer's window, joined as the app's events join them. */
function relay() {
  let commands: ((command: unknown) => void) | null = null;
  let closed: (() => void) | null = null;
  let state: ((patch: unknown) => void) | null = null;
  let open = false;
  const host = {
    openAudioPanel: vi.fn(async () => {
      open = true;
      return { onTop: false };
    }),
    closeAudioPanel: vi.fn(async () => {
      if (!open) return;
      open = false;
      closed?.();
    }),
    setAudioPanelOnTop: vi.fn(async (onTop: boolean) => ({ onTop })),
    sendAudioPanelState: vi.fn((patch: AudioPanelPatch) => {
      state?.(JSON.parse(JSON.stringify(patch)));
    }),
    subscribeAudioPanelCommands: vi.fn((listener: (command: unknown) => void) => {
      commands = listener;
      return () => {
        commands = null;
      };
    }),
    subscribeAudioPanelClosed: vi.fn((listener: () => void) => {
      closed = listener;
      return () => {
        closed = null;
      };
    }),
  } satisfies AudioPanelHost;
  const client = {
    subscribeAudioPanelState: vi.fn(async (listener: (patch: unknown) => void) => {
      state = listener;
      return () => {
        state = null;
      };
    }),
    sendAudioPanelCommand: vi.fn((command: AudioPanelCommand) => commands?.(JSON.parse(JSON.stringify(command)))),
    startMove: vi.fn(),
    startResize: vi.fn(),
    installationImageUrl: (id: string, path: string) => `dla-media://localhost/installation/${id}/${path}?thumbnail`,
  } satisfies AudioPanelClient;
  return {
    host,
    client,
    isOpen: () => open,
  };
}

function Providers({ children }: { children: ReactNode }) {
  return <PresentationProvider><KeyBindingsProvider>{children}</KeyBindingsProvider></PresentationProvider>;
}

function Close() {
  const { close, openWork } = useMediaPlayback();
  return (
    <>
      <button type="button" onClick={close}>Close the player</button>
      <button type="button" onClick={() => void openWork("installation-1")}>Open the work</button>
    </>
  );
}

function renderPage(gateway: ReturnType<typeof work>["gateway"], host?: AudioPanelHost) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const shown = { ...session, items: [] };
  return render(
    <QueryClientProvider client={queryClient}>
      <Providers>
        <MediaPlaybackProvider gateway={gateway as unknown as LibraryGateway}>
          <AudioPlayerStateProvider gateway={gateway as unknown as LibraryGateway} panel={host}>
            <AudioPlayer
              gateway={gateway as unknown as LibraryGateway}
              installation={installation()}
              session={shown}
              work={null}
              onBack={vi.fn()}
            />
            <Close />
          </AudioPlayerStateProvider>
        </MediaPlaybackProvider>
      </Providers>
    </QueryClientProvider>,
  );
}

/** What the page has before the player opens the work's session. */
const session: MediaSession = {
  id: "none",
  kind: "work",
  installationId: "installation-1",
  action: "play_audio",
  status: "active",
  repeatMode: "off",
  shuffle: false,
  items: [],
  progress: { itemOrdinal: 0, positionMs: 0, durationMs: null, completed: false, updatedAt: "" },
  openedAt: "",
  updatedAt: "",
  endedAt: null,
  error: null,
};

/** A work of several folders, whose mp3 folder the launcher picks. */
const folders = (options: Partial<Parameters<typeof work>[1]> = {}) =>
  work(DISK, { picks: ["mp3/dawn.mp3", "mp3/rain.mp3"], automatic: folder("mp3"), ...options });

const audio = () => document.querySelector("audio")!;
const tree = (inside: HTMLElement = document.body) => within(inside).findByRole("tree", { name: "Files" });
const treeRows = (inside: HTMLElement = document.body) =>
  within(inside).getAllByRole("treeitem").map((entry) =>
    `${"  ".repeat(Number(entry.getAttribute("aria-level")) - 1)}${entry.getAttribute("aria-label")}`);
const treeRow = (name: string, inside: HTMLElement = document.body) =>
  within(inside).getByRole("treeitem", { name: new RegExp(`^${name.replaceAll(".", "\\.")}(,|$)`) });
const focusedRow = () => document.activeElement?.getAttribute("aria-label")?.split(",")[0];
const box = (name: string) => within(treeRow(name)).getByRole<HTMLInputElement>("checkbox");
const button = (name: string | RegExp) => screen.getByRole<HTMLButtonElement>("button", { name });
const side = (name: "Play" | "Select") => screen.getByRole<HTMLButtonElement>("radio", { name });
const bar = () => within(screen.getByRole("group", { name: "Select" }));

const openList = async (inside: HTMLElement = document.body) =>
  fireEvent.click(await within(inside).findByRole("tab", { name: /^My list/ }));
const listRows = (inside: HTMLElement = document.body) =>
  [...inside.querySelectorAll('.audio-list > [role="listitem"]')].map((entry) =>
    [".middle-cut-name", "small", ".audio-list-length"]
      .map((part) => entry.querySelector(part)?.querySelector(".middle-cut-name-whole")?.textContent ?? entry.querySelector(part)?.textContent)
      .filter(Boolean).join(" | "));

describe("the files of a work", () => {
  it("are the plain list of tracks where one folder holds all audio", async () => {
    const disk = { "voice/dawn.mp3": MIB, "voice/rain.mp3": MIB, "voice/cover.jpg": MIB, "art/1.jpg": MIB };
    const { gateway } = work(disk, {
      picks: ["voice/dawn.mp3", "voice/rain.mp3"],
      automatic: folder("voice"),
      lengths: { "voice/dawn.mp3": 61_000, "voice/rain.mp3": 3_725_000 },
    });
    renderPage(gateway);
    await tree();
    await waitFor(() => expect(treeRows()).toEqual(["dawn.mp3, Playing, 1:01", "rain.mp3, 1:02:05"]));
    expect(treeRow("rain.mp3").textContent).toContain("02");
    expect(screen.queryByRole("button", { name: /^Play / })).toBeNull();
    expect(gateway.readAudioLengths).toHaveBeenCalledTimes(1);

    fireEvent.click(treeRow("rain.mp3"));
    await waitFor(() => expect(gateway.openAudioSource).toHaveBeenLastCalledWith("installation-1", folder("voice")));
  });

  it("open at the folder that plays, with every other folder and file below", async () => {
    renderPage(folders().gateway);
    await tree();
    expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual(
      expect.arrayContaining(["Files", "My list"]),
    );
    expect(treeRows()).toEqual([
      "mp3, Playing, 2 tracks",
      "  dawn.mp3, Playing",
      "  rain.mp3",
      "wav, 2 tracks · 380 MiB",
      "おまけ, 1 track",
      "art, 2 files",
    ]);
    expect(screen.queryByRole("button", { name: "Play mp3" })).toBeNull();

    fireEvent.click(treeRow("おまけ"));
    expect(treeRows().slice(4)).toEqual([
      "おまけ, 1 track",
      "  cover.jpg, 1 MiB",
      "  talk.mp3",
      "  あとがき.txt, 2 KiB",
      "art, 2 files",
    ]);
    expect(treeRow("cover.jpg").getAttribute("aria-disabled")).toBe("true");
  });

  it("show a whole name, and what a folder holds, while the mouse rests on it", async () => {
    renderPage(folders().gateway);
    await tree();
    const name = treeRow("おまけ").querySelector(".middle-cut-name")!;
    fireEvent.pointerEnter(name, { pointerType: "mouse" });
    const tooltip = await screen.findByRole("tooltip");
    expect(tooltip.textContent).toBe("おまけ1 audio file · 3 files · 4 MiB");
    expect(tooltip.style.position).toBe("fixed");
    fireEvent.pointerLeave(name);
    expect(screen.queryByRole("tooltip")).toBeNull();
  });

  it("put two versions of one folder in a group each, with a Play of its own", async () => {
    const disk = { "voice/a.mp3": MIB, "voice/a.wav": MIB, "voice/b.mp3": MIB, "voice/b.wav": MIB };
    const mp3 = version("voice", "mp3");
    const wav = version("voice", "wav");
    const { gateway } = work(disk, {
      picks: ["voice/a.mp3", "voice/b.mp3"],
      automatic: mp3,
      sets: [
        set("voice", mp3, true, ["voice/a.mp3", "voice/b.mp3"]),
        set("voice", wav, true, ["voice/a.wav", "voice/b.wav"]),
      ],
    });
    renderPage(gateway);
    await tree();
    expect(treeRows()).toEqual([
      "MP3, Playing, 2 tracks", "  a.mp3, Playing", "  b.mp3", "WAV, 2 tracks · 20 MiB",
    ]);
    fireEvent.click(treeRow("WAV"));
    fireEvent.click(treeRow("b.wav"));
    await waitFor(() => expect(gateway.openAudioSource).toHaveBeenLastCalledWith("installation-1", wav));
    await waitFor(() => expect(treeRow("WAV").getAttribute("aria-label")).toBe("WAV, Playing, 2 tracks · 20 MiB"));
    expect(document.querySelector(".audio-player-title small")?.textContent).toBe("b.wav");
    expect(button("Play MP3")).toBeTruthy();
  });

  it("have one row for all tracks where the launcher's pick lies in several folders", async () => {
    const disk = { "part 1/a.mp3": 1, "part 2/b.mp3": 1, "part 1/wav/a.wav": 1, "part 2/wav/b.wav": 1 };
    const all = ["part 1/a.mp3", "part 2/b.mp3"];
    const { gateway } = work(disk, {
      picks: all,
      automatic: AUTOMATIC,
      sets: [
        set("", AUTOMATIC, false, all),
        set("", version(null, "wav"), false, ["part 1/wav/a.wav", "part 2/wav/b.wav"]),
      ],
    });
    renderPage(gateway);
    await tree();
    expect(treeRows().slice(0, 4)).toEqual([
      "All tracks, 2 tracks", "All tracks · WAV, 2 tracks · 20 MiB", "part 1, Playing, 1 track", "  wav, 1 track · 0 KiB",
    ].map((row) => expect.stringContaining(row.split(" · 0")[0]!)));
    expect(treeRow("All tracks").getAttribute("aria-current")).toBe("true");
    expect(screen.queryByRole("button", { name: "Play All tracks" })).toBeNull();

    fireEvent.click(button("Play part 2"));
    await waitFor(() => expect(button("Play All tracks")).toBeTruthy());
    fireEvent.click(treeRow("All tracks"));
    await waitFor(() => expect(gateway.openAudioSource).toHaveBeenLastCalledWith("installation-1", AUTOMATIC));
  });

  it("saves the place, goes on where the launcher says, and marks what plays", async () => {
    const { gateway, calls, openSession } = folders({
      opensAt: { "wav/dawn.wav": { itemOrdinal: 1, positionMs: 22_000 } },
    });
    renderPage(gateway);
    await tree();
    fireEvent.click(treeRow("rain.mp3"));
    await waitFor(() => expect(audio().getAttribute("src")).toBe("dla-media://localhost/session-2/1"));
    await playTo(audio(), 21);

    fireEvent.click(screen.getByRole("button", { name: "Play wav" }));

    await waitFor(() => expect(treeRow("wav").getAttribute("aria-label")).toContain("wav, Playing"));
    expect(calls.at(-2)).toBe("save session-2 1 21000");
    expect(gateway.openAudioSource).toHaveBeenLastCalledWith("installation-1", folder("wav"));
    expect(document.querySelector(".audio-player-title small")?.textContent).toBe("rain.wav");
    expect(screen.getByRole("tab", { name: "Tracks (2)" }).getAttribute("aria-selected")).toBe("true");
    await waitFor(() => expect(audio().currentTime).toBe(22));
    await playTo(audio(), 25);
    expect(calls.at(-1)).toBe("save session-3 1 25000");
    expect(openSession()?.id).toBe("session-3");
    expect(calls.filter((call) => call.startsWith("close"))).toEqual([]);
  });

  it("closes the session that takes over when the player closes meanwhile", async () => {
    const { gateway, openSession } = folders();
    let answer = () => undefined as void;
    const open = gateway.openAudioSource.getMockImplementation()!;
    gateway.openAudioSource.mockImplementation(async (id, source) => {
      await new Promise<void>((resolve) => {
        answer = resolve;
      });
      return open(id, source);
    });
    renderPage(gateway);
    fireEvent.click(await screen.findByRole("button", { name: "Play wav" }));
    await waitFor(() => expect(gateway.openAudioSource).toHaveBeenCalled());

    fireEvent.click(screen.getByRole("button", { name: "Close the player" }));
    await act(async () => answer());

    await waitFor(() => expect(gateway.closeMediaSession).toHaveBeenCalledWith("session-2"));
    expect(openSession()).toBeNull();
    expect(gateway.closeMediaSession).toHaveBeenCalledTimes(1);
  });

  it("leaves everything as it was when a folder cannot play, with the reason, and reads the files again", async () => {
    const { gateway } = folders();
    gateway.openAudioSource.mockRejectedValue("The files are gone.");
    renderPage(gateway);
    await tree();
    fireEvent.click(screen.getByRole("button", { name: "Play おまけ" }));

    await waitFor(() => expect(screen.getByRole("alert").textContent).toBe("The files are gone."));
    expect(treeRow("mp3").getAttribute("aria-current")).toBe("true");
    expect(audio().getAttribute("src")).toBe("dla-media://localhost/session-1/0");
    await waitFor(() => expect(gateway.readAudioFiles).toHaveBeenCalledTimes(2));
    expect(focusedRow()).toBe("おまけ");
    const { "おまけ/talk.mp3": _talk, "おまけ/cover.jpg": _cover, "おまけ/あとがき.txt": _text, ...left } = DISK;
    gateway.readAudioFiles.mockResolvedValue(listing(left));
    fireEvent.click(screen.getByRole("button", { name: "Play おまけ" }));
    await waitFor(() => expect(screen.queryByRole("treeitem", { name: /^おまけ/ })).toBeNull());
    expect(focusedRow()).toBe("dawn.mp3");
  });

  it("fall back to what plays when they cannot be read, and say when some are left out", async () => {
    const { gateway } = folders();
    gateway.readAudioFiles.mockRejectedValueOnce("gone");
    const first = renderPage(gateway);
    expect((await screen.findByRole("alert")).textContent).toBe("The files can't be shown right now.");
    expect([...document.querySelectorAll(".audio-files li strong")].map((name) => name.textContent)).toEqual(["dawn.mp3", "rain.mp3"]);
    expect(side("Select").disabled).toBe(true);
    first.unmount();

    const listed = listing(DISK);
    listed.folders.find(({ path }) => path === "art")!.unlisted = 1_250;
    gateway.readAudioFiles.mockResolvedValue({ ...listed, complete: false });
    renderPage(gateway);
    await tree();
    fireEvent.click(treeRow("art"));
    expect(screen.getByText("1,250 more files").closest('[role="treeitem"]')?.getAttribute("aria-setsize")).toBe("3");
    expect(screen.getByText("Some files aren't shown.")).toBeTruthy();
  });

  it("is a tree for the keyboard", async () => {
    const { gateway } = folders();
    renderPage(gateway);
    await tree();
    act(() => treeRow("dawn.mp3").focus());
    const press = (key: string) => fireEvent.keyDown(document.activeElement!, { key });
    const walk = (...keys: string[]) => {
      keys.forEach(press);
      return focusedRow();
    };
    expect(focusedRow()).toBe("dawn.mp3");
    expect(screen.getAllByRole("treeitem").filter((entry) => entry.tabIndex === 0)).toHaveLength(1);
    expect(walk("ArrowLeft")).toBe("mp3");
    expect(walk("ArrowUp")).toBe("mp3");
    expect(walk("ArrowLeft")).toBe("mp3");
    expect(treeRow("mp3").getAttribute("aria-expanded")).toBe("false");
    expect(walk("ArrowRight", "ArrowRight")).toBe("dawn.mp3");
    expect(walk("End")).toBe("art");
    press("Enter");
    expect(treeRow("art").getAttribute("aria-expanded")).toBe("true");
    await playTo(audio(), 2);
    const paused = vi.mocked(HTMLMediaElement.prototype.pause).mock.calls.length;
    expect(walk("ArrowDown", "Enter", " ")).toBe("1.jpg");
    expect(HTMLMediaElement.prototype.pause).toHaveBeenCalledTimes(paused);
    expect(gateway.openAudioSource).not.toHaveBeenCalled();
    expect(walk("Home", "ArrowDown", "ArrowDown", "ArrowDown")).toBe("wav");

    press(" ");
    await waitFor(() => expect(treeRow("wav").getAttribute("aria-current")).toBe("true"));
    expect(gateway.openAudioSource).toHaveBeenCalledTimes(1);
    expect(focusedRow()).toBe("wav");
  });

  it("gives the player its keys back after a press on a row, and keeps them for a row reached with the keyboard", async () => {
    renderPage(folders().gateway);
    await tree();
    await clickWithPointer(treeRow("rain.mp3"));
    expect(document.activeElement).toBe(document.body);
    const volume = audio().volume;
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(audio().volume).toBeCloseTo(volume - 0.05);

    act(() => treeRow("dawn.mp3").focus());
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    await waitFor(() => expect(focusedRow()).toBe("rain.mp3"));
    expect(audio().volume).toBeCloseTo(volume - 0.05);
  });

  it("draws only the rows in sight of a work of thousands of files, and End still reaches the last", async () => {
    vi.spyOn(Element.prototype, "scrollHeight", "get").mockReturnValue(100_000);
    Element.prototype.scrollTo = function scrollTo(this: Element, to?: ScrollToOptions | number) {
      this.scrollTop = typeof to === "object" ? to.top ?? 0 : 0;
      this.dispatchEvent(new Event("scroll"));
    } as typeof Element.prototype.scrollTo;
    const many = Object.fromEntries(Array.from({ length: 3_000 }, (_, at) =>
      [`long/${String(at).padStart(4, "0")}.mp3`, 1024] as const));
    renderPage(work({ ...many, "wav/a.wav": 1 }, { picks: ["long/0000.mp3", "long/0001.mp3"], automatic: folder("long") }).gateway);
    await tree();
    act(() => treeRow("0000.mp3").focus());

    expect(screen.getAllByRole("treeitem").length).toBeLessThan(60);
    expect(treeRow("0001.mp3").getAttribute("aria-setsize")).toBe("3000");
    fireEvent.keyDown(document.activeElement!, { key: "End" });
    await waitFor(() => expect(focusedRow()).toBe("wav"));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    await waitFor(() => expect(focusedRow()).toBe("2999.mp3"));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    await waitFor(() => expect(focusedRow()).toBe("long"));
    expect(screen.getAllByRole("treeitem").length).toBeLessThan(60);
  });

  it("shows what is too large to play where whole tracks are loaded, and does not play it", async () => {
    const { gateway } = folders({ audioDelivery: "blob" });
    renderPage(gateway);
    await tree();
    expect(treeRow("wav").getAttribute("aria-label")).toBe("wav, Too large to play here");
    expect(screen.queryByRole("button", { name: "Play wav" })).toBeNull();
    fireEvent.click(treeRow("wav"));
    expect(treeRow("rain.wav").getAttribute("aria-label")).toBe("rain.wav, Too large to play here");
    fireEvent.click(treeRow("rain.wav"));
    fireEvent.click(treeRow("dawn.wav"));
    fireEvent.keyDown(treeRow("wav"), { key: "Enter" });
    await act(async () => undefined);
    expect(gateway.openAudioSource).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Play SEなし" })).toBeTruthy();
  });

  it("asks for a stream with CORS, so that the sound room hears it, and leaves a loaded track alone", async () => {
    renderPage(folders().gateway);
    await waitFor(() => expect(audio().src).not.toBe(""));
    expect(audio().crossOrigin).toBe("anonymous");
    cleanup();

    renderPage(folders({ audioDelivery: "blob" }).gateway);
    await waitFor(() => expect(audio().src).not.toBe(""));
    expect(audio().crossOrigin).toBeNull();
  });

  it("offers Make for the tracks of another set, and Make again only for a track made", async () => {
    const view: MadeSubtitlesView = {
      installationId: "installation-1",
      speechReady: true,
      translatorReady: true,
      state: "ready",
      pausing: false,
      speechBusy: false,
      step: null,
      track: 0,
      tracks: 2,
      done: 2,
      japaneseOnly: false,
      problem: null,
      error: null,
    };
    const lines: AudioSubtitles = {
      tracks: [{ id: "made-en", origin: "made", language: "en", label: "en", cues: [{ startMs: 0, endMs: 4_000, text: "Made line" }] }],
      made: true,
    };
    const { gateway } = folders({
      made: view,
      subtitles: (path) => path.includes("dawn") ? lines : path.includes("rain") ? { tracks: [], made: true } : { tracks: [] },
    });
    renderPage(gateway);
    const again = async () => {
      fireEvent.click(await screen.findByRole("button", { name: /^Subtitles/ }));
      const names = screen.queryAllByRole("menuitem").map((item) => item.textContent);
      fireEvent.click(screen.getByRole("button", { name: /^Subtitles/ }));
      return names;
    };
    expect(await again()).toEqual(["Make again"]);

    fireEvent.click(await screen.findByRole("button", { name: "Play wav" }));
    await waitFor(() => expect(treeRow("wav").getAttribute("aria-current")).toBe("true"));
    fireEvent.click(await screen.findByRole("tab", { name: "Text" }));
    expect(await screen.findByRole("button", { name: /Made line/ })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Make" })).toBeNull();

    fireEvent.click(screen.getByRole("tab", { name: /Tracks/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Play おまけ" }));
    await waitFor(() => expect(treeRow("おまけ").getAttribute("aria-current")).toBe("true"));
    fireEvent.click(await screen.findByRole("tab", { name: "Text" }));
    fireEvent.click(await screen.findByRole("button", { name: "Make" }));

    await waitFor(() => expect(gateway.makeAudioSubtitles).toHaveBeenCalledWith("session-3", 0, false, null));
  });
});

describe("the + of a row", () => {
  const status = () => document.querySelector(".audio-tracks-note")!.textContent;
  const plus = (name: string) => within(treeRow(name)).queryByRole("button", { name: /My list$/ });

  it("adds a track to the list, says so, and is a check from then on, without playing", async () => {
    const { gateway, saved } = folders();
    renderPage(gateway);
    await tree();
    await waitFor(() => expect(plus("rain.mp3")).toBeTruthy());
    fireEvent.click(button("Add rain.mp3 to My list"));
    expect(status()).toBe("Added 1 track to My list");
    expect(screen.getByRole("tab", { name: "My list · 1" })).toBeTruthy();
    await waitFor(() => expect(saved()).toEqual(["mp3/rain.mp3"]));

    fireEvent.click(within(treeRow("rain.mp3")).getByRole("button", { name: "Already in My list" }));
    expect(status()).toBe("Already in My list");
    expect(gateway.saveAudioList).toHaveBeenCalledTimes(1);
    expect(gateway.openAudioSource).not.toHaveBeenCalled();
  });

  it("goes away with its note after a moment", async () => {
    renderPage(folders().gateway);
    await tree();
    await waitFor(() => expect(plus("rain.mp3")).toBeTruthy());
    vi.useFakeTimers();
    try {
      fireEvent.click(plus("rain.mp3")!);
      expect(status()).toBe("Added 1 track to My list");
      act(() => void vi.advanceTimersByTime(3_000));
      expect(status()).toBe("");
    } finally {
      vi.useRealTimers();
    }
  });

  it("adds what a folder plays, each once, and is a check when all of it is in the list", async () => {
    const { saved, gateway } = folders({ list: ["mp3/rain.mp3"] });
    renderPage(gateway);
    await tree();
    await waitFor(() => expect(plus("mp3")).toBeTruthy());
    expect(plus("art")).toBeNull();
    fireEvent.click(plus("mp3")!);
    expect(status()).toBe("Added 1 track to My list · 1 was already there");
    fireEvent.click(plus("wav")!);
    await waitFor(() => expect(saved()).toEqual(["mp3/rain.mp3", "mp3/dawn.mp3", "wav/dawn.wav", "wav/rain.wav"]));
    expect(plus("wav")!.getAttribute("aria-label")).toBe("Already in My list");
    fireEvent.click(treeRow("wav"));
    fireEvent.click(treeRow("おまけ"));
    expect(plus("SEなし")!.getAttribute("aria-label")).toBe("Add SEなし to My list");
    expect(plus("cover.jpg")).toBeNull();

    fireEvent.click(side("Select"));
    expect(plus("SEなし")).toBeNull();
  });

  it("is there for a version in one folder and for all tracks", async () => {
    const disk = { "part 1/a.mp3": 1, "part 1/a.wav": 1, "part 2/b.mp3": 1 };
    const { saved, gateway } = work(disk, {
      picks: ["part 1/a.mp3", "part 2/b.mp3"],
      automatic: AUTOMATIC,
      sets: [
        set("", AUTOMATIC, false, ["part 1/a.mp3", "part 2/b.mp3"]),
        set("part 1", version("part 1", "mp3"), true, ["part 1/a.mp3"]),
        set("part 1", version("part 1", "wav"), true, ["part 1/a.wav"]),
      ],
    });
    renderPage(gateway);
    await tree();
    await waitFor(() => expect(plus("WAV")).toBeTruthy());
    fireEvent.click(plus("WAV")!);
    fireEvent.click(plus("All tracks")!);
    await waitFor(() => expect(saved()).toEqual(["part 1/a.wav", "part 1/a.mp3", "part 2/b.mp3"]));
  });

  it("is the next stop of the keyboard after its row, whose keys it does not press", async () => {
    const { gateway } = folders();
    renderPage(gateway);
    await tree();
    await waitFor(() => expect(plus("dawn.mp3")).toBeTruthy());
    act(() => treeRow("rain.mp3").focus());
    expect(plus("rain.mp3")!.tabIndex).toBe(0);
    expect(plus("dawn.mp3")!.tabIndex).toBe(-1);
    act(() => plus("rain.mp3")!.focus());
    expect(fireEvent.keyDown(document.activeElement!, { key: "Enter" })).toBe(true);
    expect(gateway.openAudioSource).not.toHaveBeenCalled();
    fireEvent.click(document.activeElement!);
    expect(document.activeElement).toBe(plus("rain.mp3"));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    expect(focusedRow()).toBe("dawn.mp3");
  });

  it("is not there for what is too large to play", async () => {
    renderPage(folders({ audioDelivery: "blob" }).gateway);
    await tree();
    await waitFor(() => expect(plus("mp3")).toBeTruthy());
    fireEvent.click(treeRow("wav"));
    expect(plus("rain.wav")).toBeNull();
    expect(plus("dawn.wav")).toBeTruthy();
  });
});

describe("the Play / Select switch", () => {
  it("is one choice of two for the keyboard, only over the files", async () => {
    renderPage(folders().gateway);
    await tree();
    const sides = () => [side("Play"), side("Select")].map((at) => [at.getAttribute("aria-checked"), at.tabIndex]);
    expect(screen.getByRole("radiogroup", { name: "Play or select" })).toBeTruthy();
    expect(sides()).toEqual([["true", 0], ["false", -1]]);
    act(() => side("Play").focus());
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(document.activeElement).toBe(side("Select"));
    expect(sides()).toEqual([["false", -1], ["true", 0]]);
    expect(box("mp3")).toBeTruthy();
    fireEvent.click(side("Select"));
    expect(box("mp3")).toBeTruthy();
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(document.activeElement).toBe(side("Play"));
    expect(screen.queryByRole("checkbox")).toBeNull();

    fireEvent.click(side("Select"));
    await openList();
    expect(screen.queryByRole("radiogroup")).toBeNull();
    fireEvent.click(screen.getByRole("tab", { name: "Files" }));
    await tree();
    expect(side("Play").getAttribute("aria-checked")).toBe("true");
  });

  it("names both sides whichever is chosen, though their words are out of sight", async () => {
    renderPage(folders().gateway);
    await tree();
    for (const chosen of ["Play", "Select"] as const) {
      fireEvent.click(side(chosen));
      for (const name of ["Play", "Select"] as const) {
        expect(side(name).getAttribute("aria-label")).toBe(name);
        expect(side(name).textContent).toBe(name);
        expect(side(name).getAttribute("aria-checked")).toBe(String(name === chosen));
      }
    }
  });
});

describe("select mode", () => {
  const start = async (options: Parameters<typeof folders>[0] = {}) => {
    const made = folders(options);
    renderPage(made.gateway);
    await tree();
    fireEvent.click(side("Select"));
    return made;
  };

  it("ticks tracks and folders, only of what can play, and nothing plays by a click", async () => {
    const { gateway } = await start();
    fireEvent.click(treeRow("おまけ"));
    expect(within(treeRow("cover.jpg")).queryByRole("checkbox")).toBeNull();
    expect(within(treeRow("art")).queryByRole("checkbox")).toBeNull();
    expect(screen.queryByRole("button", { name: "Play wav" })).toBeNull();

    fireEvent.click(treeRow("rain.mp3"));
    expect(box("rain.mp3").checked).toBe(true);
    expect(treeRow("mp3").getAttribute("aria-checked")).toBe("mixed");
    expect(box("mp3").indeterminate).toBe(true);
    expect(bar().getByRole("status").textContent).toBe("1 selected");

    fireEvent.click(box("mp3"));
    expect(box("dawn.mp3").checked).toBe(true);
    expect(treeRow("mp3").getAttribute("aria-checked")).toBe("true");
    fireEvent.click(box("wav"));
    expect(bar().getByRole("status").textContent).toBe("4 selected");
    fireEvent.click(box("mp3"));
    expect(bar().getByRole("status").textContent).toBe("2 selected");

    fireEvent.keyDown(treeRow("talk.mp3"), { key: " " });
    expect(bar().getByRole("status").textContent).toBe("3 selected");
    expect(gateway.openAudioSource).not.toHaveBeenCalled();

    fireEvent.click(side("Play"));
    expect(screen.queryByRole("group", { name: "Select" })).toBeNull();
    expect(screen.queryByRole("checkbox")).toBeNull();
    expect(button("Play wav")).toBeTruthy();
  });

  it("plays what is ticked in the order of the files, once, and leaves the list alone", async () => {
    const { gateway } = await start();
    fireEvent.click(treeRow("wav"));
    fireEvent.click(box("rain.wav"));
    fireEvent.click(box("dawn.mp3"));
    fireEvent.click(button("Play now"));

    const picked = { kind: "picked", of: ["mp3/dawn.mp3", "wav/rain.wav"] };
    await waitFor(() => expect(gateway.openAudioSource).toHaveBeenLastCalledWith("installation-1", picked));
    await waitFor(() => expect(screen.getByRole("tab", { name: "Tracks (2)" })).toBeTruthy());
    expect(gateway.saveAudioList).not.toHaveBeenCalled();
    expect(side("Play").getAttribute("aria-checked")).toBe("true");
    expect(treeRow("mp3").getAttribute("aria-label")).toBe("mp3, Playing, 2 tracks");
    expect(button("Play mp3")).toBeTruthy();
  });

  it("adds what is ticked to the list, skips what is in it, and says so", async () => {
    const { saved } = await start({ list: ["wav/rain.wav"] });
    fireEvent.click(box("mp3"));
    fireEvent.click(button("Add to My list"));
    expect(bar().getByRole("status").textContent).toBe("Added 2 tracks to My list");
    expect(screen.getByRole("tab", { name: "My list · 3" })).toBeTruthy();
    await waitFor(() => expect(saved()).toEqual(["wav/rain.wav", "mp3/dawn.mp3", "mp3/rain.mp3"]));

    fireEvent.click(box("mp3"));
    fireEvent.click(button("Add to My list"));
    expect(bar().getByRole("status").textContent).toBe("Already in My list");
    fireEvent.click(box("mp3"));
    fireEvent.click(box("おまけ"));
    fireEvent.click(button("Add to My list"));
    expect(bar().getByRole("status").textContent).toBe("Added 1 track to My list · 2 were already there");
    await waitFor(() => expect(saved()).toHaveLength(4));
  });

  it("ticks with a folder what its row counts, and leaves a version below it to its own box", async () => {
    await start();
    fireEvent.click(treeRow("wav"));
    fireEvent.click(box("wav"));
    expect(treeRow("wav").getAttribute("aria-label")).toBe("wav, 2 tracks · 380 MiB");
    expect(bar().getByRole("status").textContent).toBe("2 selected");
    expect(box("SEなし").checked).toBe(false);
    fireEvent.click(box("SEなし"));
    expect(treeRow("wav").getAttribute("aria-checked")).toBe("true");
    fireEvent.click(box("wav"));
    expect(treeRow("wav").getAttribute("aria-checked")).toBe("false");
    expect(bar().getByRole("status").textContent).toBe("1 selected");
  });

  it("ticks every track of every folder from its bar, and clears them all", async () => {
    await start();
    const all = bar().getByRole<HTMLInputElement>("checkbox", { name: "Select all" });
    const state = () => [bar().getByRole("status").textContent, all.checked, all.indeterminate];
    expect(state()).toEqual(["", false, false]);
    fireEvent.click(box("wav"));
    expect(state()).toEqual(["2 selected", false, true]);
    fireEvent.click(all);
    expect(state()).toEqual(["6 selected", true, false]);
    expect(["mp3", "wav", "おまけ"].map((name) => box(name).checked)).toEqual([true, true, true]);
    fireEvent.click(box("mp3"));
    expect(state()).toEqual(["4 selected", false, true]);
    fireEvent.click(all);
    expect(state()).toEqual(["6 selected", true, false]);
    fireEvent.click(all);
    expect(state()).toEqual(["", false, false]);
    expect(button("Play now").disabled).toBe(true);
  });

  it("ticks nothing too large to play", async () => {
    await start({ audioDelivery: "blob", picks: ["wav/dawn.wav", "wav/rain.wav"], automatic: folder("wav") });
    fireEvent.click(bar().getByRole("checkbox", { name: "Select all" }));
    expect(bar().getByRole("status").textContent).toBe("5 selected");
    expect(within(treeRow("rain.wav")).queryByRole("checkbox")).toBeNull();
    expect(box("wav").checked).toBe(true);
  });
});

describe("the search for a track", () => {
  const field = () => screen.getByRole<HTMLInputElement>("searchbox", { name: "Find a track" });
  const open = () => fireEvent.click(button("Find a track"));
  const type = (value: string) => fireEvent.change(field(), { target: { value } });
  const start = async (options: Parameters<typeof folders>[0] = {}) => {
    const made = folders(options);
    renderPage(made.gateway);
    await tree();
    return made;
  };
  const marks = () => [...document.querySelectorAll(".audio-tracks mark")].map((mark) => mark.textContent);

  it("takes the place of the tabs, and gives it back with the focus on x or Escape", async () => {
    await start();
    open();
    expect(document.activeElement).toBe(field());
    expect(screen.queryByRole("tab", { name: "Files" })).toBeNull();
    expect(treeRows()).toContain("wav, 2 tracks · 380 MiB");
    type("rain");
    fireEvent.click(button("Close search"));
    expect(document.activeElement).toBe(button("Find a track"));
    expect(screen.getByRole("tab", { name: "Files" })).toBeTruthy();
    expect(marks()).toEqual([]);

    open();
    expect(field().value).toBe("");
    type("rain");
    expect(fireEvent.keyDown(field(), { key: "Escape" })).toBe(false);
    expect(document.activeElement).toBe(button("Find a track"));
  });

  it("has the tracks found under their folders, open, marked, and only tracks act", async () => {
    const { gateway } = await start();
    await waitFor(() => expect(screen.getByRole("button", { name: "Add mp3 to My list" })).toBeTruthy());
    open();
    type("ＤＡＷＮ");
    expect(treeRows()).toEqual([
      "mp3, Playing, 2 tracks", "  dawn.mp3, Playing",
      "wav, 2 tracks · 380 MiB", "  SEなし, 1 track · 90 MiB", "    dawn.wav", "  dawn.wav",
    ]);
    expect(marks()).toEqual(["dawn", "dawn", "dawn"]);
    expect(within(treeRow("wav")).queryByRole("button")).toBeNull();
    fireEvent.click(treeRow("wav"));
    fireEvent.keyDown(treeRow("wav"), { key: "Enter" });
    expect(treeRow("wav").getAttribute("aria-expanded")).toBe("true");
    expect(treeRow("SEなし").getAttribute("aria-posinset")).toBe("1");
    expect(treeRow("SEなし").getAttribute("aria-setsize")).toBe("2");
    expect(gateway.openAudioSource).not.toHaveBeenCalled();

    type("SEなし");
    expect(treeRows()).toEqual(["wav, 2 tracks · 380 MiB", "  SEなし, 1 track · 90 MiB", "    dawn.wav"]);
    fireEvent.click(treeRow("dawn.wav"));
    await waitFor(() => expect(gateway.openAudioSource).toHaveBeenLastCalledWith("installation-1", folder("wav/SEなし")));
  });

  it("says when nothing is found, and pictures are no tracks", async () => {
    await start();
    open();
    type("cover");
    expect(screen.queryAllByRole("treeitem")).toEqual([]);
    expect(screen.getByText("No tracks found")).toBeTruthy();
    type(" ");
    expect(screen.queryByText("No tracks found")).toBeNull();
    expect(treeRow("wav")).toBeTruthy();
  });

  it("goes to the first track with the arrow down, and presses none of the player's keys", async () => {
    await start();
    await playTo(audio(), 2);
    const paused = vi.mocked(HTMLMediaElement.prototype.pause).mock.calls.length;
    open();
    type("talk");
    for (const key of [" ", "ArrowLeft", "ArrowRight", "ArrowUp", "m"]) fireEvent.keyDown(field(), { key });
    expect(HTMLMediaElement.prototype.pause).toHaveBeenCalledTimes(paused);
    expect(document.activeElement).toBe(field());
    fireEvent.keyDown(field(), { key: "ArrowDown" });
    await waitFor(() => expect(focusedRow()).toBe("talk.mp3"));
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(document.activeElement).toBe(button("Find a track"));
  });

  it("ticks with Select all what is in sight, and leaves the other ticks", async () => {
    await start();
    fireEvent.click(side("Select"));
    fireEvent.click(box("rain.mp3"));
    open();
    type("dawn");
    const all = bar().getByRole<HTMLInputElement>("checkbox", { name: "Select all" });
    const state = () => [bar().getByRole("status").textContent, all.checked, all.indeterminate];
    expect(state()).toEqual(["1 selected", false, false]);
    expect(within(treeRow("mp3")).queryByRole("checkbox")).toBeNull();
    fireEvent.click(box("dawn.mp3"));
    expect(state()).toEqual(["2 selected", false, true]);
    fireEvent.click(all);
    expect(state()).toEqual(["4 selected", true, false]);
    fireEvent.click(all);
    expect(state()).toEqual(["1 selected", false, false]);
    type("nothing");
    expect(all.disabled).toBe(true);
    fireEvent.click(button("Close search"));
    expect(box("rain.mp3").checked).toBe(true);
    expect(side("Select").getAttribute("aria-checked")).toBe("true");
  });

  it("finds in My list too, where rows are removed but not moved", async () => {
    const { saved, gateway } = await start({ list: ["wav/rain.wav", "mp3/dawn.mp3", "おまけ/talk.mp3", "wav/dawn.wav"] });
    await openList();
    open();
    type("wav");
    expect(listRows()).toEqual(["rain.wav | wav", "dawn.wav | wav"]);
    expect(screen.queryByRole("button", { name: /^Move/ })).toBeNull();
    fireEvent.click(button("Remove rain.wav"));
    await waitFor(() => expect(saved()).toEqual(["mp3/dawn.mp3", "おまけ/talk.mp3", "wav/dawn.wav"]));
    expect(document.activeElement).toBe(button("Remove dawn.wav"));
    fireEvent.click(document.activeElement!);
    await waitFor(() => expect(saved()).toEqual(["mp3/dawn.mp3", "おまけ/talk.mp3"]));
    expect(screen.getByText("No tracks found")).toBeTruthy();
    type("talk");
    fireEvent.keyDown(field(), { key: "ArrowDown" });
    fireEvent.click(document.activeElement!);
    await waitFor(() => expect(gateway.openAudioSource).toHaveBeenLastCalledWith("installation-1", LIST));

    fireEvent.click(button("Close search"));
    fireEvent.click(button("Clear"));
    expect(screen.queryByRole("button", { name: "Find a track" })).toBeNull();
  });

  it("is over with the tab it was for", async () => {
    await start({ list: ["wav/rain.wav"] });
    await openList();
    open();
    type("rain");
    fireEvent.click(button("Remove rain.wav"));
    expect(screen.getByRole("tab", { name: "My list" })).toBeTruthy();
    fireEvent.click(screen.getByRole("tab", { name: "Files" }));
    await tree();
    expect(screen.queryByRole("searchbox")).toBeNull();
  });

  it("has carets for what opens, and none in a plain list", async () => {
    await start();
    expect(screen.getByRole("tree").className).toBe("has-carets");
    expect(treeRow("wav").querySelector(".audio-files-caret")).toBeTruthy();
    expect(treeRow("dawn.mp3").querySelector(".audio-files-caret")).toBeNull();
    cleanup();
    renderPage(work({ "voice/a.mp3": 1, "voice/b.mp3": 1 }, { picks: ["voice/a.mp3"], automatic: folder("voice") }).gateway);
    await tree();
    expect(screen.getByRole("tree").className).toBe("");
    expect(document.querySelector(".audio-files-caret")).toBeNull();
  });
});

describe("the player's own list", () => {
  const LISTED = ["wav/rain.wav", "mp3/dawn.mp3", "おまけ/talk.mp3"];
  const start = async (options: Parameters<typeof folders>[0] = {}) => {
    const made = folders({ list: LISTED, ...options });
    renderPage(made.gateway);
    await tree();
    await openList();
    return made;
  };
  const play = async (name: string) => {
    fireEvent.click(screen.getByRole("button", { name: new RegExp(`^${name}`) }));
    await waitFor(() => expect(document.querySelector(".audio-player-title small")?.textContent).toBe(name));
    await playTo(audio(), 3);
  };

  it("invites to fill it while it is empty", async () => {
    await start({ list: [] });
    expect(screen.getByRole("tab", { name: "My list" }).getAttribute("aria-selected")).toBe("true");
    expect(screen.getByText("Your list is empty")).toBeTruthy();
    expect(screen.getByText("Pick tracks in Files and add them here.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Clear" })).toBeNull();
    expect(screen.queryByRole("radiogroup")).toBeNull();
  });

  it("goes from its empty view to the files with select mode on, once", async () => {
    await start({ list: [] });
    fireEvent.click(button("Add tracks"));
    await tree();
    expect(bar().getByRole("status").textContent).toBe("");
    expect(document.activeElement).toBe(screen.getByRole("tab", { name: "Files" }));
    fireEvent.click(box("wav"));
    fireEvent.click(button("Add to My list"));
    await openList();
    expect(listRows()).toHaveLength(2);
    fireEvent.click(screen.getByRole("tab", { name: "Files" }));
    await tree();
    expect(screen.queryByRole("group", { name: "Select" })).toBeNull();
  });

  it("is a tab beside Files, for the arrow keys too", async () => {
    renderPage(folders({ list: LISTED }).gateway);
    await tree();
    const tab = (name: RegExp) => screen.getByRole("tab", { name });
    expect([tab(/^Files/).tabIndex, tab(/^My list/).tabIndex]).toEqual([0, -1]);
    act(() => tab(/^Files/).focus());
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(document.activeElement).toBe(tab(/^My list/));
    expect(tab(/^My list/).getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("tabpanel", { name: "My list · 3" })).toBeTruthy();
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(document.activeElement).toBe(tab(/^Files/));
  });

  it("shows each track with its folder and length, plays from the one clicked, and opens again on it", async () => {
    const { gateway } = await start({ lengths: { "wav/rain.wav": 90_000, "mp3/dawn.mp3": 61_000 } });
    await waitFor(() => expect(listRows()).toEqual(["rain.wav | wav | 1:30", "dawn.mp3 | mp3 | 1:01", "talk.mp3 | おまけ"]));
    await play("dawn.mp3");
    expect(gateway.openAudioSource).toHaveBeenLastCalledWith("installation-1", LIST);
    expect(document.querySelector(".audio-player-position")?.textContent).toBe("2/ 3");
    expect(document.querySelector('.audio-list [aria-current="true"]')?.textContent).toContain("dawn.mp3");
    expect(screen.queryByRole("button", { name: "Play My list" })).toBeNull();

    fireEvent.click(button("Close the player"));
    await waitFor(() => expect(gateway.closeMediaSession).toHaveBeenCalled());
    cleanup();
    renderPage(gateway);
    expect((await screen.findByRole("tab", { name: "My list · 3" })).getAttribute("aria-selected")).toBe("true");
  });

  it("is not in front when the same session of the files is opened again", async () => {
    const { gateway } = await start({ list: [] });
    gateway.closeMediaSession.mockResolvedValue(undefined);
    fireEvent.click(button("Close the player"));
    await waitFor(() => expect(document.querySelector("audio")?.getAttribute("src") ?? null).toBeNull());
    fireEvent.click(button("Open the work"));
    await tree();
    expect(await gateway.openMediaSession.mock.results.at(-1)!.value).toHaveProperty("id", "session-1");
    expect(screen.getByRole("tab", { name: "Files" }).getAttribute("aria-selected")).toBe("true");
  });

  it("plays from its remembered place with the Play of its bar", async () => {
    const { gateway } = await start({ opensAt: { "wav/rain.wav": { itemOrdinal: 2, positionMs: 30_000 } } });
    fireEvent.click(button("Play My list"));
    await waitFor(() => expect(gateway.openAudioSource).toHaveBeenLastCalledWith("installation-1", LIST));
    await waitFor(() => expect(document.querySelector(".audio-player-title small")?.textContent).toBe("talk.mp3"));
  });

  it("keeps a track whose file is gone, does not play it, and lets it go", async () => {
    const { gateway, saved } = await start({ missing: ["mp3/dawn.mp3"] });
    expect(listRows()[1]).toBe("dawn.mp3 | mp3 | Missing");
    expect(button(/^dawn\.mp3/).disabled).toBe(true);
    await play("talk.mp3");
    expect(document.querySelector(".audio-player-position")?.textContent).toBe("2/ 2");
    fireEvent.click(button("Remove dawn.mp3"));
    await waitFor(() => expect(saved()).toEqual(["wav/rain.wav", "おまけ/talk.mp3"]));
    expect(document.activeElement).toBe(button("Remove talk.mp3"));
    expect(gateway.openAudioSource).toHaveBeenCalledTimes(1);
  });

  it("moves a row with the arrow keys, says where it is, and keeps the focus on it", async () => {
    const { saved } = await start();
    act(() => button("Move rain.wav").focus());
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.querySelector(".audio-list-said")?.textContent).toBe("rain.wav, 2 of 3");
    expect(document.activeElement).toBe(button("Move rain.wav"));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    await waitFor(() => expect(saved()).toEqual(["mp3/dawn.mp3", "おまけ/talk.mp3", "wav/rain.wav"]));
    expect(document.activeElement).toBe(button("Move rain.wav"));
  });

  it("moves a row with the mouse, and Escape puts it back", async () => {
    const { saved } = await start();
    const drag = (name: string, by: number) => {
      const handle = button(`Move ${name}`);
      fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientY: 100 });
      fireEvent.pointerMove(handle, { pointerId: 1, clientY: 100 + by });
      return handle;
    };
    const handle = drag("rain.wav", 70);
    const row = handle.closest<HTMLElement>('[role="listitem"]')!;
    expect(row.style.transform).toBe("translateY(70px)");
    expect(button("Move talk.mp3").closest<HTMLElement>('[role="listitem"]')!.style.transform).toBe("translateY(-46px)");
    fireEvent.keyDown(window, { key: "Escape" });
    expect(row.style.transform).toBe("");
    fireEvent.pointerUp(handle, { pointerId: 1 });
    expect(saved()).toEqual(LISTED);

    fireEvent.pointerUp(drag("talk.mp3", -400), { pointerId: 1 });
    await waitFor(() => expect(saved()).toEqual(["おまけ/talk.mp3", "wav/rain.wav", "mp3/dawn.mp3"]));
    expect(listRows()[0]).toContain("talk.mp3");
  });

  it("is emptied at once, with a way back", async () => {
    const { saved } = await start();
    fireEvent.click(button("Clear"));
    await waitFor(() => expect(saved()).toEqual([]));
    expect(screen.getByText("Your list is empty")).toBeTruthy();
    fireEvent.click(button("Undo"));
    await waitFor(() => expect(saved()).toEqual(LISTED));
    expect(button("Clear")).toBeTruthy();
  });

  it("changes under what plays without a break, and a removed track goes when it is over", async () => {
    const { gateway, openSession } = await start();
    await play("dawn.mp3");
    const source = audio().getAttribute("src");
    const paused = vi.mocked(HTMLMediaElement.prototype.pause).mock.calls.length;
    act(() => button("Move talk.mp3").focus());
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    await waitFor(() => expect(openSession()!.items.map((item) => item.ordinal)).toEqual([0, 2, 1]));
    await waitFor(() => expect(document.querySelector(".audio-player-position")?.textContent).toBe("3/ 3"));

    fireEvent.click(button("Remove dawn.mp3"));
    await waitFor(() => expect(gateway.saveAudioList).toHaveBeenLastCalledWith(
      "installation-1", ["wav/rain.wav", "おまけ/talk.mp3"], "mp3/dawn.mp3",
    ));
    await act(async () => undefined);
    expect(audio().getAttribute("src")).toBe(source);
    expect(HTMLMediaElement.prototype.pause).toHaveBeenCalledTimes(paused);
    expect(document.querySelector(".audio-player-position")?.textContent).toBe("3/ 3");

    fireEvent.click(screen.getByRole("button", { name: /^talk\.mp3/ }));
    await waitFor(() => expect(document.querySelector(".audio-player-position")?.textContent).toBe("2/ 2"));
  });

  it("gives the player its new tracks after its end, without playing them", async () => {
    const { gateway, endOpen } = await start({ list: ["wav/rain.wav", "mp3/dawn.mp3"] });
    await play("dawn.mp3");
    endOpen();
    vi.mocked(HTMLMediaElement.prototype.play).mockClear();
    fireEvent.click(button("Remove rain.wav"));
    await waitFor(() => expect(gateway.openAudioSource).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(document.querySelector(".audio-player-position")?.textContent).toBe("1/ 1"));
    await playTo(audio(), 0);
    expect(HTMLMediaElement.prototype.play).not.toHaveBeenCalled();
  });

  it("is read again when it could not be saved", async () => {
    const { gateway } = await start();
    gateway.saveAudioList.mockRejectedValueOnce("full");
    fireEvent.click(button("Remove rain.wav"));
    expect(listRows()).toHaveLength(2);
    await waitFor(() => expect(listRows()).toHaveLength(3));
  });
});

describe("the tracks in the drawer's own window", () => {
  it("are the same two tabs, and what is done there reaches the player", async () => {
    const link = relay();
    const { gateway, saved } = folders({ lengths: { "mp3/dawn.mp3": 61_000 } });
    renderPage(gateway, link.host);
    await tree();
    fireEvent.click(button("Detach panel"));
    await waitFor(() => expect(document.querySelector(".audio-player-queue")).toBeNull());
    const panel = render(<Providers><AudioPanelWindow client={link.client} /></Providers>).container;
    await tree(panel);
    await waitFor(() => expect(treeRows(panel)[1]).toBe("  dawn.mp3, Playing, 1:01"));

    fireEvent.click(treeRow("wav", panel));
    fireEvent.click(side("Select"));
    fireEvent.click(box("rain.wav"));
    fireEvent.click(button("Add to My list"));
    await waitFor(() => expect(saved()).toEqual(["wav/rain.wav"]));
    fireEvent.click(side("Play"));
    fireEvent.click(button("Add dawn.mp3 to My list"));
    fireEvent.click(button("Add rain.mp3 to My list"));
    await waitFor(() => expect(saved()).toEqual(["wav/rain.wav", "mp3/dawn.mp3", "mp3/rain.mp3"]));
    await openList(panel);
    fireEvent.click(button("Remove dawn.mp3"));
    fireEvent.click(await within(panel).findByRole("button", { name: "Remove rain.mp3" }));
    await waitFor(() => expect(saved()).toEqual(["wav/rain.wav"]));
    await waitFor(() => expect(listRows(panel)).toHaveLength(1));
    expect(listRows(panel)).toEqual(["rain.wav | wav"]);
    fireEvent.click(within(panel).getByRole("button", { name: /^rain\.wav/ }));
    await waitFor(() => expect(document.querySelector(".audio-player-position")?.textContent).toBe("1/ 1"));
    expect(gateway.openAudioSource).toHaveBeenLastCalledWith("installation-1", LIST);
    expect(panel.querySelector(".audio-panel-window-title strong")?.textContent).toBe(TITLE);
    expect(link.isOpen()).toBe(true);

    const opened = gateway.openAudioSource.mock.calls.length;
    act(() => {
      for (const [source, startAt] of [
        [folder("../private"), null],
        [folder("wav"), "mp3/dawn.mp3"],
        [folder("art"), null],
        [{ kind: "picked", of: ["おまけ/cover.jpg"] } as const, null],
        [LIST, "mp3/dawn.mp3"],
      ] satisfies [AudioSource, string | null][]) {
        link.client.sendAudioPanelCommand({ kind: "source", source, startAt });
      }
    });
    await act(async () => undefined);
    expect(gateway.openAudioSource).toHaveBeenCalledTimes(opened);

    gateway.openAudioSource.mockRejectedValueOnce("The files are gone.");
    fireEvent.click(within(panel).getByRole("tab", { name: "Files" }));
    fireEvent.click(await within(panel).findByRole("button", { name: "Play おまけ" }));
    await waitFor(() => expect(within(panel).getByRole("alert").textContent).toBe("The files are gone."));
  });
});

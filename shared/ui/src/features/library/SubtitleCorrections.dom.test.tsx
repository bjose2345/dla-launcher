// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, createEvent, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { playTo } from "../../test/fakeMediaSessions";
import type { AudioPanelClient, AudioPanelCommand, AudioPanelHost } from "./audioPanel";
import { AudioPanelWindow } from "./AudioPanelWindow";
import { AudioPlayer } from "./AudioPlayerPage";
import { AudioPlayerStateProvider } from "./AudioPlayerState";
import { MediaPlaybackProvider } from "./MediaPlaybackProvider";
import type {
  AudioSubtitlePack,
  AudioSubtitles,
  Installation,
  LibraryGateway,
  MadeSubtitlesView,
  MediaSession,
  SubtitleCue,
  SubtitleLineChange,
  SubtitleTrack,
  SubtitleWord,
} from "./types";

const TITLE = "Test voice work";

beforeEach(() => {
  vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => undefined);
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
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

function session(): MediaSession {
  const track = {
    ordinal: 0,
    installationId: "installation-1",
    workCode: null,
    relativePath: "mp3/first.mp3",
    mediaType: "audio" as const,
    sizeBytes: 1024,
    discNumber: null,
    trackNumber: 1,
    bonus: false,
  };
  return {
    id: "media-audio",
    kind: "work",
    installationId: "installation-1",
    action: "play_audio",
    status: "active",
    repeatMode: "off",
    shuffle: false,
    items: [track, { ...track, ordinal: 1, relativePath: "mp3/second.mp3", trackNumber: 2 }],
    progress: { itemOrdinal: 0, positionMs: 0, durationMs: null, completed: false, updatedAt: "2026-12-20T00:00:00Z" },
    openedAt: "2026-12-20T00:00:00Z",
    updatedAt: "2026-12-20T00:00:00Z",
    endedAt: null,
    error: null,
  };
}

function cue(startMs: number, text: string): SubtitleCue {
  return { startMs, endMs: startMs + 4_000, text };
}

function track(language: "ja" | "en", texts: string[], origin: SubtitleTrack["origin"] = "made"): SubtitleTrack {
  return { id: `${origin}-${language}`, origin, language, label: language, cues: texts.map((text, at) => cue(at * 4_000, text)) };
}

const LINES = [track("ja", ["一行目", "二行目"]), track("en", ["First line", "Second line"])];

function madeView(change: Partial<MadeSubtitlesView> = {}): MadeSubtitlesView {
  return {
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
    ...change,
  };
}

/** An app that keeps corrections as the backend does, over the lines given for the first track. */
function libraryGateway({ tracks = LINES, pack = "none", view = madeView(), more = {}, words }: {
  tracks?: SubtitleTrack[];
  pack?: AudioSubtitlePack;
  view?: MadeSubtitlesView;
  more?: Partial<AudioSubtitles>;
  /** The work's word list; an app without one when left out. */
  words?: SubtitleWord[];
} = {}) {
  const opened = session();
  const texts = new Map<string, string>();
  const state = { tracks, more, saves: true, words: words ?? [] };
  const read = (ordinal: number): AudioSubtitles => ordinal !== 0 ? { tracks: [track("en", ["Other track"])] } : {
    tracks: state.tracks.map((entry) => ({
      ...entry,
      cues: entry.cues.map((line) => {
        const text = texts.get(`${entry.language}:${line.startMs}`);
        return text === undefined ? line : { ...line, text, edited: true };
      }),
    })),
    ...(texts.size > 0 ? { correctedLines: new Set([...texts.keys()].map((key) => key.slice(3))).size } : {}),
    ...state.more,
  };
  return {
    state,
    openMediaSession: vi.fn().mockResolvedValue(opened),
    openPersonalizedVoiceQueue: vi.fn(),
    closeMediaSession: vi.fn().mockResolvedValue(undefined),
    updateMediaProgress: vi.fn().mockResolvedValue(opened),
    updateMediaQueueSettings: vi.fn(),
    mediaAssetUrl: vi.fn((sessionId: string, ordinal: number) => `dla-media://localhost/${sessionId}/${ordinal}`),
    readAudioWaveform: vi.fn().mockResolvedValue({ peaks: [0.2, 0.6], durationMs: 60_000 }),
    listInstallationImages: vi.fn().mockResolvedValue([]),
    installationImageUrl: vi.fn((id: string, path: string) => `dla-media://localhost/installation/${id}/${path}?thumbnail`),
    readAudioSubtitles: vi.fn(async (_sessionId: string, ordinal: number) => read(ordinal)),
    readAudioSubtitlePack: vi.fn().mockResolvedValue(pack),
    fetchAudioSubtitlePack: vi.fn().mockResolvedValue("fetched"),
    readMadeSubtitles: vi.fn().mockResolvedValue(view),
    makeAudioSubtitles: vi.fn().mockResolvedValue({ ...view, state: "waiting" }),
    correctAudioSubtitles: vi.fn(async (_sessionId: string, ordinal: number, changes: SubtitleLineChange[]) => {
      if (!state.saves) throw new Error("persistence");
      for (const change of changes) {
        const key = `${change.language}:${change.startMs}`;
        if (change.text === null) texts.delete(key);
        else texts.set(key, change.text);
      }
      return read(ordinal);
    }),
    settleSubtitleCorrections: vi.fn(async () => {
      state.more = {};
      return 2;
    }),
    translateMadeSubtitlesAgain: vi.fn().mockResolvedValue({ ...view, state: "making", translatingAgain: true }),
    ...(words ? {
      readSubtitleWords: vi.fn(async () => state.words),
      saveSubtitleWords: vi.fn(async (_installationId: string, next: SubtitleWord[]) => {
        if (!state.saves) throw new Error("persistence");
        state.words = next;
        return next;
      }),
    } : {}),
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
    sendAudioPanelState: vi.fn((patch: unknown) => {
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
  };
}

function Providers({ children }: { children: ReactNode }) {
  return <PresentationProvider><KeyBindingsProvider>{children}</KeyBindingsProvider></PresentationProvider>;
}

function renderMain(gateway = libraryGateway(), host: AudioPanelHost = relay().host) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const view = render(
    <QueryClientProvider client={queryClient}>
      <Providers>
        <MediaPlaybackProvider gateway={gateway}>
          <AudioPlayerStateProvider gateway={gateway as unknown as LibraryGateway} panel={host}>
            <AudioPlayer
              gateway={gateway as unknown as LibraryGateway}
              installation={installation()}
              session={session()}
              work={null}
              onBack={vi.fn()}
            />
          </AudioPlayerStateProvider>
        </MediaPlaybackProvider>
      </Providers>
    </QueryClientProvider>,
  );
  return { gateway, main: view.container };
}

function renderPanel(client: AudioPanelClient) {
  const holder = document.createElement("div");
  document.body.append(holder);
  return render(<Providers><AudioPanelWindow client={client} /></Providers>, { container: holder });
}

/** The Text tab on Japanese and English. */
async function openText(gateway = libraryGateway()) {
  window.localStorage.setItem(
    "dla-launcher:audio-subtitles:v1",
    JSON.stringify({ choice: "both", other: "en", script: "kanji" }),
  );
  const { main } = renderMain(gateway);
  fireEvent.click(await within(main).findByRole("tab", { name: "Text" }));
  const panel = within(main).getByRole("tabpanel", { name: "Text" });
  await waitFor(() => expect((within(panel).getAllByRole("button")[0] as HTMLButtonElement).disabled).toBe(false));
  return { gateway, main, panel };
}

const pencil = (panel: HTMLElement, time = "0:04") => within(panel).getByRole("button", { name: `Edit line at ${time}` });
const field = (panel: HTMLElement, name: string) => within(panel).getByRole("textbox", { name }) as HTMLTextAreaElement;
const type = (element: HTMLElement, value: string) => fireEvent.change(element, { target: { value } });
const lineOf = (panel: HTMLElement, at: number) => panel.querySelectorAll(".audio-text-lines > li")[at] as HTMLElement;
const stageLine = (main: HTMLElement) =>
  [...main.querySelectorAll(".audio-subtitle-text")].map((line) => line.textContent);
const source = (panel: HTMLElement) => panel.querySelector(".audio-text-source")?.textContent;

describe("correcting a subtitle line", () => {
  it("turns the line into its two fields, saves with Enter and shows it at once in the tab and on the stage", async () => {
    const { gateway, main, panel } = await openText();
    fireEvent.click(pencil(panel, "0:00"));

    expect(field(panel, "Japanese").value).toBe("一行目");
    expect(field(panel, "English").value).toBe("First line");
    expect(document.activeElement).toBe(field(panel, "English"));
    type(field(panel, "Japanese"), "一番目の行");
    type(field(panel, "English"), "The very first line");
    fireEvent.keyDown(field(panel, "English"), { key: "Enter" });

    await waitFor(() => expect(within(panel).queryByRole("textbox")).toBeNull());
    expect(gateway.correctAudioSubtitles).toHaveBeenCalledExactlyOnceWith("media-audio", 0, [
      { language: "ja", startMs: 0, was: "一行目", text: "一番目の行" },
      { language: "en", startMs: 0, was: "First line", text: "The very first line" },
    ]);
    expect(lineOf(panel, 0).textContent).toBe("0:00一番目の行The very first lineEditedUndo");
    expect(stageLine(main)).toEqual(["一番目の行", "The very first line"]);
    expect(source(panel)).toBe("Made on this PC · 1 line edited by you");
    expect(document.activeElement).toBe(pencil(panel, "0:00"));
    expect(gateway.readAudioSubtitles.mock.calls.filter(([, ordinal]) => ordinal === 0)).toHaveLength(1);
  });

  it("brings the original back with Undo", async () => {
    const { gateway, panel } = await openText();
    fireEvent.click(pencil(panel));
    type(field(panel, "English"), "Another line");
    fireEvent.click(within(panel).getByRole("button", { name: "Save" }));
    fireEvent.click(await within(panel).findByRole("button", { name: "Undo the edit at 0:04" }));

    await waitFor(() => expect(lineOf(panel, 1).textContent).toBe("0:04二行目Second line"));
    expect(gateway.correctAudioSubtitles).toHaveBeenLastCalledWith("media-audio", 0, [
      { language: "en", startMs: 4_000, was: "Another line", text: null },
    ]);
    expect(source(panel)).toBe("Made on this PC");
  });

  it("writes nothing for an unchanged line, Cancel or Escape, and takes no emptied text", async () => {
    const { gateway, panel } = await openText();
    fireEvent.click(pencil(panel));
    fireEvent.click(within(panel).getByRole("button", { name: "Save" }));
    expect(within(panel).queryByRole("textbox")).toBeNull();

    fireEvent.click(pencil(panel));
    type(field(panel, "Japanese"), "");
    expect((within(panel).getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.keyDown(field(panel, "Japanese"), { key: "Enter" });
    expect(field(panel, "Japanese")).toBeTruthy();
    fireEvent.click(within(panel).getByRole("button", { name: "Cancel" }));
    expect(within(panel).queryByRole("textbox")).toBeNull();

    fireEvent.click(pencil(panel));
    type(field(panel, "Japanese"), "変更");
    const escape = createEvent.keyDown(field(panel, "Japanese"), { key: "Escape" });
    fireEvent(field(panel, "Japanese"), escape);
    expect(escape.defaultPrevented).toBe(true);
    expect(within(panel).queryByRole("textbox")).toBeNull();
    expect(lineOf(panel, 1).textContent).toBe("0:04二行目Second line");
    expect(gateway.correctAudioSubtitles).not.toHaveBeenCalled();
  });

  it("leaves Enter to an input method and breaks the line with Shift", async () => {
    const { gateway, panel } = await openText();
    fireEvent.click(pencil(panel));
    type(field(panel, "Japanese"), "へんかん");
    fireEvent.keyDown(field(panel, "Japanese"), { key: "Enter", isComposing: true });
    fireEvent.keyDown(field(panel, "Japanese"), { key: "Escape", keyCode: 229 });
    fireEvent.keyDown(field(panel, "Japanese"), { key: "Enter", shiftKey: true });
    expect(field(panel, "Japanese").value).toBe("へんかん");
    expect(gateway.correctAudioSubtitles).not.toHaveBeenCalled();
  });

  it("gives a line without English an empty field to fill", async () => {
    const { gateway, panel } = await openText(libraryGateway({ tracks: [LINES[0]!] }));
    fireEvent.click(pencil(panel));
    expect(field(panel, "English").value).toBe("");
    type(field(panel, "English"), "Added");
    fireEvent.click(within(panel).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(gateway.correctAudioSubtitles).toHaveBeenCalledWith("media-audio", 0, [
      { language: "en", startMs: 4_000, was: null, text: "Added" },
    ]));
  });

  it("keeps what was written and says so when it cannot be saved", async () => {
    const { gateway, panel } = await openText();
    gateway.state.saves = false;
    fireEvent.click(pencil(panel));
    type(field(panel, "English"), "Another line");
    fireEvent.click(within(panel).getByRole("button", { name: "Save" }));

    expect((await within(panel).findByRole("alert")).textContent).toBe("Couldn't save your change.");
    expect(field(panel, "English").value).toBe("Another line");
    gateway.state.saves = true;
    fireEvent.click(within(panel).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(within(panel).queryByRole("textbox")).toBeNull());
  });

  it("keeps the player's keys silent while the listener types", async () => {
    const { main, panel } = await openText();
    const audio = document.querySelector("audio")!;
    fireEvent.click(pencil(panel));
    const before = stageLine(main);
    const played = vi.mocked(audio.play).mock.calls.length;
    const paused = vi.mocked(audio.pause).mock.calls.length;
    for (const key of [" ", "c", "t", "m", "f", "ArrowRight", "ArrowLeft", "ArrowUp"]) {
      const event = createEvent.keyDown(field(panel, "English"), { key, code: key === " " ? "Space" : `Key${key.toUpperCase()}` });
      fireEvent(field(panel, "English"), event);
      expect(event.defaultPrevented, key).toBe(false);
    }
    fireEvent.wheel(field(panel, "English"), { deltaY: -100 });
    expect(stageLine(main)).toEqual(before);
    expect(main.querySelector<HTMLElement>(".audio-player-workspace")!.dataset.panel).toBe("shown");
    expect(vi.mocked(audio.play).mock.calls.length).toBe(played);
    expect(vi.mocked(audio.pause).mock.calls.length).toBe(paused);
    expect(audio.volume).toBe(1);
    fireEvent.keyDown(document.body, { key: "c", code: "KeyC" });
    expect(stageLine(main)).toEqual([]);
  });

  it("holds the list still while a line is edited and follows the voice again after", async () => {
    const { panel } = await openText();
    const scrollTo = vi.fn();
    panel.scrollTo = scrollTo;
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function rect(this: HTMLElement) {
      return new DOMRect(0, this === panel ? 0 : 500, 300, this === panel ? 200 : 40);
    });
    const audio = document.querySelector("audio")!;
    fireEvent.click(pencil(panel, "0:00"));
    await playTo(audio, 5);
    await waitFor(() => expect(lineOf(panel, 1).querySelector("[aria-current]")).toBeTruthy());
    expect(scrollTo).not.toHaveBeenCalled();
    fireEvent.click(within(panel).getByRole("button", { name: "Cancel" }));
    expect(scrollTo).toHaveBeenCalled();
  });

  it("keeps the line open over a change of track and saves it to its own", async () => {
    const { gateway, main, panel } = await openText();
    fireEvent.click(pencil(panel));
    type(field(panel, "English"), "Another line");
    fireEvent.ended(document.querySelector("audio")!);
    await waitFor(() => expect(main.querySelector(".audio-player-title small")?.textContent).toBe("second.mp3"));
    expect(field(panel, "English").value).toBe("Another line");
    fireEvent.click(within(panel).getByRole("button", { name: "Save" }));

    await waitFor(() => expect(gateway.correctAudioSubtitles).toHaveBeenCalledWith("media-audio", 0, [
      { language: "en", startMs: 4_000, was: "Second line", text: "Another line" },
    ]));
    await waitFor(() => expect(panel.textContent).toContain("Other track"));
  });

  it("offers no pencil where the app cannot keep corrections", async () => {
    const { correctAudioSubtitles: _, ...gateway } = libraryGateway();
    const { main } = renderMain(gateway as ReturnType<typeof libraryGateway>);
    fireEvent.click(await within(main).findByRole("tab", { name: "Text" }));
    expect(within(main).getByRole("button", { name: /Second line/ })).toBeTruthy();
    expect(within(main).queryByRole("button", { name: /^Edit line/ })).toBeNull();
  });
});

describe("where the lines come from", () => {
  it.each([
    ["the model that heard them", LINES, { madeWith: "whisper-large" }, {}, "Made on this PC with whisper-large"],
    ["the model of the setting", LINES, {}, { speechModel: "whisper-turbo" }, "Made on this PC with whisper-turbo"],
    ["this PC alone without a model", LINES, {}, {}, "Made on this PC"],
    ["Japanese alone without a translator", [LINES[0]!], {}, { japaneseOnly: true, translatorReady: false },
      "Made on this PCA translator adds English."],
    ["the Archive", [track("en", ["First line"], "pack")], {}, {}, "Downloaded from the Archive"],
    ["the work's files", [track("en", ["First line"], "file")], {}, {}, "From the work's folder"],
  ])("names %s", async (_what, tracks, more, view, text) => {
    const { panel } = await openText(libraryGateway({ tracks, more, view: madeView(view) }));
    await waitFor(() => expect(source(panel)).toBe(text));
  });
});

describe("new subtitles over corrected ones", () => {
  const edited = { correctedLines: 3 };

  it("asks once before Get, keeps by default, and Escape starts nothing", async () => {
    const { gateway, panel } = await openText(libraryGateway({ pack: "offer", more: edited }));
    fireEvent.click(await within(panel).findByRole("button", { name: "Get" }));
    const question = screen.getByRole("alertdialog", { name: "Keep your changes?" });
    expect(question.textContent).toContain("You edited 3 lines. The new subtitles can keep them or replace them.");
    await waitFor(() => expect(document.activeElement).toBe(within(question).getByRole("button", { name: "Keep my changes" })));
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(gateway.fetchAudioSubtitlePack).not.toHaveBeenCalled();

    fireEvent.click(within(panel).getByRole("button", { name: "Get" }));
    fireEvent.click(screen.getByRole("button", { name: "Keep my changes" }));
    await waitFor(() => expect(gateway.fetchAudioSubtitlePack).toHaveBeenCalledExactlyOnceWith("media-audio", 0, "keep"));
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("asks before Make again, in the words for one line, and replaces when told", async () => {
    const { gateway, main } = await openText(libraryGateway({ more: { correctedLines: 1 } }));
    fireEvent.click(within(main).getByRole("button", { name: "Subtitles (C)" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Make again" }));
    const question = screen.getByRole("alertdialog", { name: "Keep your changes?" });
    expect(question.textContent).toContain("You edited 1 line. The new subtitles can keep it or replace it.");
    expect(gateway.makeAudioSubtitles).not.toHaveBeenCalled();
    fireEvent.click(within(question).getByRole("button", { name: "Replace them" }));
    await waitFor(() => expect(gateway.makeAudioSubtitles).toHaveBeenCalledExactlyOnceWith("media-audio", 0, true, "replace"));
  });

  it("asks nothing without corrections", async () => {
    const { gateway, panel } = await openText(libraryGateway({ pack: "offer" }));
    fireEvent.click(await within(panel).findByRole("button", { name: "Get" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    await waitFor(() => expect(gateway.fetchAudioSubtitlePack).toHaveBeenCalledWith("media-audio", 0, null));
  });

  it("settles what is kept once and says how many could not be, until the note is closed", async () => {
    const { gateway, panel } = await openText(libraryGateway({ more: { ...edited, correctionsUnsettled: true } }));
    expect(await within(panel).findByText("2 changes couldn't be kept.")).toBeTruthy();
    expect(gateway.settleSubtitleCorrections).toHaveBeenCalledExactlyOnceWith("media-audio", 0);
    fireEvent.click(within(panel).getByRole("button", { name: "Close" }));
    expect(within(panel).queryByText("2 changes couldn't be kept.")).toBeNull();
  });
});

describe("corrections in the drawer's own window", () => {
  it("corrects a line there and shows it in both windows, asks there, and closes the note there", async () => {
    const link = relay();
    const gateway = libraryGateway({ pack: "offer" });
    const { main } = renderMain(gateway, link.host);
    await within(main).findByRole("tab", { name: "Text" });
    fireEvent.click(within(main).getByRole("button", { name: "Detach panel" }));
    await waitFor(() => expect(main.querySelector(".audio-player-queue")).toBeNull());
    const panel = renderPanel(link.client).container;
    fireEvent.click(await within(panel).findByRole("tab", { name: "Text" }));

    fireEvent.click(pencil(panel, "0:00"));
    type(field(panel, "English"), "The very first line");
    fireEvent.keyDown(field(panel, "English"), { key: "Enter" });
    await waitFor(() => expect(within(panel).queryByRole("textbox")).toBeNull());
    expect(lineOf(panel, 0).textContent).toContain("The very first line");
    expect(stageLine(main)).toEqual(["The very first line"]);
    expect(source(panel)).toBe("Made on this PC · 1 line edited by you");

    fireEvent.click(within(panel).getByRole("button", { name: "Get" }));
    gateway.state.more = { correctionsUnsettled: true };
    fireEvent.click(screen.getByRole("button", { name: "Keep my changes" }));
    await waitFor(() => expect(gateway.fetchAudioSubtitlePack).toHaveBeenCalledWith("media-audio", 0, "keep"));
    expect(await within(panel).findByText("2 changes couldn't be kept.")).toBeTruthy();
    fireEvent.click(within(panel).getByRole("button", { name: "Close" }));
    expect(within(panel).queryByText("2 changes couldn't be kept.")).toBeNull();
  });
});

describe("the work's word list", () => {
  const WORDS: SubtitleWord[] = [
    { japanese: "星見亭", english: "Hoshimi Inn" },
    { japanese: "鈴", english: "Suzu" },
  ];
  const list = (panel: HTMLElement) => within(panel).getByRole("region", { name: "Word list" });
  const rows = (panel: HTMLElement) =>
    [...list(panel).querySelectorAll("li")].map((row) => [...row.querySelectorAll("input")]);
  const shownWords = (panel: HTMLElement) => rows(panel).slice(0, -1).map((fields) => fields.map((input) => input.value));
  const newRow = (panel: HTMLElement) => rows(panel).at(-1) as [HTMLInputElement, HTMLInputElement];
  const openWords = async (gateway: ReturnType<typeof libraryGateway>, name = "Words · 2") => {
    const opened = await openText(gateway);
    fireEvent.click(await within(opened.panel).findByRole("button", { name }));
    return opened;
  };

  it("opens beside the source line with its count and gives the lines back with Back or Escape", async () => {
    const { panel } = await openWords(libraryGateway({ words: WORDS }));
    expect(panel.querySelector(".audio-text-lines")).toBeNull();
    expect(within(panel).getByText("Names and words your AI should always write this way.")).toBeTruthy();
    expect(shownWords(panel)).toEqual([["星見亭", "Hoshimi Inn"], ["鈴", "Suzu"]]);
    expect(document.activeElement).toBe(newRow(panel)[0]);

    fireEvent.click(within(panel).getByRole("button", { name: "Back" }));
    expect(lineOf(panel, 0).textContent).toContain("First line");
    const button = within(panel).getByRole("button", { name: "Words · 2" });
    expect(document.activeElement).toBe(button);
    fireEvent.click(button);
    fireEvent.keyDown(newRow(panel)[0], { key: "Escape" });
    expect(lineOf(panel, 0).textContent).toContain("First line");
  });

  it("adds with Enter once both sides are filled, trims, and writes a known word over", async () => {
    const { gateway, panel } = await openWords(libraryGateway({ words: [] }), "Words");
    const [japanese, english] = newRow(panel);
    expect(within(panel).getByRole("textbox", { name: "Japanese" })).toBe(japanese);
    expect(within(panel).getByRole("textbox", { name: "English" })).toBe(english);
    type(japanese, " 鈴 ");
    fireEvent.keyDown(japanese, { key: "Enter" });
    expect((within(panel).getByRole("button", { name: "Add word" }) as HTMLButtonElement).disabled).toBe(true);
    expect(gateway.saveSubtitleWords).not.toHaveBeenCalled();
    type(english, "Bell  Girl");
    fireEvent.keyDown(english, { key: "Enter" });
    await waitFor(() => expect(shownWords(panel)).toEqual([["鈴", "Bell Girl"]]));
    expect(newRow(panel).map((input) => input.value)).toEqual(["", ""]);
    expect(document.activeElement).toBe(newRow(panel)[0]);

    type(newRow(panel)[0], "鈴");
    type(newRow(panel)[1], "Suzu");
    fireEvent.click(within(panel).getByRole("button", { name: "Add word" }));
    await waitFor(() => expect(shownWords(panel)).toEqual([["鈴", "Suzu"]]));
    expect(gateway.saveSubtitleWords).toHaveBeenLastCalledWith("installation-1", [{ japanese: "鈴", english: "Suzu" }]);
    fireEvent.click(within(panel).getByRole("button", { name: "Back" }));
    expect(within(panel).getByRole("button", { name: "Words · 1" })).toBeTruthy();
  });

  it("corrects a row in place, takes back an emptied one, and removes", async () => {
    const { gateway, panel } = await openWords(libraryGateway({ words: WORDS }));
    const [japanese, english] = rows(panel)[1]!;
    fireEvent.focus(english!);
    type(english!, "Rin");
    fireEvent.blur(english!, { relatedTarget: japanese });
    expect(gateway.saveSubtitleWords).not.toHaveBeenCalled();
    fireEvent.blur(japanese!, { relatedTarget: null });
    await waitFor(() => expect(gateway.saveSubtitleWords).toHaveBeenCalledExactlyOnceWith("installation-1", [
      WORDS[0], { japanese: "鈴", english: "Rin" },
    ]));

    type(rows(panel)[0]![1]!, "");
    fireEvent.keyDown(rows(panel)[0]![1]!, { key: "Enter" });
    expect(shownWords(panel)[0]).toEqual(["星見亭", "Hoshimi Inn"]);
    type(rows(panel)[0]![1]!, "Inn");
    fireEvent.keyDown(rows(panel)[0]![1]!, { key: "Escape" });
    expect(shownWords(panel)[0]).toEqual(["星見亭", "Hoshimi Inn"]);

    fireEvent.click(within(panel).getByRole("button", { name: "Remove 星見亭" }));
    await waitFor(() => expect(shownWords(panel)).toEqual([["鈴", "Rin"]]));
    expect(document.activeElement).toBe(newRow(panel)[0]);
  });

  it("leaves Enter and Escape to an input method and keeps the player's keys silent", async () => {
    const { gateway, main, panel } = await openWords(libraryGateway({ words: WORDS }));
    const [japanese, english] = newRow(panel);
    type(japanese, "葵");
    type(english, "Aoi");
    fireEvent.keyDown(japanese, { key: "Enter", keyCode: 229 });
    fireEvent.keyDown(japanese, { key: "Escape", isComposing: true });
    expect(gateway.saveSubtitleWords).not.toHaveBeenCalled();
    expect(japanese.value).toBe("葵");
    const before = stageLine(main);
    for (const key of [" ", "c", "t", "m", "ArrowRight"]) {
      const event = createEvent.keyDown(japanese, { key, code: key === " " ? "Space" : `Key${key.toUpperCase()}` });
      fireEvent(japanese, event);
      expect(event.defaultPrevented, key).toBe(false);
    }
    expect(stageLine(main)).toEqual(before);
    expect(main.querySelector<HTMLElement>(".audio-player-workspace")!.dataset.panel).toBe("shown");
  });

  it("says when the words cannot be kept and shows those that are", async () => {
    const gateway = libraryGateway({ words: WORDS });
    const { panel } = await openWords(gateway);
    gateway.state.saves = false;
    fireEvent.click(within(panel).getByRole("button", { name: "Remove 鈴" }));
    expect(await within(panel).findByRole("alert")).toBeTruthy();
    await waitFor(() => expect(shownWords(panel)).toHaveLength(2));
  });

  it("stops at a full list", async () => {
    const many = Array.from({ length: 100 }, (_, at) => ({ japanese: `語${at}`, english: `word ${at}` }));
    const { panel } = await openWords(libraryGateway({ words: many }), "Words · 100");
    expect(within(panel).getByText("The list is full (100 words).")).toBeTruthy();
    type(newRow(panel)[0], "新");
    type(newRow(panel)[1], "new");
    expect((within(panel).getByRole("button", { name: "Add word" }) as HTMLButtonElement).disabled).toBe(true);
    type(newRow(panel)[0], "語5");
    expect((within(panel).getByRole("button", { name: "Add word" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("is not offered for subtitles from the Archive or from files", async () => {
    for (const origin of ["pack", "file"] as const) {
      const gateway = libraryGateway({ tracks: [track("en", ["First line"], origin)], words: WORDS });
      const { panel } = await openText(gateway);
      await waitFor(() => expect(gateway.readSubtitleWords).toHaveBeenCalled());
      expect(source(panel)).toBe(origin === "pack" ? "Downloaded from the Archive" : "From the work's folder");
      expect(within(panel).queryByRole("button", { name: /^Words/ })).toBeNull();
      cleanup();
    }
  });

  it("is reached from the offer before the first making", async () => {
    const gateway = libraryGateway({
      tracks: [],
      view: madeView({ state: null, tracks: 0, done: 0 }),
      words: [],
    });
    const { panel } = await openWords(gateway, "Words");
    expect(within(panel).queryByRole("button", { name: "Translate again" })).toBeNull();
    expect(within(panel).queryByRole("button", { name: "Make" })).toBeNull();
    type(newRow(panel)[0], "鈴");
    type(newRow(panel)[1], "Suzu");
    fireEvent.click(within(panel).getByRole("button", { name: "Back" }));
    fireEvent.click(await within(panel).findByRole("button", { name: "Make" }));
    await waitFor(() => expect(gateway.makeAudioSubtitles).toHaveBeenCalled());
    expect(gateway.saveSubtitleWords!.mock.invocationCallOrder[0]).toBeLessThan(
      gateway.makeAudioSubtitles.mock.invocationCallOrder[0]!,
    );
  });

  it("translates again after the words are kept and asks nothing about corrected lines", async () => {
    const gateway = libraryGateway({ words: WORDS, more: { correctedLines: 1 } });
    let keep: (() => void) | undefined;
    gateway.saveSubtitleWords!.mockImplementationOnce((_id, next) => new Promise((resolve) => {
      keep = () => resolve(next);
    }));
    const { panel } = await openWords(gateway);
    expect(within(panel).getByText("Your edited lines stay.")).toBeTruthy();
    fireEvent.click(within(panel).getByRole("button", { name: "Remove 鈴" }));
    fireEvent.click(within(panel).getByRole("button", { name: "Translate again" }));
    await waitFor(() => expect(gateway.saveSubtitleWords).toHaveBeenCalled());
    expect(gateway.translateMadeSubtitlesAgain).not.toHaveBeenCalled();
    gateway.readMadeSubtitles.mockResolvedValue(madeView({
      state: "making", step: "translating", translatingAgain: true, track: 1, done: 0,
    }));
    keep!();
    await waitFor(() => expect(gateway.translateMadeSubtitlesAgain).toHaveBeenCalledExactlyOnceWith("installation-1"));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(await within(panel).findByText("Translating again… track 1 of 2")).toBeTruthy();
    expect(within(panel).queryByRole("button", { name: "Translate again" })).toBeNull();
    fireEvent.click(within(panel).getByRole("button", { name: "Back" }));
    expect(within(panel).getByText("Translating again… track 1 of 2")).toBeTruthy();
    expect(lineOf(panel, 0).textContent).toContain("First line");
  });

  it("turns Translate again off without a translator", async () => {
    const view = madeView({ translatorReady: false, japaneseOnly: true });
    const { panel } = await openWords(libraryGateway({ tracks: [LINES[0]!], view, words: WORDS }));
    expect((within(panel).getByRole("button", { name: "Translate again" }) as HTMLButtonElement).disabled).toBe(true);
    expect(within(panel).getByText("Set up a translator first")).toBeTruthy();
  });

  it("works from the drawer's own window", async () => {
    const link = relay();
    const gateway = libraryGateway({ words: WORDS });
    const { main } = renderMain(gateway, link.host);
    await within(main).findByRole("tab", { name: "Text" });
    fireEvent.click(within(main).getByRole("button", { name: "Detach panel" }));
    await waitFor(() => expect(main.querySelector(".audio-player-queue")).toBeNull());
    const panel = renderPanel(link.client).container;
    fireEvent.click(await within(panel).findByRole("tab", { name: "Text" }));
    fireEvent.click(await within(panel).findByRole("button", { name: "Words · 2" }));
    type(newRow(panel)[0], "葵");
    type(newRow(panel)[1], "Aoi");
    fireEvent.keyDown(newRow(panel)[1], { key: "Enter" });
    await waitFor(() => expect(shownWords(panel)).toHaveLength(3));
    expect(gateway.state.words).toHaveLength(3);
    fireEvent.click(within(panel).getByRole("button", { name: "Translate again" }));
    await waitFor(() => expect(gateway.translateMadeSubtitlesAgain).toHaveBeenCalledOnce());
  });
});

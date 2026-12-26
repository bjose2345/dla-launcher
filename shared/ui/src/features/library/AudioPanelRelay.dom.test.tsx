// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { FakeAudioContext } from "../../test/fakeAudioContext";
import { fakeMediaSessions, playTo } from "../../test/fakeMediaSessions";
import type { AudioPanelClient, AudioPanelCommand, AudioPanelHost, AudioPanelPatch } from "./audioPanel";
import { AudioPanelWindow } from "./AudioPanelWindow";
import { AudioPlayer } from "./AudioPlayerPage";
import { AudioPlayerStateProvider } from "./AudioPlayerState";
import { MediaPlaybackProvider } from "./MediaPlaybackProvider";
import type { AudioSubtitles, Installation, LibraryGateway, MediaSession, SubtitleCue } from "./types";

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

function cue(startMs: number, endMs: number, text: string): SubtitleCue {
  return { startMs, endMs, text };
}

const SUBTITLES: Record<number, AudioSubtitles> = {
  0: {
    tracks: [
      { id: "file-0", origin: "file", language: "en", label: "en", cues: [cue(0, 4_000, "First line"), cue(4_000, 8_000, "Second line")] },
    ],
  },
};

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

function libraryGateway() {
  const opened = session();
  return {
    openMediaSession: vi.fn().mockResolvedValue(opened),
    openPersonalizedVoiceQueue: vi.fn(),
    closeMediaSession: vi.fn().mockResolvedValue(undefined),
    updateMediaProgress: vi.fn().mockResolvedValue(opened),
    updateMediaQueueSettings: vi.fn(),
    mediaAssetUrl: vi.fn((sessionId: string, ordinal: number) => `dla-media://localhost/${sessionId}/${ordinal}`),
    readAudioWaveform: vi.fn().mockResolvedValue({ peaks: [0.2, 0.6], durationMs: 60_000 }),
    listInstallationImages: vi.fn().mockResolvedValue([]),
    installationImageUrl: vi.fn((id: string, path: string) => `dla-media://localhost/installation/${id}/${path}?thumbnail`),
    readAudioSubtitles: vi.fn((_sessionId: string, ordinal: number) =>
      Promise.resolve(SUBTITLES[ordinal] ?? { tracks: [] })),
  };
}

/** Both sides of the drawer's window, joined as the app's events join them. */
function relay() {
  let commands: ((command: unknown) => void) | null = null;
  let closed: (() => void) | null = null;
  let state: ((patch: unknown) => void) | null = null;
  const sent: AudioPanelPatch[] = [];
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
      sent.push(patch);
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
    sent,
    isOpen: () => open,
    /** The listener closes the window itself. */
    closeWindow: () => act(() => {
      open = false;
      closed?.();
    }),
  };
}

function Providers({ children }: { children: ReactNode }) {
  return <PresentationProvider><KeyBindingsProvider>{children}</KeyBindingsProvider></PresentationProvider>;
}

function renderMain(host: AudioPanelHost, gateway = libraryGateway()) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const tree = (page: boolean) => (
    <QueryClientProvider client={queryClient}>
      <Providers>
        <MediaPlaybackProvider gateway={gateway}>
          <AudioPlayerStateProvider gateway={gateway as unknown as LibraryGateway} panel={host}>
            {page ? (
              <AudioPlayer
                gateway={gateway as unknown as LibraryGateway}
                installation={installation()}
                session={session()}
                work={null}
                onBack={vi.fn()}
              />
            ) : <p>Library</p>}
          </AudioPlayerStateProvider>
        </MediaPlaybackProvider>
      </Providers>
    </QueryClientProvider>
  );
  const view = render(tree(true));
  return { gateway, view, showPage: (page: boolean) => view.rerender(tree(page)) };
}

function renderPanel(client: AudioPanelClient) {
  const holder = document.createElement("div");
  document.body.append(holder);
  return render(<Providers><AudioPanelWindow client={client} /></Providers>, { container: holder });
}

function workspace(container: HTMLElement) {
  return container.querySelector<HTMLElement>(".audio-player-workspace")!;
}

async function detach(main: HTMLElement) {
  await within(main).findByRole("tab", { name: "Text" });
  fireEvent.click(within(main).getByRole("button", { name: "Detach panel" }));
  await waitFor(() => expect(workspace(main).dataset.panel).toBe("hidden"));
}

describe("audio player state above the page", () => {
  it("keeps the drawer's tab and the line while the listener browses with the drawer docked", async () => {
    const link = relay();
    const { gateway, view, showPage } = renderMain(link.host);
    const main = view.container;
    fireEvent.click(await within(main).findByRole("tab", { name: "Text" }));
    fireEvent.click(await within(main).findByRole("button", { name: /Second line/ }));
    await waitFor(() => expect(gateway.updateMediaProgress)
      .toHaveBeenCalledWith(expect.objectContaining({ positionMs: 4_000 })));

    showPage(false);
    const reads = gateway.readAudioSubtitles.mock.calls.length;
    showPage(true);

    expect(within(main).getByRole("tab", { name: "Text" }).getAttribute("aria-selected")).toBe("true");
    expect([...main.querySelectorAll(".audio-subtitle-text")].map((line) => line.textContent)).toEqual(["Second line"]);
    expect(within(main).getByRole("button", { name: /Second line/ }).getAttribute("aria-current")).toBe("true");
    expect(gateway.readAudioSubtitles.mock.calls.length).toBe(reads);
    expect(link.host.sendAudioPanelState).not.toHaveBeenCalled();
  });
});

describe("audio drawer in a window of its own", () => {
  it("moves the whole drawer out and back, and both windows show the same tab, line and track", async () => {
    const link = relay();
    const { gateway, view } = renderMain(link.host);
    const main = view.container;
    expect(link.host.closeAudioPanel).toHaveBeenCalledTimes(1);

    await detach(main);

    expect(link.host.openAudioPanel).toHaveBeenCalledWith(TITLE);
    expect(main.querySelector(".audio-player-queue")).toBeNull();
    expect(within(main).getByRole("button", { name: "Dock panel" }).getAttribute("aria-expanded")).toBe("false");

    const panel = renderPanel(link.client).container;
    await within(panel).findByText(TITLE);
    expect(link.client.sendAudioPanelCommand).toHaveBeenCalledWith({ kind: "ready" });
    expect(within(panel).getAllByRole("tab").map((tab) => tab.textContent)).toEqual(["Tracks (2)", "Text", "Sound room"]);

    fireEvent.click(within(panel).getByRole("tab", { name: "Text" }));
    const text = within(panel).getByRole("tabpanel", { name: "Text" });
    expect(within(text).getByRole("button", { name: /First line/ }).getAttribute("aria-current")).toBe("true");

    fireEvent.click(within(text).getByRole("button", { name: /Second line/ }));

    await waitFor(() => expect(within(text).getByRole("button", { name: /Second line/ }).getAttribute("aria-current"))
      .toBe("true"));
    expect([...main.querySelectorAll(".audio-subtitle-text")].map((line) => line.textContent)).toEqual(["Second line"]);
    await waitFor(() => expect(gateway.updateMediaProgress)
      .toHaveBeenCalledWith(expect.objectContaining({ itemOrdinal: 0, positionMs: 4_000 })));

    fireEvent.click(within(panel).getByRole("tab", { name: /Tracks/ }));
    fireEvent.click(within(panel).getByRole("button", { name: /second/ }));

    await waitFor(() => expect(main.querySelector(".audio-player-title small")?.textContent).toBe("second.mp3"));
    expect(panel.querySelector(".audio-panel-window-title small")?.textContent).toBe("second.mp3");
    await waitFor(() => expect(within(panel).getByRole("button", { name: /second/ }).getAttribute("aria-current"))
      .toBe("true"));

    fireEvent.click(within(panel).getByRole("button", { name: "Dock panel" }));

    await waitFor(() => expect(workspace(main).dataset.panel).toBe("shown"));
    expect(link.isOpen()).toBe(false);
    expect(within(main).getByRole("tab", { name: /Tracks/ }).getAttribute("aria-selected")).toBe("true");
    expect(within(main).getByRole("button", { name: "Hide panel" })).toBeTruthy();
  });

  it("plays a track picked in its own window after the last one ended, in an open session", async () => {
    const link = relay();
    const sessions = fakeMediaSessions(session());
    const { view } = renderMain(link.host, { ...libraryGateway(), ...sessions.gateway });
    const main = view.container;
    await detach(main);
    const panel = renderPanel(link.client).container;
    fireEvent.click(await within(panel).findByRole("button", { name: /second/ }));
    await waitFor(() => expect(main.querySelector(".audio-player-title small")?.textContent).toBe("second.mp3"));
    fireEvent.ended(document.querySelector("audio")!);
    await waitFor(() => expect(sessions.latest().status).toBe("completed"));

    fireEvent.click(within(panel).getByRole("button", { name: /first/ }));
    await waitFor(() => expect(main.querySelector(".audio-player-title small")?.textContent).toBe("first.mp3"));
    await playTo(document.querySelector("audio")!, 3);

    await waitFor(() => expect(sessions.latest()).toMatchObject({
      id: "session-2",
      status: "active",
      progress: { itemOrdinal: 0, positionMs: 3_000 },
    }));
    expect(sessions.refused).toEqual([]);
  });

  it("keeps the tab the listener chose when the drawer moves, and pins the window through the main window", async () => {
    vi.stubGlobal("AudioContext", FakeAudioContext);
    const link = relay();
    const { view } = renderMain(link.host);
    const main = view.container;
    fireEvent.click(await within(main).findByRole("tab", { name: "Text" }));

    await detach(main);
    const panel = renderPanel(link.client).container;

    await waitFor(() => expect(within(panel).getByRole("tab", { name: "Text" }).getAttribute("aria-selected"))
      .toBe("true"));
    const pin = within(panel).getByRole("button", { name: "Always on top" });
    expect(pin.getAttribute("aria-pressed")).toBe("false");

    fireEvent.click(pin);

    expect(link.host.setAudioPanelOnTop).toHaveBeenCalledWith(true);
    await waitFor(() => expect(pin.getAttribute("aria-pressed")).toBe("true"));

    fireEvent.click(within(panel).getByRole("tab", { name: "Sound room" }));
    fireEvent.click(within(panel).getByRole("button", { name: "Equalizer: Off" }));
    fireEvent.click(within(document.body).getByRole("radio", { name: "Full bass" }));
    await waitFor(() => expect(JSON.parse(window.localStorage.getItem("dla.library.audio-sound-room") ?? "{}").equalizer)
      .toEqual({ on: true, choice: "fullBass", custom: null }));
    fireEvent.click(within(main).getByRole("button", { name: "Dock panel" }));

    await waitFor(() => expect(within(main).getByRole("tab", { name: "Sound room" }).getAttribute("aria-selected"))
      .toBe("true"));
  });

  it("plays by the keys pressed in the window: volume, speed, repeat and a tenth of the track", async () => {
    const link = relay();
    const { view } = renderMain(link.host);
    await detach(view.container);
    renderPanel(link.client);
    const audio = view.container.querySelector("audio")!;
    await playTo(audio, 30);
    link.host.sendAudioPanelState.mockClear();

    const command = (sent: AudioPanelCommand) => act(async () => link.client.sendAudioPanelCommand(sent));
    await command({ kind: "playerKey", action: "SkipForward" });
    expect(audio.currentTime).toBe(45);
    await command({ kind: "seekTenth", tenth: 2 });
    expect(audio.currentTime).toBe(12);
    await command({ kind: "playerKey", action: "VolumeDown" });
    await command({ kind: "playerKey", action: "VolumeDown" });
    expect(audio.volume).toBeCloseTo(0.9);
    await command({ kind: "playerKey", action: "Faster" });
    expect(audio.playbackRate).toBe(1.25);
  });

  it("docks when the listener closes the window, and T brings the drawer back while it is out", async () => {
    const link = relay();
    const { view } = renderMain(link.host);
    const main = view.container;
    await detach(main);

    link.closeWindow();

    await waitFor(() => expect(workspace(main).dataset.panel).toBe("shown"));
    expect(main.querySelector(".audio-player-queue")).toBeTruthy();

    await detach(main);
    fireEvent.keyDown(document.body, { key: "t" });

    await waitFor(() => expect(workspace(main).dataset.panel).toBe("shown"));
    expect(link.isOpen()).toBe(false);
    expect(window.localStorage.getItem("dla.library.audio-panel")).toBeNull();
  });

  it("keeps the window while the listener browses, and closes it when the listening ends", async () => {
    const link = relay();
    const { view, showPage } = renderMain(link.host);
    await detach(view.container);
    const panel = renderPanel(link.client).container;
    await within(panel).findByText(TITLE);

    showPage(false);
    link.host.sendAudioPanelState.mockClear();
    link.client.sendAudioPanelCommand({ kind: "select", ordinal: 1 });

    await waitFor(() => expect(link.host.sendAudioPanelState)
      .toHaveBeenCalledWith(expect.objectContaining({ track: expect.objectContaining({ ordinal: 1 }) })));
    expect(link.isOpen()).toBe(true);

    showPage(true);
    expect(workspace(view.container).dataset.panel).toBe("hidden");
    fireEvent.click(within(view.container).getByRole("button", { name: "Back to Library" }));

    await waitFor(() => expect(link.isOpen()).toBe(false));
  });

  it("steps from its own window past the ends of the list with Repeat all", async () => {
    const link = relay();
    const gateway = libraryGateway();
    gateway.openMediaSession.mockResolvedValue({ ...session(), repeatMode: "all" });
    const { view } = renderMain(link.host, gateway);
    await detach(view.container);
    await within(renderPanel(link.client).container).findByText(TITLE);
    const shows = (ordinal: number) => waitFor(() => expect(link.host.sendAudioPanelState)
      .toHaveBeenCalledWith(expect.objectContaining({ track: expect.objectContaining({ ordinal }) })));

    link.host.sendAudioPanelState.mockClear();
    link.client.sendAudioPanelCommand({ kind: "step", direction: -1 });
    await shows(1);
    link.host.sendAudioPanelState.mockClear();
    link.client.sendAudioPanelCommand({ kind: "step", direction: 1 });
    await shows(0);
  });

  it("asks for one window however often Detach is pressed, and sends nothing while docked", async () => {
    const link = relay();
    const { view } = renderMain(link.host);
    const main = view.container;
    await within(main).findByRole("tab", { name: "Text" });
    const button = within(main).getByRole("button", { name: "Detach panel" });

    fireEvent.click(button);
    fireEvent.click(button);

    await waitFor(() => expect(workspace(main).dataset.panel).toBe("hidden"));
    expect(link.host.openAudioPanel).toHaveBeenCalledTimes(2);

    fireEvent.click(within(main).getByRole("button", { name: "Dock panel" }));
    await waitFor(() => expect(workspace(main).dataset.panel).toBe("shown"));
    link.host.sendAudioPanelState.mockClear();

    link.client.sendAudioPanelCommand({ kind: "select", ordinal: 1 });
    link.client.sendAudioPanelCommand({ kind: "ready" });

    expect(link.host.sendAudioPanelState).not.toHaveBeenCalled();
    expect(within(main).getByRole("button", { name: /first/ }).getAttribute("aria-current")).toBe("true");
  });
});


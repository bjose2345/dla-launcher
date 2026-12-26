// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { fakeMediaSessions, playTo, playToTheEnd } from "../../test/fakeMediaSessions";
import {
  MediaPlaybackProvider,
  useMediaPlayback,
  type MediaPlaybackGateway,
  type VideoPlaybackRegistration,
} from "./MediaPlaybackProvider";
import type { MediaSession } from "./types";

beforeEach(() => {
  vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => undefined);
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({
    ok: true,
    status: 200,
    blob: vi.fn().mockResolvedValue(new Blob(["media"])),
  }));
  vi.stubGlobal("URL", { ...URL, createObjectURL: vi.fn(() => "blob:media"), revokeObjectURL: vi.fn() });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  window.localStorage.clear();
});

describe("the place of audio left while it plays", () => {
  const ways: Record<string, () => unknown> = {
    "another work": () => playback!.openWork("second"),
    "the personalized voice queue": () => playback!.openVoiceQueue(),
    "the close button": () => playback!.close(),
    "a video": () => playback!.publishVideoPlayback({
      session: { ...session("video"), action: "play_video" },
      setPlaybackRate: vi.fn(),
    } as unknown as VideoPlaybackRegistration),
  };

  for (const [way, leave] of Object.entries(ways)) {
    it(`is the moment it was left for ${way}`, async () => {
      const { works, audio } = await openFirst();
      await playTo(audio(), 7);
      audio().currentTime = 7.9;

      await act(async () => void await leave());

      await waitFor(() => expect(works.first.latest().progress).toMatchObject({ itemOrdinal: 0, positionMs: 7_900, completed: false }));
    });
  }

  it("is where the work goes on when the listener comes back to it", async () => {
    const { audio } = await openFirst();
    await playTo(audio(), 7);
    audio().currentTime = 7.9;

    await open("second");
    await playTo(audio(), 3);
    audio().currentTime = 3.6;
    await open("first");
    expect(playback!.session).toMatchObject({ installationId: "first", progress: { positionMs: 7_900 } });

    await open("second");
    expect(playback!.session).toMatchObject({ installationId: "second", progress: { positionMs: 3_600 } });
  });

  it("counts what played while the other work was opening", async () => {
    const { works, audio } = await openFirst();
    await playTo(audio(), 7);
    let answer = () => {};
    const opening = works.second.gateway.openMediaSession.getMockImplementation()!;
    works.second.gateway.openMediaSession.mockImplementationOnce(async () => {
      await new Promise<void>((resolve) => { answer = resolve; });
      return opening();
    });

    await act(async () => void playback!.openWork("second"));
    audio().currentTime = 7.8;
    await act(async () => answer());

    await waitFor(() => expect(works.first.latest().progress.positionMs).toBe(7_800));
  });

  it("goes on at the same moment when the voice queue that plays is opened again", async () => {
    const { audio } = await openFirst();
    await act(async () => void await playback!.openVoiceQueue());
    await waitFor(() => expect(audio().getAttribute("src")).toBeTruthy());
    await playTo(audio(), 4);
    audio().currentTime = 4.9;

    await act(async () => void await playback!.openVoiceQueue());

    expect(playback!.session?.progress.positionMs).toBe(4_900);
  });

  it("does not start a track over that was left as it ended", async () => {
    const { works, audio } = await openFirst();
    await playTo(audio(), 59);
    audio().currentTime = 59.95;

    await open("second");

    expect(works.first.latest().progress).toMatchObject({ positionMs: 59_000, completed: false });
  });

  it("writes nothing more for a paused work", async () => {
    const { works, audio } = await openFirst();
    await playTo(audio(), 7);
    await act(async () => playback!.toggle());
    const { calls } = works.first.gateway.updateMediaProgress.mock;
    const written = calls.length;

    await open("second");

    expect(calls).toHaveLength(written);
  });

  it("stays finished when another work is opened after the end", async () => {
    const { works, audio } = await openFirst();
    await playToTheEnd(audio());
    await waitFor(() => expect(works.first.latest().status).toBe("completed"));

    await open("second");

    expect(works.first.latest()).toMatchObject({ status: "completed", progress: { completed: true } });
  });

  it("opens the other work although the last write is never answered", async () => {
    const { works, audio } = await openFirst();
    await playTo(audio(), 7);
    works.first.gateway.updateMediaProgress.mockReturnValue(new Promise(() => {}));
    vi.useFakeTimers();
    try {
      await act(async () => void playback!.openWork("second"));
      await act(() => vi.advanceTimersByTimeAsync(2_500));
    } finally {
      vi.useRealTimers();
    }

    expect(playback!.session?.installationId).toBe("second");
  });
});

let playback: ReturnType<typeof useMediaPlayback> | null = null;

function ReadPlayback() {
  playback = useMediaPlayback();
  return null;
}

async function open(installationId: string) {
  await act(async () => void await playback!.openWork(installationId));
}

async function openFirst() {
  const works = {
    first: fakeMediaSessions(session("first")),
    second: fakeMediaSessions(session("second")),
    voice: fakeMediaSessions({ ...session("voice"), kind: "personalized_voice" }),
  };
  const of = (name: string) => works[name as keyof typeof works].gateway;
  const gateway: MediaPlaybackGateway = {
    openMediaSession: (installationId) => of(installationId).openMediaSession(),
    openPersonalizedVoiceQueue: () => works.voice.gateway.openPersonalizedVoiceQueue(),
    closeMediaSession: (sessionId) => of(sessionId).closeMediaSession(sessionId),
    updateMediaProgress: (request) => of(request.sessionId).updateMediaProgress(request),
    updateMediaQueueSettings: (request) => of(request.sessionId).updateMediaQueueSettings(request),
    mediaAssetUrl: (sessionId, ordinal) => `dla-media://localhost/${sessionId}/${ordinal}`,
  };
  const view = render(
    <QueryClientProvider client={new QueryClient()}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway}><ReadPlayback /></MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
  const audio = () => view.container.querySelector("audio")!;
  await open("first");
  await waitFor(() => expect(audio().getAttribute("src")).toBeTruthy());
  await playTo(audio(), 1);
  return { works, audio };
}

/** A session is named after the work it plays. */
function session(name: string): MediaSession {
  return {
    id: name,
    kind: "work",
    installationId: name,
    action: "play_audio",
    status: "active",
    repeatMode: "off",
    shuffle: false,
    items: [{
      ordinal: 0,
      installationId: name,
      workCode: null,
      relativePath: "made-up.mp3",
      mediaType: "audio",
      sizeBytes: 1024,
      discNumber: null,
      trackNumber: 1,
      bonus: false,
    }],
    progress: { itemOrdinal: 0, positionMs: 0, durationMs: null, completed: false, updatedAt: "2026-12-22T00:00:00Z" },
    openedAt: "2026-12-22T00:00:00Z",
    updatedAt: "2026-12-22T00:00:00Z",
    endedAt: null,
    error: null,
  };
}

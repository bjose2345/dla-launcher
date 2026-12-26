// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { playTo } from "../../test/fakeMediaSessions";
import { AudioPlayer } from "./AudioPlayerPage";
import { AudioPlayerStateProvider } from "./AudioPlayerState";
import { readAudioPictures } from "./audioPictures";
import { AudioStagePicture } from "./AudioStagePicture";
import { MediaPlaybackProvider } from "./MediaPlaybackProvider";
import type {
  AudioSubtitlePack,
  AudioSubtitlePackFetch,
  AudioSubtitles,
  Installation,
  InstallationImage,
  LibraryGateway,
  MadeSubtitlesView,
  MediaSession,
  SubtitleCue,
} from "./types";
import { useAudioPictures } from "./useAudioPictures";

const PANEL_KEY = "dla.library.audio-panel";
const PICTURES = ["cg/a.png", "cg/b.png", "cg/c.png"];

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
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  window.localStorage.clear();
});

function images(paths: string[]): InstallationImage[] {
  return paths.map((relativePath) => ({ relativePath, sizeBytes: 2048 }));
}

function installation(id = "installation-1"): Installation {
  return {
    id,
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
      customTitle: "Test voice work",
      preferredAction: null,
      contentItems: [],
      reviewedAt: "2026-12-20T00:00:00Z",
    },
    discoveredAt: "2026-12-20T00:00:00Z",
    updatedAt: "2026-12-20T00:00:00Z",
  };
}

function session(installationId: string): MediaSession {
  return {
    id: "media-audio",
    kind: "work",
    installationId,
    action: "play_audio",
    status: "active",
    repeatMode: "off",
    shuffle: false,
    items: [{
      ordinal: 0,
      installationId,
      workCode: null,
      relativePath: "mp3/first.mp3",
      mediaType: "audio",
      sizeBytes: 1024,
      discNumber: null,
      trackNumber: 1,
      bonus: false,
    }],
    progress: {
      itemOrdinal: 0,
      positionMs: 0,
      durationMs: null,
      completed: false,
      updatedAt: "2026-12-20T00:00:00Z",
    },
    openedAt: "2026-12-20T00:00:00Z",
    updatedAt: "2026-12-20T00:00:00Z",
    endedAt: null,
    error: null,
  };
}

function libraryGateway(pictures: string[], installationId = "installation-1") {
  const opened = session(installationId);
  return {
    openMediaSession: vi.fn().mockResolvedValue(opened),
    openPersonalizedVoiceQueue: vi.fn(),
    closeMediaSession: vi.fn().mockResolvedValue(undefined),
    updateMediaProgress: vi.fn().mockResolvedValue(opened),
    updateMediaQueueSettings: vi.fn(),
    mediaAssetUrl: vi.fn((sessionId: string, ordinal: number) => `dla-media://localhost/${sessionId}/${ordinal}`),
    readAudioWaveform: vi.fn().mockResolvedValue({ peaks: [0.2, 0.6], durationMs: 60_000 }),
    listInstallationImages: vi.fn().mockResolvedValue(images(pictures)),
    installationImageUrl: vi.fn((id: string, path: string) => `dla-media://localhost/installation/${id}/${path}?thumbnail`),
    installationPictureUrl: vi.fn((id: string, path: string) => `dla-media://localhost/installation/${id}/${path}`),
  };
}

function Providers({ children }: { children: ReactNode }) {
  return <PresentationProvider><KeyBindingsProvider>{children}</KeyBindingsProvider></PresentationProvider>;
}

function renderPage(pictures: string[] = PICTURES, installationId = "installation-1") {
  const gateway = libraryGateway(pictures, installationId);
  return { gateway, view: mount(gateway, installationId, session(installationId)) };
}

function mount(gateway: ReturnType<typeof libraryGateway>, installationId: string, opened: MediaSession) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <Providers>
        <MediaPlaybackProvider gateway={gateway}>
          <AudioPlayerStateProvider gateway={gateway as unknown as LibraryGateway}>
            <AudioPlayer
              gateway={gateway as unknown as LibraryGateway}
              installation={installation(installationId)}
              session={opened}
              work={null}
              onBack={vi.fn()}
            />
          </AudioPlayerStateProvider>
        </MediaPlaybackProvider>
      </Providers>
    </QueryClientProvider>,
  );
}

function workspace(container: HTMLElement) {
  return container.querySelector<HTMLElement>(".audio-player-workspace")!;
}

function stagePicture(container: HTMLElement) {
  return container.querySelector<HTMLImageElement>(".audio-player-picture.is-framed .is-current img:not(.is-full)");
}

function key(name: string) {
  fireEvent.keyDown(document.body, { key: name });
}

describe("audio player drawer", () => {
  it("hides and shows the panel with its button and its key, and keeps that for every work", async () => {
    const { view } = renderPage();
    const drawer = view.container.querySelector<HTMLElement>(".audio-player-queue")!;
    const toggle = screen.getByRole("button", { name: "Hide panel" });

    expect(workspace(view.container).dataset.panel).toBe("shown");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(toggle.getAttribute("aria-controls")).toBe(drawer.id);
    expect(toggle.getAttribute("aria-keyshortcuts")).toBe("T");
    expect(drawer.hasAttribute("inert")).toBe(false);

    fireEvent.click(toggle);

    expect(workspace(view.container).dataset.panel).toBe("hidden");
    expect(toggle.getAttribute("aria-label")).toBe("Show panel");
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(drawer.hasAttribute("inert")).toBe(true);
    expect(window.localStorage.getItem(PANEL_KEY)).toBe("hidden");

    key("t");

    expect(workspace(view.container).dataset.panel).toBe("shown");
    expect(drawer.hasAttribute("inert")).toBe(false);
    expect(window.localStorage.getItem(PANEL_KEY)).toBe("shown");

    key("t");
    cleanup();
    const other = renderPage(PICTURES, "installation-2");
    expect(workspace(other.view.container).dataset.panel).toBe("hidden");
    expect(screen.getByRole("button", { name: "Show panel" })).toBeTruthy();
    await screen.findByRole("button", { name: "Next picture" });
  });

  it("leaves the key alone while a control has the focus", () => {
    const { view } = renderPage();
    const tracks = screen.getByRole("tab", { name: "Tracks (1)" });

    fireEvent.keyDown(tracks, { key: "t" });

    expect(workspace(view.container).dataset.panel).toBe("shown");
  });
});

describe("audio player pictures", () => {
  it("adds a Pictures tab with the count only for a work with pictures of its own", async () => {
    renderPage();
    const tab = await screen.findByRole("tab", { name: "Pictures (3)" });
    const tabs = screen.getAllByRole("tab").map((element) => element.textContent);
    expect(tabs).toEqual(["Tracks (1)", "Sound room", "Pictures (3)"]);

    fireEvent.click(tab);

    const panel = screen.getByRole("tabpanel", { name: "Pictures (3)" });
    expect(within(panel).getByRole("button", { name: "Cover" }).getAttribute("aria-pressed")).toBe("true");
    expect(within(panel).getAllByRole("button", { name: /^Show / })).toHaveLength(3);
    expect(within(panel).getByRole("switch", { name: /Change every 30 s/ }).getAttribute("aria-checked")).toBe("false");
    expect(within(panel).getByRole("switch", { name: /Move slowly/ }).getAttribute("aria-checked")).toBe("false");
  });

  it("moves the picture behind the player with Move slowly, kept for that work only", async () => {
    const { view } = renderPage();
    fireEvent.click(await screen.findByRole("tab", { name: "Pictures (3)" }));
    const fits = () => [...view.container.querySelectorAll<HTMLElement>(".audio-player-picture .is-current")]
      .map((layer) => layer.dataset.fit);
    expect(fits()).toEqual(["fill", "fill"]);

    fireEvent.click(screen.getByRole("switch", { name: /Move slowly/ }));

    expect(screen.getByRole("switch", { name: /Move slowly/ }).getAttribute("aria-checked")).toBe("true");
    expect(readAudioPictures("installation-1")).toEqual({ picture: null, slideshow: false, drift: true });
    expect(readAudioPictures("installation-2").drift).toBe(false);
    expect(fits()).toEqual(["zoom", "zoom"]);

    fireEvent.click(screen.getByRole("switch", { name: /Move slowly/ }));
    expect(fits()).toEqual(["fill", "fill"]);
  });

  it("has no Pictures tab and no picture arrows for a work without pictures", async () => {
    const { gateway, view } = renderPage([]);
    await waitFor(() => expect(gateway.listInstallationImages).toHaveBeenCalledWith("installation-1"));

    fireEvent.click(screen.getByRole("button", { name: "Hide panel" }));

    expect(screen.getAllByRole("tab")).toHaveLength(2);
    expect(screen.queryByRole("button", { name: "Next picture" })).toBeNull();
    key("PageDown");
    expect(stagePicture(view.container)).toBeNull();
  });

  it("puts a picked picture behind the player from its thumbnail and keeps it for that work only", async () => {
    const { view } = renderPage();
    fireEvent.click(await screen.findByRole("tab", { name: "Pictures (3)" }));
    const panel = screen.getByRole("tabpanel");

    fireEvent.click(within(panel).getByRole("button", { name: "Show b.png" }));

    expect(within(panel).getByRole("button", { name: "Show b.png" }).getAttribute("aria-pressed")).toBe("true");
    expect(within(panel).getByRole("button", { name: "Cover" }).getAttribute("aria-pressed")).toBe("false");
    expect(stagePicture(view.container)?.getAttribute("src"))
      .toBe("dla-media://localhost/installation/installation-1/cg/b.png?thumbnail");
    expect(view.container.querySelector(".audio-player-picture.is-framed .is-current img.is-full")?.getAttribute("src"))
      .toBe("dla-media://localhost/installation/installation-1/cg/b.png");
    expect(within(panel).getByRole("button", { name: "Show b.png" }).querySelector("img")?.getAttribute("src"))
      .toBe("dla-media://localhost/installation/installation-1/cg/b.png?thumbnail");
    expect(readAudioPictures("installation-1")).toEqual({ picture: "cg/b.png", slideshow: false, drift: false });
    expect(readAudioPictures("installation-2")).toEqual({ picture: null, slideshow: false, drift: false });

    fireEvent.click(within(panel).getByRole("button", { name: "Cover" }));

    expect(readAudioPictures("installation-1").picture).toBeNull();
  });

  it("shows the kept picture again when the page opens", async () => {
    window.localStorage.setItem(
      "dla-launcher:audio-picture:v1:installation-1",
      JSON.stringify({ picture: "cg/c.png", slideshow: false }),
    );
    const { view } = renderPage();

    expect(stagePicture(view.container)?.getAttribute("src"))
      .toBe("dla-media://localhost/installation/installation-1/cg/c.png?thumbnail");
    fireEvent.click(await screen.findByRole("tab", { name: "Pictures (3)" }));
    expect(screen.getByRole("button", { name: "Show c.png" }).getAttribute("aria-pressed")).toBe("true");
  });

  it("goes back to the cover when the kept picture is gone from the work", async () => {
    window.localStorage.setItem(
      "dla-launcher:audio-picture:v1:installation-1",
      JSON.stringify({ picture: "cg/removed.png", slideshow: false }),
    );
    const { view } = renderPage();

    await screen.findByRole("tab", { name: "Pictures (3)" });
    await waitFor(() => expect(stagePicture(view.container)).toBeNull());
  });

  it("steps through the cover and the pictures with arrows and keys only while the panel is hidden", async () => {
    const { view } = renderPage();
    await screen.findByRole("tab", { name: "Pictures (3)" });
    expect(screen.queryByRole("button", { name: "Next picture" })).toBeNull();
    key("PageDown");
    expect(stagePicture(view.container)).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Hide panel" }));
    fireEvent.click(screen.getByRole("button", { name: "Next picture" }));
    expect(readAudioPictures("installation-1").picture).toBe("cg/a.png");

    key("PageDown");
    expect(readAudioPictures("installation-1").picture).toBe("cg/b.png");

    key("PageUp");
    fireEvent.click(screen.getByRole("button", { name: "Previous picture" }));
    expect(readAudioPictures("installation-1").picture).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Previous picture" }));
    expect(readAudioPictures("installation-1").picture).toBe("cg/c.png");
    expect(stagePicture(view.container)?.getAttribute("src"))
      .toBe("dla-media://localhost/installation/installation-1/cg/c.png?thumbnail");
  });
});

function SlideshowHarness({ playing, gateway }: { playing: boolean; gateway: ReturnType<typeof libraryGateway> }) {
  const pictures = useAudioPictures(gateway, "installation-1", playing);
  return (
    <>
      <span data-testid="choice">{pictures.choice ?? "cover"}</span>
      <span data-testid="count">{pictures.images.length}</span>
      <button type="button" onClick={() => pictures.setSlideshow(true)}>Slideshow on</button>
      <button type="button" onClick={() => pictures.setSlideshow(false)}>Slideshow off</button>
      <button type="button" onClick={() => pictures.choose("cg/c.png")}>Pick c</button>
    </>
  );
}

describe("audio picture slideshow", () => {
  it("changes the picture every 30 s only while the work plays, from the last change", async () => {
    const gateway = libraryGateway(PICTURES);
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const page = (playing: boolean) => (
      <QueryClientProvider client={client}>
        <SlideshowHarness playing={playing} gateway={gateway} />
      </QueryClientProvider>
    );
    const view = render(page(true));
    await waitFor(() => expect(screen.getByTestId("count").textContent).toBe("3"));
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const choice = () => screen.getByTestId("choice").textContent;
    const wait = (milliseconds: number) => act(() => {
      vi.advanceTimersByTime(milliseconds);
    });

    wait(60_000);
    expect(choice()).toBe("cover");

    fireEvent.click(screen.getByRole("button", { name: "Slideshow on" }));
    expect(readAudioPictures("installation-1").slideshow).toBe(true);
    wait(29_999);
    expect(choice()).toBe("cover");
    wait(1);
    expect(choice()).toBe("cg/a.png");

    view.rerender(page(false));
    wait(90_000);
    expect(choice()).toBe("cg/a.png");

    view.rerender(page(true));
    wait(20_000);
    fireEvent.click(screen.getByRole("button", { name: "Pick c" }));
    wait(29_999);
    expect(choice()).toBe("cg/c.png");
    wait(1);
    expect(choice()).toBe("cover");

    fireEvent.click(screen.getByRole("button", { name: "Slideshow off" }));
    wait(90_000);
    expect(choice()).toBe("cover");
  });
});

describe("audio stage picture", () => {
  const thumbnailUrl = (path: string) => `dla-media://localhost/installation/installation-1/${path}?thumbnail`;
  const pictureUrl = (path: string) => `dla-media://localhost/installation/installation-1/${path}`;
  const stage = (
    choice: string | null,
    whole = true,
    moving: { drift?: boolean; playing?: boolean; panelHidden?: boolean } = {},
  ) => (
    <AudioStagePicture
      choice={choice}
      thumbnailUrl={thumbnailUrl}
      pictureUrl={whole ? pictureUrl : undefined}
      title="Test voice work"
      {...moving}
    />
  );
  const framedLayers = (container: HTMLElement) =>
    [...container.querySelectorAll<HTMLElement>(".audio-player-picture.is-framed .audio-player-picture-layer")];
  const images = (layer: HTMLElement | undefined) =>
    [...(layer?.querySelectorAll<HTMLImageElement>("img") ?? [])].map((image) => ({
      src: image.getAttribute("src"),
      className: image.className,
    }));

  it("shows the thumbnail first and the picture itself over it once that has loaded", () => {
    const view = render(stage("cg/a.png"));
    const [layer] = framedLayers(view.container);
    expect(layer?.className).toBe("audio-player-picture-layer is-current");
    expect(images(layer)).toEqual([
      { src: thumbnailUrl("cg/a.png"), className: "audio-player-picture-image" },
      { src: pictureUrl("cg/a.png"), className: "audio-player-picture-image is-full" },
    ]);

    fireEvent.load(layer!.querySelector("img:not(.is-full)")!);
    expect(layer?.className).toBe("audio-player-picture-layer is-ready is-current");

    fireEvent.load(layer!.querySelector("img.is-full")!);
    expect(images(layer)[1]?.className).toBe("audio-player-picture-image is-full is-loaded");
    const whole = view.container.querySelector(".audio-player-picture.is-whole .is-current");
    expect(images(whole as HTMLElement).map((image) => image.src)).toEqual([
      thumbnailUrl("cg/a.png"),
      pictureUrl("cg/a.png"),
    ]);
    const frame = layer!.querySelector(".audio-player-picture-frame");
    expect([...layer!.querySelectorAll("img")].every((image) => image.parentElement === frame)).toBe(true);
  });

  it("is ready when the picture itself loads before its thumbnail", () => {
    const view = render(stage("cg/a.png"));
    const [layer] = framedLayers(view.container);

    fireEvent.load(layer!.querySelector("img.is-full")!);

    expect(layer?.className).toBe("audio-player-picture-layer is-ready is-current");
  });

  it("keeps the thumbnail when the picture itself cannot be drawn, and the cover when neither can", () => {
    const view = render(stage("cg/a.png"));
    const [layer] = framedLayers(view.container);
    fireEvent.load(layer!.querySelector("img:not(.is-full)")!);

    fireEvent.error(layer!.querySelector("img.is-full")!);
    expect(images(layer)).toEqual([{ src: thumbnailUrl("cg/a.png"), className: "audio-player-picture-image" }]);

    view.rerender(stage("cg/broken.png"));
    const broken = framedLayers(view.container)[1]!;
    fireEvent.error(broken.querySelector("img:not(.is-full)")!);
    expect(broken.className).toBe("audio-player-picture-layer is-current");
    fireEvent.error(broken.querySelector("img.is-full")!);
    expect(broken.className).toBe("audio-player-picture-layer is-ready is-current");
    expect(broken.querySelector("img")).toBeNull();
    expect(broken.querySelector(".library-artwork")).toBeTruthy();
  });

  it("stays on the thumbnail where the gateway serves no picture itself", () => {
    const view = render(stage("cg/a.png", false));

    expect(images(framedLayers(view.container)[0])).toEqual([
      { src: thumbnailUrl("cg/a.png"), className: "audio-player-picture-image" },
    ]);
  });

  it("fades a new picture in over the last one once it can be drawn, then lets the last one go", () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const view = render(stage(null));
    expect(framedLayers(view.container).map((layer) => layer.className))
      .toEqual(["audio-player-picture-layer is-ready is-current"]);

    view.rerender(stage("cg/a.png"));
    const [cover, next] = framedLayers(view.container);
    expect(cover?.className).toBe("audio-player-picture-layer is-ready");
    expect(next?.className).toBe("audio-player-picture-layer is-current");

    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(framedLayers(view.container)).toHaveLength(2);

    fireEvent.load(next!.querySelector("img")!);
    expect(next?.className).toBe("audio-player-picture-layer is-ready is-current");
    act(() => {
      vi.advanceTimersByTime(699);
    });
    expect(framedLayers(view.container)).toHaveLength(2);
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(framedLayers(view.container)).toEqual([next]);
  });

  // The boxes of a window of about 1600 by 900 pixels: beside the drawer, and whole.
  const boxSizes = (framed: [number, number], whole: [number, number]) => {
    const side = (element: HTMLElement, index: 0 | 1) => {
      if (element.classList.contains("is-framed")) return framed[index];
      return element.classList.contains("is-whole") ? whole[index] : 0;
    };
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(function (this: HTMLElement) {
      return side(this, 0);
    });
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(function (this: HTMLElement) {
      return side(this, 1);
    });
  };
  const loadAs = (image: Element | null | undefined, width: number, height: number) => {
    Object.defineProperty(image!, "naturalWidth", { configurable: true, value: width });
    Object.defineProperty(image!, "naturalHeight", { configurable: true, value: height });
    fireEvent.load(image!);
  };
  const current = (container: HTMLElement) =>
    [...container.querySelectorAll<HTMLElement>(".audio-player-picture .is-current")];
  const frames = (container: HTMLElement) =>
    current(container).map((layer) => layer.querySelector<HTMLElement>(".audio-player-picture-frame")!);

  it("shows a picture whole over its blur where filling would cut over a quarter of it, and fills otherwise", () => {
    boxSizes([1206, 720], [1564, 720]);
    const view = render(stage("cg/a.png"));
    loadAs(framedLayers(view.container)[0]!.querySelector("img:not(.is-full)"), 320, 480);

    expect(current(view.container).map((layer) => layer.dataset.fit)).toEqual(["whole", "whole"]);
    expect(current(view.container).map((layer) => layer.querySelector(".audio-player-picture-blur img")?.getAttribute("src")))
      .toEqual([thumbnailUrl("cg/a.png"), thumbnailUrl("cg/a.png")]);

    view.rerender(stage("cg/b.png"));
    loadAs(framedLayers(view.container)[1]!.querySelector("img.is-full"), 1920, 1080);

    expect(current(view.container).map((layer) => layer.dataset.fit)).toEqual(["fill", "fill"]);
    expect(view.container.querySelector(".is-current .audio-player-picture-blur")).toBeNull();
  });

  it("takes the cover's shape from the cover itself", () => {
    boxSizes([1206, 720], [1564, 720]);
    const view = render(
      <Providers>
        <AudioStagePicture choice={null} thumbnailUrl={thumbnailUrl} title="Test voice work" cover="covers/own.png" />
      </Providers>,
    );
    expect(current(view.container).map((layer) => layer.dataset.fit)).toEqual(["fill", "fill"]);

    loadAs(framedLayers(view.container)[0]!.querySelector(".library-artwork img"), 560, 420);

    expect(current(view.container).map((layer) => layer.dataset.fit)).toEqual(["fill", "whole"]);
  });

  it("with Move slowly fills the stage and drifts a tall picture head first, once it can be drawn and while the work plays", () => {
    boxSizes([1206, 720], [1564, 720]);
    const view = render(stage("cg/a.png", true, { drift: true }));
    const [layer] = framedLayers(view.container);
    expect(layer?.className).toBe("audio-player-picture-layer is-current");

    loadAs(layer!.querySelector("img:not(.is-full)"), 320, 480);

    expect(layer?.className).toBe("audio-player-picture-layer is-ready is-current");
    expect(current(view.container).map((each) => each.dataset.fit)).toEqual(["drift-y", "drift-y"]);
    expect(view.container.querySelector(".audio-player-picture-blur")).toBeNull();
    expect(frames(view.container).map((frame) => [
      frame.dataset.pace,
      frame.style.getPropertyValue("--audio-picture-pace"),
      frame.style.getPropertyValue("--audio-picture-shape"),
    ])).toEqual([["45.4", "45.4s", "320 / 480"], ["45.4", "45.4s", "320 / 480"]]);
    const boxes = () => [...view.container.querySelectorAll<HTMLElement>(".audio-player-picture")];
    expect(boxes().map((box) => box.hasAttribute("data-playing"))).toEqual([false, false]);

    view.rerender(stage("cg/a.png", true, { drift: true, playing: true }));
    expect(boxes().map((box) => box.hasAttribute("data-playing"))).toEqual([true, true]);

    view.rerender(stage("cg/a.png", true, { drift: true, playing: true, panelHidden: true }));
    expect(frames(view.container).map((frame) => frame.dataset.pace)).toEqual(["67.8", "67.8"]);
  });

  it("keeps a drift's place in the picture when its pace changes with the drawer", () => {
    boxSizes([1206, 720], [1564, 720]);
    const view = render(stage("cg/a.png", true, { drift: true, playing: true }));
    loadAs(framedLayers(view.container)[0]!.querySelector("img:not(.is-full)"), 320, 480);
    const animations = frames(view.container).map((frame) => {
      const animation = { currentTime: 30_000 as number | null };
      Object.defineProperty(frame, "getAnimations", { configurable: true, value: () => [animation] });
      return animation;
    });

    view.rerender(stage("cg/a.png", true, { drift: true, playing: true, panelHidden: true }));

    for (const animation of animations) expect(animation.currentTime).toBeCloseTo((30_000 * 67.8) / 45.4, 6);
  });

  it("zooms gently a picture close to the stage's shape, and drifts only the box that cuts it", () => {
    boxSizes([1206, 720], [1564, 720]);
    const view = render(stage("cg/a.png", true, { drift: true }));
    loadAs(framedLayers(view.container)[0]!.querySelector("img:not(.is-full)"), 560, 420);

    expect(current(view.container).map((layer) => layer.dataset.fit)).toEqual(["zoom", "drift-y"]);
    expect(frames(view.container).map((frame) => frame.dataset.pace)).toEqual([undefined, "20"]);
  });

  it("shows the whole picture instead of moving it when the system asks for less motion", () => {
    vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: true })));
    boxSizes([1206, 720], [1564, 720]);
    const view = render(stage("cg/a.png", true, { drift: true, playing: true }));
    loadAs(framedLayers(view.container)[0]!.querySelector("img:not(.is-full)"), 320, 480);

    expect(current(view.container).map((layer) => layer.dataset.fit)).toEqual(["whole", "whole"]);
    expect(frames(view.container).map((frame) => frame.dataset.pace)).toEqual([undefined, undefined]);
  });

  it("starts each new picture of a slideshow in a frame of its own, the thumbnail and the picture itself in one", () => {
    boxSizes([1206, 720], [1564, 720]);
    const view = render(stage("cg/a.png", true, { drift: true, playing: true }));
    loadAs(framedLayers(view.container)[0]!.querySelector("img:not(.is-full)"), 320, 480);
    const [first] = frames(view.container);

    view.rerender(stage("cg/b.png", true, { drift: true, playing: true }));
    const [, next] = framedLayers(view.container);

    expect(framedLayers(view.container)[0]?.querySelector(".audio-player-picture-frame")).toBe(first);
    expect(next?.className).toBe("audio-player-picture-layer is-current");
    const frame = next!.querySelector(".audio-player-picture-frame")!;
    expect(frame).not.toBe(first);
    expect([...next!.querySelectorAll("img")].map((image) => image.parentElement === frame)).toEqual([true, true]);

    loadAs(next!.querySelector("img:not(.is-full)"), 320, 480);
    expect(next?.className).toBe("audio-player-picture-layer is-ready is-current");
    expect(next?.dataset.fit).toBe("drift-y");
  });
});

const SUBTITLE_KEY = "dla-launcher:audio-subtitles:v1";

function cue(startMs: number, endMs: number, text: string, romaji?: string): SubtitleCue {
  return romaji === undefined ? { startMs, endMs, text } : { startMs, endMs, text, romaji };
}

const SUBTITLES: Record<number, AudioSubtitles> = {
  0: {
    tracks: [
      { id: "file-0", origin: "file", language: "ja", label: "ja", cues: [cue(0, 4_000, "一行目"), cue(4_000, 8_000, "二行目")] },
      { id: "file-1", origin: "file", language: "en", label: "en", cues: [cue(0, 4_000, "First line"), cue(4_000, 8_000, "Second line")] },
    ],
  },
  1: {
    tracks: [{ id: "file-0", origin: "file", language: "en", label: "en", cues: [cue(0, 5_000, "Other track")] }],
  },
};

const READ_SUBTITLES: Record<number, AudioSubtitles> = {
  0: {
    tracks: [
      {
        id: "file-0",
        origin: "file",
        language: "ja",
        label: "ja",
        cues: [cue(0, 4_000, "一行目", "ichigyōme"), cue(4_000, 8_000, "♪")],
      },
      SUBTITLES[0]!.tracks[1]!,
    ],
  },
};

function twoTrackSession(installationId: string): MediaSession {
  const base = session(installationId);
  return {
    ...base,
    items: [...base.items, { ...base.items[0]!, ordinal: 1, relativePath: "mp3/second.mp3", trackNumber: 2 }],
  };
}

function renderSubtitledPage(subtitles: Record<number, AudioSubtitles> = SUBTITLES, installationId = "installation-1") {
  const opened = twoTrackSession(installationId);
  const gateway = {
    ...libraryGateway([], installationId),
    openMediaSession: vi.fn().mockResolvedValue(opened),
    updateMediaProgress: vi.fn().mockResolvedValue(opened),
    readAudioSubtitles: vi.fn((_sessionId: string, ordinal: number) =>
      Promise.resolve(subtitles[ordinal] ?? { tracks: [] })),
  };
  return { gateway, view: mount(gateway, installationId, opened) };
}

function subtitleLine(container: HTMLElement) {
  return [...container.querySelectorAll(".audio-subtitle-text")].map((line) => line.textContent);
}

async function enabled(button: HTMLElement) {
  await waitFor(() => expect((button as HTMLButtonElement).disabled).toBe(false));
  return button;
}

const page = vi.hoisted(() => ({ rendered: 0 }));

// The page's way back stands in for the page: it renders whenever the page does.
vi.mock("../../app/BackButton", async (original) => {
  const { BackButton } = await original<typeof import("../../app/BackButton")>();
  return {
    BackButton: (props: Parameters<typeof BackButton>[0]) => {
      page.rendered += 1;
      return BackButton(props);
    },
  };
});

describe("the audio page while the time goes on", () => {
  it("renders for a new line, not for the time, which the waveform and the marked line still follow", async () => {
    const { view } = renderSubtitledPage();
    const audio = view.container.querySelector("audio")!;
    fireEvent.click(await screen.findByRole("tab", { name: "Text" }));
    const panel = screen.getByRole("tabpanel", { name: "Text" });
    await enabled(within(panel).getByRole("button", { name: /Second line/ }));
    await playTo(audio, 1);
    await waitFor(() => expect(view.container.querySelector(".track-waveform")?.className).not.toContain("is-loading"));
    page.rendered = 0;

    for (const seconds of [1.5, 2, 3]) await playTo(audio, seconds);

    expect(page.rendered).toBe(0);
    expect(view.container.querySelector(".track-waveform")!.getAttribute("aria-valuetext")).toBe("0:03");
    expect(subtitleLine(view.container)).toEqual(["First line"]);

    await playTo(audio, 5);

    expect(page.rendered).toBeGreaterThan(0);
    expect(subtitleLine(view.container)).toEqual(["Second line"]);
    expect(within(panel).getByRole("button", { name: /Second line/ }).getAttribute("aria-current")).toBe("true");
  });

  it("turns the volume from what it is now, one notch at a time", async () => {
    const { view } = renderSubtitledPage();
    const audio = view.container.querySelector("audio")!;
    await waitFor(() => expect(audio.hasAttribute("src")).toBe(true));
    const root = view.container.querySelector("main")!;

    fireEvent.wheel(root, { deltaY: 100 });
    fireEvent.wheel(root, { deltaY: 100 });
    expect(audio.volume).toBeCloseTo(0.9);
    fireEvent.wheel(root, { deltaY: -100 });
    expect(audio.volume).toBeCloseTo(0.95);
  });
});

describe("audio subtitles", () => {
  it("adds a Text tab and the subtitle button only for a work with subtitles, reading the next track ahead", async () => {
    const { gateway } = renderSubtitledPage();

    await screen.findByRole("tab", { name: "Text" });
    expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual(["Tracks (2)", "Text", "Sound room"]);
    expect(screen.getByRole("button", { name: "Subtitles (C)" })).toBeTruthy();
    expect(gateway.readAudioSubtitles).toHaveBeenCalledWith("media-audio", 0);
    await waitFor(() => expect(gateway.readAudioSubtitles).toHaveBeenCalledWith("media-audio", 1));

    cleanup();
    const bare = renderSubtitledPage({});
    await waitFor(() => expect(bare.gateway.readAudioSubtitles).toHaveBeenCalledWith("media-audio", 0));
    expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual(["Tracks (2)", "Sound room"]);
    expect(screen.queryByRole("button", { name: "Subtitles (C)" })).toBeNull();
    expect(subtitleLine(bare.view.container)).toEqual([]);
  });

  it("shows English over the picture, and a line pressed starts the track from it, the drawer shown or not", async () => {
    const { gateway, view } = renderSubtitledPage();
    fireEvent.click(await screen.findByRole("tab", { name: "Text" }));
    const panel = screen.getByRole("tabpanel", { name: "Text" });
    const second = await enabled(within(panel).getByRole("button", { name: /Second line/ }));

    expect(subtitleLine(view.container)).toEqual(["First line"]);
    expect(within(panel).getByRole("button", { name: /First line/ }).getAttribute("aria-current")).toBe("true");
    expect(second.textContent).toBe("0:04Second line");

    fireEvent.click(second);

    expect(subtitleLine(view.container)).toEqual(["Second line"]);
    expect(second.getAttribute("aria-current")).toBe("true");
    await waitFor(() => expect(gateway.updateMediaProgress)
      .toHaveBeenCalledWith(expect.objectContaining({ itemOrdinal: 0, positionMs: 4_000 })));
    expect(subtitleLine(view.container)).toEqual(["Second line"]);

    fireEvent.click(screen.getByRole("button", { name: "Hide panel" }));

    expect(workspace(view.container).dataset.panel).toBe("hidden");
    expect(subtitleLine(view.container)).toEqual(["Second line"]);
    const line = view.container.querySelector(".audio-subtitle-line")!;
    expect(line.closest(".audio-player-view")).toBeTruthy();
    expect(line.closest(".audio-player-queue")).toBeNull();
  });

  it("keeps the listener's choice for every work and steps through it with C", async () => {
    const first = renderSubtitledPage();
    await waitFor(() => expect(subtitleLine(first.view.container)).toEqual(["First line"]));

    fireEvent.click(screen.getByRole("button", { name: "Subtitles (C)" }));
    expect(screen.getAllByRole("menuitemradio").map((item) => item.textContent))
      .toEqual(["Off", "Japanese", "English", "Both"]);
    expect(screen.getByRole("menuitemradio", { name: "English" }).getAttribute("aria-checked")).toBe("true");
    fireEvent.click(screen.getByRole("menuitemradio", { name: "Both" }));

    expect(subtitleLine(first.view.container)).toEqual(["一行目", "First line"]);
    expect(JSON.parse(window.localStorage.getItem(SUBTITLE_KEY)!)).toEqual({ choice: "both", other: null, script: "kanji" });

    key("c");
    expect(subtitleLine(first.view.container)).toEqual([]);
    key("c");
    expect(subtitleLine(first.view.container)).toEqual(["一行目"]);
    key("c");
    key("c");
    key("c");
    expect(subtitleLine(first.view.container)).toEqual([]);
    expect(JSON.parse(window.localStorage.getItem(SUBTITLE_KEY)!)).toEqual({ choice: "off", other: "en", script: "kanji" });

    cleanup();
    const other = renderSubtitledPage(SUBTITLES, "installation-2");
    await screen.findByRole("tab", { name: "Text" });
    expect(subtitleLine(other.view.container)).toEqual([]);
    fireEvent.click(screen.getByRole("tab", { name: "Text" }));
    expect(within(screen.getByRole("tabpanel", { name: "Text" })).getByRole("button", { name: /First line/ })).toBeTruthy();
  });

  it("follows the track that plays, and keeps the Text tab for a track without subtitles", async () => {
    const { view } = renderSubtitledPage({ 0: SUBTITLES[0]!, 1: { tracks: [] } });
    await screen.findByRole("tab", { name: "Text" });
    await enabled(screen.getByRole("button", { name: /second/ }));

    fireEvent.click(screen.getByRole("button", { name: /second/ }));

    await waitFor(() => expect(subtitleLine(view.container)).toEqual([]));
    fireEvent.click(screen.getByRole("tab", { name: "Text" }));
    expect(screen.getByRole("tabpanel", { name: "Text" }).textContent).toBe("No subtitles for this track");
    expect(screen.queryByRole("button", { name: "Subtitles (C)" })).toBeNull();
  });

  it("offers how Japanese is written beside the language, for the line and the Text tab, while C steps the language", async () => {
    const { view } = renderSubtitledPage(READ_SUBTITLES);
    await waitFor(() => expect(subtitleLine(view.container)).toEqual(["First line"]));
    const romaji = () => [...view.container.querySelectorAll(".audio-subtitle-line [lang='ja-Latn']")]
      .map((element) => element.textContent);

    fireEvent.click(screen.getByRole("button", { name: "Subtitles (C)" }));
    expect(screen.getAllByRole("menuitem").map((row) => row.getAttribute("aria-label")))
      .toEqual(["Subtitles, English", "Japanese as, Kanji"]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Subtitles, English" }));
    fireEvent.click(screen.getByRole("menuitemradio", { name: "Both" }));
    expect(screen.queryByRole("menu")).toBeNull();
    expect(subtitleLine(view.container)).toEqual(["一行目", "First line"]);

    fireEvent.click(screen.getByRole("button", { name: "Subtitles (C)" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Japanese as, Kanji" }));
    expect(screen.getAllByRole("menuitemradio").map((item) => item.textContent))
      .toEqual(["Kanji", "Romaji", "Kanji + romaji"]);
    fireEvent.click(screen.getByRole("menuitemradio", { name: "Kanji + romaji" }));
    expect(screen.getByRole("menuitem", { name: "Japanese as, Kanji + romaji" })).toBeTruthy();
    expect(subtitleLine(view.container)).toEqual(["一行目ichigyōme", "First line"]);
    expect(romaji()).toEqual(["ichigyōme"]);

    fireEvent.click(screen.getByRole("menuitem", { name: "Japanese as, Kanji + romaji" }));
    fireEvent.click(screen.getByRole("menuitemradio", { name: "Romaji" }));
    expect(subtitleLine(view.container)).toEqual(["ichigyōme", "First line"]);
    expect(romaji()).toEqual(["ichigyōme"]);
    expect(JSON.parse(window.localStorage.getItem(SUBTITLE_KEY)!))
      .toEqual({ choice: "both", other: null, script: "romaji" });

    fireEvent.click(screen.getByRole("tab", { name: "Text" }));
    const panel = screen.getByRole("tabpanel", { name: "Text" });
    expect(within(panel).getAllByRole("button").map((line) => line.textContent))
      .toEqual(["0:00ichigyōmeFirst line", "0:04♪Second line"]);
    expect(panel.querySelector("small[lang='ja-Latn']")?.textContent).toBe("ichigyōme");

    key("c");
    key("c");
    expect(subtitleLine(view.container)).toEqual(["ichigyōme"]);
    expect(view.container.querySelector(".audio-subtitle-text")?.getAttribute("lang")).toBe("ja-Latn");
    expect(JSON.parse(window.localStorage.getItem(SUBTITLE_KEY)!))
      .toEqual({ choice: "ja", other: null, script: "romaji" });
  });

  it("shows the next track's lines as it starts", async () => {
    const { view } = renderSubtitledPage();
    await screen.findByRole("tab", { name: "Text" });

    fireEvent.click(await enabled(screen.getByRole("button", { name: /second/ })));

    await waitFor(() => expect(subtitleLine(view.container)).toEqual(["Other track"]));
    fireEvent.click(screen.getByRole("button", { name: "Subtitles (C)" }));
    expect(screen.getAllByRole("menuitemradio").map((item) => item.textContent)).toEqual(["Off", "English"]);
  });
});

function renderPackPage({
  subtitles = {},
  pack,
  fetched = Promise.resolve<AudioSubtitlePackFetch>("fetched"),
  gotten = SUBTITLES,
}: {
  subtitles?: Record<number, AudioSubtitles>;
  pack: AudioSubtitlePack;
  fetched?: Promise<AudioSubtitlePackFetch>;
  gotten?: Record<number, AudioSubtitles>;
}) {
  let got = false;
  const opened = twoTrackSession("installation-1");
  const gateway = {
    ...libraryGateway([]),
    openMediaSession: vi.fn().mockResolvedValue(opened),
    updateMediaProgress: vi.fn().mockResolvedValue(opened),
    readAudioSubtitles: vi.fn((_sessionId: string, ordinal: number) =>
      Promise.resolve((got ? gotten : subtitles)[ordinal] ?? { tracks: [] })),
    readAudioSubtitlePack: vi.fn().mockResolvedValue(pack),
    fetchAudioSubtitlePack: vi.fn(() => fetched.then((outcome) => {
      got = outcome === "fetched";
      return outcome;
    })),
  };
  return { gateway, view: mount(gateway, "installation-1", opened) };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

describe("audio subtitle packs", () => {
  it("offers a listed pack in the Text tab and the subtitle menu, then shows its lines once got", async () => {
    const fetch = deferred<AudioSubtitlePackFetch>();
    const { gateway, view } = renderPackPage({ pack: "offer", fetched: fetch.promise });

    fireEvent.click(await screen.findByRole("tab", { name: "Text" }));
    expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual(["Tracks (2)", "Text", "Sound room"]);
    const panel = screen.getByRole("tabpanel", { name: "Text" });
    expect(panel.textContent).toBe("Subtitles availableGet");
    fireEvent.click(screen.getByRole("button", { name: "Subtitles (C)" }));
    expect(screen.getByRole("menuitem", { name: "Get subtitles" })).toBeTruthy();
    expect(screen.queryAllByRole("menuitemradio")).toEqual([]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Get subtitles" }));

    await waitFor(() => expect(gateway.fetchAudioSubtitlePack).toHaveBeenCalledWith("media-audio", 0, null));
    await waitFor(() => expect(within(panel).getByRole("status").textContent).toBe("Getting subtitles…"));
    expect(within(panel).queryByRole("button", { name: "Get" })).toBeNull();

    await act(async () => fetch.resolve("fetched"));

    await waitFor(() => expect(subtitleLine(view.container)).toEqual(["First line"]));
    expect(within(panel).queryByRole("status")).toBeNull();
    expect(within(panel).queryByText("Subtitles available")).toBeNull();
    expect(within(panel).getByRole("button", { name: /First line/ })).toBeTruthy();
    expect(gateway.fetchAudioSubtitlePack).toHaveBeenCalledTimes(1);
    expect(gateway.readAudioSubtitlePack).toHaveBeenCalledTimes(1);
  });

  it("tells why a pack could not be got, and offers Get again only where trying later may help", async () => {
    const cases: [AudioSubtitlePackFetch, string, boolean][] = [
      ["refused", "Subtitles are for Elite members.", false],
      ["signedOut", "Sign in to DLA to get subtitles.", false],
      ["unavailable", "Can't get subtitles right now.", true],
    ];
    for (const [outcome, text, again] of cases) {
      const { gateway } = renderPackPage({ pack: "offer", fetched: Promise.resolve(outcome) });
      fireEvent.click(await screen.findByRole("tab", { name: "Text" }));
      const panel = screen.getByRole("tabpanel", { name: "Text" });
      fireEvent.click(within(panel).getByRole("button", { name: "Get" }));

      await waitFor(() => expect(within(panel).getByRole("alert").textContent).toBe(text));
      expect(Boolean(within(panel).queryByRole("button", { name: "Get" }))).toBe(again);
      expect(Boolean(screen.queryByRole("button", { name: "Subtitles (C)" }))).toBe(again);
      if (again) {
        fireEvent.click(within(panel).getByRole("button", { name: "Get" }));
        await waitFor(() => expect(gateway.fetchAudioSubtitlePack).toHaveBeenCalledTimes(2));
      }
      cleanup();
    }
  });

  it("gets a newer pack without a word, keeps the one it has when that fails, and offers nothing without a pack", async () => {
    const { gateway, view } = renderPackPage({
      subtitles: SUBTITLES,
      pack: "update",
      fetched: Promise.resolve("unavailable"),
    });

    await waitFor(() => expect(gateway.fetchAudioSubtitlePack).toHaveBeenCalledTimes(1));
    fireEvent.click(await screen.findByRole("tab", { name: "Text" }));
    const panel = screen.getByRole("tabpanel", { name: "Text" });
    await waitFor(() => expect(subtitleLine(view.container)).toEqual(["First line"]));
    expect(within(panel).queryByRole("alert")).toBeNull();
    expect(within(panel).queryByRole("button", { name: "Get" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Subtitles (C)" }));
    expect(screen.queryByRole("menuitem", { name: "Get subtitles" })).toBeNull();
    expect(gateway.fetchAudioSubtitlePack).toHaveBeenCalledTimes(1);

    cleanup();
    const none = renderPackPage({ pack: "none" });
    await waitFor(() => expect(none.gateway.readAudioSubtitlePack).toHaveBeenCalledWith("media-audio", 0));
    expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual(["Tracks (2)", "Sound room"]);
    expect(screen.queryByRole("button", { name: "Subtitles (C)" })).toBeNull();
    expect(none.gateway.fetchAudioSubtitlePack).not.toHaveBeenCalled();
  });

  it("says when the work's subtitles are for another version of the track", async () => {
    renderPackPage({ subtitles: { 0: { tracks: [], otherVersion: true } }, pack: "ready" });

    fireEvent.click(await screen.findByRole("tab", { name: "Text" }));

    expect(screen.getByRole("tabpanel", { name: "Text" }).textContent)
      .toBe("These subtitles are for another version of this work.");
    expect(screen.queryByRole("button", { name: "Subtitles (C)" })).toBeNull();
  });
});

function madeView(change: Partial<MadeSubtitlesView> = {}): MadeSubtitlesView {
  return {
    installationId: "installation-1",
    speechReady: true,
    translatorReady: true,
    state: null,
    pausing: false,
    speechBusy: false,
    step: null,
    track: 0,
    tracks: 0,
    done: 0,
    japaneseOnly: false,
    problem: null,
    error: null,
    ...change,
  };
}

const MADE: Record<number, AudioSubtitles> = {
  0: {
    tracks: [
      { id: "made-ja", origin: "made", language: "ja", label: "ja", cues: [cue(0, 4_000, "作った一行目")] },
      { id: "made-en", origin: "made", language: "en", label: "en", cues: [cue(0, 4_000, "Made first line")] },
    ],
  },
};

/** A page whose work can have subtitles made with the player's AI; `announce` plays the job's events. */
function renderMadePage({
  view = madeView(),
  subtitles = {},
  pack = "none",
  fetched = Promise.resolve<AudioSubtitlePackFetch>("fetched"),
  opened = twoTrackSession("installation-1"),
}: {
  view?: MadeSubtitlesView;
  subtitles?: Record<number, AudioSubtitles>;
  pack?: AudioSubtitlePack;
  fetched?: Promise<AudioSubtitlePackFetch>;
  opened?: MediaSession;
} = {}) {
  let current = view;
  let shown = subtitles;
  const listeners = new Set<(view: MadeSubtitlesView) => void>();
  const answer = (next: MadeSubtitlesView) => {
    current = next;
    return Promise.resolve(next);
  };
  const gateway = {
    ...libraryGateway([]),
    openMediaSession: vi.fn().mockResolvedValue(opened),
    updateMediaProgress: vi.fn().mockResolvedValue(opened),
    readAudioSubtitles: vi.fn((_sessionId: string, ordinal: number) => Promise.resolve(shown[ordinal] ?? { tracks: [] })),
    readAudioSubtitlePack: vi.fn().mockResolvedValue(pack),
    fetchAudioSubtitlePack: vi.fn(() => fetched.then((outcome) => {
      if (outcome === "fetched") shown = SUBTITLES;
      return outcome;
    })),
    readMadeSubtitles: vi.fn(() => Promise.resolve(current)),
    makeAudioSubtitles: vi.fn((_sessionId: string, _ordinal: number, _again: boolean) =>
      answer({ ...current, state: "waiting", tracks: 2 })),
    pauseMadeSubtitles: vi.fn(() => answer({ ...current, state: "paused" })),
    resumeMadeSubtitles: vi.fn(() => answer({ ...current, state: "waiting", problem: null })),
    cancelMadeSubtitles: vi.fn(() => answer({ ...current, state: null, tracks: 0, done: 0 })),
    subscribeMadeSubtitles: vi.fn((listener: (view: MadeSubtitlesView) => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    }),
  };
  const announce = async (next: MadeSubtitlesView, lines?: Record<number, AudioSubtitles>) => {
    if (lines) shown = lines;
    current = next;
    await act(async () => listeners.forEach((listener) => listener(next)));
  };
  return { gateway, announce, view: mount(gateway, "installation-1", opened) };
}

async function textPanel() {
  fireEvent.click(await screen.findByRole("tab", { name: "Text" }));
  return screen.getByRole("tabpanel", { name: "Text" });
}

describe("subtitles made with the player's AI", () => {
  it("offers Make in the Text tab and the subtitle menu, the playing track first", async () => {
    const { gateway } = renderMadePage();
    const panel = await textPanel();

    expect(panel.textContent).toBe("Make subtitles with your AIJapanese and English, made on your PC.Make");
    fireEvent.click(screen.getByRole("button", { name: "Subtitles (C)" }));
    expect(screen.getByRole("menuitem", { name: "Make subtitles" })).toBeTruthy();
    fireEvent.click(screen.getByRole("menuitem", { name: "Make subtitles" }));

    await waitFor(() => expect(gateway.makeAudioSubtitles).toHaveBeenCalledWith("media-audio", 0, false, null));
    await waitFor(() => expect(within(panel).getByRole("status").textContent).toBe("Waiting to make subtitles…"));
    expect(within(panel).queryByRole("button", { name: "Make" })).toBeNull();
  });

  it("asks for the track that plays, with shuffle on and after a track change", async () => {
    const base = twoTrackSession("installation-1");
    const shuffled = { ...base, shuffle: true, progress: { ...base.progress, itemOrdinal: 1 } };
    const first = renderMadePage({ opened: shuffled });
    const panel = await textPanel();
    fireEvent.click(within(panel).getByRole("button", { name: "Make" }));
    await waitFor(() => expect(first.gateway.makeAudioSubtitles).toHaveBeenCalledWith("media-audio", 1, false, null));
    cleanup();

    const changed = renderMadePage();
    await screen.findByRole("tab", { name: "Text" });
    fireEvent.click(await enabled(screen.getByRole("button", { name: /second/ })));
    fireEvent.click(screen.getByRole("tab", { name: "Text" }));
    fireEvent.click(within(screen.getByRole("tabpanel", { name: "Text" })).getByRole("button", { name: "Make" }));
    await waitFor(() => expect(changed.gateway.makeAudioSubtitles).toHaveBeenCalledWith("media-audio", 1, false, null));
  });

  it("says when it waits for the speech server, which track it makes, and keeps Pause and Cancel", async () => {
    const { announce } = renderMadePage({
      view: madeView({ state: "waiting", speechBusy: true, step: "listening", track: 3, tracks: 5 }),
    });
    const panel = await textPanel();
    expect(within(panel).getByRole("status").textContent).toBe("Waiting for your speech server…");
    expect((within(panel).getByRole("button", { name: "Pause" }) as HTMLButtonElement).disabled).toBe(false);
    expect(within(panel).getByRole("button", { name: "Cancel" })).toBeTruthy();

    await announce(madeView({ state: "making", step: "listening", track: 3, tracks: 5 }));
    await waitFor(() => expect(within(panel).getByRole("status").textContent).toBe("Making subtitles… track 3 of 5"));
    expect(panel.textContent).toContain("Listening");

    await announce(madeView({ state: "waiting", tracks: 5 }));
    await waitFor(() => expect(within(panel).getByRole("status").textContent).toBe("Waiting to make subtitles…"));
  });

  it("says a translator adds the English when none is set", async () => {
    renderMadePage({ view: madeView({ translatorReady: false }) });
    const panel = await textPanel();
    expect(panel.textContent).toBe("Make subtitles with your AIJapanese, made on your PC. A translator adds English.Make");
  });

  it("offers nothing without a speech server, and nothing more than before without a pack", async () => {
    const { gateway } = renderMadePage({ view: madeView({ speechReady: false }) });
    await waitFor(() => expect(gateway.readMadeSubtitles).toHaveBeenCalledWith("installation-1"));
    await waitFor(() => expect(gateway.readAudioSubtitlePack).toHaveBeenCalled());
    expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual(["Tracks (2)", "Sound room"]);
    expect(screen.queryByRole("button", { name: "Subtitles (C)" })).toBeNull();
  });

  it("shows progress, each track's lines as soon as they are made, and a quiet note once done", async () => {
    const { gateway, announce } = renderMadePage();
    const panel = await textPanel();
    fireEvent.click(within(panel).getByRole("button", { name: "Make" }));
    await waitFor(() => expect(gateway.makeAudioSubtitles).toHaveBeenCalled());

    await announce(madeView({ state: "making", step: "listening", track: 1, tracks: 2 }));
    await waitFor(() => expect(within(panel).getByRole("status").textContent).toBe("Making subtitles… track 1 of 2"));
    expect(panel.textContent).toContain("Listening");
    expect(within(panel).getByRole("progressbar").getAttribute("aria-valuenow")).toBe("0");

    const japaneseFirst = { 0: { tracks: [MADE[0]!.tracks[0]!] } };
    await announce(madeView({ state: "making", step: "translating", track: 1, tracks: 2 }), japaneseFirst);
    await waitFor(() => expect(within(panel).getByRole("button", { name: /作った一行目/ })).toBeTruthy());
    await waitFor(() => expect(panel.textContent).toContain("Translating"));

    await announce(madeView({ state: "ready", tracks: 2, done: 2 }), MADE);
    await waitFor(() => expect(within(panel).getByRole("button", { name: /Made first line/ })).toBeTruthy());
    await waitFor(() => expect(within(panel).queryByRole("status")).toBeNull());
    expect(panel.querySelector(".audio-text-source")?.textContent).toBe("Made on this PC");
    fireEvent.click(screen.getByRole("button", { name: "Subtitles (C)" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Make again" }));
    await waitFor(() => expect(gateway.makeAudioSubtitles).toHaveBeenLastCalledWith("media-audio", 0, true, null));
  });

  it("pauses, resumes and cancels the job", async () => {
    const { gateway, announce } = renderMadePage({
      view: madeView({ state: "making", step: "listening", track: 2, tracks: 5, done: 1 }),
    });
    const panel = await textPanel();
    expect(within(panel).getByRole("status").textContent).toBe("Making subtitles… track 2 of 5");

    fireEvent.click(within(panel).getByRole("button", { name: "Pause" }));
    await waitFor(() => expect(gateway.pauseMadeSubtitles).toHaveBeenCalledWith("installation-1"));
    await waitFor(() => expect(within(panel).getByRole("status").textContent).toBe("Paused · 1 of 5 tracks made"));

    fireEvent.click(within(panel).getByRole("button", { name: "Resume" }));
    await waitFor(() => expect(gateway.resumeMadeSubtitles).toHaveBeenCalledWith("installation-1"));
    await announce(madeView({ state: "making", pausing: true, step: "listening", track: 2, tracks: 5, done: 1 }));
    await waitFor(() => expect(within(panel).getByRole("status").textContent).toBe("Pausing after this track…"));
    expect((within(panel).getByRole("button", { name: "Pause" }) as HTMLButtonElement).disabled).toBe(true);

    expect((within(panel).getByRole("button", { name: "Cancel" }) as HTMLButtonElement).disabled).toBe(false);
    expect(panel.textContent).not.toContain("Listening");

    fireEvent.click(within(panel).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(gateway.cancelMadeSubtitles).toHaveBeenCalledWith("installation-1"));
    await waitFor(() => expect(within(panel).getByRole("button", { name: "Make" })).toBeTruthy());
    expect(within(panel).queryByRole("status")).toBeNull();
  });

  it("tells each failure in a few words, keeps the Japanese, and tries again", async () => {
    const cases: [MadeSubtitlesView["problem"], string][] = [
      ["speech_unreachable", "Can't reach your speech server."],
      ["speech_reply", "Your speech server's answer couldn't be used."],
      ["translator", "Can't reach your translator. The Japanese made so far is kept."],
      ["files", "Couldn't make subtitles."],
    ];
    for (const [problem, text] of cases) {
      const japanese = { 0: { tracks: [MADE[0]!.tracks[0]!] } };
      const { gateway } = renderMadePage({
        view: madeView({ state: "failed", problem, tracks: 2, done: 0, japaneseOnly: true }),
        subtitles: problem === "translator" ? japanese : {},
      });
      const panel = await textPanel();
      await waitFor(() => expect(within(panel).getByRole("alert").textContent).toBe(text));
      if (problem === "translator") {
        await waitFor(() => expect(within(panel).getByRole("button", { name: /作った一行目/ })).toBeTruthy());
      }
      fireEvent.click(within(panel).getByRole("button", { name: "Try again" }));
      await waitFor(() => expect(gateway.resumeMadeSubtitles).toHaveBeenCalledWith("installation-1"));
      cleanup();
    }
  });

  it("offers the pack instead of Make, and a better pack over made subtitles, which shows once got", async () => {
    const offered = renderMadePage({ pack: "offer" });
    const panel = await textPanel();
    expect(panel.textContent).toBe("Subtitles availableGet");
    fireEvent.click(screen.getByRole("button", { name: "Subtitles (C)" }));
    expect(screen.getByRole("menuitem", { name: "Get subtitles" })).toBeTruthy();
    expect(screen.queryByRole("menuitem", { name: "Make subtitles" })).toBeNull();
    expect(offered.gateway.makeAudioSubtitles).not.toHaveBeenCalled();
    cleanup();

    const { view } = renderMadePage({
      view: madeView({ state: "ready", tracks: 2, done: 2 }),
      subtitles: MADE,
      pack: "offer",
    });
    const made = await textPanel();
    await waitFor(() => expect(within(made).getByRole("button", { name: /Made first line/ })).toBeTruthy());
    expect(made.querySelector(".audio-text-pack")?.textContent).toBe("Better subtitles availableGet");
    fireEvent.click(within(made).getByRole("button", { name: "Get" }));
    await waitFor(() => expect(subtitleLine(view.container)).toEqual(["First line"]));
    expect(within(made).queryByText("Better subtitles available")).toBeNull();
    expect(made.querySelector(".audio-text-source")?.textContent).toBe("From the work's folder");
  });

  it("still offers Make to a player the pack is refused to", async () => {
    renderMadePage({ pack: "offer", fetched: Promise.resolve("refused") });
    const panel = await textPanel();
    fireEvent.click(within(panel).getByRole("button", { name: "Get" }));
    await waitFor(() => expect(within(panel).getByRole("alert").textContent).toBe("Subtitles are for Elite members."));
    expect(within(panel).getByRole("button", { name: "Make" })).toBeTruthy();
  });
});

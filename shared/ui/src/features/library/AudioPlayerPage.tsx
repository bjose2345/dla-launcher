import {
  AudioLines,
  Captions,
  ChevronLeft,
  ChevronRight,
  Headphones,
  PanelBottomClose,
  PanelBottomOpen,
  PanelRightClose,
  PanelRightOpen,
  SquareArrowDownLeft,
  SquareArrowOutUpRight,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
  type MouseEvent as ReactMouseEvent,
  type RefObject,
} from "react";

import { BackButton } from "../../app/BackButton";
import { useBoundKeys, useKeyBindings } from "../../preferences/KeyBindingsProvider";
import { ariaKeyShortcuts, bindingsForAction, formatCombo, isInteractiveTarget } from "../../preferences/keyBindings";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { MessageKey } from "../../i18n/catalogs";
import type { CatalogWork } from "../catalog";
import { AUDIO_DRAWER_TABS, type AudioDrawerTab } from "./audioPanel";
import { readAudioPanelHidden, readAudioPictures, writeAudioPanelHidden } from "./audioPictures";
import { AudioPicturesPanel } from "./AudioPicturesPanel";
import { useAudioPlayerState, type AudioPresentation } from "./AudioPlayerState";
import { VOLUME_STEP } from "./audioPlayer";
import { AudioStagePicture } from "./AudioStagePicture";
import { AudioSubtitleLine } from "./AudioSubtitleLine";
import {
  JAPANESE_SCRIPTS,
  subtitleKey,
  subtitleRows,
  type JapaneseScript,
  type SubtitleChoice,
} from "./audioSubtitles";
import { AudioTextPanel } from "./AudioTextPanel";
import type { AudioTracks, AudioTracksActions } from "./audioTracks";
import { AudioPlayerTabs } from "./AudioPlayerTabs";
import { AudioTracksPanel } from "./AudioTracksPanel";
import { LiveVisual } from "./AudioVisualCanvas";
import {
  VISUAL_COLORS,
  VISUAL_COLOR_LABELS,
  VISUAL_STYLES,
  VISUAL_STYLE_LABELS,
  coverColor,
  readVisualColor,
  readVisualStyle,
  showsWholeTrack,
  writeVisualColor,
  writeVisualStyle,
  type VisualColor,
  type VisualStyle,
} from "./audioVisual";
import { useKeepChangesQuestion } from "./KeepChangesDialog";
import { libraryDisplayTitle } from "./libraryHome";
import { useDrawerPlayback } from "./drawerPlayback";
import { MediaDockMenu, MediaDockMenuAction, MediaDockMenuGroup, MediaDockMenuItem } from "./MediaDockMenu";
import { usePlaybackPart, usePlaybackReader, type AudioDisplayControls } from "./MediaPlaybackProvider";
import { mediaItemName, orderedSessionItems } from "./mediaSession";
import { useOwnWork } from "./ownWorkDetails";
import { useControlsReveal, usePageFullscreen } from "./playerFullscreen";
import { giveBackKeys, seekToTenth, usePlaybackKeyHandlers, usePlayerKeys } from "./playerKeys";
import { soundRoomInUse } from "./soundRoom";
import { SoundRoomPanel } from "./SoundRoomPanel";
import { TrackWaveform, useWarmWaveforms } from "./TrackWaveform";
import type {
  Installation,
  LibraryGateway,
  MediaSession,
  MediaSessionItem,
  SubtitleTrack,
} from "./types";
import type { AudioPictures } from "./useAudioPictures";

const COVER_SAMPLE_PX = 24;
const NO_TRACKS: SubtitleTrack[] = [];
const NO_OPTIONS: SubtitleChoice[] = [];
const ignore = () => undefined;
const RAINBOW_SWATCH =
  "linear-gradient(90deg, hsl(0 85% 64%), hsl(100 85% 64%), hsl(200 85% 64%), hsl(300 85% 64%))";

const LANGUAGE_LABELS: Partial<Record<string, MessageKey>> = {
  ja: "media.subtitles.japanese",
  en: "media.subtitles.english",
};

const SCRIPT_LABELS: Record<JapaneseScript, MessageKey> = {
  kanji: "media.subtitles.kanji",
  romaji: "media.subtitles.romaji",
  kanjiRomaji: "media.subtitles.kanjiRomaji",
};

/** A subtitle choice as the listener reads it: a language by its name in the app's language. */
function subtitleChoiceLabel(
  choice: SubtitleChoice,
  tracks: readonly SubtitleTrack[],
  t: (key: MessageKey) => string,
  locale: string,
): string {
  if (choice === "off") return t("media.video.subtitlesOff");
  if (choice === "both") return t("media.subtitles.both");
  const known = LANGUAGE_LABELS[choice];
  if (known) return t(known);
  const track = tracks.find((candidate) => subtitleKey(candidate) === choice);
  if (track?.language) {
    try {
      return new Intl.DisplayNames([locale], { type: "language" }).of(track.language) ?? track.language;
    } catch {
      return track.language;
    }
  }
  return track?.label ?? choice;
}

/**
 * The colour the stage's artwork gives the "From the cover" set. The cover
 * is loaded once more as a picture the page may read; one it may not read
 * gives no colour.
 */
function useCoverColor(stageRef: RefObject<HTMLElement | null>, artwork: string): string | null {
  const [color, setColor] = useState<string | null>(null);
  useEffect(() => {
    const image = stageRef.current?.querySelector<HTMLImageElement>(
      ".audio-player-picture.is-framed .is-current .audio-player-picture-frame img:not(.is-full)",
    );
    if (!image) {
      setColor(null);
      return undefined;
    }
    let stale = false;
    const read = () => {
      if (!image.currentSrc) return;
      const copy = new Image();
      copy.crossOrigin = "anonymous";
      copy.onload = () => {
        if (stale) return;
        try {
          const canvas = document.createElement("canvas");
          canvas.width = COVER_SAMPLE_PX;
          canvas.height = COVER_SAMPLE_PX;
          const context = canvas.getContext("2d");
          if (!context) return;
          context.drawImage(copy, 0, 0, COVER_SAMPLE_PX, COVER_SAMPLE_PX);
          setColor(coverColor(context.getImageData(0, 0, COVER_SAMPLE_PX, COVER_SAMPLE_PX).data));
        } catch {
          setColor(null);
        }
      };
      copy.src = image.currentSrc;
    };
    if (image.complete) read();
    image.addEventListener("load", read);
    return () => {
      stale = true;
      image.removeEventListener("load", read);
    };
  }, [artwork, stageRef]);
  return color;
}

/** In use while a menu of theirs is open or the pointer rests on them, the floating drawer included. */
function controlsAreHeld(pointer: Element | null): boolean {
  return document.querySelector(".media-dock-menu-panel") !== null || Boolean(pointer?.closest(
    ".media-dock, .audio-player-topbar, .audio-player-stage-controls, .audio-player-picture-step, .audio-player-queue:not([inert])",
  ));
}

/** A press on the stage itself, not on a control of it nor in a menu, which React passes on from the page's end. */
function isPicturePress(event: ReactMouseEvent<HTMLElement>): boolean {
  return event.target instanceof Element
    && event.currentTarget.contains(event.target)
    && !isInteractiveTarget(event.target);
}

interface AudioPlayerProps {
  gateway: LibraryGateway;
  installation: Installation;
  session: MediaSession;
  work: CatalogWork | null;
  onBack: () => void | Promise<void>;
}

/**
 * The full-screen audio player: the work's cover or one of its pictures with
 * the waveform or the analyser over it, and beside it a panel of tabs that
 * slides away to show the picture whole. Playback runs in the app's player,
 * whose dock is the transport; leaving closes the player, as the video player
 * does, and closing it from the dock leaves the page. Full screen (ADR 0115)
 * leaves only the stage, the picture whole, with the dock over it and the
 * panel floating in when asked for.
 */
export function AudioPlayer({ gateway, installation, session, work, onBack }: AudioPlayerProps) {
  const { t, locale } = usePresentation();
  const player = usePlaybackReader();
  const own = useOwnWork();
  const playedSessionId = usePlaybackPart((playback) => (
    playback.session?.installationId === installation.id ? playback.session.id : null
  ));
  const current = playedSessionId !== null;
  const playedItems = usePlaybackPart((playback) => playback.items);
  const playedItem = usePlaybackPart((playback) => playback.item);
  const playing = usePlaybackPart((playback) => playback.playing);
  const playError = usePlaybackPart((playback) => playback.error);
  const [visualStyle, setVisualStyle] = useState<VisualStyle>(readVisualStyle);
  const [visualColor, setVisualColor] = useState<VisualColor>(readVisualColor);
  const [visualMenuOpen, setVisualMenuOpen] = useState(false);
  const [subtitleMenuOpen, setSubtitleMenuOpen] = useState(false);
  const [panelHidden, setPanelHidden] = useState(readAudioPanelHidden);
  const [panelMoved, setPanelMoved] = useState(false);
  const { bindings } = useKeyBindings();
  const panelBindings = bindingsForAction(bindings, "audioTogglePanel");
  const drawerId = useId();
  const stageRef = useRef<HTMLDivElement>(null);
  const [opened, setOpened] = useState(false);
  const [openFailed, setOpenFailed] = useState(false);
  const rootRef = useRef<HTMLElement>(null);
  const onBackRef = useRef(onBack);
  onBackRef.current = onBack;
  const requestedRef = useRef(false);

  useEffect(() => {
    if (current) {
      setOpened(true);
      return;
    }
    if (opened) {
      void onBackRef.current();
      return;
    }
    if (requestedRef.current) return;
    requestedRef.current = true;
    void player().openWork(installation.id).then((result) => {
      if (!result) setOpenFailed(true);
    });
  }, [current, installation.id, opened, player]);

  // The wheel anywhere but over the track list turns the volume, as over the
  // video picture. A listener of its own, since React's wheel handlers cannot
  // stop the page from scrolling.
  useEffect(() => {
    const root = rootRef.current;
    if (!root) return;
    const onWheel = (event: WheelEvent) => {
      if (event.deltaY === 0 || isInteractiveTarget(event.target)) return;
      if (event.target instanceof Element && event.target.closest(".audio-player-queue")) return;
      event.preventDefault();
      const { volume, setVolume } = player();
      setVolume(volume + (event.deltaY < 0 ? VOLUME_STEP : -VOLUME_STEP));
    };
    root.addEventListener("wheel", onWheel, { passive: false });
    return () => root.removeEventListener("wheel", onWheel);
  }, [player]);

  const audio = useAudioPlayerState();
  const { watch, describe } = audio;
  // Before the first frame, so a work's state shows from its first frame.
  useLayoutEffect(() => watch(true), [watch]);
  const shared = current && audio.installationId === installation.id;
  const items = current ? playedItems : orderedSessionItems(session, session.shuffle);
  const item = current
    ? playedItem
    : items.find((candidate) => candidate.ordinal === session.progress.itemOrdinal) ?? items[0] ?? null;
  const index = item ? items.findIndex((candidate) => candidate.ordinal === item.ordinal) : -1;
  const shownSessionId = playedSessionId ?? session.id;
  useWarmWaveforms(
    gateway,
    shownSessionId,
    current && index >= 0 ? [...items.slice(index), ...items.slice(0, index)] : [],
  );
  const subtitleTracks = shared ? audio.subtitles.tracks : NO_TRACKS;
  const packOffer = shared ? audio.packOffer : null;
  const packGettable = shared && audio.packGettable;
  const makeOffered = shared && audio.makeOffered;
  const makeAgain = shared && audio.makeAgain;
  const madePanel = shared ? audio.madePanel : null;
  const { setting: subtitleSetting, chooseSubtitles, chooseScript } = audio;
  const script = subtitleSetting.script;
  const subtitleOptions = shared ? audio.subtitleOptions : NO_OPTIONS;
  const scriptOffered = shared && audio.scriptOffered;
  const subtitleLine = audio.subtitleLine;
  const lineOn = shared && subtitleLine.choice !== "off";
  const title = libraryDisplayTitle(installation, work ?? undefined, locale !== "ja-JP");
  const ownCover = own.coverUrl(installation.id);
  const keptPicture = useMemo(() => readAudioPictures(installation.id), [installation.id]);
  const pictures = useMemo<AudioPictures>(() => shared ? audio.pictures : {
    images: [],
    choice: keptPicture.picture,
    choose: ignore,
    step: ignore,
    slideshow: keptPicture.slideshow,
    setSlideshow: ignore,
    drift: keptPicture.drift,
    setDrift: ignore,
  }, [audio.pictures, keptPicture, shared]);
  const thumbnailUrl = useCallback(
    (relativePath: string) => gateway.installationImageUrl(installation.id, relativePath),
    [gateway, installation.id],
  );
  const pictureUrl = useMemo(() => {
    const whole = gateway.installationPictureUrl?.bind(gateway);
    return whole ? (relativePath: string) => whole(installation.id, relativePath) : undefined;
  }, [gateway, installation.id]);
  const cover = useCoverColor(
    stageRef,
    `${installation.id}|${work?.code ?? ""}|${ownCover ?? ""}|${pictures.choice ?? ""}`,
  );
  const wholeTrack = showsWholeTrack(visualStyle);
  const failure = openFailed ? t("media.openFailed") : playError;
  const presentation = useMemo<AudioPresentation>(() => ({
    title,
    artwork: work ? { code: work.code, mainImageUrls: work.mainImageUrls, thumbnailUrls: work.thumbnailUrls } : null,
    cover: ownCover,
    coverArtwork: ownCover ? own.details(installation.id)?.cover ?? null : null,
  }), [installation.id, own, ownCover, title, work]);
  useEffect(() => {
    if (shared) describe(presentation);
  }, [describe, presentation, shared]);
  const detached = shared && audio.detached;
  const page = usePageFullscreen(rootRef, gateway.enterWindowFullscreen);
  const { active: fullscreen, toggle: togglePageFullscreen, leave: leaveFullscreen } = page;
  const canFullscreen = current && page.supported;
  const [floating, setFloating] = useState(false);
  const drawerAway = fullscreen || panelHidden || detached;
  const drawerHidden = fullscreen ? !floating : panelHidden;
  const { visible: controlsVisible } = useControlsReveal({ hides: fullscreen, fullscreen, held: controlsAreHeld });
  const { detach: detachDrawer, dock } = audio;
  const detach = useMemo(
    () => (shared && detachDrawer ? () => detachDrawer(presentation) : undefined),
    [detachDrawer, presentation, shared],
  );

  const focusPanelToggle = useCallback(() => {
    if (!rootRef.current?.querySelector(".audio-player-queue")?.contains(document.activeElement)) return;
    document.querySelector<HTMLElement>(`[aria-controls="${drawerId}"]`)?.focus();
  }, [drawerId]);
  const hideFloating = useCallback(() => {
    focusPanelToggle();
    setFloating(false);
  }, [focusPanelToggle]);
  const togglePanel = useCallback(() => {
    if (detached) {
      dock();
      if (fullscreen) setFloating(true);
      return;
    }
    if (fullscreen) {
      if (floating) hideFloating();
      else setFloating(true);
      return;
    }
    const hide = !panelHidden;
    if (hide) focusPanelToggle();
    setPanelHidden(hide);
    setPanelMoved(true);
    writeAudioPanelHidden(hide);
  }, [detached, dock, floating, focusPanelToggle, fullscreen, hideFloating, panelHidden]);

  const toggleFullscreen = useCallback(() => void togglePageFullscreen(), [togglePageFullscreen]);
  const audioDisplay = useMemo<AudioDisplayControls | null>(() => canFullscreen ? {
    fullscreen,
    controlsVisible,
    toggleFullscreen,
    leaveFullscreen,
    panel: detached ? null : { id: drawerId, shown: !drawerHidden, toggle: togglePanel },
  } : null, [
    canFullscreen, controlsVisible, detached, drawerHidden, drawerId, fullscreen, leaveFullscreen, toggleFullscreen, togglePanel,
  ]);
  useEffect(() => player().publishAudioDisplay(audioDisplay), [audioDisplay, player]);
  useEffect(() => () => player().publishAudioDisplay(null), [player]);

  useEffect(() => {
    if (!fullscreen) {
      setFloating(false);
      return undefined;
    }
    if (!current) {
      void leaveFullscreen();
      return undefined;
    }
    return gateway.subscribeWindowMinimized?.(() => void leaveFullscreen());
  }, [current, fullscreen, gateway, leaveFullscreen]);

  useEffect(() => {
    if (!fullscreen) return undefined;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      event.preventDefault();
      if (event.repeat) return;
      if (floating) hideFloating();
      else void leaveFullscreen();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [floating, fullscreen, hideFloating, leaveFullscreen]);

  const stepPicture = pictures.step;
  const stepping = drawerAway && pictures.images.length > 0;
  const subtitleChoice = subtitleLine.choice;
  const nextSubtitles = audio.nextSubtitles;
  const keyHandlers = useMemo(() => ({
    audioTogglePanel: togglePanel,
    audioPreviousPicture: stepping ? () => stepPicture(-1) : undefined,
    audioNextPicture: stepping ? () => stepPicture(1) : undefined,
  }), [stepPicture, stepping, togglePanel]);
  useBoundKeys("audio", keyHandlers);
  const playbackKeys = usePlaybackKeyHandlers(player);
  const playerKeys = useMemo(() => ({
    ...(current ? playbackKeys : null),
    Subtitles: subtitleOptions.length > 0 ? nextSubtitles : undefined,
    Fullscreen: canFullscreen ? toggleFullscreen : undefined,
  }), [canFullscreen, current, nextSubtitles, playbackKeys, subtitleOptions.length, toggleFullscreen]);
  usePlayerKeys("audio", playerKeys, {
    onSeekTenth: (tenth) => {
      if (current) seekToTenth(player(), tenth);
    },
  });

  const panelLabel = t(detached ? "media.panel.dock" : panelHidden ? "media.panel.show" : "media.panel.hide");
  const panelKey = panelBindings[0];
  const subtitleCombo = bindingsForAction(bindings, "audioSubtitles")[0];
  const subtitleLabel = t("media.video.subtitles");
  const getPack = audio.getPack;
  const make = audio.made.make;
  const { ask: askKeepChanges, question: keepChanges } = useKeepChangesQuestion(audio.corrections?.count ?? 0);
  const subtitleItems = subtitleOptions.map((choice) => (
    <MediaDockMenuItem
      key={choice}
      active={choice === subtitleChoice}
      label={subtitleChoiceLabel(choice, subtitleTracks, t, locale)}
      onSelect={() => chooseSubtitles(choice)}
    />
  ));
  const packAction = packGettable ? (
    <MediaDockMenuAction
      label={t("media.subtitles.pack.menu")}
      onSelect={() => {
        setSubtitleMenuOpen(false);
        askKeepChanges(getPack);
      }}
    />
  ) : makeOffered || makeAgain ? (
    <MediaDockMenuAction
      label={t(makeAgain ? "media.subtitles.made.again" : "media.subtitles.made.menu")}
      onSelect={() => {
        setSubtitleMenuOpen(false);
        if (makeAgain) askKeepChanges((corrections) => make(true, corrections));
        else make(false);
      }}
    />
  ) : null;
  return (
    <main
      ref={rootRef}
      className={`audio-player${fullscreen ? " is-fullscreen" : ""}${fullscreen && !controlsVisible ? " is-controls-hidden" : ""}`}
      onPointerDownCapture={giveBackKeys}
    >
      <header className="audio-player-topbar">
        <BackButton
          label={fullscreen ? t("media.fullscreen.exit") : undefined}
          onClick={fullscreen ? toggleFullscreen : () => player().close()}
        />
        <div className="audio-player-title">
          <span><Headphones aria-hidden="true" />{t("media.player.audio")}</span>
          <strong title={title}>{title}</strong>
          <small>{item ? mediaItemName(item) : t("media.noItems")}</small>
        </div>
        <div className="audio-player-position" aria-live="polite">
          <strong>{items.length > 0 ? index + 1 : 0}</strong><span>/ {items.length}</span>
        </div>
      </header>

      <div
        className="audio-player-workspace"
        data-panel={drawerAway ? "hidden" : "shown"}
        data-drawer={fullscreen && floating ? "floating" : undefined}
        data-moved={panelMoved || detached ? "" : undefined}
      >
        <div
          ref={stageRef}
          className="audio-player-stage"
          onClick={(event) => {
            if (fullscreen && floating && isPicturePress(event)) hideFloating();
          }}
          onDoubleClick={(event) => {
            if (canFullscreen && isPicturePress(event)) toggleFullscreen();
          }}
        >
          <AudioStagePicture
            choice={pictures.choice}
            thumbnailUrl={thumbnailUrl}
            pictureUrl={pictureUrl}
            title={title}
            work={work ?? undefined}
            cover={ownCover}
            drift={pictures.drift}
            playing={current && playing}
            panelHidden={drawerAway}
            uncut={fullscreen}
          />
          <div className="audio-player-stage-controls">
            {subtitleOptions.length > 0 || packAction ? (
              <div className="audio-player-visual-menu audio-player-subtitle-menu">
                <MediaDockMenu
                  label={subtitleCombo ? `${subtitleLabel} (${formatCombo(subtitleCombo)})` : subtitleLabel}
                  icon={<Captions aria-hidden="true" />}
                  active={lineOn}
                  open={subtitleMenuOpen}
                  side="bottom"
                  onOpenChange={setSubtitleMenuOpen}
                >
                  {scriptOffered ? (
                    <>
                      <MediaDockMenuGroup labelKey="media.video.subtitles">{subtitleItems}</MediaDockMenuGroup>
                      <MediaDockMenuGroup labelKey="media.subtitles.script">
                        {JAPANESE_SCRIPTS.map((option) => (
                          <MediaDockMenuItem
                            key={option}
                            active={option === script}
                            label={t(SCRIPT_LABELS[option])}
                            keepOpen
                            onSelect={() => chooseScript(option)}
                          />
                        ))}
                      </MediaDockMenuGroup>
                      {packAction}
                    </>
                  ) : (
                    <>
                      {subtitleItems}
                      {packAction}
                    </>
                  )}
                </MediaDockMenu>
              </div>
            ) : null}
            <div className="audio-player-visual-menu">
              <MediaDockMenu
                label={t("media.visual.menu")}
                icon={<AudioLines aria-hidden="true" />}
                open={visualMenuOpen}
                side="bottom"
                onOpenChange={setVisualMenuOpen}
              >
                <MediaDockMenuGroup labelKey="media.visual.style">
                  {VISUAL_STYLES.map((style) => (
                    <MediaDockMenuItem
                      key={style}
                      active={style === visualStyle}
                      label={t(VISUAL_STYLE_LABELS[style])}
                      keepOpen
                      onSelect={() => {
                        setVisualStyle(style);
                        writeVisualStyle(style);
                      }}
                    />
                  ))}
                </MediaDockMenuGroup>
                <MediaDockMenuGroup labelKey="media.visual.color">
                  {VISUAL_COLORS.map((color) => (
                    <MediaDockMenuItem
                      key={color}
                      active={color === visualColor}
                      label={t(VISUAL_COLOR_LABELS[color])}
                      swatch={{
                        theme: "var(--color-primary)",
                        cover: cover ?? "var(--color-primary)",
                        white: "#ffffff",
                        ice: "#6fe3ff",
                        rainbow: RAINBOW_SWATCH,
                      }[color]}
                      keepOpen
                      onSelect={() => {
                        setVisualColor(color);
                        writeVisualColor(color);
                      }}
                    />
                  ))}
                </MediaDockMenuGroup>
              </MediaDockMenu>
            </div>
            {fullscreen ? null : (
              <button
                className="audio-player-stage-button audio-player-panel-toggle"
                type="button"
                aria-label={panelLabel}
                aria-expanded={!drawerAway}
                aria-controls={detached ? undefined : drawerId}
                aria-keyshortcuts={ariaKeyShortcuts(panelBindings)}
                title={panelKey ? `${panelLabel} (${formatCombo(panelKey)})` : panelLabel}
                onClick={togglePanel}
              >
                {detached ? (
                  <SquareArrowDownLeft aria-hidden="true" />
                ) : drawerAway ? (
                  <>
                    <PanelRightOpen className="is-wide" aria-hidden="true" />
                    <PanelBottomOpen className="is-narrow" aria-hidden="true" />
                  </>
                ) : (
                  <>
                    <PanelRightClose className="is-wide" aria-hidden="true" />
                    <PanelBottomClose className="is-narrow" aria-hidden="true" />
                  </>
                )}
              </button>
            )}
          </div>
          {stepping ? (
            <>
              <button
                className="audio-player-stage-button audio-player-picture-step is-previous"
                type="button"
                aria-label={t("media.pictures.previous")}
                title={t("media.pictures.previous")}
                onClick={() => stepPicture(-1)}
              >
                <ChevronLeft aria-hidden="true" />
              </button>
              <button
                className="audio-player-stage-button audio-player-picture-step is-next"
                type="button"
                aria-label={t("media.pictures.next")}
                title={t("media.pictures.next")}
                onClick={() => stepPicture(1)}
              >
                <ChevronRight aria-hidden="true" />
              </button>
            </>
          ) : null}
          <div className={`audio-player-view${visualStyle === "ring" ? " is-tall" : ""}`}>
            {lineOn ? (
              <AudioSubtitleLine
                rows={subtitleRows(
                  subtitleLine,
                  script,
                  subtitleLine.main?.cues[audio.showingText],
                  subtitleLine.japanese?.cues[audio.showingJapanese],
                )}
              />
            ) : null}
            <div className="audio-player-visualizer-stage">
              {item ? (
                <div
                  className={`audio-player-visualizer-layer${wholeTrack ? " is-active" : ""}`}
                  aria-hidden={!wholeTrack}
                  inert={!wholeTrack}
                >
                  <TrackWaveform
                    gateway={gateway}
                    sessionId={shownSessionId}
                    track={item}
                    resume={null}
                    visualStyle={visualStyle}
                    visualColor={visualColor}
                    coverColor={cover}
                    onStart={async (ordinal, positionSeconds) => {
                      if (current) player().selectOrdinal(ordinal, positionSeconds);
                    }}
                  />
                </div>
              ) : null}
              <div
                className={`audio-player-visualizer-layer is-live${wholeTrack ? "" : " is-active"}`}
                aria-hidden="true"
              >
                <LiveVisual
                  installationId={installation.id}
                  style={visualStyle}
                  color={visualColor}
                  cover={cover}
                  active={!wholeTrack}
                />
              </div>
            </div>
            {failure ? <div className="app-callout audio-player-error" role="alert">{failure}</div> : null}
          </div>
        </div>

        {detached ? null : (
          <AudioPlayerPanels
            id={drawerId}
            hidden={drawerHidden}
            items={items}
            item={item}
            current={current}
            tab={shared ? audio.tab : undefined}
            onTab={shared ? audio.setTab : undefined}
            onDetach={detach}
            tracks={shared ? audio.tracks : null}
            tracksActions={audio.tracksActions}
            pictures={{ pictures, thumbnailUrl, title, work: work ?? undefined, cover: ownCover }}
            text={shared && (audio.hasSubtitles || packOffer || madePanel) ? {
              lines: audio.lines,
              showing: audio.showingLine,
              onSeek: audio.seekToLine,
              otherVersion: audio.otherVersion,
              pack: packOffer,
              onGetPack: getPack,
              made: madePanel,
              source: audio.source,
              corrections: audio.corrections,
              onCorrect: audio.correctLine,
              onCloseNote: audio.closeCorrectionsNote,
              words: audio.words,
              onSaveWords: audio.saveWords,
            } : undefined}
          />
        )}
      </div>
      {keepChanges}
    </main>
  );
}

/**
 * The panel beside the stage, which slides away when hidden: the track list,
 * for a work with subtitles the lines of the track, the sound room and, for
 * a work with pictures of its own, the pictures as tabs. The track list is
 * first and is what the page opens on. Beside the tabs, the button that moves
 * the drawer into a window of its own (ADR 0113). The same drawer fills that
 * window.
 */
export function AudioPlayerPanels({
  id: drawerId,
  hidden = false,
  items,
  item,
  current,
  tab,
  onTab,
  onDetach,
  tracks = null,
  tracksActions,
  pictures,
  text,
}: {
  id?: string;
  hidden?: boolean;
  items: MediaSessionItem[];
  item: MediaSessionItem | null;
  /** Whether the player plays this work, so a track can be picked. */
  current: boolean;
  /** The tab shown, where the drawer's tab is kept outside it. */
  tab?: AudioDrawerTab;
  onTab?: (tab: AudioDrawerTab) => void;
  onDetach?: () => void;
  /** The work's files and the player's list, where they can be listed. */
  tracks?: AudioTracks | null;
  tracksActions?: AudioTracksActions;
  pictures?: ComponentProps<typeof AudioPicturesPanel>;
  /** The lines of the track, for a work with subtitles or a subtitle pack to get. */
  text?: Omit<ComponentProps<typeof AudioTextPanel>, "disabled">;
}) {
  const { t } = usePresentation();
  const [ownTab, setOwnTab] = useState<AudioDrawerTab>("tracks");
  const selected = tab ?? ownTab;
  const id = useId();
  const tabId = (value: AudioDrawerTab) => `${id}-tab-${value}`;
  const panelId = (value: AudioDrawerTab) => `${id}-panel-${value}`;
  const roomInUse = useDrawerPlayback(({ soundRoom }) => soundRoomInUse(soundRoom.settings) || soundRoom.sleepTimer !== "off");
  const pictureCount = pictures?.pictures.images.length ?? 0;
  const panels = AUDIO_DRAWER_TABS.filter((value) =>
    (value !== "pictures" || pictureCount > 0) && (value !== "text" || text !== undefined));
  const panel = panels.includes(selected) ? selected : "tracks";
  const detachLabel = t("media.panel.detach");

  const selectPanel = (next: AudioDrawerTab, focus: boolean) => {
    if (onTab) onTab(next);
    else setOwnTab(next);
    if (focus) document.getElementById(tabId(next))?.focus();
  };

  return (
    <aside id={drawerId} className="audio-player-queue" aria-labelledby={tabId(panel)} inert={hidden}>
      <div className="audio-player-tab-row">
        <AudioPlayerTabs
          tabs={panels}
          selected={panel}
          counts={{ tracks: items.length, pictures: pictureCount }}
          soundRoomInUse={roomInUse}
          tabId={tabId}
          panelId={panelId}
          onSelect={selectPanel}
        />
        {onDetach ? (
          <button
            className="audio-player-detach"
            type="button"
            aria-label={detachLabel}
            title={detachLabel}
            onClick={onDetach}
          >
            <SquareArrowOutUpRight aria-hidden="true" />
          </button>
        ) : null}
      </div>
      <div className="audio-player-panel" role="tabpanel" id={panelId(panel)} aria-labelledby={tabId(panel)}>
        {panel === "tracks" ? (
          <AudioTracksPanel items={items} item={item} current={current} tracks={tracks} actions={tracksActions} />
        ) : panel === "pictures" && pictures ? (
          <AudioPicturesPanel {...pictures} />
        ) : panel === "text" && text ? (
          <AudioTextPanel {...text} disabled={!current} />
        ) : (
          <SoundRoomPanel />
        )}
      </div>
    </aside>
  );
}

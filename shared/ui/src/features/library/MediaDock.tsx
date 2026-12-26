import {
  Captions,
  LoaderCircle,
  Maximize2,
  Minimize2,
  Music2,
  PanelRightClose,
  PanelRightOpen,
  Pause,
  PictureInPicture2,
  Play,
  Repeat,
  Repeat1,
  RotateCcw,
  RotateCw,
  Shuffle,
  SkipBack,
  SkipForward,
  SlidersVertical,
  Video,
  Volume2,
  VolumeX,
  X,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";

import { useKeyBindings } from "../../preferences/KeyBindingsProvider";
import { ariaKeyShortcuts, bindingsForAction, formatCombo } from "../../preferences/keyBindings";
import { usePresentation } from "../../preferences/PresentationProvider";
import { PLAYER_SKIP_SECONDS, VOLUME_STEP, clampPlaybackPosition, formatPlaybackTime } from "./audioPlayer";
import { EqualizerMenu, equalizerName } from "./EqualizerMenu";
import { useMediaPlayback } from "./MediaPlaybackProvider";
import { mediaItemName, nextRepeat, stepTarget } from "./mediaSession";
import { useMiniPlayer } from "./MiniPlayerProvider";
import { giveBackKeys } from "./playerKeys";
import { assetFailureMessageKey } from "./mediaAsset";
import type { MessageKey } from "../../preferences/preferences";
import {
  SUBTITLE_BACKGROUNDS,
  SUBTITLE_COLORS,
  SUBTITLE_OPACITIES,
  SUBTITLE_SIZES,
  type SubtitleStyle,
} from "./videoPlayerModel";
import {
  formatPlaybackRate,
  MediaDockMenu,
  MediaDockMenuAction,
  MediaDockMenuGroup,
  MediaDockMenuItem,
  MediaDockMenuToggle,
  PLAYBACK_RATES,
} from "./MediaDockMenu";
import type { MediaRepeatMode } from "./types";

export function MediaDock({
  shownPlayer,
  onOpenPlayer,
}: {
  /** The work whose player page is the page shown, if one is. */
  shownPlayer: string | null;
  onOpenPlayer: (installationId: string) => void;
}) {
  const { t } = usePresentation();
  const playback = useMediaPlayback();
  const { session, item } = playback;
  const { equalizer } = playback.soundRoom.settings;
  const miniPlayer = useMiniPlayer();
  const [openMenu, setOpenMenu] = useState<"subtitles" | "more" | null>(null);
  // The bar keeps the value under the pointer itself while pressed: the
  // player's position only follows the seek, and the press can blur the bar
  // (Chromium under GTK blurs the page on every press) before it is released.
  const [scrub, setScrub] = useState<number | null>(null);
  const pressRef = useRef({ pressed: false, moved: false, changed: false });
  const { bindings } = useKeyBindings();
  const muteBindings = bindingsForAction(bindings, "toggleMute");
  const fullscreenBindings = bindingsForAction(
    bindings,
    session?.action === "play_video" ? "videoFullscreen" : "audioFullscreen",
  );
  const panelBindings = bindingsForAction(bindings, "audioTogglePanel");
  const volumeRef = useRef(playback.volume);
  volumeRef.current = playback.volume;
  const setVolume = playback.setVolume;
  // The wheel over the volume control turns it, as over the video picture. A
  // listener of its own, since React's wheel handlers cannot stop the page
  // from scrolling; attached by the ref, since the control appears only once
  // a session plays.
  const volumeControl = useCallback((control: HTMLDivElement | null) => {
    if (!control) return undefined;
    const onWheel = (event: WheelEvent) => {
      if (event.deltaY === 0) return;
      event.preventDefault();
      setVolume(volumeRef.current + (event.deltaY < 0 ? VOLUME_STEP : -VOLUME_STEP));
    };
    control.addEventListener("wheel", onWheel, { passive: false });
    return () => control.removeEventListener("wheel", onWheel);
  }, [setVolume]);
  const setSubtitleStyle = (change: Partial<SubtitleStyle>) => {
    const display = playback.videoDisplay;
    if (display) display.setSubtitleStyle({ ...display.subtitleStyle, ...change });
  };
  const playerPosition = playback.positionSeconds;
  // After a release the bar shows the chosen point until the player reports
  // it, or gives up after a while, so it does not flash the old position.
  useEffect(() => {
    if (scrub === null || pressRef.current.pressed) return;
    if (Math.abs(playerPosition - scrub) <= 0.5) {
      setScrub(null);
      return;
    }
    const timer = window.setTimeout(() => setScrub(null), 2_000);
    return () => window.clearTimeout(timer);
  }, [playerPosition, scrub]);

  if (!session || !item) return null;

  const duration = playback.durationSeconds;
  const position = clampPlaybackPosition(scrub ?? playback.positionSeconds, duration);
  const percent = duration && duration > 0 ? (position / duration) * 100 : 0;
  const bufferedPercent = duration && duration > 0
    ? Math.min(100, (playback.bufferedSeconds / duration) * 100)
    : 0;
  const index = playback.items.findIndex((candidate) => candidate.ordinal === item.ordinal);
  const isVideo = session.action === "play_video";
  const mini = miniPlayer?.available && !isVideo ? miniPlayer : null;
  const canStep = (direction: -1 | 1) => (
    stepTarget(playback.items, item.ordinal, direction, session.repeatMode) !== undefined
  );
  const commitScrub = (value: number) => {
    if (!pressRef.current.changed) return;
    pressRef.current.changed = false;
    setScrub(value);
    playback.seek(value);
  };
  // In fullscreen the dock lies over the picture and leaves with the player's
  // controls.
  const audioDisplay = playback.audioDisplay;
  const display = playback.videoDisplay ?? audioDisplay;
  const overlay = display?.fullscreen === true;
  const hidden = overlay && !display.controlsVisible;
  // Off the audio page the bar has no display to show, but the control still
  // applies: it keeps its place, disabled. On its own page none means the
  // webview has no full screen.
  const mayShowFullscreen = display !== null || shownPlayer !== session.installationId;
  const fullscreenLabel = t(overlay ? "media.fullscreen.exit" : "media.fullscreen.enter");
  const audioPanel = overlay ? audioDisplay?.panel ?? null : null;
  const panelLabel = t(audioPanel?.shown ? "media.panel.hide" : "media.panel.show");
  const nowPlaying = (
    <>
      <span className="media-dock-art" aria-hidden="true">
        {isVideo
          ? <Video fill="currentColor" />
          : playback.loading
            ? <LoaderCircle className="app-spin" />
            : <Music2 />}
      </span>
      <span className="media-dock-copy">
        <strong title={mediaItemName(item)}>{mediaItemName(item)}</strong>
        <small>{t(isVideo ? "media.videoPosition" : "media.trackPosition", {
          position: index + 1,
          total: playback.items.length,
        })}</small>
      </span>
    </>
  );
  return (
    <section
      className={`media-dock${overlay ? " is-overlay" : ""}${hidden ? " is-hidden" : ""}`}
      aria-label={t("media.dock")}
      onPointerDownCapture={giveBackKeys}
    >
      {shownPlayer === session.installationId ? (
        <div className="media-dock-now">{nowPlaying}</div>
      ) : (
        <button
          type="button"
          className="media-dock-now"
          title={t("media.openPlayer")}
          onClick={() => onOpenPlayer(session.installationId)}
        >
          {nowPlaying}
        </button>
      )}

      <div className="media-dock-transport">
        <button
          type="button"
          aria-pressed={session.shuffle}
          title={t("media.shuffle")}
          aria-label={t("media.shuffle")}
          disabled={playback.items.length <= 1}
          onClick={() => playback.setShuffle(!session.shuffle)}
        >
          <Shuffle aria-hidden="true" />
        </button>
        <button
          type="button"
          title={t("media.previous")}
          aria-label={t("media.previous")}
          disabled={!canStep(-1)}
          onClick={() => playback.step(-1)}
        >
          <SkipBack fill="currentColor" aria-hidden="true" />
        </button>
        <button
          type="button"
          title={t("media.skipBackward")}
          aria-label={t("media.skipBackward")}
          onClick={() => playback.skip(-PLAYER_SKIP_SECONDS)}
        >
          <RotateCcw aria-hidden="true" />
        </button>
        <button
          className="media-dock-play"
          type="button"
          aria-label={t(playback.loading && isVideo
            ? "media.video.loading"
            : playback.playing
              ? "media.pause"
              : "media.play")}
          disabled={playback.loading}
          onClick={playback.toggle}
        >
          {playback.loading
            ? <LoaderCircle className="app-spin" aria-hidden="true" />
            : playback.playing
              ? <Pause fill="currentColor" aria-hidden="true" />
              : <Play fill="currentColor" aria-hidden="true" />}
        </button>
        <button
          type="button"
          title={t("media.skipForward")}
          aria-label={t("media.skipForward")}
          onClick={() => playback.skip(PLAYER_SKIP_SECONDS)}
        >
          <RotateCw aria-hidden="true" />
        </button>
        <button
          type="button"
          title={t("media.next")}
          aria-label={t("media.next")}
          disabled={!canStep(1)}
          onClick={() => playback.step(1)}
        >
          <SkipForward fill="currentColor" aria-hidden="true" />
        </button>
        <button
          type="button"
          aria-pressed={session.repeatMode !== "off"}
          title={t(repeatLabelKey(session.repeatMode))}
          aria-label={t(repeatLabelKey(session.repeatMode))}
          onClick={() => playback.setRepeatMode(nextRepeat(session.repeatMode))}
        >
          {session.repeatMode === "one"
            ? <Repeat1 aria-hidden="true" />
            : <Repeat aria-hidden="true" />}
        </button>
      </div>

      <div className="media-dock-scrub">
        <span>{formatPlaybackTime(position)}</span>
        <input
          className="media-dock-rail"
          type="range"
          min={0}
          max={duration ?? 0}
          step={0.1}
          value={position}
          disabled={!duration || duration <= 0}
          aria-label={t("media.seek")}
          aria-valuetext={formatPlaybackTime(position)}
          style={{
            "--media-dock-progress": `${percent}%`,
            "--media-dock-buffered": `${bufferedPercent}%`,
          } as CSSProperties}
          onPointerDown={() => {
            pressRef.current = { pressed: true, moved: false, changed: false };
          }}
          onPointerMove={() => {
            if (pressRef.current.pressed) pressRef.current.moved = true;
          }}
          onPointerCancel={() => {
            pressRef.current.pressed = false;
            setScrub(null);
          }}
          onInput={(event) => {
            const value = Number(event.currentTarget.value);
            pressRef.current.changed = true;
            setScrub(value);
            if (pressRef.current.pressed && pressRef.current.moved) playback.seek(value, false);
          }}
          onPointerUp={(event) => {
            pressRef.current.pressed = false;
            commitScrub(Number(event.currentTarget.value));
          }}
          onKeyUp={(event) => commitScrub(Number(event.currentTarget.value))}
          onBlur={(event) => {
            if (!pressRef.current.pressed) commitScrub(Number(event.currentTarget.value));
          }}
        />
        <span>{formatPlaybackTime(duration)}</span>
      </div>

      <div className="media-dock-actions">
        {playback.videoDisplay?.subtitles.length ? (
          <MediaDockMenu
            active={playback.videoDisplay.subtitleTrack !== null}
            icon={<Captions aria-hidden="true" />}
            label={t("media.video.subtitles")}
            open={openMenu === "subtitles"}
            gap={MENU_GAP}
            onOpenChange={(open) => setOpenMenu(open ? "subtitles" : null)}
          >
            <MediaDockMenuGroup labelKey="media.video.subtitles">
              <MediaDockMenuItem
                active={playback.videoDisplay.subtitleTrack === null}
                label={t("media.video.subtitlesOff")}
                onSelect={() => playback.videoDisplay?.setSubtitle(null)}
              />
              {playback.videoDisplay.subtitles.map((subtitle) => (
                <MediaDockMenuItem
                  active={playback.videoDisplay?.subtitleTrack === subtitle.index}
                  key={`${subtitle.index}:${subtitle.label}`}
                  label={subtitle.label}
                  onSelect={() => playback.videoDisplay?.setSubtitle(subtitle.index)}
                />
              ))}
            </MediaDockMenuGroup>
            <MediaDockMenuGroup labelKey="media.video.subtitleSize">
              {SUBTITLE_SIZES.map((size) => (
                <MediaDockMenuItem
                  active={playback.videoDisplay?.subtitleStyle.size === size}
                  key={size}
                  keepOpen
                  label={`${Math.round(size * 100)}%`}
                  onSelect={() => setSubtitleStyle({ size })}
                />
              ))}
            </MediaDockMenuGroup>
            <MediaDockMenuGroup labelKey="media.video.subtitleColor">
              {SUBTITLE_COLORS.map((color) => (
                <MediaDockMenuItem
                  active={playback.videoDisplay?.subtitleStyle.color === color}
                  key={color}
                  keepOpen
                  label={t(subtitleColorKey(color))}
                  swatch={SUBTITLE_SWATCHES[color]}
                  onSelect={() => setSubtitleStyle({ color })}
                />
              ))}
            </MediaDockMenuGroup>
            <MediaDockMenuGroup labelKey="media.video.subtitleOpacity">
              {SUBTITLE_OPACITIES.map((opacity) => (
                <MediaDockMenuItem
                  active={playback.videoDisplay?.subtitleStyle.opacity === opacity}
                  key={opacity}
                  keepOpen
                  label={`${Math.round(opacity * 100)}%`}
                  onSelect={() => setSubtitleStyle({ opacity })}
                />
              ))}
            </MediaDockMenuGroup>
            <MediaDockMenuGroup labelKey="media.video.subtitleBackground">
              {SUBTITLE_BACKGROUNDS.map((background) => (
                <MediaDockMenuItem
                  active={playback.videoDisplay?.subtitleStyle.background === background}
                  key={background}
                  keepOpen
                  label={background === 0 ? t("media.video.subtitleBackgroundNone") : `${Math.round(background * 100)}%`}
                  onSelect={() => setSubtitleStyle({ background })}
                />
              ))}
            </MediaDockMenuGroup>
          </MediaDockMenu>
        ) : null}
        {audioPanel ? (
          <button
            type="button"
            title={titleWithKey(panelLabel, panelBindings[0])}
            aria-label={panelLabel}
            aria-keyshortcuts={ariaKeyShortcuts(panelBindings)}
            aria-expanded={audioPanel.shown}
            aria-controls={audioPanel.id}
            onClick={() => audioPanel.toggle()}
          >
            {audioPanel.shown
              ? <PanelRightClose aria-hidden="true" />
              : <PanelRightOpen aria-hidden="true" />}
          </button>
        ) : null}
        {isVideo && !playback.videoDisplay?.canEqualize ? null : (
          <div className="media-dock-menu media-dock-equalizer">
            <EqualizerMenu
              gap={MENU_GAP}
              label={t("media.equalizer.now", { name: equalizerName(equalizer, t) })}
            >
              <SlidersVertical aria-hidden="true" />
            </EqualizerMenu>
          </div>
        )}
        <MediaDockMenu
          className="media-dock-more"
          label={t("media.menu.more")}
          open={openMenu === "more"}
          gap={MENU_GAP}
          onOpenChange={(open) => setOpenMenu(open ? "more" : null)}
        >
          <MediaDockMenuGroup labelKey="media.menu.speed">
            {PLAYBACK_RATES.map((rate) => (
              <MediaDockMenuItem
                active={playback.playbackRate === rate}
                key={rate}
                label={formatPlaybackRate(rate)}
                onSelect={() => playback.setPlaybackRate(rate)}
              />
            ))}
          </MediaDockMenuGroup>
          {mini ? (
            <MediaDockMenuToggle
              label={t("media.miniPlayer.whenMinimized")}
              checked={mini.whenMinimized}
              onToggle={mini.setWhenMinimized}
            />
          ) : null}
          {playback.videoDisplay ? (
            <MediaDockMenuGroup labelKey="media.video.fit">
              <MediaDockMenuItem
                active={playback.videoDisplay.fit !== "cover"}
                label={t("media.video.fitContain")}
                onSelect={() => playback.videoDisplay?.setFit("contain")}
              />
              <MediaDockMenuItem
                active={playback.videoDisplay.fit === "cover"}
                label={t("media.video.fitCover")}
                onSelect={() => playback.videoDisplay?.setFit("cover")}
              />
            </MediaDockMenuGroup>
          ) : null}
          {playback.videoDisplay ? (
            <MediaDockMenuToggle
              label={t("media.video.backgroundAmbient")}
              checked={playback.videoDisplay.ambient}
              onToggle={(enabled) => playback.videoDisplay?.setAmbient(enabled)}
            />
          ) : null}
          {display ? (
            <MediaDockMenuAction label={fullscreenLabel} onSelect={() => display.toggleFullscreen()} />
          ) : null}
        </MediaDockMenu>
        <div className="media-dock-volume" ref={volumeControl}>
          <span className="media-dock-hint-anchor">
            <button
              type="button"
              className="media-dock-volume-toggle"
              aria-label={t(playback.volume > 0 ? "media.video.mute" : "media.video.unmute")}
              aria-keyshortcuts={ariaKeyShortcuts(muteBindings)}
              aria-pressed={playback.volume <= 0}
              onClick={() => playback.toggleMute()}
            >
              {playback.volume > 0 ? <Volume2 aria-hidden="true" /> : <VolumeX aria-hidden="true" />}
            </button>
            {/* The hover hint YouTube shows: the action in the user's language and its key. */}
            <span className="media-dock-hint" aria-hidden="true">
              {t(playback.volume > 0 ? "media.video.mute" : "media.video.unmute")}
              {muteBindings[0] ? <kbd>{formatCombo(muteBindings[0])}</kbd> : null}
            </span>
          </span>
          <input
            type="range"
            min={0}
            max={1}
            step={0.01}
            value={playback.volume}
            aria-label={t("media.volume")}
            onChange={(event) => playback.setVolume(Number(event.target.value))}
          />
        </div>
        {mayShowFullscreen ? (
          <button
            type="button"
            title={display ? titleWithKey(fullscreenLabel, fullscreenBindings[0]) : fullscreenLabel}
            aria-label={fullscreenLabel}
            aria-keyshortcuts={display ? ariaKeyShortcuts(fullscreenBindings) : undefined}
            disabled={!display}
            onClick={() => display?.toggleFullscreen()}
          >
            {overlay
              ? <Minimize2 aria-hidden="true" />
              : <Maximize2 aria-hidden="true" />}
          </button>
        ) : null}
        {mini ? (
          <button
            type="button"
            title={t("media.miniPlayer.open")}
            aria-label={t("media.miniPlayer.open")}
            onClick={() => {
              if (overlay && audioDisplay) void audioDisplay.leaveFullscreen().then(mini.open);
              else mini.open();
            }}
          >
            <PictureInPicture2 aria-hidden="true" />
          </button>
        ) : null}
        {playback.videoDisplay?.canPictureInPicture ? (
          <button
            type="button"
            title={t("media.video.pictureInPicture")}
            aria-label={t("media.video.pictureInPicture")}
            onClick={() => playback.videoDisplay?.togglePictureInPicture()}
          >
            <PictureInPicture2 aria-hidden="true" />
          </button>
        ) : null}
        <button
          className="media-dock-close"
          type="button"
          title={t("media.closePlayer")}
          aria-label={t("media.closePlayer")}
          onClick={playback.close}
        >
          <X aria-hidden="true" />
        </button>
      </div>

      {playback.failure || playback.videoDisplay?.subtitleError
        ? <p className="media-dock-error" role="alert">{t(playback.failure
          ? assetFailureMessageKey(playback.failure)
          : "media.video.subtitleFailed")}</p>
        : null}
    </section>
  );
}

function titleWithKey(label: string, combo: string | undefined): string {
  return combo ? `${label} (${formatCombo(combo)})` : label;
}

/** Clear of the seek line above the buttons, so it stays in reach while a menu is open. */
const MENU_GAP = 26;

const SUBTITLE_SWATCHES: Record<SubtitleStyle["color"], string> = {
  white: "#ffffff",
  yellow: "#ffe44d",
  cyan: "#7fe9ff",
};

function subtitleColorKey(color: SubtitleStyle["color"]): MessageKey {
  if (color === "yellow") return "media.video.subtitleColorYellow";
  if (color === "cyan") return "media.video.subtitleColorCyan";
  return "media.video.subtitleColorWhite";
}

function repeatLabelKey(mode: MediaRepeatMode) {
  if (mode === "all") return "media.repeatAll" as const;
  if (mode === "one") return "media.repeatOne" as const;
  return "media.repeatOff" as const;
}

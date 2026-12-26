import { useCallback, useEffect, useRef, useState, type RefObject } from "react";

import {
  anySoundOn,
  countDownSleepTimer,
  sleepFadeGain,
  sleepTimerMilliseconds,
  trackRemainingSeconds,
  voiceIsNeutral,
  type SleepTimerChoice,
  type SoundRoomSettings,
} from "./soundRoom";
import { openSoundRoomAudio, type SoundRoomAudio } from "./soundRoomAudio";

/** A graph nothing sounds through is suspended, or closed, once the background has faded. */
const IDLE_MS = 900;
/** The longest the voice waits for a suspended graph before it starts anyway. */
const RESUME_WAIT_MS = 300;
const SLEEP_TICK_MS = 250;

/** Whether this engine has Web Audio; without it only the sleep timer works. */
export function soundRoomAvailable(): boolean {
  return typeof globalThis.AudioContext === "function";
}

export interface SoundRoomEngine {
  analyser: AnalyserNode | null;
  /**
   * Before the voice starts: takes the element when the voice needs the graph,
   * and wakes a suspended graph. Null when there is nothing to wait for.
   */
  prepareToPlay: () => Promise<void> | null;
  /**
   * At a track change (`always` false) or when the player closes (`always`
   * true): lets go of the element when nothing needs the voice in the graph.
   * True when it did, and the caller must give the player a fresh element.
   */
  release: (always: boolean) => boolean;
  setMaster: (level: number) => void;
}

/**
 * The plain path stays the rule: no graph exists while every setting is at
 * its default and no live visual shows. The graph is made when a background
 * sound plays or the voice needs it, runs only while something sounds through
 * it, and is closed once nothing will.
 */
export function useSoundRoomEngine({
  audioRef,
  settings,
  analyserWanted,
  sessionOpen,
  bedOpen,
  intendsToPlay,
  playing,
  levelRef,
}: {
  audioRef: RefObject<HTMLMediaElement | null>;
  settings: SoundRoomSettings;
  analyserWanted: boolean;
  sessionOpen: boolean;
  /** The background may play: a session wants to play and nothing failed. */
  bedOpen: boolean;
  intendsToPlay: boolean;
  playing: boolean;
  levelRef: RefObject<number>;
}): SoundRoomEngine {
  const audioApiRef = useRef<SoundRoomAudio | null>(null);
  const idleRef = useRef<number | null>(null);
  const [analyser, setAnalyser] = useState<AnalyserNode | null>(null);
  const voiceWanted = analyserWanted || !voiceIsNeutral(settings);
  const bedWanted = bedOpen && anySoundOn(settings);
  const latestRef = useRef({ settings, voiceWanted, bedOpen });
  latestRef.current = { settings, voiceWanted, bedOpen };

  const open = useCallback((): SoundRoomAudio | null => {
    if (audioApiRef.current) return audioApiRef.current;
    if (!soundRoomAvailable()) return null;
    try {
      audioApiRef.current = openSoundRoomAudio(new AudioContext());
    } catch {
      return null;
    }
    return audioApiRef.current;
  }, []);

  const capture = useCallback((): SoundRoomAudio | null => {
    const element = audioRef.current;
    if (!element) return null;
    const audio = open();
    if (!audio) return null;
    if (!audio.captured()) {
      try {
        audio.capture(element);
      } catch {
        return null;
      }
    }
    audio.apply(latestRef.current.settings, { bed: latestRef.current.bedOpen, master: levelRef.current });
    return audio;
  }, [audioRef, levelRef, open]);

  useEffect(() => {
    let audio = audioApiRef.current;
    if (!audio && bedWanted) audio = open();
    if (voiceWanted && playing && !audio?.captured()) audio = capture() ?? audio;
    if (!audio) {
      setAnalyser(null);
      return;
    }
    audio.apply(settings, { bed: bedOpen, master: levelRef.current });
    setAnalyser(analyserWanted && audio.captured() ? audio.analyser : null);
    if (idleRef.current !== null) {
      window.clearTimeout(idleRef.current);
      idleRef.current = null;
    }
    if (bedWanted || (audio.captured() && intendsToPlay)) {
      if (audio.context.state !== "running") void audio.context.resume().catch(() => undefined);
      return;
    }
    const idle = audio;
    idleRef.current = window.setTimeout(() => {
      idleRef.current = null;
      if (audioApiRef.current !== idle) return;
      if (!idle.captured() && (!sessionOpen || !anySoundOn(latestRef.current.settings))) {
        idle.dispose();
        audioApiRef.current = null;
        setAnalyser(null);
      } else if (idle.context.state === "running") {
        void idle.context.suspend().catch(() => undefined);
      }
    }, IDLE_MS);
  }, [
    analyserWanted, bedOpen, bedWanted, capture, intendsToPlay, levelRef, open, playing, sessionOpen, settings,
    voiceWanted,
  ]);

  useEffect(() => () => {
    if (idleRef.current !== null) window.clearTimeout(idleRef.current);
    audioApiRef.current?.dispose();
    audioApiRef.current = null;
  }, []);

  const prepareToPlay = useCallback((): Promise<void> | null => {
    const audio = latestRef.current.voiceWanted ? capture() : audioApiRef.current;
    if (!audio?.captured() || audio.context.state === "running") return null;
    return Promise.race([
      audio.context.resume().catch(() => undefined),
      new Promise<void>((resolve) => window.setTimeout(resolve, RESUME_WAIT_MS)),
    ]);
  }, [capture]);

  const release = useCallback((always: boolean): boolean => {
    const audio = audioApiRef.current;
    if (!audio?.captured()) return false;
    if (!always && latestRef.current.voiceWanted) {
      audio.settle();
      return false;
    }
    audio.releaseElement();
    setAnalyser(null);
    return true;
  }, []);

  const setMaster = useCallback((level: number) => {
    audioApiRef.current?.setMaster(level);
  }, []);

  return { analyser, prepareToPlay, release, setMaster };
}

export interface SleepTimer {
  choice: SleepTimerChoice;
  /** Whole seconds left of a minutes timer; null for "End of track" and off. */
  remainingSeconds: number | null;
  choiceRef: RefObject<SleepTimerChoice>;
  /** The listener's choice: starts the count again and brings the level back. */
  choose: (choice: SleepTimerChoice) => void;
  /** The timer ended: off, and the level stays down until playback starts again. */
  expire: () => void;
}

/**
 * Counts playing time only. In the last 30 seconds it reports a falling
 * level through `onFade`; when the minutes run out it calls `onElapsed`.
 * "End of track" fades by the current track's time left; the player stops it
 * when the track ends.
 */
export function useSleepTimer({
  playing,
  audioRef,
  onFade,
  onElapsed,
}: {
  playing: boolean;
  audioRef: RefObject<HTMLAudioElement | null>;
  onFade: (gain: number) => void;
  onElapsed: () => void;
}): SleepTimer {
  const [choice, setChoice] = useState<SleepTimerChoice>("off");
  const [remainingSeconds, setRemainingSeconds] = useState<number | null>(null);
  const choiceRef = useRef<SleepTimerChoice>("off");
  const remainingRef = useRef<number | null>(null);
  const handlersRef = useRef({ onFade, onElapsed });
  handlersRef.current = { onFade, onElapsed };

  const set = useCallback((next: SleepTimerChoice) => {
    choiceRef.current = next;
    remainingRef.current = sleepTimerMilliseconds(next);
    setChoice(next);
    setRemainingSeconds(remainingRef.current === null ? null : Math.ceil(remainingRef.current / 1_000));
  }, []);

  const choose = useCallback((next: SleepTimerChoice) => {
    set(next);
    handlersRef.current.onFade(1);
  }, [set]);

  const expire = useCallback(() => set("off"), [set]);

  useEffect(() => {
    if (choice === "off" || !playing) return undefined;
    let last = performance.now();
    const timer = window.setInterval(() => {
      const now = performance.now();
      const played = now - last;
      last = now;
      if (choiceRef.current === "endOfTrack") {
        const element = audioRef.current;
        const remaining = element
          ? trackRemainingSeconds(
            element.currentTime,
            Number.isFinite(element.duration) ? element.duration : null,
            element.playbackRate,
          )
          : null;
        handlersRef.current.onFade(sleepFadeGain(remaining));
        return;
      }
      const remaining = countDownSleepTimer(remainingRef.current ?? 0, played);
      remainingRef.current = remaining;
      setRemainingSeconds(Math.ceil(remaining / 1_000));
      handlersRef.current.onFade(sleepFadeGain(remaining / 1_000));
      if (remaining <= 0) {
        expire();
        handlersRef.current.onElapsed();
      }
    }, SLEEP_TICK_MS);
    return () => window.clearInterval(timer);
  }, [audioRef, choice, expire, playing]);

  return { choice, remainingSeconds, choiceRef, choose, expire };
}

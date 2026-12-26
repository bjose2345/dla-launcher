import { ChevronRight } from "lucide-react";
import { useId } from "react";

import { usePresentation } from "../../preferences/PresentationProvider";
import type { MessageKey } from "../../preferences/preferences";
import { formatPlaybackTime } from "./audioPlayer";
import { EqualizerMenu, equalizerName } from "./EqualizerMenu";
import { useDrawerPlayback } from "./drawerPlayback";
import {
  SLEEP_TIMER_CHOICES,
  SOUND_GROUPS,
  SOUND_LABELS,
  trackRemainingSeconds,
  type SleepTimerChoice,
} from "./soundRoom";

const VOICE_STEP = 0.05;

function percent(value: number): number {
  return Math.round(Math.abs(value) * 100);
}

/** One of the voice's two sliders: -1 to 1 with its ends named and a mark in the middle. */
function VoiceSlider({
  label,
  start,
  end,
  value,
  valueText,
  disabled,
  onChange,
}: {
  label: string;
  start: string;
  end: string;
  value: number;
  valueText: string;
  disabled: boolean;
  onChange: (value: number) => void;
}) {
  const id = useId();
  return (
    <div className="audio-sound-room-voice">
      <label htmlFor={id}>{label}</label>
      <div className="audio-sound-room-scale">
        <span aria-hidden="true">{start}</span>
        <input
          id={id}
          type="range"
          min={-1}
          max={1}
          step={VOICE_STEP}
          value={value}
          list={`${id}-centre`}
          aria-valuetext={valueText}
          disabled={disabled}
          onChange={(event) => onChange(Number(event.currentTarget.value))}
        />
        <span aria-hidden="true">{end}</span>
      </div>
      <datalist id={`${id}-centre`}>
        <option value={0} />
      </datalist>
    </div>
  );
}

function sleepLabelKey(choice: SleepTimerChoice): MessageKey {
  if (choice === "off") return "common.off";
  if (choice === "endOfTrack") return "media.soundRoom.sleepEndOfTrack";
  return "media.soundRoom.sleepMinutes";
}

/**
 * The sound room tab of the audio player (ADR 0108): background sounds, the
 * voice's balance and tone, and a sleep timer. Everything lives in the
 * player, so it goes on in the dock when this page closes.
 */
export function SoundRoomPanel() {
  const { t } = usePresentation();
  const room = useDrawerPlayback((playback) => playback.soundRoom);
  const id = useId();
  const unavailable = !room.available;
  const { balance, tone, equalizer } = room.settings;

  const trackLeft = useDrawerPlayback(({ positionSeconds, durationSeconds, playbackRate, soundRoom }) => {
    const seconds = soundRoom.sleepTimer === "endOfTrack"
      ? trackRemainingSeconds(positionSeconds, durationSeconds, playbackRate)
      : null;
    return seconds === null ? null : formatPlaybackTime(seconds);
  });
  const sleepStatus = trackLeft !== null
    ? t("media.soundRoom.sleepAtEnd", { time: trackLeft })
    : room.sleepRemainingSeconds !== null
      ? t("media.soundRoom.sleepLeft", { time: formatPlaybackTime(room.sleepRemainingSeconds) })
      : null;

  return (
    <div className="audio-sound-room">
      {unavailable ? <p className="audio-sound-room-note">{t("media.soundRoom.unavailable")}</p> : null}

      <section className="audio-sound-room-section" aria-labelledby={`${id}-background`}>
        <h3 id={`${id}-background`}>{t("media.soundRoom.background")}</h3>
        {SOUND_GROUPS.map((group, index) => {
          const groupId = `${id}-group-${index}`;
          return (
            <div className="audio-sound-room-group" role="group" aria-labelledby={groupId} key={group.label}>
              <h4 id={groupId}>{t(group.label)}</h4>
              {group.sounds.map((sound) => {
                const setting = room.settings.sounds[sound];
                const name = t(SOUND_LABELS[sound]);
                const switchId = `${id}-${sound}`;
                return (
                  <div className="audio-sound-room-sound" key={sound}>
                    <button
                      id={switchId}
                      className="audio-sound-room-switch"
                      type="button"
                      role="switch"
                      aria-checked={setting.on}
                      disabled={unavailable}
                      onClick={() => room.setSound(sound, { on: !setting.on })}
                    >
                      <span className="app-switch-track" aria-hidden="true" />
                    </button>
                    <label className="audio-sound-room-name" htmlFor={switchId}>{name}</label>
                    <input
                      type="range"
                      min={0}
                      max={1}
                      step={0.05}
                      value={setting.volume}
                      aria-label={t("media.soundRoom.soundVolume", { sound: name })}
                      aria-valuetext={t("media.soundRoom.percent", { percent: percent(setting.volume) })}
                      disabled={unavailable}
                      onChange={(event) => room.setSound(sound, { volume: Number(event.currentTarget.value) })}
                    />
                  </div>
                );
              })}
            </div>
          );
        })}
      </section>

      <section className="audio-sound-room-section" aria-labelledby={`${id}-voice`}>
        <h3 id={`${id}-voice`}>{t("media.soundRoom.voice")}</h3>
        <EqualizerMenu className="audio-sound-room-equalizer" align="start">
          <span>{t("media.equalizer.now", { name: equalizerName(equalizer, t) })}</span>
          <ChevronRight aria-hidden="true" />
        </EqualizerMenu>
        <VoiceSlider
          label={t("media.soundRoom.balance")}
          start={t("media.soundRoom.balanceLeft")}
          end={t("media.soundRoom.balanceRight")}
          value={balance}
          valueText={balance === 0
            ? t("media.soundRoom.balanceCenter")
            : t(balance < 0 ? "media.soundRoom.balanceToLeft" : "media.soundRoom.balanceToRight", {
              percent: percent(balance),
            })}
          disabled={unavailable}
          onChange={room.setBalance}
        />
        <VoiceSlider
          label={t("media.soundRoom.tone")}
          start={t("media.soundRoom.toneSoft")}
          end={t("media.soundRoom.toneBright")}
          value={tone}
          valueText={tone === 0
            ? t("media.soundRoom.toneNeutral")
            : t(tone < 0 ? "media.soundRoom.toneSofter" : "media.soundRoom.toneBrighter", { percent: percent(tone) })}
          disabled={unavailable}
          onChange={room.setTone}
        />
      </section>

      <section className="audio-sound-room-section" aria-labelledby={`${id}-sleep`}>
        <h3 id={`${id}-sleep`}>{t("media.soundRoom.sleep")}</h3>
        <div className="audio-sound-room-chips" role="group" aria-labelledby={`${id}-sleep`}>
          {SLEEP_TIMER_CHOICES.map((choice) => {
            const active = room.sleepTimer === choice;
            return (
              <button
                className={`audio-sound-room-chip${active ? " is-active" : ""}`}
                type="button"
                key={choice}
                aria-pressed={active}
                onClick={() => room.setSleepTimer(choice)}
              >
                {t(sleepLabelKey(choice), typeof choice === "number" ? { minutes: choice } : undefined)}
              </button>
            );
          })}
        </div>
        {sleepStatus ? <p className="audio-sound-room-status">{sleepStatus}</p> : null}
      </section>
    </div>
  );
}

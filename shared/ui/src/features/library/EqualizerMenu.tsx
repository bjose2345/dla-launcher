import { Check, ChevronLeft } from "lucide-react";
import {
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";

import { AnchoredPopover, type AnchoredPopoverAlign } from "../../app/AnchoredPopover";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { MessageKey } from "../../preferences/preferences";
import { useDrawerPlayback } from "./drawerPlayback";
import {
  EQUALIZER_BANDS,
  EQUALIZER_GROUPS,
  EQUALIZER_LABELS,
  EQUALIZER_RANGE_DB,
  EQUALIZER_STEP_DB,
  FLAT_GAINS,
  choiceGains,
  equalizerPath,
  heardGains,
  type EqualizerChange,
  type EqualizerChoice,
  type EqualizerGains,
  type EqualizerSettings,
} from "./equalizer";

type Translate = (key: MessageKey, values?: Record<string, string | number>) => string;

/** What the equalizer does now, in one word: its choice, or off. */
export function equalizerName(settings: EqualizerSettings, t: Translate): string {
  return t(settings.on && settings.choice ? EQUALIZER_LABELS[settings.choice] : "common.off");
}

export function EqualizerCurve({ gains, width, height, rangeDb }: {
  gains: EqualizerGains;
  width: number;
  height: number;
  rangeDb: number;
}) {
  const path = useMemo(() => equalizerPath(gains, width, height, rangeDb), [gains, height, rangeDb, width]);
  return (
    <svg className="equalizer-curve" viewBox={`0 0 ${width} ${height}`} aria-hidden="true">
      <path className="is-middle" d={`M0 ${height / 2}H${width}`} />
      <path d={path} />
    </svg>
  );
}

/**
 * The equalizer's button and the popover it opens (ADR 0126): the presets as
 * one radio group, and behind Custom its ten sliders. It stays open while the
 * listener tries one choice after another.
 */
export function EqualizerMenu({ className, label, align = "end", gap, children }: {
  className?: string;
  /** Names the button where its content does not. */
  label?: string;
  align?: AnchoredPopoverAlign;
  gap?: number;
  children: ReactNode;
}) {
  const { t } = usePresentation();
  const room = useDrawerPlayback((playback) => playback.soundRoom);
  const { equalizer } = room.settings;
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const byKeyboardRef = useRef(false);
  const close = () => {
    const focused = document.activeElement;
    if ((byKeyboardRef.current && focused === document.body) || panelRef.current?.contains(focused)) {
      triggerRef.current?.focus();
    }
    setOpen(false);
  };

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className={`${className ?? ""}${equalizer.on ? " is-active" : ""}`.trim() || undefined}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={label}
        title={room.available ? label : t("media.soundRoom.unavailable")}
        disabled={!room.available}
        onClick={(event) => {
          byKeyboardRef.current = event.detail === 0;
          setOpen(!open);
        }}
      >
        {children}
      </button>
      {open ? (
        <AnchoredPopover
          anchorRef={triggerRef}
          className="media-dock-menu-panel equalizer-panel"
          role="dialog"
          ariaLabel={t("media.equalizer.title")}
          side="top"
          align={align}
          gap={gap}
          maximumWidth={320}
          onClose={close}
        >
          <EqualizerPanel
            panelRef={panelRef}
            focusFirst={byKeyboardRef.current}
            equalizer={equalizer}
            onChange={room.changeEqualizer}
          />
        </AnchoredPopover>
      ) : null}
    </>
  );
}

function EqualizerPanel({ panelRef, focusFirst, equalizer, onChange }: {
  panelRef: RefObject<HTMLDivElement | null>;
  focusFirst: boolean;
  equalizer: EqualizerSettings;
  onChange: (change: EqualizerChange) => void;
}) {
  const { t } = usePresentation();
  const [sliders, setSliders] = useState(false);
  const takesFocusRef = useRef(focusFirst);
  useEffect(() => {
    if (!takesFocusRef.current) return;
    panelRef.current?.querySelector<HTMLElement>('.equalizer-back, [role="radio"][tabindex="0"]')?.focus();
  }, [panelRef, sliders]);
  const show = (next: boolean, byKeyboard: boolean) => {
    takesFocusRef.current = byKeyboard;
    setSliders(next);
  };

  return (
    <div ref={panelRef} className="equalizer">
      {sliders ? (
        <EqualizerSliders gains={heardGains(equalizer)} onChange={onChange} onBack={(byKeyboard) => show(false, byKeyboard)} />
      ) : (
        <>
          <p className="equalizer-title" aria-hidden="true">{t("media.equalizer.title")}</p>
          <EqualizerChoices equalizer={equalizer} onChange={onChange} onSliders={(byKeyboard) => show(true, byKeyboard)} />
        </>
      )}
    </div>
  );
}

const CHOICES: readonly (EqualizerChoice | "off")[] = [
  "off",
  ...EQUALIZER_GROUPS.flatMap((group) => group.presets),
  "custom",
];

function EqualizerChoices({ equalizer, onChange, onSliders }: {
  equalizer: EqualizerSettings;
  onChange: (change: EqualizerChange) => void;
  onSliders: (byKeyboard: boolean) => void;
}) {
  const { t } = usePresentation();
  const id = useId();
  const listRef = useRef<HTMLDivElement>(null);
  const current = equalizer.on && equalizer.choice ? equalizer.choice : "off";
  const choose = (choice: EqualizerChoice | "off") => onChange({ kind: "choose", choice });

  const move = (event: KeyboardEvent<HTMLDivElement>) => {
    const radios = [...listRef.current!.querySelectorAll<HTMLElement>('[role="radio"]')];
    const at = radios.indexOf(event.target as HTMLElement);
    const next = { ArrowDown: at + 1, ArrowRight: at + 1, ArrowUp: at - 1, ArrowLeft: at - 1, Home: 0, End: -1 }[event.key];
    if (next === undefined || at < 0) return;
    event.preventDefault();
    event.stopPropagation();
    const index = (next + radios.length) % radios.length;
    radios[index]!.focus();
    choose(CHOICES[index]!);
  };

  const row = (choice: EqualizerChoice | "off") => {
    const active = choice === current;
    return (
      <button
        key={choice}
        type="button"
        role="radio"
        aria-checked={active}
        tabIndex={active ? 0 : -1}
        className={`media-dock-menu-row equalizer-choice${active ? " is-active" : ""}`}
        onClick={(event) => {
          choose(choice);
          if (choice === "custom") onSliders(event.detail === 0);
        }}
      >
        <EqualizerCurve
          gains={choice === "off" ? FLAT_GAINS : choiceGains(equalizer, choice)}
          width={46}
          height={18}
          rangeDb={EQUALIZER_RANGE_DB}
        />
        <span>{choice === "off" ? t("common.off") : t(EQUALIZER_LABELS[choice])}{choice === "custom" ? "…" : ""}</span>
        {active || (!equalizer.on && choice === equalizer.choice)
          ? <Check className={active ? undefined : "is-kept"} aria-hidden="true" />
          : null}
      </button>
    );
  };

  return (
    <div
      ref={listRef}
      className="equalizer-choices"
      role="radiogroup"
      aria-label={t("media.equalizer.title")}
      onKeyDown={move}
    >
      {row("off")}
      {EQUALIZER_GROUPS.map((group, index) => (
        <div role="group" aria-labelledby={`${id}-${index}`} key={group.label}>
          <h4 id={`${id}-${index}`}>{t(group.label)}</h4>
          {group.presets.map(row)}
        </div>
      ))}
      <div className="equalizer-own">{row("custom")}</div>
    </div>
  );
}

function EqualizerSliders({ gains, onChange, onBack }: {
  gains: EqualizerGains;
  onChange: (change: EqualizerChange) => void;
  onBack: (byKeyboard: boolean) => void;
}) {
  const { t, locale } = usePresentation();
  const signed = useMemo(() => new Intl.NumberFormat(locale, { signDisplay: "exceptZero" }), [locale]);
  return (
    <>
      <div className="equalizer-head">
        <button type="button" className="equalizer-back" aria-label={t("common.back")} onClick={(event) => onBack(event.detail === 0)}>
          <ChevronLeft aria-hidden="true" />
        </button>
        <span>{t("media.equalizer.custom")}</span>
        <button type="button" className="equalizer-reset" onClick={() => onChange({ kind: "reset" })}>
          {t("media.equalizer.reset")}
        </button>
      </div>
      <EqualizerCurve gains={gains} width={280} height={54} rangeDb={EQUALIZER_RANGE_DB} />
      <div className="equalizer-bands">
        {EQUALIZER_BANDS.map((hz, band) => {
          const gain = gains[band] ?? 0;
          const thousands = hz >= 1_000;
          return (
            <div key={hz}>
              <span aria-hidden="true">{signed.format(gain)}</span>
              <input
                type="range"
                min={-EQUALIZER_RANGE_DB}
                max={EQUALIZER_RANGE_DB}
                step={EQUALIZER_STEP_DB}
                value={gain}
                aria-orientation="vertical"
                aria-label={t(thousands ? "media.equalizer.kilohertz" : "media.equalizer.hertz", {
                  value: thousands ? hz / 1_000 : hz,
                })}
                aria-valuetext={t("media.equalizer.decibels", { value: signed.format(gain) })}
                onChange={(event) => onChange({ kind: "band", band, gain: Number(event.currentTarget.value) })}
              />
              <span aria-hidden="true">{thousands ? `${hz / 1_000}k` : hz}</span>
            </div>
          );
        })}
      </div>
    </>
  );
}

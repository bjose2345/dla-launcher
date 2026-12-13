import { useRef, type KeyboardEvent } from "react";

import evenPreview from "../../assets/picture/even.webp";
import fsrPreview from "../../assets/picture/fsr.webp";
import linesPreview from "../../assets/picture/lines.webp";
import nisPreview from "../../assets/picture/nis.webp";
import roundedPreview from "../../assets/picture/rounded.webp";
import scanlinesPreview from "../../assets/picture/scanlines.webp";
import sharpPreview from "../../assets/picture/sharp.webp";
import smoothPreview from "../../assets/picture/smooth.webp";
import tvPreview from "../../assets/picture/tv.webp";
import { usePresentation } from "../../preferences/PresentationProvider";
import type {
  PictureFilter,
  PictureLookWithStrength,
  PictureStrength,
  PictureUpscaler,
  WindowScale,
} from "./types";

export type PictureKind = "sharp" | "even" | "smooth" | "rounded" | PictureUpscaler | PictureLookWithStrength;

/**
 * The previews are what the bundled gamescope draws for each card
 * (tauri2/scripts/make-picture-previews.py), at twice the size they are shown.
 */
const cards = [
  { kind: "sharp", label: "library.manage.pictureFilterSharp", preview: sharpPreview },
  { kind: "even", label: "library.manage.pictureFilterEven", preview: evenPreview },
  { kind: "smooth", label: "library.manage.pictureFilterSmooth", preview: smoothPreview },
  { kind: "fsr", label: "library.manage.pictureFilterFsr", preview: fsrPreview },
  { kind: "nis", label: "library.manage.pictureFilterNis", preview: nisPreview },
  { kind: "tv", label: "library.manage.pictureFilterTv", preview: tvPreview },
  { kind: "scanlines", label: "library.manage.pictureFilterScanlines", preview: scanlinesPreview },
  { kind: "rounded", label: "library.manage.pictureFilterRounded", preview: roundedPreview },
  { kind: "lines", label: "library.manage.pictureFilterLines", preview: linesPreview },
] as const satisfies readonly { kind: PictureKind; label: string; preview: string }[];

/** Drawn through effect files, which only the gamescope the Linux packages bring can do. */
const looks: readonly PictureKind[] = ["tv", "scanlines", "rounded", "lines"];

/**
 * The looks whose effect draws the enlarged picture itself. Whole steps keep hard
 * pixels, and these draw over hard pixels.
 */
const looksOverHardPixels: readonly PictureKind[] = ["tv", "scanlines", "rounded"];

export function pictureParts(filter: PictureFilter | null): { kind: PictureKind; strength: PictureStrength | null } {
  if (filter === null) return { kind: "sharp", strength: null };
  if (filter === "even" || filter === "smooth" || filter === "rounded") return { kind: filter, strength: null };
  const [kind, strength] = filter.split("-") as [PictureUpscaler | PictureLookWithStrength, PictureStrength];
  return { kind, strength };
}

/** The stored value of a card; a card with a strength keeps the one already chosen. */
export function pictureFilterOf(kind: PictureKind, strength: PictureStrength | null): PictureFilter | null {
  if (kind === "sharp") return null;
  if (kind === "even" || kind === "smooth" || kind === "rounded") return kind;
  return `${kind}-${strength ?? "medium"}`;
}

/** What the control under the cards changes for a card: an upscaler's sharpness, or a look's lines. */
export function pictureStrengthLabel(kind: PictureKind) {
  if (kind === "fsr" || kind === "nis") return "library.manage.sharpness" as const;
  if (kind === "tv" || kind === "scanlines" || kind === "lines") return "library.manage.strength" as const;
  return null;
}

export interface PictureChoice {
  offered: readonly PictureKind[];
  /** The cards that can be picked at this resolution. */
  enabled: readonly PictureKind[];
  /**
   * The card marked as chosen. A stored look that cannot be drawn here shows as the
   * filter the game starts with instead, and the stored value stays until another
   * card is picked.
   */
  shown: PictureKind;
}

export function pictureChoice(stored: PictureKind, scale: WindowScale | null, looksAvailable: boolean): PictureChoice {
  const offered = cards.map((card) => card.kind).filter((kind) => looksAvailable || !looks.includes(kind));
  if (scale === null) return { offered, enabled: [], shown: "sharp" };
  if (scale === "integer") {
    const overHardPixels = offered.filter((kind) => looksOverHardPixels.includes(kind));
    const enabled: PictureKind[] = overHardPixels.length > 0 ? ["sharp", ...overHardPixels] : [];
    return { offered, enabled, shown: enabled.includes(stored) ? stored : "sharp" };
  }
  const shown = offered.includes(stored) ? stored : stored === "lines" ? "smooth" : "sharp";
  return { offered, enabled: offered, shown };
}

/** One card for each way the enlarged picture can be drawn, with a preview of it. */
export function PictureCards({
  labelledBy,
  choice,
  busy,
  onChoose,
}: {
  labelledBy: string;
  choice: PictureChoice;
  busy: boolean;
  onChoose: (kind: PictureKind) => void;
}) {
  const { t } = usePresentation();
  const group = useRef<HTMLDivElement>(null);
  const { offered, enabled, shown } = choice;
  const reachable = enabled.includes(shown) ? shown : enabled[0];
  const choose = (kind: PictureKind) => {
    if (!busy && kind !== shown) onChoose(kind);
  };
  const onKeyDown = (event: KeyboardEvent<HTMLButtonElement>, kind: PictureKind) => {
    const index = enabled.indexOf(kind);
    const target = event.key === "ArrowRight" || event.key === "ArrowDown" ? enabled[(index + 1) % enabled.length]
      : event.key === "ArrowLeft" || event.key === "ArrowUp" ? enabled[(index - 1 + enabled.length) % enabled.length]
      : event.key === "Home" ? enabled[0]
      : event.key === "End" ? enabled[enabled.length - 1]
      : undefined;
    if (target === undefined) return;
    event.preventDefault();
    if (busy) return;
    group.current?.querySelector<HTMLButtonElement>(`[data-kind="${target}"]`)?.focus();
    choose(target);
  };
  return (
    <div className="library-picture-cards" role="radiogroup" aria-labelledby={labelledBy} aria-busy={busy} ref={group}>
      {cards.filter((card) => offered.includes(card.kind)).map((card) => (
        <button
          className="library-picture-card"
          type="button"
          role="radio"
          key={card.kind}
          data-kind={card.kind}
          aria-checked={card.kind === shown}
          tabIndex={card.kind === reachable ? 0 : -1}
          disabled={!enabled.includes(card.kind)}
          onClick={() => choose(card.kind)}
          onKeyDown={(event) => onKeyDown(event, card.kind)}
        >
          <img src={card.preview} alt="" width={144} height={108} draggable={false} />
          <span>{t(card.label)}</span>
        </button>
      ))}
    </div>
  );
}

import { LoaderCircle } from "lucide-react";
import type { ReactNode } from "react";

import { basename } from "../../basename";
import { usePresentation } from "../../preferences/PresentationProvider";

/** How many pictures a grid shows before "Show all". */
export const IMAGES_SHOWN = 24;

/** One picture to pick, as a small tile. */
export function ImageChoiceTile({
  label,
  title,
  selected,
  busy = false,
  disabled = false,
  onPick,
  children,
}: {
  label: string;
  title: string;
  /** Marks the tile as the current choice; leave it out where nothing is chosen. */
  selected?: boolean;
  busy?: boolean;
  disabled?: boolean;
  onPick: () => void;
  children: ReactNode;
}) {
  return (
    <button
      className="image-choice-tile"
      type="button"
      aria-label={label}
      aria-pressed={selected}
      title={title}
      disabled={disabled}
      onClick={onPick}
    >
      {children}
      {busy ? <LoaderCircle className="app-spin" aria-hidden="true" /> : null}
    </button>
  );
}

/**
 * A work's own pictures as thumbnails to pick one from, the first ones shown
 * and the rest behind "Show all". The own-work editor picks a cover or
 * samples with it, the audio page the picture behind the player.
 */
export function ImageChoiceGrid({
  images,
  total,
  imageUrl,
  label,
  onPick,
  onShowAll,
  selected,
  busy = null,
  disabled = false,
  leading,
  className,
}: {
  images: readonly { relativePath: string }[];
  total: number;
  imageUrl: (relativePath: string) => string;
  label: (name: string) => string;
  onPick: (relativePath: string) => void;
  onShowAll?: () => void;
  /** The chosen picture, so its tile is marked; undefined where nothing is chosen. */
  selected?: string | null;
  busy?: string | null;
  disabled?: boolean;
  /** A tile before the pictures, such as the cover. */
  leading?: ReactNode;
  className?: string;
}) {
  const { t } = usePresentation();
  return (
    <div className={className ? `image-choices ${className}` : "image-choices"}>
      <div className="image-choice-grid">
        {leading}
        {images.map((image) => {
          const name = basename(image.relativePath);
          return (
            <ImageChoiceTile
              key={image.relativePath}
              label={label(name)}
              title={name}
              selected={selected === undefined ? undefined : selected === image.relativePath}
              busy={busy === image.relativePath}
              disabled={disabled}
              onPick={() => onPick(image.relativePath)}
            >
              <img src={imageUrl(image.relativePath)} alt="" loading="lazy" decoding="async" />
            </ImageChoiceTile>
          );
        })}
      </div>
      {onShowAll && total > images.length ? (
        <button className="library-manage-link" type="button" onClick={onShowAll}>
          {t("library.own.showAll", { count: total })}
        </button>
      ) : null}
    </div>
  );
}

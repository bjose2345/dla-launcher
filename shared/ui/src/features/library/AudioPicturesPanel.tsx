import { useState } from "react";

import { Switch } from "../../app/Switch";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { CatalogWork } from "../catalog";
import { SLIDESHOW_SECONDS } from "./audioPictures";
import { IMAGES_SHOWN, ImageChoiceGrid, ImageChoiceTile } from "./ImageChoiceGrid";
import { LibraryArtwork } from "./LibraryArtwork";
import type { AudioPictures } from "./useAudioPictures";

/**
 * The Pictures tab of the audio page: the cover and the work's own pictures
 * as thumbnails, one click putting a picture behind the player, and the
 * switches for the slideshow and "Move slowly".
 */
export function AudioPicturesPanel({
  pictures,
  thumbnailUrl,
  title,
  work,
  cover,
}: {
  pictures: AudioPictures;
  thumbnailUrl: (relativePath: string) => string;
  title: string;
  work?: Pick<CatalogWork, "code" | "mainImageUrls" | "thumbnailUrls">;
  cover?: string | null;
}) {
  const { t } = usePresentation();
  const [showAll, setShowAll] = useState(false);
  const { images, choice } = pictures;
  const chosenAt = choice === null ? -1 : images.findIndex((image) => image.relativePath === choice);
  const shown = showAll ? images : images.slice(0, Math.max(IMAGES_SHOWN, chosenAt + 1));
  const coverLabel = t("media.pictures.cover");
  return (
    <div className="audio-pictures">
      <div className="audio-pictures-switches">
        <Switch
          checked={pictures.slideshow}
          label={t("media.pictures.slideshow", { seconds: SLIDESHOW_SECONDS })}
          help={t("media.pictures.slideshowHelp")}
          onChange={pictures.setSlideshow}
        />
        <Switch
          checked={pictures.drift}
          label={t("media.pictures.drift")}
          help={t("media.pictures.driftHelp")}
          onChange={pictures.setDrift}
        />
      </div>
      <ImageChoiceGrid
        className="audio-pictures-grid"
        images={shown}
        total={images.length}
        imageUrl={thumbnailUrl}
        label={(name) => t("media.pictures.show", { name })}
        selected={choice}
        onPick={pictures.choose}
        onShowAll={showAll ? undefined : () => setShowAll(true)}
        leading={(
          <ImageChoiceTile
            label={coverLabel}
            title={coverLabel}
            selected={choice === null}
            onPick={() => pictures.choose(null)}
          >
            <LibraryArtwork kind="audio" title={title} work={work} cover={cover} />
            <span className="audio-pictures-cover-label" aria-hidden="true">{coverLabel}</span>
          </ImageChoiceTile>
        )}
      />
    </div>
  );
}

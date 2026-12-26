import { useMemo, useState } from "react";

import { useImageSourceChain } from "../../app/useImageSourceChain";
import { usePresentation } from "../../preferences/PresentationProvider";
import { ArchiveImagePlaceholder } from "./ArchiveImagePlaceholder";
import { visualImageUrls } from "./workImages";

interface WorkCardImageProps {
  code: string;
  title: string;
  mainImageUrls: string[];
  thumbnailUrls: string[];
}

export function WorkCardImage({
  code,
  title,
  mainImageUrls,
  thumbnailUrls,
}: WorkCardImageProps) {
  const { t } = usePresentation();
  const candidates = useMemo(
    () => visualImageUrls({ mainImageUrls, thumbnailUrls }),
    [mainImageUrls, thumbnailUrls],
  );
  const { source, advance } = useImageSourceChain(candidates, code);
  // Kept by address: a picture already at hand loads before an effect could say that it has not.
  const [loadedSource, setLoadedSource] = useState<string | null>(null);
  if (!source) {
    return <ArchiveImagePlaceholder className="work-card-image-missing" label={t("image.noCover", { title })} />;
  }

  return (
    <span className={`work-card-image cover-hover-media ${loadedSource === source ? "loaded" : "loading"}`}>
      <img
        src={source}
        alt={title}
        width={900}
        height={600}
        loading="lazy"
        decoding="async"
        fetchPriority="low"
        sizes="(min-width: 1280px) 20vw, (min-width: 768px) 28vw, 45vw"
        referrerPolicy="no-referrer"
        onLoad={() => setLoadedSource(source)}
        onError={advance}
      />
    </span>
  );
}

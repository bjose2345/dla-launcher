import { useQuery } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useState } from "react";

import {
  SLIDESHOW_SECONDS,
  knownPicture,
  pictureChoices,
  readAudioPictures,
  stepPicture,
  writeAudioPictures,
  type AudioPictureSettings,
  type PictureChoice,
} from "./audioPictures";
import type { InstallationImage, LibraryGateway } from "./types";

export interface AudioPictures {
  /** The work's own pictures; empty while they are read or when it has none. */
  images: InstallationImage[];
  choice: PictureChoice;
  choose: (choice: PictureChoice) => void;
  step: (direction: -1 | 1) => void;
  slideshow: boolean;
  setSlideshow: (on: boolean) => void;
  drift: boolean;
  setDrift: (on: boolean) => void;
}

/** The same list and cache key the own-work editor reads. */
export function installationImagesKey(installationId: string) {
  return ["library", "installation-images", installationId] as const;
}

const NO_IMAGES: InstallationImage[] = [];
const NO_PICTURE: AudioPictureSettings = { picture: null, slideshow: false, drift: false };

/**
 * The picture the audio page shows for a work, kept for that work. The
 * slideshow moves on only while the work plays, and a picture chosen by hand
 * starts its 30 seconds again. With no work, nothing is read or kept.
 */
export function useAudioPictures(
  gateway: Pick<LibraryGateway, "listInstallationImages">,
  installationId: string | null,
  playing: boolean,
): AudioPictures {
  const list = useQuery({
    queryKey: installationImagesKey(installationId ?? ""),
    queryFn: () => gateway.listInstallationImages(installationId ?? ""),
    enabled: installationId !== null,
  });
  const images = installationId !== null && list.data ? list.data : NO_IMAGES;
  const paths = useMemo(() => images.map((image) => image.relativePath), [images]);
  // Read while rendering, so a work's kept picture shows from its first frame.
  const read = useMemo(() => readPictures(installationId), [installationId]);
  const [kept, setKept] = useState(() => ({ installationId, settings: read }));
  const stored = kept.installationId === installationId ? kept.settings : read;
  // The kept picture shows at once; only the list can say it is gone.
  const choice = list.data && installationId !== null ? knownPicture(stored.picture, paths) : stored.picture;
  const choices = useMemo(() => pictureChoices(paths), [paths]);

  const update = useCallback((change: Partial<AudioPictureSettings>) => {
    if (installationId === null) return;
    setKept((current) => {
      const base = current.installationId === installationId ? current.settings : readPictures(installationId);
      const next = { ...base, ...change };
      writeAudioPictures(installationId, next);
      return { installationId, settings: next };
    });
  }, [installationId]);

  const choose = useCallback((next: PictureChoice) => update({ picture: next }), [update]);
  const step = useCallback(
    (direction: -1 | 1) => update({ picture: stepPicture(choices, choice, direction) }),
    [choice, choices, update],
  );
  const setSlideshow = useCallback((on: boolean) => update({ slideshow: on }), [update]);
  const setDrift = useCallback((on: boolean) => update({ drift: on }), [update]);

  const turning = stored.slideshow && playing && choices.length > 1;
  useEffect(() => {
    if (!turning) return undefined;
    const timer = window.setTimeout(() => step(1), SLIDESHOW_SECONDS * 1_000);
    return () => window.clearTimeout(timer);
  }, [choice, step, turning]);

  const { slideshow, drift } = stored;
  return useMemo(
    () => ({ images, choice, choose, step, slideshow, setSlideshow, drift, setDrift }),
    [images, choice, choose, step, slideshow, setSlideshow, drift, setDrift],
  );
}

function readPictures(installationId: string | null): AudioPictureSettings {
  return installationId === null ? NO_PICTURE : readAudioPictures(installationId);
}

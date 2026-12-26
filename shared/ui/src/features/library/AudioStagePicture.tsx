import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
  type RefObject,
} from "react";

import type { CatalogWork } from "../catalog";
import { stageFit, type PictureChoice, type PictureSize, type StageFit } from "./audioPictures";
import { LibraryArtwork } from "./LibraryArtwork";
import { useElementSize } from "./readerControls";

/** How long a new picture takes to fade in over the last one; matches the stylesheet. */
const FADE_MS = 700;

type Load = "loading" | "loaded" | "failed";

interface Layer {
  id: number;
  choice: PictureChoice;
  thumbnail: Load;
  whole: Load;
  /** The picture's own size, from whichever copy of it loads first. */
  size: PictureSize | null;
}

function reducedMotion(): boolean {
  return window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
}

function newLayer(id: number, choice: PictureChoice, wholeShown: boolean): Layer {
  return { id, choice, thumbnail: "loading", whole: wholeShown ? "loading" : "failed", size: null };
}

/** The cover stands in for a picture neither copy of which can be drawn. */
function showsCover(layer: Layer): boolean {
  return layer.choice === null || (layer.thumbnail === "failed" && layer.whole === "failed");
}

/** A layer fades in once something of it can be drawn, never while it is empty. */
function isReady(layer: Layer): boolean {
  return showsCover(layer) || layer.thumbnail === "loaded" || layer.whole === "loaded";
}

function fitName(fit: StageFit): string {
  return fit.kind === "drift" ? `drift-${fit.axis}` : fit.kind;
}

/**
 * Both copies of a picture drift at the pace of the one shown, so they stay
 * at the same place in the picture and the drawer can move at any time.
 */
function driftPace(shown: StageFit, other: StageFit): number | null {
  if (shown.kind === "drift") return shown.seconds;
  return other.kind === "drift" ? other.seconds : null;
}

/**
 * A drift's duration changes when the drawer moves or the window resizes;
 * a running animation would then jump to another place, so its time is
 * scaled to keep it where it is in the picture.
 */
function useDriftKeepsItsPlace(boxes: RefObject<HTMLElement | null>[]) {
  const paces = useRef(new WeakMap<Element, number>());
  useLayoutEffect(() => {
    for (const box of boxes) {
      box.current?.querySelectorAll<HTMLElement>(".audio-player-picture-frame").forEach((frame) => {
        const pace = Number(frame.dataset.pace ?? 0);
        const last = paces.current.get(frame);
        paces.current.set(frame, pace);
        if (!last || !pace || last === pace) return;
        for (const animation of frame.getAnimations?.() ?? []) {
          if (typeof animation.currentTime === "number") animation.currentTime *= pace / last;
        }
      });
    }
  });
}

/**
 * The picture behind the audio player, drawn twice: in the box beside the
 * panel, and over the full width for while the panel is hidden. The page
 * fades between the two as the panel moves; neither box changes size then.
 * In each box a picture fills it when filling cuts little of it, and shows
 * whole over its own blur otherwise; with "Move slowly" it fills the box and
 * zooms gently or drifts along the cut side while the work plays. A picture
 * shows its thumbnail first and the picture itself over it once that has
 * loaded, both in one frame that moves; a new picture fades in over the last
 * one once either has loaded. The cover stands in for a picture that cannot
 * be drawn at all.
 */
export function AudioStagePicture({
  choice,
  thumbnailUrl,
  pictureUrl,
  title,
  work,
  cover,
  drift = false,
  playing = false,
  panelHidden = false,
  uncut = false,
}: {
  choice: PictureChoice;
  thumbnailUrl: (relativePath: string) => string;
  /** The picture itself; without it the stage keeps the thumbnail. */
  pictureUrl?: (relativePath: string) => string;
  title: string;
  work?: CatalogWork;
  cover?: string | null;
  /** "Move slowly" is on. */
  drift?: boolean;
  /** The work plays; a moving picture holds its place otherwise. */
  playing?: boolean;
  panelHidden?: boolean;
  /** Full screen: every picture shows whole and still, "Move slowly" or not. */
  uncut?: boolean;
}) {
  const wholeShown = pictureUrl !== undefined;
  const [layers, setLayers] = useState<Layer[]>(() => [newLayer(0, choice, wholeShown)]);
  const newest = layers[layers.length - 1];
  if (newest && newest.choice !== choice) {
    setLayers([...layers.slice(-2), newLayer(newest.id + 1, choice, wholeShown)]);
  }
  const framedRef = useRef<HTMLDivElement>(null);
  const wholeRef = useRef<HTMLDivElement>(null);
  const framedBox = useElementSize(framedRef);
  const wholeBox = useElementSize(wholeRef);
  useDriftKeepsItsPlace([framedRef, wholeRef]);

  useEffect(() => {
    const top = layers[layers.length - 1];
    if (!top || layers.length < 2 || !isReady(top)) return undefined;
    const timer = window.setTimeout(
      () => setLayers((current) => current.filter((layer) => layer.id >= top.id)),
      reducedMotion() ? 0 : FADE_MS,
    );
    return () => window.clearTimeout(timer);
  }, [layers]);

  const settle = (id: number, copy: "thumbnail" | "whole", load: Load) => {
    setLayers((current) => current.map((layer) => (
      layer.id === id && layer[copy] === "loading" ? { ...layer, [copy]: load } : layer
    )));
  };
  // Load events of the images in a layer, the cover's included, reach it here.
  const measure = (id: number, target: EventTarget) => {
    if (!(target instanceof HTMLImageElement) || !target.naturalWidth || !target.naturalHeight) return;
    const size = { width: target.naturalWidth, height: target.naturalHeight };
    setLayers((current) => (current.some((layer) => layer.id === id && !layer.size)
      ? current.map((layer) => (layer.id === id && !layer.size ? { ...layer, size } : layer))
      : current));
  };
  const artwork = <LibraryArtwork kind="audio" title={title} work={work} cover={cover} />;
  const thumbnail = (layer: Layer, path: string, className = "audio-player-picture-image") => (
    <img
      className={className}
      src={thumbnailUrl(path)}
      alt=""
      decoding="async"
      onLoad={() => settle(layer.id, "thumbnail", "loaded")}
      onError={() => settle(layer.id, "thumbnail", "failed")}
    />
  );
  const sources = (layer: Layer): ReactNode => {
    if (showsCover(layer) || layer.choice === null) return artwork;
    const path = layer.choice;
    return (
      <>
        {layer.thumbnail === "failed" ? null : thumbnail(layer, path)}
        {pictureUrl && layer.whole !== "failed" ? (
          <img
            className={`audio-player-picture-image is-full${layer.whole === "loaded" ? " is-loaded" : ""}`}
            src={pictureUrl(path)}
            alt=""
            decoding="async"
            onLoad={() => settle(layer.id, "whole", "loaded")}
            onError={() => settle(layer.id, "whole", "failed")}
          />
        ) : null}
      </>
    );
  };
  // The blur needs no more than the thumbnail.
  const blurred = (layer: Layer): ReactNode => {
    if (showsCover(layer) || layer.choice === null) return artwork;
    if (layer.thumbnail !== "failed") return thumbnail(layer, layer.choice);
    return pictureUrl ? <img className="audio-player-picture-image" src={pictureUrl(layer.choice)} alt="" /> : null;
  };
  const layerClass = (layer: Layer) => `audio-player-picture-layer${isReady(layer) ? " is-ready" : ""}${
    layer === newest ? " is-current" : ""}`;

  const moving = drift && !uncut && !reducedMotion();
  const placement = (layer: Layer, name: "framed" | "whole") => {
    const framed = stageFit(layer.size, framedBox, moving);
    const whole = stageFit(layer.size, wholeBox, moving);
    if (uncut && name === "whole") return { placed: { kind: "whole" } as const, pace: null };
    const placed = name === "framed" ? framed : whole;
    const pace = panelHidden ? driftPace(whole, framed) : driftPace(framed, whole);
    return { placed, pace: placed.kind === "drift" ? pace : null };
  };
  const box = (name: "framed" | "whole", ref: RefObject<HTMLDivElement | null>) => (
    <div
      ref={ref}
      className={`audio-player-picture is-${name}`}
      data-playing={playing ? "" : undefined}
      aria-hidden="true"
    >
      {layers.map((layer) => {
        const { placed, pace } = placement(layer, name);
        const frame = {
          ...(layer.size ? { "--audio-picture-shape": `${layer.size.width} / ${layer.size.height}` } : {}),
          ...(pace ? { "--audio-picture-pace": `${pace}s` } : {}),
        } as CSSProperties;
        return (
          <div
            className={layerClass(layer)}
            data-fit={fitName(placed)}
            key={layer.id}
            onLoad={(event) => measure(layer.id, event.target)}
          >
            {placed.kind === "whole" ? <span className="audio-player-picture-blur">{blurred(layer)}</span> : null}
            <div className="audio-player-picture-frame" data-pace={pace ?? undefined} style={frame}>
              {sources(layer)}
            </div>
          </div>
        );
      })}
      <span className="audio-player-shade" />
    </div>
  );

  return (
    <>
      {box("framed", framedRef)}
      {box("whole", wholeRef)}
    </>
  );
}

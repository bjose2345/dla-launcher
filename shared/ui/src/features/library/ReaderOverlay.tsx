import {
  Suspense,
  lazy,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";

import { AlertTriangle, X } from "lucide-react";

import { useModalDialog } from "../../app/useModalDialog";
import { heldText } from "../../app/requestFailed";
import { useBoundKeys } from "../../preferences/KeyBindingsProvider";
import { usePresentation } from "../../preferences/PresentationProvider";
import { readImageViewerPreferences, type ImageSetViewer } from "./imageViewerModel";
import { usePageFullscreen } from "./playerFullscreen";
import { useReader, type ReaderPosition } from "./ReaderProvider";
import type { LibraryGateway, MediaSession } from "./types";

// The overlay is mounted above the router from startup; a viewer loads the
// first time a session needs it.
const Reader = lazy(() => import("./Reader").then((module) => ({ default: module.Reader })));
const ImageViewer = lazy(() => import("./ImageViewer").then((module) => ({ default: module.ImageViewer })));

export function ReaderOverlay({ gateway }: { gateway: LibraryGateway }) {
  const reader = useReader();
  const { t } = usePresentation();

  if (!reader.session) {
    return reader.openError ? (
      <div className="reader-open-error" role="alert">
        <AlertTriangle aria-hidden="true" />
        <div>
          <strong>{t("reader.openFailed")}</strong>
          <span>{heldText(t, reader.openError) ?? t("common.technicalDetail", { detail: reader.openError })}</span>
        </div>
        <button className="reader-icon-button is-plain" type="button" aria-label={t("notice.close")} onClick={reader.dismissOpenError}>
          <X aria-hidden="true" />
        </button>
      </div>
    ) : null;
  }

  return <OpenReader gateway={gateway} session={reader.session} />;
}

function OpenReader({ gateway, session }: { gateway: LibraryGateway; session: MediaSession }) {
  const reader = useReader();
  const { locale, t } = usePresentation();
  const overlayRef = useRef<HTMLDivElement>(null);
  const [moved, setMoved] = useState<{ sessionId: string; viewer: ImageSetViewer } | null>(null);
  // Held here rather than in a viewer, so it lasts while an image set moves
  // from one viewer to the other.
  const fullscreen = usePageFullscreen(overlayRef, gateway.enterWindowFullscreen);
  // Escape is one of the reader's own keys, bound below.
  useModalDialog({
    dialog: overlayRef,
    initialFocus: () => readerElement(overlayRef.current),
  });
  const { close, handOver } = reader;
  const readerHandlers = useMemo(() => ({
    readerClose: () => void (fullscreen.active ? fullscreen.leave() : close()),
  }), [close, fullscreen]);
  useBoundKeys("reader", readerHandlers, { ignoreInteractive: false });

  const sessionId = session.id;
  const openIn = useCallback((viewer: ImageSetViewer, position: ReaderPosition) => {
    handOver(position);
    setMoved({ sessionId, viewer });
    requestAnimationFrame(() => focusReader(overlayRef.current));
  }, [handOver, sessionId]);

  const images = session.action === "read_images";
  const readerLabel = images ? t("media.player.images") : t("media.player.document");
  const viewer = !images
    ? "reader"
    : moved?.sessionId === sessionId
      ? moved.viewer
      : readImageViewerPreferences(session.installationId).openIn;

  return (
    <div
      className="reader-overlay"
      ref={overlayRef}
      role="dialog"
      aria-modal="true"
      aria-label={`${readerLabel}: ${reader.title(locale !== "ja-JP")}`}
      tabIndex={-1}
    >
      <Suspense fallback={null}>
        {viewer === "viewer" ? (
          <ImageViewer key="viewer" gateway={gateway} fullscreen={fullscreen} onOpenIn={openIn} />
        ) : (
          <Reader key="reader" gateway={gateway} fullscreen={fullscreen} onOpenIn={images ? openIn : undefined} />
        )}
        <FocusLoadedReader overlay={overlayRef} />
      </Suspense>
    </div>
  );
}

// When the reader chunk arrives after the overlay took focus, move focus on
// to the reader as an already loaded reader would have.
function FocusLoadedReader({ overlay }: { overlay: RefObject<HTMLDivElement | null> }) {
  useEffect(() => {
    const container = overlay.current;
    if (!container || document.activeElement !== container) return;
    focusReader(container);
  }, [overlay]);
  return null;
}

// The reader itself takes focus rather than its first button, so the page
// keys work at once and Space turns the page instead of pressing Back.
function readerElement(overlay: HTMLElement | null): HTMLElement | null {
  return overlay ? overlay.querySelector<HTMLElement>(".reader") ?? overlay : null;
}

function focusReader(overlay: HTMLElement | null) {
  readerElement(overlay)?.focus();
}

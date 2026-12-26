import type {
  AudioPanelClient,
  AudioPanelCommand,
  AudioPanelEdge,
  AudioPanelHost,
  AudioPanelPatch,
  AudioPanelView,
} from "@dla-launcher/shared-ui/library";
import { invoke } from "@tauri-apps/api/core";
import { emitTo, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { tauriLibraryGateway } from "./tauriLibraryGateway";

const PANEL_WINDOW = "audio-panel";
const STATE_EVENT = "audio-panel-state";
const COMMAND_EVENT = "audio-panel-command";
const CLOSED_EVENT = "audio-panel-closed";
const RESIZE_DIRECTIONS = {
  north: "North",
  south: "South",
  east: "East",
  west: "West",
  northEast: "NorthEast",
  northWest: "NorthWest",
  southEast: "SouthEast",
  southWest: "SouthWest",
} as const satisfies Record<AudioPanelEdge, Parameters<ReturnType<typeof getCurrentWindow>["startResizeDragging"]>[0]>;

/**
 * On the Chromium build the webview keeps the pointer it pressed, so the
 * window manager cannot take over a move or resize: the launcher follows the
 * pointer itself until the button is released. Elsewhere the window manager
 * does it (ADR 0113).
 */
const followsPointer = __DLA_WEBVIEW__ === "chromium";

function followPointer(edge: AudioPanelEdge | null): void {
  let frame = 0;
  // Commands run side by side: an end sent before its start has run would
  // leave the start behind and finish a later click with this drag's offset.
  const begun = invoke("begin_audio_panel_drag", { edge });
  const follow = (event: MouseEvent) => {
    if (event.buttons === 0) {
      stop();
      return;
    }
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      void begun.then(() => invoke("follow_audio_panel_drag")).catch(() => undefined);
    });
  };
  // Not on blur: the window manager may take the focus from the page and
  // give it back on the press itself (Openbox does, on a frameless window).
  const stop = () => {
    window.removeEventListener("mousemove", follow, true);
    window.removeEventListener("mouseup", stop, true);
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
    void begun.then(() => invoke("end_audio_panel_drag")).catch(() => undefined);
  };
  window.addEventListener("mousemove", follow, true);
  window.addEventListener("mouseup", stop, true);
  begun.catch(stop);
}

/** Whether this page is the audio player's drawer in its own window (ADR 0113). */
export function isAudioPanelWindow(): boolean {
  try {
    return getCurrentWindow().label === PANEL_WINDOW;
  } catch {
    return false;
  }
}

function subscription(stop: Promise<() => void>): () => void {
  return () => void stop.then((unlisten) => unlisten()).catch(() => undefined);
}

/** The main window's side: opens the drawer's window and talks to it. Desktop only. */
export const tauriAudioPanelHost: AudioPanelHost | undefined = __DLA_TARGET_PLATFORM__ === "android"
  ? undefined
  : {
      openAudioPanel(title: string): Promise<AudioPanelView> {
        return invoke("open_audio_panel", { request: { title } });
      },
      closeAudioPanel(): Promise<void> {
        return invoke("close_audio_panel");
      },
      setAudioPanelOnTop(onTop: boolean): Promise<AudioPanelView> {
        return invoke("set_audio_panel_on_top", { onTop });
      },
      sendAudioPanelState(patch: AudioPanelPatch): void {
        void emitTo(PANEL_WINDOW, STATE_EVENT, patch).catch(() => undefined);
      },
      subscribeAudioPanelCommands(listener: (command: unknown) => void): () => void {
        return subscription(listen<unknown>(COMMAND_EVENT, (event) => listener(event.payload)));
      },
      subscribeAudioPanelClosed(listener: () => void): () => void {
        return subscription(listen(CLOSED_EVENT, () => listener()));
      },
    };

/** The drawer window's side: hears the main window and sends it what the listener does. */
export const tauriAudioPanelClient: AudioPanelClient = {
  async subscribeAudioPanelState(listener: (patch: unknown) => void): Promise<() => void> {
    const stop = await listen<unknown>(STATE_EVENT, (event) => listener(event.payload));
    return () => stop();
  },
  sendAudioPanelCommand(command: AudioPanelCommand): void {
    void emitTo("main", COMMAND_EVENT, command).catch(() => undefined);
  },
  startMove(): void {
    if (followsPointer) followPointer(null);
    else void getCurrentWindow().startDragging().catch(() => undefined);
  },
  startResize(edge: AudioPanelEdge): void {
    if (followsPointer) followPointer(edge);
    else void getCurrentWindow().startResizeDragging(RESIZE_DIRECTIONS[edge]).catch(() => undefined);
  },
  installationImageUrl: (installationId: string, relativePath: string): string =>
    tauriLibraryGateway.installationImageUrl(installationId, relativePath),
};

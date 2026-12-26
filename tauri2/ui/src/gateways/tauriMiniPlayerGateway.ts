import type {
  MiniPlayerHost,
  MiniPlayerLabels,
  MiniPlayerMessage,
  MiniPlayerTrack,
  MiniPlayerView,
} from "@dla-launcher/shared-ui/library";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

const EVENT = "mini-player";

/** The mini player's program (ADR 0114). Desktop only; the app offers it where it finds the program. */
export const tauriMiniPlayerHost: MiniPlayerHost | undefined = __DLA_TARGET_PLATFORM__ === "android"
  ? undefined
  : {
      readMiniPlayer(): Promise<MiniPlayerView> {
        return invoke("read_mini_player");
      },
      showMiniPlayer(labels: MiniPlayerLabels, accent: string | null, minimize: boolean): Promise<MiniPlayerView> {
        return invoke("show_mini_player", { request: { labels, accent, minimize } });
      },
      hideMiniPlayer(): Promise<void> {
        return invoke("hide_mini_player");
      },
      sendMiniPlayerTrack(track: MiniPlayerTrack): Promise<void> {
        return invoke("send_mini_player_track", { track });
      },
      sendMiniPlayer(message: MiniPlayerMessage): void {
        void invoke("send_mini_player", { message }).catch(() => undefined);
      },
      watchMinimized(on: boolean): void {
        void invoke("watch_main_window_minimized", { on }).catch(() => undefined);
      },
      subscribeMiniPlayer(listener: (event: unknown) => void): () => void {
        const stop = listen<unknown>(EVENT, (event) => listener(event.payload));
        return () => void stop.then((unlisten) => unlisten()).catch(() => undefined);
      },
    };

import type {
  LauncherUpdateGateway,
  LauncherUpdateView,
} from "@dla-launcher/shared-ui/preferences";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export const tauriLauncherUpdateGateway: LauncherUpdateGateway = {
  read: () => invoke("read_launcher_update"),
  setAutomatic: (automatic) => invoke("set_launcher_update_automatic", { automatic }),
  check: () => invoke("check_launcher_update"),
  download: () => invoke("download_launcher_update"),
  install: () => invoke("install_launcher_update"),
  later: (version) => invoke("later_launcher_update", { version }),
  subscribe(listener) {
    const unlisten = listen<LauncherUpdateView>("launcher-update-changed", (event) =>
      listener(event.payload),
    );
    return () => void unlisten.then((stop) => stop());
  },
};

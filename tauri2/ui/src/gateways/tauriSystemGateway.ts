import type { LicenseGateway, LicenseText } from "@dla-launcher/shared-ui/about";
import type {
  SystemGateway,
  SystemReport,
  WindowGateway,
  WindowMetrics,
  WindowSize,
} from "@dla-launcher/shared-ui/preferences";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";

export const tauriSystemGateway: WindowGateway & SystemGateway & LicenseGateway = {
  readSystemReport(): Promise<SystemReport> {
    return invoke("read_system_report");
  },
  readLicenseTexts(): Promise<LicenseText[]> {
    return invoke("read_license_texts");
  },
  readWindowMetrics(): Promise<WindowMetrics> {
    return invoke("read_window_metrics");
  },
  resizeWindow(size: WindowSize): Promise<WindowMetrics> {
    return invoke("resize_window", { size });
  },
  maximizeWindow(): Promise<WindowMetrics> {
    return invoke("maximize_window");
  },
  subscribeWindowFocus(listener: () => void): Promise<() => void> {
    return getCurrentWindow().onFocusChanged(({ payload: focused }) => {
      if (focused) listener();
    });
  },
};

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { RouterProvider } from "@tanstack/react-router";
import {
  installClipboardReader,
  installClipboardWriter,
  installReadOnlyDeepLinkNavigation,
  installRenderWatchdog,
  installRenderingCapabilities,
  installVideoCapabilities,
  TextFieldMenu,
} from "@dla-launcher/shared-ui/app";
import {
  AudioPanelWindow,
  AudioPlayerStateProvider,
  MediaPlaybackProvider,
  MiniPlayerProvider,
  ReaderProvider,
} from "@dla-launcher/shared-ui/library/shell";
import { tauriCatalogGateway } from "./gateways/tauriCatalogGateway";
import { isAudioPanelWindow, tauriAudioPanelClient, tauriAudioPanelHost } from "./gateways/tauriAudioPanelGateway";
import { tauriLibraryGateway } from "./gateways/tauriLibraryGateway";
import { tauriMiniPlayerHost } from "./gateways/tauriMiniPlayerGateway";
import { invoke } from "@tauri-apps/api/core";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { StrictMode, useEffect } from "react";
import { createRoot } from "react-dom/client";
import "@dla-launcher/shared-ui/styles.css";
import {
  initializePresentationPreferences,
  KeyBindingsProvider,
  loadLocaleCatalog,
  PresentationProvider,
  translate,
} from "@dla-launcher/shared-ui/preferences/shell";
import { ApplicationErrorBoundary, installGlobalFaultCapture } from "@dla-launcher/shared-ui/support/shell";

import { audioPlayerPage, navigateReadOnlyDeepLink, router } from "./router";
import { tauriDeepLinkGateway } from "./gateways/tauriDeepLinkGateway";
import { recoverWebviewRendering } from "./gateways/tauriRenderGateway";
import { chromiumWebview } from "./gateways/webview";
import { tauriSupportGateway } from "./gateways/tauriSupportGateway";

const panelWindow = isAudioPanelWindow();
const presentation = initializePresentationPreferences();
// The webview's own context menu (reload, inspect) stays a development tool;
// text fields get the launcher's own menu (TextFieldMenu).
if (!import.meta.env.DEV) {
  document.addEventListener("contextmenu", (event) => event.preventDefault());
}
installGlobalFaultCapture(tauriSupportGateway);
if (recoverWebviewRendering) installRenderWatchdog(recoverWebviewRendering);
installRenderingCapabilities({ cssBlur: chromiumWebview });
if (!panelWindow) {
  const playsH264 = document.createElement("video").canPlayType('video/mp4; codecs="avc1.4d4032, mp4a.40.2"') !== "";
  installVideoCapabilities({ nativeVideo: (await invoke<string>("read_video_backend", { playsH264 })) === "native" });
}
installClipboardWriter(writeText);
installClipboardReader(readText);
await loadLocaleCatalog(presentation.locale);

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      retry: false,
      staleTime: Number.POSITIVE_INFINITY,
    },
  },
});

const root = document.getElementById("root");

if (!root) {
  throw new Error("Application root was not found");
}

createRoot(root).render(
  <StrictMode>
    <ApplicationErrorBoundary
      gateway={tauriSupportGateway}
      labels={{
        title: translate(presentation.locale, "support.errorTitle"),
        help: translate(presentation.locale, "support.errorHelp"),
        copy: translate(presentation.locale, "support.copySummary"),
        copied: translate(presentation.locale, "support.copied"),
        save: translate(presentation.locale, "support.saveReport"),
        saving: translate(presentation.locale, "support.saving"),
        saved: translate(presentation.locale, "support.saved"),
        reload: translate(presentation.locale, "support.reload"),
        actionFailed: translate(presentation.locale, "support.actionFailed"),
      }}
    >
      <PresentationProvider>
        <KeyBindingsProvider>
          <QueryClientProvider client={queryClient}>
            {panelWindow ? (
              <AudioPanelWindow client={tauriAudioPanelClient} />
            ) : (
              <MediaPlaybackProvider gateway={tauriLibraryGateway}>
                <AudioPlayerStateProvider gateway={tauriLibraryGateway} panel={tauriAudioPanelHost}>
                  <MiniPlayerProvider
                    host={tauriMiniPlayerHost}
                    gateway={tauriLibraryGateway}
                    playerPage={audioPlayerPage}
                  >
                    <ReaderProvider gateway={tauriLibraryGateway} catalog={tauriCatalogGateway}>
                      <TextFieldMenu />
                      <RouterProvider router={router} />
                      <RouterReady />
                    </ReaderProvider>
                  </MiniPlayerProvider>
                </AudioPlayerStateProvider>
              </MediaPlaybackProvider>
            )}
          </QueryClientProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </ApplicationErrorBoundary>
  </StrictMode>,
);

let deepLinkNavigationStarted = false;

function RouterReady() {
  useEffect(() => {
    if (deepLinkNavigationStarted) return;
    deepLinkNavigationStarted = true;
    void installReadOnlyDeepLinkNavigation(
      tauriDeepLinkGateway,
      (target) => void navigateReadOnlyDeepLink(target),
    ).catch((cause: unknown) => {
      const error = cause instanceof Error ? cause : new Error(String(cause));
      return tauriSupportGateway
        .recordFrontendFault({
          kind: "startupFailure",
          message: `Deep-link initialization failed: ${error.message}`,
          stack: error.stack ?? "",
          componentStack: "",
        })
        .catch(() => undefined);
    });
  }, []);
  return null;
}

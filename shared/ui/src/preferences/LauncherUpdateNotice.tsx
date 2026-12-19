import { useMutation, useQueryClient } from "@tanstack/react-query";

import { Notice } from "../app/Notice";
import { requestFailedText } from "../app/requestFailed";
import {
  acceptLauncherUpdateView,
  shortVersion,
  useLauncherUpdate,
  type LauncherUpdateGateway,
  type LauncherUpdateView,
} from "./launcherUpdate";
import { usePresentation } from "./PresentationProvider";

/**
 * The corner notice for an update that is ready, once per version. It stays
 * until Install, Later or its close button answers it; after Later or close,
 * a dot on Settings stands for the update until it is installed. When it was
 * not installed (the launcher came back without it, or the installer was
 * declined or did not start), a short notice says so and offers it again;
 * after a failed one-click install Install opens it in the system's own
 * installer.
 */
export function LauncherUpdateNotice({ gateway }: { gateway: LauncherUpdateGateway }) {
  const { t } = usePresentation();
  const queryClient = useQueryClient();
  const { data: view } = useLauncherUpdate(gateway);
  const act = useMutation({
    mutationFn: (action: () => Promise<LauncherUpdateView>) => action(),
    onSuccess: (next) => acceptLauncherUpdateView(queryClient, next),
  });
  if (!view?.available || !view.latest || !(view.notice || view.notInstalled)) return null;
  const version = view.latest;
  const later = () => act.mutate(() => gateway.later(version));
  const detail = act.error
    ? requestFailedText(t, act.error)
    : view.blocked === "game"
      ? t("settings.updates.closeGame")
      : view.blocked === "files"
        ? t("settings.updates.afterTask")
        : t("settings.updates.version", { version: shortVersion(version, view.current) });
  const install = () => act.mutate(() => gateway.install());
  if (view.notInstalled) {
    const failed = view.notInstalled === "failed";
    return (
      <Notice
        tone={failed ? "problem" : "info"}
        title={t(failed ? "settings.updates.failed" : "settings.updates.notInstalled")}
        detail={detail}
        actions={[{ label: t("settings.updates.install"), primary: true, onClick: install }]}
        onClose={later}
      />
    );
  }
  return (
    <Notice
      title={t("settings.updates.ready")}
      detail={detail}
      actions={[
        { label: t("settings.updates.install"), primary: true, onClick: install },
        { label: t("settings.updates.later"), onClick: later },
      ]}
      stay
      onClose={later}
    />
  );
}

import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Download, LoaderCircle, RefreshCw, TriangleAlert } from "lucide-react";
import type { ReactNode } from "react";

import { ProgressBar } from "../app/ProgressBar";
import { Switch } from "../app/Switch";
import { formatByteSize } from "../formatByteSize";
import type { MessageKey } from "../i18n/catalogs";
import {
  acceptLauncherUpdateView,
  shortVersion,
  useLauncherUpdate,
  type LauncherUpdateGateway,
  type LauncherUpdateProblem,
  type LauncherUpdateView,
} from "./launcherUpdate";
import { usePresentation } from "./PresentationProvider";
import { SettingsSection } from "./SettingsSection";

const problemKeys = {
  check: "settings.updates.problem.check",
  download: "settings.updates.problem.download",
  verify: "settings.updates.problem.verify",
  disk_space: "settings.updates.problem.disk_space",
  install: "settings.updates.problem.install",
} as const satisfies Record<LauncherUpdateProblem, MessageKey>;

/**
 * The launcher's own updates (ADR 0100): the switch, and one row that says
 * where the update stands with the one action that fits. Hidden in a copy
 * that does not update itself.
 */
export function UpdatesSection({ gateway }: { gateway: LauncherUpdateGateway }) {
  const { locale, t } = usePresentation();
  const queryClient = useQueryClient();
  const { data: view } = useLauncherUpdate(gateway, true);
  const act = useMutation({
    mutationFn: (action: () => Promise<LauncherUpdateView>) => action(),
    onSuccess: (next) => acceptLauncherUpdateView(queryClient, next),
  });
  if (!view?.available) return null;

  const short = (version: string) => shortVersion(version, view.current);
  const current = t("settings.updates.version", { version: view.current });
  let title: string;
  let line: ReactNode = null;
  let action: ReactNode = null;
  let progress: ReactNode = null;
  if (view.download && view.latest) {
    const { received, total } = view.download;
    title = t("settings.updates.downloading", { version: short(view.latest) });
    line = t("settings.updates.progress", {
      received: formatByteSize(received, locale),
      total: formatByteSize(total, locale),
    });
    progress = <ProgressBar percent={total > 0 ? (received / total) * 100 : null} size="slim" label={title} />;
  } else if (view.ready && view.latest) {
    if (view.blocked === "game") {
      title = t("settings.updates.gameRunning");
      line = t("settings.updates.closeGame");
    } else if (view.blocked === "files") {
      title = t("settings.updates.taskRunning");
      line = t("settings.updates.afterTask");
    } else if (view.opened) {
      title = t("settings.updates.opened");
      line = t("settings.updates.restart");
    } else {
      title = t("settings.updates.ready");
      line = t("settings.updates.version", { version: short(view.latest) });
    }
    action = (
      <button
        className="app-button is-primary"
        type="button"
        disabled={view.blocked !== null || act.isPending}
        onClick={() => act.mutate(() => gateway.install())}
      >
        {t("settings.updates.install")}
      </button>
    );
  } else {
    const answer = view.answer === "up_to_date"
      ? t("settings.updates.upToDate")
      : view.answer === "nothing" ? t("settings.updates.noUpdates") : null;
    title = answer ? `${current} · ${answer}` : current;
    const found = view.answer === "newer" && view.latest ? view.latest : null;
    if (view.checking) {
      line = <><LoaderCircle className="app-spin" aria-hidden="true" />{t("settings.updates.checking")}</>;
    } else if (view.waiting) {
      line = t("settings.updates.waiting");
    } else if (!view.signedIn) {
      line = t("settings.updates.signIn");
    } else if (found) {
      line = t("settings.updates.available", { version: short(found) });
    }
    const idle = view.signedIn && !view.checking && !view.waiting && !act.isPending;
    action = found ? (
      <button
        className="app-button is-quiet"
        type="button"
        disabled={!idle}
        onClick={() => act.mutate(() => gateway.download())}
      >
        <Download aria-hidden="true" />
        {t("settings.updates.download")}
      </button>
    ) : (
      <button
        className="app-button is-quiet"
        type="button"
        disabled={!idle}
        onClick={() => act.mutate(() => gateway.check())}
      >
        <RefreshCw aria-hidden="true" />
        {t("settings.updates.check")}
      </button>
    );
  }

  return (
    <SettingsSection
      icon={<RefreshCw aria-hidden="true" />}
      title={t("settings.updates.title")}
      description={t("settings.updates.description")}
    >
      <div className="settings-switches">
        <Switch
          checked={view.automatic}
          label={t("settings.updates.automatic")}
          help={t("settings.updates.automaticHelp")}
          disabled={act.isPending}
          onChange={(automatic) => act.mutate(() => gateway.setAutomatic(automatic))}
        />
      </div>
      <div className="settings-update">
        <div className="settings-update-copy">
          <strong>{title}</strong>
          {line ? <span>{line}</span> : null}
        </div>
        {action}
        {progress}
        {view.problem ? (
          <p className="settings-update-problem">
            <TriangleAlert aria-hidden="true" />
            {t(problemKeys[view.problem])}
          </p>
        ) : null}
      </div>
      {act.error ? (
        <p className="app-callout" role="alert">{t("common.requestFailed", { error: String(act.error) })}</p>
      ) : null}
    </SettingsSection>
  );
}

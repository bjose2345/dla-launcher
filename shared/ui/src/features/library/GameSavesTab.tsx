import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, LoaderCircle, Pencil, Pin, PinOff, Plus, Trash2 } from "lucide-react";
import { useState } from "react";

import { Switch } from "../../app/Switch";
import { formatByteSize } from "../../formatByteSize";
import { formatDateTime } from "../../i18n/formatters";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { MessageKey } from "../../preferences/preferences";
import { versionLabel } from "./GameCheatsTab";
import type { GameSaves, LibraryGateway, SaveBackup, SaveBackupReason } from "./types";

const gameSavesQueryKey = (installationId: string) => ["library", "saves", installationId] as const;

/** Read again each time the panel shows them: playing a game adds a backup. */
export const gameSavesQuery = (gateway: LibraryGateway, installationId: string) => ({
  queryKey: gameSavesQueryKey(installationId),
  queryFn: () => gateway.readGameSaves!(installationId),
  staleTime: 0,
});

const reasons: Record<Exclude<SaveBackupReason, "manual">, MessageKey> = {
  before_addon: "library.saves.reason.beforeAddon",
  after_playing: "library.saves.reason.afterPlaying",
  before_cheats: "library.saves.reason.beforeCheats",
  before_restore: "library.saves.reason.beforeRestore",
  before_update: "library.saves.reason.beforeUpdate",
};

type Asking = { backup: string; about: "restore" | "delete" | "name" };

/**
 * The backups of a game's saves, newest first: the ones the user made, and
 * the ones the launcher made after playing, before cheats and before a
 * restore.
 */
export function GameSavesTab({
  installationId,
  gateway,
  gameRunning,
}: {
  installationId: string;
  gateway: LibraryGateway;
  gameRunning: boolean;
}) {
  const { t, locale } = usePresentation();
  const queryClient = useQueryClient();
  const queryKey = gameSavesQueryKey(installationId);
  const saves = useQuery(gameSavesQuery(gateway, installationId));
  const [asking, setAsking] = useState<Asking | null>(null);
  const [name, setName] = useState("");
  const [restoredFrom, setRestoredFrom] = useState<string | null>(null);
  const change = useMutation({
    mutationFn: (action: () => Promise<GameSaves>) => action(),
    // A read still on its way would show the list as it was.
    onMutate: () => queryClient.cancelQueries({ queryKey }),
    onSuccess: (view) => {
      queryClient.setQueryData(queryKey, view);
      setAsking(null);
    },
  });

  const view = saves.data;
  if (!view) {
    return saves.isError ? (
      <p className="app-callout" role="alert">
        <AlertTriangle aria-hidden="true" />{t("common.requestFailed", { error: String(saves.error) })}
      </p>
    ) : (
      <p className="library-manage-note"><LoaderCircle className="app-spin" aria-hidden="true" />{t("library.loading")}</p>
    );
  }
  if (!view.available) {
    return <p className="library-manage-help">{t("library.saves.unknown")}</p>;
  }

  const busy = change.isPending;
  const when = (backup: SaveBackup) => formatDateTime(backup.madeAt, locale);
  const size = (files: number, bytes: number) => t("library.saves.size", {
    files: files.toLocaleString(locale),
    size: formatByteSize(bytes, locale),
  });
  const ask = (backup: SaveBackup, about: Asking["about"]) => {
    setRestoredFrom(null);
    setName(backup.label);
    setAsking({ backup: backup.id, about });
  };

  return (
    <div className="library-saves">
      {change.error ? (
        <p className="app-callout" role="alert">
          <AlertTriangle aria-hidden="true" />{t("common.requestFailed", { error: String(change.error) })}
        </p>
      ) : null}
      <section className="library-saves-now">
        <div>
          <h3>{t("library.saves.yours")}</h3>
          <p className="library-manage-help">
            {view.files === 0
              ? t("library.saves.none")
              : `${size(view.files, view.bytes)} ${t(view.backedUp ? "library.saves.backedUp" : "library.saves.notBackedUp")}`}
          </p>
        </div>
        <button
          className="app-button"
          type="button"
          disabled={busy || view.files === 0}
          onClick={() => {
            setRestoredFrom(null);
            change.mutate(() => gateway.backUpGameSaves!(installationId, ""));
          }}
        >
          <Plus aria-hidden="true" />{t("library.saves.backUp")}
        </button>
      </section>
      <Switch
        checked={view.afterPlaying}
        label={t("library.saves.afterPlaying")}
        help={t("library.saves.afterPlayingHelp")}
        disabled={busy}
        onChange={(on) => change.mutate(() => gateway.setGameSavesAfterPlaying!(installationId, on))}
      />
      <section className="library-manage-field">
        <h3>{t("library.saves.backups")}</h3>
        {gameRunning ? <p className="library-manage-help">{t("library.saves.restoreWhileRunning")}</p> : null}
        {restoredFrom ? <p className="library-manage-help" role="status">{t("library.saves.restored", { date: restoredFrom })}</p> : null}
        {view.backups.length === 0 ? (
          <p className="library-manage-help">{t("library.saves.empty")}</p>
        ) : (
          <ul className="library-saves-list">
            {view.backups.map((backup) => {
              const question = asking?.backup === backup.id ? asking.about : null;
              return (
                <li key={backup.id}>
                  <div className="library-saves-row">
                    <div className="library-saves-what">
                      <strong>
                        {when(backup)}
                        {backup.reason === "manual" ? null : <span className="library-saves-chip">{t(reasons[backup.reason])}</span>}
                        {backup.kept ? <span className="library-saves-chip is-kept">{t("library.saves.kept")}</span> : null}
                      </strong>
                      <span>
                        {backup.label ? `${backup.label} · ` : ""}{size(backup.files, backup.bytes)}
                        {backup.version ? ` ${t("library.saves.madeWith", { version: versionLabel(backup.version) })}` : ""}
                      </span>
                    </div>
                    <button className="app-button" type="button" disabled={busy || gameRunning} onClick={() => ask(backup, "restore")}>
                      {t("library.saves.restore")}
                    </button>
                    {backup.kept ? (
                      <button className="library-saves-icon" type="button" disabled={busy} aria-label={t("library.saves.rename")} title={t("library.saves.rename")} onClick={() => ask(backup, "name")}>
                        <Pencil aria-hidden="true" />
                      </button>
                    ) : null}
                    {backup.reason === "manual" ? null : (
                      <button
                        className="library-saves-icon"
                        type="button"
                        disabled={busy}
                        aria-label={t(backup.kept ? "library.saves.letGo" : "library.saves.keep")}
                        title={t(backup.kept ? "library.saves.letGo" : "library.saves.keep")}
                        onClick={() => change.mutate(() => gateway.keepGameSaveBackup!(installationId, backup.id, !backup.kept, backup.label))}
                      >
                        {backup.kept ? <PinOff aria-hidden="true" /> : <Pin aria-hidden="true" />}
                      </button>
                    )}
                    <button className="library-saves-icon" type="button" disabled={busy} aria-label={t("library.saves.delete")} title={t("library.saves.delete")} onClick={() => ask(backup, "delete")}>
                      <Trash2 aria-hidden="true" />
                    </button>
                  </div>
                  {question === "restore" || question === "delete" ? (
                    <div
                      className="library-manage-confirm"
                      role="alertdialog"
                      aria-modal="false"
                      aria-label={t(question === "restore" ? "library.saves.restoreQuestion" : "library.saves.deleteQuestion", { date: when(backup) })}
                    >
                      <span>
                        {t(question === "restore" ? "library.saves.restoreQuestion" : "library.saves.deleteQuestion", { date: when(backup) })}
                        {question === "restore" && backup.version && view.installed && backup.version.day !== view.installed.day
                          ? ` ${t("library.saves.restoreOtherVersion", { backup: versionLabel(backup.version), current: versionLabel(view.installed) })}`
                          : ""}
                      </span>
                      <button
                        className="app-button is-primary"
                        type="button"
                        disabled={busy}
                        onClick={() => change.mutate(() => (
                          question === "restore"
                            ? gateway.restoreGameSaves!(installationId, backup.id).then((restored) => {
                              setRestoredFrom(when(backup));
                              return restored;
                            })
                            : gateway.deleteGameSaveBackup!(installationId, backup.id)
                        ))}
                      >
                        {busy ? <LoaderCircle className="app-spin" aria-hidden="true" /> : null}
                        {t(question === "restore" ? "library.saves.restore" : "library.saves.delete")}
                      </button>
                      <button className="library-manage-link" type="button" disabled={busy} onClick={() => setAsking(null)}>
                        {t("common.cancel")}
                      </button>
                    </div>
                  ) : null}
                  {question === "name" ? (
                    <form
                      className="library-manage-confirm"
                      onSubmit={(event) => {
                        event.preventDefault();
                        change.mutate(() => gateway.keepGameSaveBackup!(installationId, backup.id, true, name));
                      }}
                    >
                      <input
                        className="library-manage-input"
                        aria-label={t("library.saves.rename")}
                        placeholder={t("library.saves.namePlaceholder")}
                        maxLength={80}
                        value={name}
                        autoFocus
                        onChange={(event) => setName(event.target.value)}
                      />
                      <button className="app-button is-primary" type="submit" disabled={busy}>{t("library.saves.saveName")}</button>
                      <button className="library-manage-link" type="button" disabled={busy} onClick={() => setAsking(null)}>
                        {t("common.cancel")}
                      </button>
                    </form>
                  ) : null}
                </li>
              );
            })}
          </ul>
        )}
        <p className="library-manage-help">{t("library.saves.rule")}</p>
      </section>
    </div>
  );
}

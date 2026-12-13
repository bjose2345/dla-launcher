import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, LoaderCircle, RefreshCw } from "lucide-react";

import { Switch } from "../../app/Switch";
import { requestFailedText } from "../../app/requestFailed";
import { formatDateTime, listFormatter } from "../../i18n/formatters";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { MessageKey } from "../../preferences/preferences";
import type { GameCheat, GameCheats, GameVersion, LibraryGateway } from "./types";

export const gameCheatsQueryKey = (installationId: string) => ["library", "cheats", installationId] as const;

/**
 * Read again each time the panel shows them: the launcher fetches newer
 * cheat sheets while it runs.
 */
export const gameCheatsQuery = (gateway: LibraryGateway, installationId: string) => ({
  queryKey: gameCheatsQueryKey(installationId),
  queryFn: () => gateway.readGameCheats!(installationId),
  staleTime: 0,
});

const names: Record<string, MessageKey> = {
  max_money: "library.cheats.name.maxMoney",
  max_level: "library.cheats.name.maxLevel",
  no_damage: "library.cheats.name.noDamage",
  no_encounters: "library.cheats.name.noEncounters",
  gallery: "library.cheats.name.gallery",
};

/** The maker's number when the version has one, else its day. */
export const versionLabel = (version: GameVersion) => version.version ?? version.day;

const helps: Record<string, MessageKey> = {
  max_money: "library.cheats.help.maxMoney",
  max_level: "library.cheats.help.maxLevel",
  no_damage: "library.cheats.help.noDamage",
  no_encounters: "library.cheats.help.noEncounters",
  gallery: "library.cheats.help.gallery",
};

/**
 * The cheats the launcher has for a game: the standard ones every game of
 * its engine gets, and the ones a cheat sheet made for this game. The main
 * switch puts the launcher's cheat script into the game's folder, after
 * backing up the saves; each cheat below it is a switch the running game
 * follows.
 */
export function GameCheatsTab({ installationId, gateway }: { installationId: string; gateway: LibraryGateway }) {
  const { t, locale } = usePresentation();
  const queryClient = useQueryClient();
  const queryKey = gameCheatsQueryKey(installationId);
  const cheats = useQuery(gameCheatsQuery(gateway, installationId));
  const change = useMutation({
    mutationFn: (action: () => Promise<GameCheats>) => action(),
    // A read still on its way would show the switch as it was.
    onMutate: () => queryClient.cancelQueries({ queryKey }),
    onSuccess: (view) => queryClient.setQueryData(queryKey, view),
  });
  const check = useMutation({
    mutationFn: () => gateway.checkCheatSheets!(installationId),
    onMutate: () => queryClient.cancelQueries({ queryKey }),
    onSuccess: (view) => queryClient.setQueryData(queryKey, view),
  });

  const view = cheats.data;
  if (!view) {
    return cheats.isError ? (
      <p className="app-callout" role="alert">
        <AlertTriangle aria-hidden="true" />{t("common.requestFailed", { error: String(cheats.error) })}
      </p>
    ) : (
      <p className="library-manage-note"><LoaderCircle className="app-spin" aria-hidden="true" />{t("library.loading")}</p>
    );
  }
  if (!view.available) {
    return <p className="library-manage-help">{t("library.cheats.none")}</p>;
  }

  const failure = change.error ?? check.error;
  const cheatLabel = (cheat: GameCheat) => {
    const name = names[cheat.id];
    return name
      ? t(name)
      : cheat.name[locale] ?? cheat.name[locale.split("-")[0] ?? ""] ?? cheat.name.en ?? cheat.id;
  };
  const cheatHelp = (cheat: GameCheat) => t(
    helps[cheat.id] ?? (cheat.changesSave ? "library.cheats.help.changesSave" : "library.cheats.help.whileOn"),
  );
  const busy = change.isPending || check.isPending;
  const hasSheet = view.revision > 0;
  const versions = view.tested.map(versionLabel).join(", ");
  const sameVersion = view.installed
    ? view.tested.some((version) => version.day === view.installed!.day)
    : null;
  const tested = view.tested.length === 0
    ? null
    : !view.installed
      ? t("library.cheats.tested", { versions })
      : sameVersion
        ? t("library.cheats.testedSame", { version: versionLabel(view.installed) })
        : t("library.cheats.testedOther", { versions, version: versionLabel(view.installed) });
  const mark: MessageKey | null = !hasSheet
    ? "library.cheats.mark.untested"
    : sameVersion === null || view.tested.length === 0
      ? null
      : sameVersion
        ? "library.cheats.mark.tested"
        : "library.cheats.mark.testedOther";
  const standard = view.cheats.filter((cheat) => cheat.standard);
  const own = view.cheats.filter((cheat) => !cheat.standard);
  // With the main switch off the cheats are named, not offered.
  const cheatList = (cheats: GameCheat[]) => (view.on ? (
    <div className="library-cheats-list">
      {cheats.map((cheat) => (
        <Switch
          key={cheat.id}
          checked={cheat.on}
          label={cheatLabel(cheat)}
          help={cheatHelp(cheat)}
          disabled={busy}
          onChange={(on) => change.mutate(() => gateway.setGameCheat!(installationId, cheat.id, on))}
        />
      ))}
    </div>
  ) : (
    <p className="library-manage-help">{listFormatter(locale).format(cheats.map(cheatLabel))}</p>
  ));

  return (
    <div className="library-cheats">
      <p className="app-callout is-warning">
        <AlertTriangle aria-hidden="true" />{t("library.cheats.warning")}
      </p>
      {failure ? (
        <p className="app-callout" role="alert">
          <AlertTriangle aria-hidden="true" />{requestFailedText(t, failure)}
        </p>
      ) : null}
      <Switch
        checked={view.on}
        label={t("library.cheats.main")}
        help={t(view.on ? "library.cheats.mainOnHelp" : "library.cheats.mainHelp")}
        disabled={busy}
        onChange={(on) => change.mutate(() => (
          on ? gateway.turnOnGameCheats!(installationId) : gateway.turnOffGameCheats!(installationId)
        ))}
      />
      {gateway.readGameSaves ? <p className="library-manage-help">{t("library.cheats.savesBackup")}</p> : null}
      {standard.length > 0 ? (
        <section className="library-manage-field">
          <h3 className="library-cheats-heading">
            {t("library.cheats.standard")}
            {mark ? (
              <span className={mark === "library.cheats.mark.tested" ? "library-cheats-mark is-tested" : "library-cheats-mark"}>
                {t(mark)}
              </span>
            ) : null}
          </h3>
          {view.on ? <p className="library-manage-help">{t("library.cheats.listHelp")}</p> : null}
          {cheatList(standard)}
        </section>
      ) : null}
      <section className="library-manage-field">
        <div className="library-cheats-sheet">
          <div>
            <h3>{t("library.cheats.own")}</h3>
            <p className="library-manage-help">
              {hasSheet ? t("library.cheats.sheetInfo", { revision: view.revision }) : t("library.cheats.ownNone")}
              {tested ? ` ${tested}` : null}
              {view.sheetsCheckedAt
                ? ` ${t("library.cheats.sheetChecked", { date: formatDateTime(view.sheetsCheckedAt, locale) })}`
                : null}
            </p>
          </div>
          {gateway.checkCheatSheets ? (
            <button className="app-button" type="button" disabled={busy} onClick={() => check.mutate()}>
              {check.isPending
                ? <LoaderCircle className="app-spin" aria-hidden="true" />
                : <RefreshCw aria-hidden="true" />}
              {t("library.cheats.check")}
            </button>
          ) : null}
        </div>
        {own.length > 0 ? cheatList(own) : null}
      </section>
    </div>
  );
}

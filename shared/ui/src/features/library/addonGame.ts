import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";

import { useGatewaySubscription } from "../../app/useGatewaySubscription";
import type { MessageKey } from "../../i18n/catalogs";
import { gameTranslationKey, shownGamesKey } from "../translation/GameTranslationTab";
import { gameCheatsQueryKey } from "./GameCheatsTab";
import { gameFixKey, turnedOffKeys } from "./GameFixNotice";
import type {
  AddonFolder,
  AddonGameAction,
  AddonGameFailure,
  AddonGameProgress,
  AddonGameView,
  GameAddon,
  LibraryAddonGame,
  LibraryGateway,
  NamedWork,
} from "./types";

/** Every add-on's card and every game's add-ons: a change to one work can move the others too. */
export const addonGamesKey = ["library", "addon-game"] as const;
const addonGameKey = (installationId: string) => [...addonGamesKey, "of", installationId] as const;
const gameAddonsKey = (installationId: string) => [...addonGamesKey, "in", installationId] as const;

/** The add-on is in its game, with its files of now: what every check mark says. */
export const addonIsIn = ({ state, older }: Pick<AddonGameView, "state" | "older">) => state === "in_game" && !older;

/**
 * The Library's add-ons the launcher put into their games, for the lists to
 * mark, each with the installation of its game. One the player copied himself is known to its card alone, which
 * reads the folders.
 */
export function useAddonsInGames(gateway: Pick<LibraryGateway, "readLibraryAddonGames">): ReadonlyMap<string, string> {
  const answer = useQuery({
    queryKey: [...addonGamesKey, "library"],
    queryFn: () => gateway.readLibraryAddonGames!(),
    enabled: Boolean(gateway.readLibraryAddonGames),
    staleTime: 0,
    select: gamesOfAddons,
  });
  return answer.data ?? noAddons;
}

const noAddons: ReadonlyMap<string, string> = new Map();
const gamesOfAddons = (addons: LibraryAddonGame[]) => (
  new Map(addons.filter(addonIsIn).map((addon) => [addon.installationId, addon.baseInstallationId]))
);

type AddonGameGateway = Pick<
  LibraryGateway,
  | "readAddonGame" | "readGameAddons" | "forgetAddonsBack" | "installAddonIntoGame" | "removeAddonFromGame"
  | "subscribeAddonGameProgress" | "openAddonPlace"
>;

/** How a job ended, in words, with the add-on it names. */
export interface AddonGameNote {
  messageKey: MessageKey;
  other: NamedWork | null;
  done: boolean;
}

export interface AddonGame {
  /** The add-on's card; null until read, and for a work that is no add-on. */
  view: AddonGameView | null;
  /** The add-ons of a game; none for an add-on. */
  gameAddons: GameAddon[];
  /** The job under way, from the click until the card is read after its last progress. */
  working: { action: AddonGameAction; addonInstallationId: string | null } | null;
  notes: AddonGameNote[];
  /** The add-on that may be for another version, until the player answers. */
  asksAnyway: string | null;
  install: (addonInstallationId: string, anyway?: boolean) => void;
  remove: (operationId: string) => void;
  /** Takes back the question, and what the last job said. */
  dismiss: () => void;
  openFolder: (folder: AddonFolder) => void;
}

export function addonFailureKey(
  code: AddonGameFailure | string | null,
  action: AddonGameAction,
  hasOther: boolean,
): MessageKey {
  switch (code) {
    case "busy": return "library.fix.problem.busy";
    case "in_use": return "library.fix.problem.inUse";
    case "fix_first": return "addon.game.problem.fixFirst";
    case "no_space": return "addon.game.problem.noSpace";
    case "originals_missing": return "addon.game.problem.originalsMissing";
    case "already_in": return "addon.place.alreadyIn";
    case "clash": if (hasOther) return "addon.game.problem.clash"; break;
    case "addon_first": if (hasOther) return "addon.game.problem.addonFirst"; break;
  }
  return action === "install" ? "addon.game.problem.installFailed" : "addon.game.problem.removeFailed";
}

const isTerminal = (progress: AddonGameProgress) => progress.stage === "done" || progress.stage === "failed";

function notesOf(progress: AddonGameProgress, view: AddonGameView | null, ready: boolean): AddonGameNote[] {
  const { action, code, other } = progress;
  const notes: AddonGameNote[] = [];
  if (progress.stage === "done") {
    if (action === "remove") {
      notes.push({
        messageKey: progress.left > 0 ? "addon.game.removedKept" : "addon.game.removed",
        other: null,
        done: true,
      });
    }
    // The card says these itself.
  } else if (
    code !== "unfinished" && code !== "other_version"
    && !(code === "already_in" && view?.state === "already_in")
    // The card no longer offers it: that says enough.
    && !(code === "no_place" && !ready)
  ) {
    notes.push({ messageKey: addonFailureKey(code, action, other !== null), other, done: false });
  }
  notes.push(...progress.turnedOff.map((change) => ({ messageKey: turnedOffKeys[change], other: null, done: false })));
  return notes;
}

/**
 * An add-on and its game (ADR 0120), for the card of either: what the card
 * shows, the job under way and how the last one ended. The add-on's folders
 * are read again each time its card shows, and once a folder was opened, when
 * the player comes back to the window: they may have copied the files.
 */
export function useAddonGame(
  gateway: AddonGameGateway,
  { addon, game }: { addon: string | null; game: string | null },
): AddonGame {
  const queryClient = useQueryClient();
  const canRead = Boolean(gateway.readAddonGame && gateway.openAddonPlace);
  const canChange = Boolean(
    gateway.installAddonIntoGame && gateway.removeAddonFromGame && gateway.subscribeAddonGameProgress,
  );
  const card = useQuery({
    queryKey: addonGameKey(addon ?? ""),
    queryFn: () => gateway.readAddonGame!(addon!),
    enabled: canRead && addon !== null,
    staleTime: 0,
  });
  const inGame = useQuery({
    queryKey: gameAddonsKey(game ?? ""),
    queryFn: () => gateway.readGameAddons!(game!),
    enabled: canChange && Boolean(gateway.readGameAddons) && game !== null,
    staleTime: 0,
  });
  const shown = addon ?? game;
  const [latest, setLatest] = useState<{ progress: AddonGameProgress; at: number } | null>(null);
  const [openedFor, setOpenedFor] = useState<string | null>(null);

  const accept = (progress: AddonGameProgress) => {
    setLatest((current) => (
      current?.progress.operationId === progress.operationId && isTerminal(current.progress)
        ? current
        : { progress, at: Date.now() }
    ));
    if (!isTerminal(progress)) return;
    const base = progress.baseInstallationId;
    void queryClient.invalidateQueries({ queryKey: addonGamesKey });
    void queryClient.invalidateQueries({ queryKey: gameFixKey(base) });
    void queryClient.invalidateQueries({ queryKey: gameTranslationKey(base) });
    void queryClient.invalidateQueries({ queryKey: shownGamesKey });
    void queryClient.invalidateQueries({ queryKey: gameCheatsQueryKey(base) });
    void queryClient.invalidateQueries({ queryKey: ["library", "installation-health", base] });
  };
  useGatewaySubscription(
    canChange && shown !== null ? gateway.subscribeAddonGameProgress?.bind(gateway) : undefined,
    accept,
    [gateway],
  );
  const start = useMutation({
    mutationFn: (job: { action: "install"; id: string; anyway: boolean } | { action: "remove"; id: string }) => (
      job.action === "install"
        ? gateway.installAddonIntoGame!(job.id, job.anyway)
        : gateway.removeAddonFromGame!(job.id)
    ),
    onSuccess: accept,
    onError: () => void queryClient.invalidateQueries({ queryKey: addonGamesKey }),
  });
  const { reset } = start;
  useEffect(() => {
    setLatest(null);
    reset();
  }, [shown, reset]);

  // Said once: what went back by itself is news until the card is left.
  const saysBack = game !== null && Boolean(inGame.data?.some((item) => item.back));
  useEffect(() => {
    if (!saysBack || game === null) return;
    return () => {
      queryClient.setQueryData<GameAddon[]>(gameAddonsKey(game), (list) => (
        list?.map((item) => ({ ...item, back: false }))
      ));
      gateway.forgetAddonsBack?.(game).catch(() => undefined);
    };
  }, [saysBack, game, gateway, queryClient]);

  const { refetch } = card;
  const opened = addon !== null && openedFor === addon;
  useEffect(() => {
    if (!opened) return;
    const ask = () => void refetch();
    window.addEventListener("focus", ask);
    return () => window.removeEventListener("focus", ask);
  }, [opened, refetch]);

  const answer = addon === null ? inGame : card;
  const own = latest && (addon === null
    ? latest.progress.baseInstallationId === game
    : latest.progress.addonInstallationId === addon) ? latest : null;
  // A job done, or one that found no place, stays on screen until the card is
  // read again, so the button it answered never shows once more in between.
  const reading = (own?.progress.stage === "done" || own?.progress.code === "no_place")
    && Math.max(answer.dataUpdatedAt, answer.errorUpdatedAt) < own.at;
  const listed = inGame.data?.find((item) => item.working !== null);
  const working = start.isPending
    ? {
      action: start.variables.action,
      addonInstallationId: start.variables.action === "install"
        ? start.variables.id
        : addon ?? inGame.data?.find((item) => item.operationId === start.variables.id)?.addonInstallationId ?? null,
    }
    : own
      ? !isTerminal(own.progress) || reading
        ? { action: own.progress.action, addonInstallationId: own.progress.addonInstallationId }
        : null
      : card.data?.working
        ? { action: card.data.working, addonInstallationId: addon }
        : listed ? { action: listed.working!, addonInstallationId: listed.addonInstallationId } : null;
  const view = addon === null ? null : card.data ?? null;
  const ready = addon === null
    ? Boolean(inGame.data?.some((item) => item.ready && item.addonInstallationId === own?.progress.addonInstallationId))
    : view?.state === "ready";
  const ended = working === null && own ? own.progress : null;
  const notes = working !== null
    ? []
    : start.isError
      ? [{ messageKey: addonFailureKey(null, start.variables.action, false), other: null, done: false }]
      : ended ? notesOf(ended, view, ready) : [];

  return {
    view,
    gameAddons: game === null ? [] : inGame.data ?? [],
    working,
    notes,
    asksAnyway: ended?.code === "other_version" ? ended.addonInstallationId : null,
    install: (id, anyway = false) => start.mutate({ action: "install", id, anyway }),
    remove: (id) => start.mutate({ action: "remove", id }),
    dismiss: () => {
      setLatest(null);
      reset();
    },
    openFolder: (folder) => {
      if (addon === null) return;
      setOpenedFor(addon);
      gateway.openAddonPlace!(addon, folder).catch(() => void refetch());
    },
  };
}

/** What an uninstall refused because the add-on is still in a game answers with, or null for another failure. */
export function stillInGame(error: unknown): { messageKey: MessageKey; other: string } | null {
  const [, code, other = ""] = /^addon_still_in_game:(\w+):(.*)$/s.exec(
    error instanceof Error ? error.message : String(error),
  ) ?? [];
  return code ? { messageKey: addonFailureKey(code, "remove", other !== ""), other } : null;
}

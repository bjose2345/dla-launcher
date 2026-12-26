import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, LoaderCircle, Wrench } from "lucide-react";
import { useEffect, useState } from "react";

import { useGatewaySubscription } from "../../app/useGatewaySubscription";
import type { MessageKey } from "../../i18n/catalogs";
import { usePresentation } from "../../preferences/PresentationProvider";
import { gameTranslationKey, shownGamesKey } from "../translation/GameTranslationTab";
import { gameCheatsQueryKey } from "./GameCheatsTab";
import type { FixAction, GameFixProgress, GameFixView, LibraryGateway } from "./types";

export const gameFixKey = (installationId: string) => ["library", "fix", installationId] as const;

type FixGateway = Pick<LibraryGateway, "readGameFix" | "applyGameFix" | "undoGameFix" | "subscribeGameFixProgress">;

export interface GameFix {
  /** The view to show from, once read; null where nothing about fixes is shown. */
  view: GameFixView | null;
  /** The apply or undo under way, from the click until the view is read after its last progress. */
  working: FixAction | null;
  /** Why the last apply or undo stopped, and what it left off. */
  problems: MessageKey[];
  apply: (letter: string) => void;
  undo: () => void;
}

function problemKey(progress: GameFixProgress): MessageKey | null {
  if (progress.stage !== "failed") return null;
  const apply = progress.action === "apply";
  switch (progress.code) {
    case "busy": return "library.fix.problem.busy";
    case "declined": return "library.fix.problem.declined";
    case "download_failed": return "library.fix.problem.download";
    case "in_use": return "library.fix.problem.inUse";
    case "originals_missing": return "library.fix.problem.originalsMissing";
    case "not_offered": return apply ? "library.fix.problem.gone" : null;
    // The view says the change was cut short, and offers to remove it.
    case "unfinished": return null;
    default: return apply ? "library.fix.problem.applyFailed" : "library.fix.problem.removeFailed";
  }
}

export const turnedOffKeys = {
  translation: "library.fix.turnedOff.translation",
  cheats: "library.fix.turnedOff.cheats",
} as const satisfies Record<string, MessageKey>;

const isTerminal = (progress: GameFixProgress) => progress.stage === "done" || progress.stage === "failed";

/**
 * The fix of one installed game, where the launcher can apply fixes: the
 * view, the job under way and how the last one ended. A job's last progress
 * reads the view again, and the translation and cheats it took out and put
 * back. Nothing is read for `installationId` null.
 */
export function useGameFix(gateway: FixGateway, installationId: string | null): GameFix {
  const queryClient = useQueryClient();
  const enabled = Boolean(
    gateway.readGameFix && gateway.applyGameFix && gateway.undoGameFix && gateway.subscribeGameFixProgress,
  ) && installationId !== null;
  const view = useQuery({
    queryKey: gameFixKey(installationId ?? ""),
    queryFn: () => gateway.readGameFix!(installationId!),
    enabled,
    staleTime: 0,
  });
  // When the last progress came: the view read before it still shows the game as it was.
  const [latest, setLatest] = useState<{ progress: GameFixProgress; at: number } | null>(null);
  useEffect(() => setLatest(null), [installationId]);
  const settled = (progress: GameFixProgress) => {
    const id = progress.installationId;
    void queryClient.invalidateQueries({ queryKey: gameFixKey(id) });
    void queryClient.invalidateQueries({ queryKey: gameTranslationKey(id) });
    void queryClient.invalidateQueries({ queryKey: shownGamesKey });
    void queryClient.invalidateQueries({ queryKey: gameCheatsQueryKey(id) });
    // A fix with its own program drops the start the player chose.
    void queryClient.invalidateQueries({ queryKey: ["library", "installation", id] });
    void queryClient.invalidateQueries({ queryKey: ["library", "start-programs", id] });
  };
  const accept = (progress: GameFixProgress) => {
    setLatest((current) => (
      current?.progress.operationId === progress.operationId && isTerminal(current.progress)
        ? current
        : { progress, at: Date.now() }
    ));
    if (isTerminal(progress)) settled(progress);
  };
  useGatewaySubscription(enabled ? gateway.subscribeGameFixProgress?.bind(gateway) : undefined, accept, [gateway]);
  const start = useMutation({
    mutationFn: (action: { kind: FixAction; letter?: string }) => (
      action.kind === "apply"
        ? gateway.applyGameFix!(installationId!, action.letter!)
        : gateway.undoGameFix!(installationId!)
    ),
    onSuccess: accept,
  });

  const own = latest?.progress.installationId === installationId ? latest.progress : null;
  // A job done stays on screen until the view is read again, so the offer it
  // answered never shows once more in between.
  const reading = own?.stage === "done" && Math.max(view.dataUpdatedAt, view.errorUpdatedAt) < latest!.at;
  const working = start.isPending
    ? start.variables?.kind ?? null
    : own
      ? !isTerminal(own) || reading ? own.action : null
      : view.data?.working ?? null;
  const problems: MessageKey[] = [];
  if (start.isError) {
    problems.push(start.variables?.kind === "undo" ? "library.fix.problem.removeFailed" : "library.fix.problem.applyFailed");
  } else if (own && isTerminal(own) && !reading && !start.isPending) {
    const problem = problemKey(own);
    if (problem) problems.push(problem);
    problems.push(...own.turnedOff.map((change) => turnedOffKeys[change]));
  }
  return {
    view: enabled ? view.data ?? null : null,
    working: enabled ? working : null,
    problems: enabled && !working ? problems : [],
    apply: (letter) => start.mutate({ kind: "apply", letter }),
    undo: () => start.mutate({ kind: "undo" }),
  };
}

/**
 * The fix notice under a game's actions: an offer, a newer letter, the job
 * under way, a change cut short, or how the last job ended. Nothing when
 * there is none of these, so a game without a fix shows nothing at all.
 */
export function GameFixNotice({ fix }: { fix: GameFix }) {
  const { t } = usePresentation();
  const { view, working, problems } = fix;
  let icon = <AlertTriangle aria-hidden="true" />;
  let title: string | null = null;
  let line: string | null = null;
  let action: { label: string; run: () => void } | null = null;
  if (working) {
    icon = <LoaderCircle className="app-spin" aria-hidden="true" />;
    title = t(working === "apply" ? "library.fix.applying" : "library.fix.removing");
  } else if (view?.unfinished) {
    title = t("library.fix.unfinished");
    action = { label: t("library.fix.remove"), run: fix.undo };
  } else if (view?.offer && view.checked) {
    const letter = view.offer.letter;
    icon = <Wrench aria-hidden="true" />;
    title = t(view.applied ? "library.fix.newer" : "library.fix.available");
    line = view.applied ? null : t("library.fix.availableHelp");
    action = { label: t(view.applied ? "library.fix.update" : "library.fix.apply"), run: () => fix.apply(letter) };
  }
  if (!title && problems.length === 0) return null;

  return (
    <div className="game-update">
      <div className="game-update-notice" role="status">
        {icon}
        <div>
          {title ? <strong>{title}</strong> : null}
          {line ? <p>{line}</p> : null}
          {problems.map((problem) => <p key={problem}>{t(problem)}</p>)}
        </div>
        {action ? <button className="app-button" type="button" onClick={action.run}>{action.label}</button> : null}
      </div>
    </div>
  );
}

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useRef, useState } from "react";

import { AnimatedDots } from "../../app/AnimatedDots";
import { Notice } from "../../app/Notice";
import { useGatewaySubscription } from "../../app/useGatewaySubscription";
import { requestFailedText } from "../../app/requestFailed";
import { usePresentation } from "../../preferences/PresentationProvider";
import { formatDuration } from "./LaunchHistory";
import { installationTitle } from "./libraryPresentation";
import { launchActivityIsActive, type LaunchActivity, type LibraryGateway, type QuickExitOffer } from "./types";
import { pluralText } from "../../i18n/pluralText";

export type ActiveLaunchGateway = Pick<
  LibraryGateway,
  | "listRecentLaunches"
  | "subscribeLaunchActivity"
  | "launchInstallation"
  | "readInstallation"
  | "readQuickExitOffer"
  | "tryNextProgram"
  | "undoRememberedStart"
>;

/**
 * How often to ask for the launches again: without launch events, often while
 * one runs and now and then otherwise; with events, only a slow safety net
 * while one runs.
 */
export function launchPollInterval(activities: LaunchActivity[] | undefined, eventsAvailable: boolean): number | false {
  const active = activities?.some((activity) => launchActivityIsActive(activity.status)) ?? false;
  if (!eventsAvailable) return active ? 750 : 15_000;
  return active ? 5_000 : false;
}

/**
 * A game that ends by itself this soon after it started most likely could
 * not run; a program tried in its place is kept once it has run this long.
 * The launcher checks it is the same as its own.
 */
const QUICK_EXIT_MS = 15_000;

export function activeLaunch(activities: LaunchActivity[]): LaunchActivity | null {
  return activities.find((activity) => launchActivityIsActive(activity.status)) ?? null;
}

/**
 * The launches that just ended by themselves right after they started.
 * `handled` holds the launches already looked at; the finished ones among
 * `activities` are added to it, so each is reported once.
 */
export function quickExits(activities: LaunchActivity[], handled: Set<string>): LaunchActivity[] {
  const found: LaunchActivity[] = [];
  for (const activity of activities) {
    if (handled.has(activity.id) || launchActivityIsActive(activity.status)) continue;
    handled.add(activity.id);
    // A crash counts too: the game started, then failed on its own. One that
    // never started has no duration and gets the launch error instead.
    if (
      (activity.status === "exited" || activity.status === "failed")
      && activity.stopRequestedAt === null
      && activity.durationMs !== null
      && activity.durationMs < QUICK_EXIT_MS
    ) {
      found.push(activity);
    }
  }
  return found;
}

interface Closed {
  activity: LaunchActivity;
  title: string;
  offer: QuickExitOffer;
}

/** A program started from the notice in place of one that closed. */
interface Tried {
  activityId: string;
  installationId: string;
  title: string;
  program: string;
}

export function ActiveLaunchPill({
  gateway,
  onOpenLibrary,
  onChooseProgram,
}: {
  gateway: ActiveLaunchGateway;
  onOpenLibrary: () => void;
  /** Opens Edit details at the program the work starts with. */
  onChooseProgram?: (installationId: string) => void;
}) {
  const { locale, t } = usePresentation();
  const queryClient = useQueryClient();
  const launches = useQuery({
    queryKey: ["library", "launches", "recent"],
    queryFn: () => gateway.listRecentLaunches(50),
    refetchInterval: (query) => launchPollInterval(query.state.data, Boolean(gateway.subscribeLaunchActivity)),
  });
  const invalidate = () => Promise.all([
    queryClient.invalidateQueries({ queryKey: ["library", "launches"] }),
    queryClient.invalidateQueries({ queryKey: ["library", "shelves"] }),
  ]);
  useGatewaySubscription(
    gateway.subscribeLaunchActivity?.bind(gateway),
    (activity) => {
      void queryClient.invalidateQueries({ queryKey: ["library", "launches"] });
      // Shelves count a launch once it has ended.
      if (!launchActivityIsActive(activity.status)) {
        void queryClient.invalidateQueries({ queryKey: ["library", "shelves"] });
      }
    },
    [gateway],
  );
  const relaunch = useMutation({
    mutationFn: (installationId: string) => gateway.launchInstallation(installationId),
    onSettled: invalidate,
  });
  const [tried, setTried] = useState<Tried | null>(null);
  const [kept, setKept] = useState<Tried | null>(null);
  const tryNext = useMutation({
    mutationFn: ({ closed }: { closed: Closed; program: string }) => gateway.tryNextProgram!(closed.activity.installationId),
    onSuccess: (activity, { closed, program }) => setTried({
      activityId: activity.id,
      installationId: activity.installationId,
      title: closed.title,
      program,
    }),
    onSettled: invalidate,
  });
  // What the work starts with shows in Edit details.
  const startChanged = useCallback((installationId: string) => Promise.all([
    queryClient.invalidateQueries({ queryKey: ["library", "installation", installationId] }),
    queryClient.invalidateQueries({ queryKey: ["library", "start-programs", installationId] }),
  ]), [queryClient]);
  const undo = useMutation({
    mutationFn: (installationId: string) => gateway.undoRememberedStart!(installationId),
    onSettled: (_undone, _error, installationId) => startChanged(installationId),
  });
  const active = activeLaunch(launches.data ?? []);
  const elapsed = useElapsed(active?.startedAt ?? null);

  // Launches that had finished before the launcher opened are not news.
  const handled = useRef<Set<string> | null>(null);
  const [closed, setClosed] = useState<Closed | null>(null);
  useEffect(() => {
    const activities = launches.data;
    if (!activities) return;
    if (!handled.current) {
      handled.current = new Set(
        activities.filter((activity) => !launchActivityIsActive(activity.status)).map((activity) => activity.id),
      );
      return;
    }
    const [exited] = quickExits(activities, handled.current);
    if (!exited) return;
    const offer: Promise<QuickExitOffer> = gateway.readQuickExitOffer
      ? gateway.readQuickExitOffer(exited.id).catch(() => ({ kind: "try_again" }))
      : Promise.resolve({ kind: "try_again" });
    void Promise.all([
      gateway.readInstallation(exited.installationId).then(installationTitle, () => exited.targetPath ?? ""),
      offer,
    ]).then(([title, offer]) => {
      // The game went on in another of its programs: nothing closed.
      setClosed(offer.kind === "handed_over" ? null : { activity: exited, title, offer });
    });
  }, [gateway, launches.data]);

  // A program tried in place of one that closed is kept once it has run
  // as long as a start that did not close at once; one that closes sooner
  // is a quick exit again.
  useEffect(() => {
    if (!tried) return;
    const activity = launches.data?.find((candidate) => candidate.id === tried.activityId);
    if (!activity) return;
    const ranLongEnough = launchActivityIsActive(activity.status)
      ? active?.id === activity.id && elapsed !== null && elapsed >= QUICK_EXIT_MS
      : activity.durationMs !== null && activity.durationMs >= QUICK_EXIT_MS;
    if (ranLongEnough) {
      setKept(tried);
      setTried(null);
      void startChanged(tried.installationId);
    } else if (!launchActivityIsActive(activity.status)) {
      setTried(null);
    }
  }, [active?.id, elapsed, launches.data, startChanged, tried]);

  const seconds = Math.max(1, Math.round((closed?.activity.durationMs ?? 0) / 1_000));
  const tryAgain = closed ? {
    label: t("library.launchAgain"),
    onClick: () => {
      relaunch.mutate(closed.activity.installationId);
      setClosed(null);
    },
  } : null;
  const nextProgram = closed?.offer.kind === "next" ? closed.offer.program : null;
  const closedOffer = closed && tryAgain
    ? nextProgram !== null && gateway.tryNextProgram
      ? {
        detail: t("library.closedSoonTryProgram", { program: nextProgram }),
        actions: [
          {
            label: t("library.startProgram", { program: nextProgram }),
            primary: true,
            onClick: () => {
              tryNext.mutate({ closed, program: nextProgram });
              setClosed(null);
            },
          },
          tryAgain,
        ],
      }
      : closed.offer.kind === "choose_program" && onChooseProgram
        ? {
          detail: t("library.closedSoonChooseProgram"),
          actions: [
            {
              label: t("library.chooseProgram"),
              primary: true,
              onClick: () => {
                onChooseProgram(closed.activity.installationId);
                setClosed(null);
              },
            },
            tryAgain,
          ],
        }
        : { detail: t("library.closedSoonHelp"), actions: [{ ...tryAgain, primary: true }] }
    : null;
  const failure = relaunch.error ?? tryNext.error ?? undo.error;
  const notice = closed && closedOffer ? (
    <Notice
      tone="problem"
      title={pluralText(t, locale, seconds, "library.closedSoonOne", "library.closedSoon", { title: closed.title, seconds })}
      detail={closedOffer.detail}
      actions={closedOffer.actions}
      onClose={() => setClosed(null)}
    />
  ) : kept ? (
    <Notice
      title={t("library.startsWithProgramNow", { title: kept.title, program: kept.program })}
      actions={gateway.undoRememberedStart ? [{
        label: t("library.manage.undo"),
        onClick: () => {
          undo.mutate(kept.installationId);
          setKept(null);
        },
      }] : []}
      onClose={() => setKept(null)}
    />
  ) : failure ? (
    <Notice
      tone="problem"
      title={requestFailedText(t, failure)}
      onClose={() => {
        relaunch.reset();
        tryNext.reset();
        undo.reset();
      }}
    />
  ) : null;

  if (!active) return notice;

  return (
    <>
      <button className="app-launch-running" type="button" onClick={onOpenLibrary}>
        <strong>{t("library.launchStatus.running")}</strong>
        <AnimatedDots />
        {elapsed === null ? null : <small>{formatDuration(elapsed, t)}</small>}
      </button>
      {notice}
    </>
  );
}

function useElapsed(startedAt: string | null): number | null {
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (!startedAt) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [startedAt]);

  if (!startedAt) return null;
  const started = Date.parse(startedAt);
  return Number.isNaN(started) ? null : Math.max(0, now - started);
}

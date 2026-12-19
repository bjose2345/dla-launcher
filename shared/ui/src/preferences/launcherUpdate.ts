import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { useEffect } from "react";

import { newestView } from "../app/revisionedView";

export type LauncherUpdateAnswer = "nothing" | "up_to_date" | "newer";
export type LauncherUpdateProblem = "check" | "download" | "verify" | "disk_space" | "install";
export type LauncherInstallBlocker = "game" | "files";
/** Why the launcher came back from an install still on its old version. */
export type LauncherInstallReturn = "cancelled" | "failed";

/** The launcher's own updates, as the Rust side holds them (ADR 0100). */
export interface LauncherUpdateView {
  /** Counts changes on the Rust side; the higher revision is the newer view. */
  revision: number;
  /** This copy updates itself; otherwise nothing about updates is shown. */
  available: boolean;
  automatic: boolean;
  current: string;
  signedIn: boolean;
  checking: boolean;
  /** A check or download waits for the game downloads to finish. */
  waiting: boolean;
  answer: LauncherUpdateAnswer | null;
  /** The later version, while one is known. */
  latest: string | null;
  download: { received: number; total: number } | null;
  /** The later version is downloaded and verified. */
  ready: boolean;
  blocked: LauncherInstallBlocker | null;
  /** The corner notice is due: ready, and not answered for this version. */
  notice: boolean;
  /** The installer was opened beside the running launcher. */
  opened: boolean;
  /**
   * The ready version was not installed: the launcher closed to install it
   * and came back without it, or the installer was declined or did not
   * start. A short notice says so once.
   */
  notInstalled: LauncherInstallReturn | null;
  problem: LauncherUpdateProblem | null;
}

export interface LauncherUpdateGateway {
  read(): Promise<LauncherUpdateView>;
  setAutomatic(automatic: boolean): Promise<LauncherUpdateView>;
  check(): Promise<LauncherUpdateView>;
  download(): Promise<LauncherUpdateView>;
  /**
   * Installs the verified update, closing the launcher, which comes back in
   * the new version; or opens the installer where the system needs the
   * player to finish. The view says when it could not.
   */
  install(): Promise<LauncherUpdateView>;
  /** The corner notice does not show again for this version. */
  later(version: string): Promise<LauncherUpdateView>;
  subscribe(listener: (view: LauncherUpdateView) => void): () => void;
}

export const LAUNCHER_UPDATE_QUERY_KEY = ["launcher-update"] as const;

/**
 * "alpha.10" for "0.1.0-alpha.10" while the running version has the same
 * number before its pre-release part; the whole version otherwise.
 */
export function shortVersion(version: string, current: string): string {
  const withoutBuild = (value: string) => value.split("+")[0] ?? value;
  const core = (value: string) => withoutBuild(value).split("-")[0] ?? value;
  const full = withoutBuild(version);
  const preRelease = full.slice(core(version).length + 1);
  return preRelease && core(version) === core(current) ? preRelease : full;
}

/** Whether Settings carries the dot: an update is ready and its notice was answered. */
export function launcherUpdateWaits(view: LauncherUpdateView | undefined): boolean {
  return Boolean(view?.available && view.ready && !view.notice);
}

/**
 * The update view, kept current by the gateway's change events. `poll`
 * asks again every few seconds while an update is ready, so a game started
 * or a download finished meanwhile shows on the Install button.
 */
export function useLauncherUpdate(gateway: LauncherUpdateGateway | undefined, poll = false) {
  const queryClient = useQueryClient();
  const query = useQuery({
    queryKey: LAUNCHER_UPDATE_QUERY_KEY,
    queryFn: async () => newestView(
      queryClient.getQueryData<LauncherUpdateView>(LAUNCHER_UPDATE_QUERY_KEY),
      await gateway!.read(),
    ),
    enabled: gateway !== undefined,
    refetchInterval: (current) => (poll && current.state.data?.ready ? 5_000 : false),
  });
  useEffect(() => {
    if (!gateway) return undefined;
    return gateway.subscribe((view) => acceptLauncherUpdateView(queryClient, view));
  }, [gateway, queryClient]);
  return query;
}

/** Stores a view from a command or event unless a newer one is already held. */
export function acceptLauncherUpdateView(queryClient: QueryClient, next: LauncherUpdateView) {
  queryClient.setQueryData<LauncherUpdateView>(
    LAUNCHER_UPDATE_QUERY_KEY,
    (current) => newestView(current, next),
  );
}

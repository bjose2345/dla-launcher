import { useQuery, useQueryClient } from "@tanstack/react-query";
import { CloudDownload, Folder, FolderSearch2, LoaderCircle, LogIn, RefreshCw } from "lucide-react";
import { useState } from "react";

import { errorMessage } from "../../app/errorMessage";
import { basename } from "../../basename";
import type { CatalogWorkUpdate } from "../catalog/types";
import { formatByteSize } from "../../formatByteSize";
import { usePresentation } from "../../preferences/PresentationProvider";
import { versionLabel } from "../library/GameCheatsTab";
import type { LibraryGateway } from "../library/types";
import { scanInstallIsActive, type ScanInstallGateway } from "../scanner/types";
import { acceptScanInstallView, useScanInstalls } from "../scanner/useScanInstalls";
import { DeliverySignIn } from "./DeliverySignIn";
import { GameUpdateDialog, type GameUpdateSource } from "./GameUpdateDialog";
import { jobStatusText, problemText } from "./deliveryText";
import { availableUpdate } from "../library/gameUpdate";
import { deliveryFailure, latestJob, type DeliveryGateway } from "./types";
import { acceptDeliveryView, useDelivery } from "./useDelivery";

/**
 * Says that the catalog has a newer release of an installed game, and
 * updates the game when asked, through one window. The new version comes
 * from an archive the last scan found on this computer when there is one,
 * else from the Archive; the window lets the user choose, and says what a
 * source that is not at hand needs.
 */
export function GameUpdateNotice({
  installationId,
  workCode,
  workTitle,
  latest,
  downloadBytes,
  showsProgress = false,
  gateway,
  deliveryGateway,
  installs,
  onFindOnThisPc,
  onOpenExternal,
}: {
  installationId: string;
  workCode: string;
  workTitle?: string;
  latest: CatalogWorkUpdate | null | undefined;
  /** The size of the newer release's archives, when the catalog has it. */
  downloadBytes?: number | null;
  /** Says how a download under way stands, where no download box sits beside the notice. */
  showsProgress?: boolean;
  gateway: Pick<LibraryGateway, "readInstallation" | "readPreparedPackage">;
  /** Downloads the new version from the Archive, where that can be done. */
  deliveryGateway?: DeliveryGateway;
  /** Updates from an archive on this computer, where that can be done. */
  installs?: ScanInstallGateway;
  /** Opens the scan of the user's folder, to look for the newer archive. */
  onFindOnThisPc?: () => void;
  onOpenExternal?: (url: string) => Promise<void>;
}) {
  const { t, locale } = usePresentation();
  const queryClient = useQueryClient();
  const delivery = useDelivery(deliveryGateway);
  const scanInstalls = useScanInstalls(installs);
  const installation = useQuery({
    queryKey: ["library", "installation", installationId],
    queryFn: () => gateway.readInstallation(installationId),
  });
  const prepared = useQuery({
    queryKey: ["library", "prepared-package", installationId],
    queryFn: () => gateway.readPreparedPackage(installationId),
  });
  const onThisPc = useQuery({
    queryKey: ["library", "update-on-this-pc", installationId],
    queryFn: () => installs!.findUpdateOnThisPc!(installationId),
    enabled: Boolean(installs?.findUpdateOnThisPc && installs.updateFromFinding),
    staleTime: 0,
  });
  const [asking, setAsking] = useState(false);
  // The answer about the old version, kept while the user signs in.
  const [signingIn, setSigningIn] = useState<{ keepOld: boolean } | null>(null);
  const [pending, setPending] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  const view = delivery.data;
  const update = availableUpdate(installation.data, prepared.data, latest);
  if (!update) return null;
  const canDownload = Boolean(view?.available && deliveryGateway?.updateInstallation);
  const file = installs?.updateFromFinding ? onThisPc.data ?? null : null;
  const canFind = Boolean(installs?.updateFromFinding && onFindOnThisPc);
  if (!canDownload && !file && !canFind) return null;

  const newest = versionLabel(update.newest);
  const underWay = (working: boolean, status: string) => (
    <div className="game-update">
      <div className="game-update-notice" role="status">
        {working ? <LoaderCircle className="app-spin" aria-hidden="true" /> : <RefreshCw aria-hidden="true" />}
        <div>
          <strong>{t("update.underWay", { version: newest })}</strong>
          <p>{status}</p>
        </div>
      </div>
    </div>
  );
  const fromFile = scanInstalls.data?.installs.find((install) => (
    install.installationId === installationId && scanInstallIsActive(install.status)
  ));
  if (fromFile) {
    return underWay(true, t(fromFile.status === "queued" ? "scanner.status.queued" : "scanner.status.installing"));
  }
  const job = canDownload ? latestJob(view, workCode) : null;
  if (job && !["installed", "cancelled"].includes(job.status)) {
    // On the work's page the download box beside this shows the job.
    return showsProgress
      ? underWay(["queued", "downloading", "installing"].includes(job.status), jobStatusText(t, locale, job, view!.progress))
      : null;
  }

  const close = () => {
    setAsking(false);
    setProblem(null);
  };
  const run = async (start: () => Promise<void>, failed: (error: unknown) => string) => {
    setPending(true);
    setProblem(null);
    try {
      await start();
      close();
    } catch (error) {
      setProblem(failed(error));
    } finally {
      setPending(false);
    }
  };
  const download = (keepOld: boolean) => run(
    async () => {
      acceptDeliveryView(queryClient, await deliveryGateway!.updateInstallation!(installationId, keepOld));
    },
    (error) => {
      const failure = deliveryFailure(error);
      return failure.detail || problemText(t, failure.problem);
    },
  );
  const updateFromFile = (keepOld: boolean) => run(
    async () => {
      acceptScanInstallView(
        queryClient,
        await installs!.updateFromFinding!(file!.sessionId, file!.key, keepOld),
      );
    },
    (error) => errorMessage(error),
  );

  const sources: GameUpdateSource[] = [];
  if (file) {
    sources.push({
      id: "file",
      icon: <Folder aria-hidden="true" />,
      title: t("update.sourceThisPc"),
      detail: t("update.sourceThisPcDetail", { name: basename(file.name), folder: basename(file.folder) }),
    });
  } else if (canFind) {
    sources.push({
      id: "file",
      icon: <FolderSearch2 aria-hidden="true" />,
      title: t("update.findOnPc"),
      detail: t("update.findOnPcHelp"),
      onGet: onFindOnThisPc,
    });
  }
  if (canDownload) {
    sources.push(view?.account
      ? {
        id: "archive",
        icon: <CloudDownload aria-hidden="true" />,
        title: t("update.sourceArchive"),
        detail: downloadBytes
          ? t("update.sourceArchiveDetailSize", { size: formatByteSize(downloadBytes, locale) })
          : t("update.sourceArchiveDetail"),
      }
      : {
        id: "archive",
        icon: <LogIn aria-hidden="true" />,
        title: t("update.signIn"),
        detail: t("update.signInHelp"),
      });
  }

  return (
    <div className="game-update">
      <div className="game-update-notice" role="status">
        <RefreshCw aria-hidden="true" />
        <div>
          <strong>{t("update.available", { version: newest })}</strong>
          <p>
            {t("update.availableHelp", {
              installed: versionLabel(update.installed),
              date: new Date(`${update.newest.day}T00:00:00`).toLocaleDateString(locale, {
                year: "numeric",
                month: "short",
                day: "numeric",
              }),
            })}
          </p>
        </div>
        <button className="app-button" type="button" onClick={() => setAsking(true)}>{t("update.update")}</button>
      </div>
      {asking ? (
        <GameUpdateDialog
          workTitle={workTitle}
          newest={newest}
          installed={versionLabel(update.installed)}
          sources={sources}
          pending={pending}
          problem={problem}
          onClose={close}
          onConfirm={(source, keepOld) => {
            if (source === "file") void updateFromFile(keepOld);
            else if (view?.account) void download(keepOld);
            else setSigningIn({ keepOld });
          }}
        />
      ) : null}
      {signingIn && deliveryGateway ? (
        <DeliverySignIn
          gateway={deliveryGateway}
          onSignedIn={(next) => {
            acceptDeliveryView(queryClient, next);
            const { keepOld } = signingIn;
            setSigningIn(null);
            void download(keepOld);
          }}
          onClose={() => setSigningIn(null)}
          onOpenExternal={onOpenExternal}
        />
      ) : null}
    </div>
  );
}

import { useQueryClient } from "@tanstack/react-query";
import { CheckCircle2, CircleArrowUp, LoaderCircle, X } from "lucide-react";
import { useState } from "react";

import { ProgressBar } from "../../app/ProgressBar";
import { usePresentation } from "../../preferences/PresentationProvider";
import { versionLabel } from "../library/GameCheatsTab";
import {
  packagePreparationPercent,
  unpackingSetupText,
  usePackagePreparationProgress,
  type PackagePreparationProgressGateway,
} from "../library/usePackagePreparationProgress";
import { installFromThisPc } from "../scanner/installFromThisPc";
import { refusalKey } from "../scanner/scanFindings";
import {
  scanInstallIsActive,
  type ScanFindingRefusal,
  type ScanInstall,
  type ScanInstallGateway,
  type WorkOnThisPc,
} from "../scanner/types";
import { acceptScanInstallView, useScanInstalls } from "../scanner/useScanInstalls";
import { problemText } from "./deliveryText";
import { useAddonInstall } from "./useAddonInstall";
import { useDelivery } from "./useDelivery";
import { useStartInstall } from "./useStartInstall";
import { DeliveryInstalled, DownloadButton, signedOut, WorkDeliveryJob } from "./WorkInstall";
import { latestJob, type DeliveryGateway } from "./types";

/** An install from this PC that this page started: an archive being unpacked, or a folder added where it is. */
export type ThisPcStarted = { kind: "installing" | "added"; installationId: string };

/**
 * A work the last scan found on this PC, or a Library entry still waiting to
 * be unpacked, installed from the player's own files the way the Scanner
 * does (ADR 0107). The copy comes first and the download is a link; when the
 * Archive has a newer release than the copy, the download comes first. The
 * status line, the buttons, the link and the hint read as one block.
 */
export function WorkInstallFromThisPc({
  workCode,
  workTitle,
  here,
  installs,
  progressGateway,
  deliveryGateway,
  started,
  onStarted,
  onOpenInstallation,
}: {
  workCode: string;
  workTitle: string;
  here: WorkOnThisPc;
  installs: ScanInstallGateway;
  progressGateway?: PackagePreparationProgressGateway;
  deliveryGateway?: DeliveryGateway;
  /** Kept by the page, so the end shows once the work is in the Library and this offer is gone. */
  started: ThisPcStarted | null;
  onStarted: (started: ThisPcStarted) => void;
  onOpenInstallation: (installationId: string, intent: "install" | "review") => void;
}) {
  const { t } = usePresentation();
  const queryClient = useQueryClient();
  const delivery = useDelivery(deliveryGateway);
  const view = delivery.data;
  const download = useStartInstall(deliveryGateway, view);
  const own = useOwnInstall(installs, workCode, started);
  const [working, setWorking] = useState(false);
  const [refused, setRefused] = useState<ScanFindingRefusal | "failed" | null>(null);

  const installHere = async (target: WorkOnThisPc, thisWork: boolean): Promise<boolean> => {
    setWorking(true);
    setRefused(null);
    try {
      const result = await installFromThisPc(installs, target, queryClient);
      if (result.kind === "refused") setRefused(result.refusal ?? "failed");
      else if (result.kind !== "stopped" && thisWork) onStarted(result);
      return result.kind === "installing" || result.kind === "added";
    } catch {
      setRefused("failed");
      return false;
    } finally {
      setWorking(false);
    }
  };
  const addon = useAddonInstall({
    workCode,
    workTitle,
    gateway: deliveryGateway,
    here,
    download: download.start,
    installHere,
  });

  const archive = deliveryGateway && view?.available ? view : null;
  const pendingHere = here.pending?.present === true;
  const copy = pendingHere ? null : here.copy;
  const older = archive && copy?.release && here.archiveNewer
    ? { found: versionLabel(copy.release), newest: versionLabel(here.archiveNewer) }
    : null;
  const job = archive ? latestJob(archive, workCode) : null;
  const shownJob = job && job.status !== "installed" ? job : null;
  const downloading = shownJob !== null
    && (shownJob.status === "queued" || shownJob.status === "downloading" || shownJob.status === "installing");
  const installing = own !== null && scanInstallIsActive(own.status);
  const busy = working || download.pending || addon.asking;
  const blocked = busy || downloading || installing;
  const openLibrary = (installationId: string) => onOpenInstallation(installationId, "review");

  const version = copy?.release ? versionLabel(copy.release) : null;
  const otherWay = older ? (
    <OtherWayLink
      label={t("thisPc.orInstallVersion", { version: older.found })}
      tone="this-pc"
      disabled={blocked}
      onClick={() => void addon.install("this_pc")}
    />
  ) : archive ? (
    <OtherWayLink
      label={t("thisPc.orDownload")}
      tone="archive"
      note={signedOut(archive) ? t("delivery.installRequirement") : null}
      disabled={blocked}
      onClick={() => void addon.install("archive")}
    />
  ) : null;

  let body;
  if (own && (installing || started?.installationId === own.installationId) && own.status !== "cancelled") {
    body = (
      <ThisPcInstall
        install={own}
        installs={installs}
        progressGateway={progressGateway}
        onOpenInstallation={onOpenInstallation}
      />
    );
  } else if (started?.kind === "added") {
    body = <AddedHere installationId={started.installationId} onOpenInstallation={openLibrary} />;
  } else if (shownJob && archive && deliveryGateway) {
    body = (
      <>
        <WorkDeliveryJob gateway={deliveryGateway} job={shownJob} view={archive} onOpenInstallation={openLibrary} />
        {downloading || !older ? null : otherWay}
      </>
    );
  } else {
    body = (
      <>
        {otherWay}
        {older && <p className="delivery-work-hint">{t("thisPc.olderHint")}</p>}
      </>
    );
  }

  return (
    <>
      <p className={`work-this-pc-line${older ? " is-older" : ""}`}>
        {older ? <CircleArrowUp aria-hidden="true" /> : <CheckCircle2 aria-hidden="true" />}
        <span>
          {older
            ? t("thisPc.olderFound", older)
            : version ? t("thisPc.foundVersion", { version }) : t("thisPc.found")}
        </span>
      </p>
      {older && archive ? (
        <DownloadButton
          className="work-local-button-archive"
          label={t("thisPc.downloadVersion", { version: older.newest })}
          busy={download.pending || addon.asking}
          disabled={blocked}
          signedOut={signedOut(archive)}
          onClick={() => void addon.install("archive")}
        />
      ) : (
        <button
          className="work-local-button work-local-button-this-pc"
          type="button"
          disabled={blocked}
          aria-busy={working || addon.asking}
          onClick={() => void addon.install("this_pc")}
        >
          <span className="work-local-button-delivery-label">
            {working || addon.asking ? <LoaderCircle className="app-spin delivery-spin" aria-hidden="true" /> : null}
            {t("thisPc.install")}
            <span aria-hidden="true">→</span>
          </span>
        </button>
      )}
      <div className="delivery-work-panel work-this-pc-panel">
        {body}
        {download.failure && <p className="delivery-problem" role="alert">{problemText(t, download.failure.problem)}</p>}
        {refused && (
          <p className="delivery-problem" role="alert">
            {t(refused === "failed" ? "scanner.status.failed" : refusalKey(refused))}
          </p>
        )}
        {addon.dialog}
      </div>
    </>
  );
}

/**
 * How the install this page started from this PC ended, once the work is in
 * the Library and the offer is gone: as after a download, it points there.
 */
export function WorkInstalledFromThisPc({
  workCode,
  started,
  installs,
  progressGateway,
  onOpenInstallation,
}: {
  workCode: string;
  started: ThisPcStarted;
  installs: ScanInstallGateway;
  progressGateway?: PackagePreparationProgressGateway;
  onOpenInstallation: (installationId: string, intent: "install" | "review") => void;
}) {
  const own = useOwnInstall(installs, workCode, started);
  if (started.kind === "added") {
    return (
      <div className="delivery-work-panel work-this-pc-panel">
        <AddedHere installationId={started.installationId} onOpenInstallation={(id) => onOpenInstallation(id, "review")} />
      </div>
    );
  }
  if (!own || own.installationId !== started.installationId || own.status === "cancelled") return null;
  return (
    <div className="delivery-work-panel work-this-pc-panel">
      <ThisPcInstall install={own} installs={installs} progressGateway={progressGateway} onOpenInstallation={onOpenInstallation} />
    </div>
  );
}

/** The newest install of this work the Scanner's queue holds, the one this page started first. */
function useOwnInstall(
  installs: ScanInstallGateway,
  workCode: string,
  started: ThisPcStarted | null,
): ScanInstall | null {
  const list = useScanInstalls(installs).data?.installs ?? [];
  const code = workCode.toLowerCase();
  return list.find((install) => install.installationId === started?.installationId)
    ?? list.filter((install) => install.workCode?.toLowerCase() === code).at(-1)
    ?? null;
}

function OtherWayLink({
  label,
  tone,
  note = null,
  disabled,
  onClick,
}: {
  label: string;
  tone: "this-pc" | "archive";
  note?: string | null;
  disabled: boolean;
  onClick: () => void;
}) {
  return (
    <p className="work-this-pc-other">
      <button className={`work-this-pc-link is-${tone}`} type="button" disabled={disabled} onClick={onClick}>
        <span>{label}</span>
        <span aria-hidden="true">→</span>
      </button>
      {note ? <small>{note}</small> : null}
    </p>
  );
}

function ThisPcInstall({
  install,
  installs,
  progressGateway,
  onOpenInstallation,
}: {
  install: ScanInstall;
  installs: ScanInstallGateway;
  progressGateway?: PackagePreparationProgressGateway;
  onOpenInstallation: (installationId: string, intent: "install" | "review") => void;
}) {
  const { t } = usePresentation();
  const queryClient = useQueryClient();
  const preparation = usePackagePreparationProgress(progressGateway);
  const [cancelling, setCancelling] = useState(false);
  const { installationId, status } = install;
  const progress = preparation.data?.installationId === installationId ? preparation.data : null;
  if (status === "installed") {
    return <DeliveryInstalled installationId={installationId} onOpenInstallation={(id) => onOpenInstallation(id, "review")} />;
  }
  if (status === "needs_review") {
    return (
      <div className="delivery-installed" role="status">
        <p>{t("scanner.status.needsReview")}</p>
        <button className="delivery-link" type="button" onClick={() => onOpenInstallation(installationId, "review")}>
          {t("library.setUp")}
        </button>
      </div>
    );
  }
  if (status === "failed") {
    return install.conflict ? (
      <p className="work-this-pc-failed" role="alert">
        <span>{t("folderTaken.message", { name: install.conflict.folderName })}</span>
        <button className="delivery-link" type="button" onClick={() => onOpenInstallation(installationId, "install")}>
          {t("folderTaken.choose")}
        </button>
      </p>
    ) : (
      <p className="delivery-problem" role="alert">
        {t(install.refusal ? refusalKey(install.refusal) : "scanner.status.failed")}
      </p>
    );
  }
  const percent = status === "installing" && progress ? packagePreparationPercent(progress) : null;
  return (
    <div className={`delivery-job delivery-job-${status}`}>
      <p className="delivery-job-status" role="status">
        {status === "queued"
          ? t("scanner.status.queued")
          : unpackingSetupText(t, progress, percent) ?? (percent === null
            ? t("scanner.status.installing")
            : t("scanner.status.installingPercent", { percent }))}
      </p>
      <ProgressBar
        percent={percent}
        state={status === "queued" ? "waiting" : "running"}
        label={t("scanner.status.installing")}
      />
      <div className="delivery-job-actions">
        <button
          className="app-button is-quiet is-danger"
          type="button"
          disabled={cancelling}
          onClick={() => {
            setCancelling(true);
            void installs.cancelInstall(installationId)
              .then((next) => acceptScanInstallView(queryClient, next))
              .catch(() => undefined)
              .finally(() => setCancelling(false));
          }}
        >
          <X aria-hidden="true" />{t("common.cancel")}
        </button>
      </div>
    </div>
  );
}

function AddedHere({
  installationId,
  onOpenInstallation,
}: {
  installationId: string;
  onOpenInstallation: (installationId: string) => void;
}) {
  const { t } = usePresentation();
  return (
    <div className="delivery-installed" role="status">
      <p>{t("scanner.status.added")}</p>
      <button className="delivery-link" type="button" onClick={() => onOpenInstallation(installationId)}>
        {t("delivery.openLibrary")}
      </button>
    </div>
  );
}

import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query";
import { CloudDownload, LockKeyhole, LogIn, Pause, Play, Settings, Trash2, X } from "lucide-react";
import { useState, type MouseEvent, type ReactNode } from "react";

import { markCoverSource } from "../../app/coverTransition";
import { ProgressBar } from "../../app/ProgressBar";
import { formatByteSize } from "../../formatByteSize";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { CatalogDetailGateway, CatalogWork } from "../catalog/types";
import { catalogKeys } from "../catalog/catalogQueryKeys";
import { WorkCardImage } from "../catalog/WorkCardImage";
import { DeliveryJobControls, useJobAction } from "./DeliveryJobControls";
import { useDeliverySignIn, useOwnSignInButton } from "./DeliverySignInProvider";
import { jobProgressFraction, jobStatusText, leftText, patreonPageUrl, problemText, speedText } from "./deliveryText";
import { SpeedGraph } from "./SpeedGraph";
import { useTransferStats } from "./transferHistory";
import { acceptDeliveryView, useDelivery } from "./useDelivery";
import {
  deliveryFailure,
  receivedBytes,
  totalBytes,
  type DeliveryFailure,
  type DeliveryGateway,
  type DeliveryJob,
  type DeliveryProgress,
  type DeliveryView,
} from "./types";

type OpenWork = (event: MouseEvent<HTMLElement>, code: string) => void;

const newestFirst = (left: DeliveryJob, right: DeliveryJob) => right.updatedAt.localeCompare(left.updatedAt);
const oldestFirst = (left: DeliveryJob, right: DeliveryJob) => left.createdAt.localeCompare(right.createdAt);

/**
 * Install from DLA, like a game store's downloads: the download that runs
 * now on top, what comes next, and what finished. Signed out it shows one
 * sign with a way to sign in, except while a kept sign-in can still sign
 * the launcher in by itself. The install folder is in Settings.
 */
export function DownloadsPage({
  gateway,
  catalogGateway,
  onOpenWork,
  onOpenInstallation,
  onOpenCatalog,
  onOpenSettings,
  onOpenExternal,
}: {
  gateway: DeliveryGateway;
  catalogGateway: Pick<CatalogDetailGateway, "readWorks">;
  onOpenWork: (code: string) => void;
  onOpenInstallation: (installationId: string) => void;
  onOpenCatalog?: () => void;
  /** Opens Settings where the install folder is. */
  onOpenSettings?: () => void;
  onOpenExternal?: (url: string) => void | Promise<void>;
}) {
  const { t } = usePresentation();
  const view = useDelivery(gateway).data;
  const requestSignIn = useDeliverySignIn();
  const signedOut = view?.available === true && !view.account;
  const pending = signedOut ? view.pendingSignIn ?? null : null;
  const sign = signedOut && pending === null;
  useOwnSignInButton(sign && requestSignIn !== null);
  const listed = view?.available === true && !sign && pending !== "restoring";

  let body: ReactNode = null;
  if (view && !view.available) {
    body = <p className="downloads-note">{t("delivery.unavailableBuild")}</p>;
  } else if (sign) {
    body = (
      <section className="downloads-sign" aria-labelledby="downloads-sign-title">
        <span className="downloads-mark"><LockKeyhole aria-hidden="true" /></span>
        <h2 id="downloads-sign-title">{t("delivery.page.signInTitle")}</h2>
        <p>{t("delivery.page.signInLead")}</p>
        {requestSignIn ? (
          <button className="app-button is-primary" type="button" onClick={() => requestSignIn()}>
            <LogIn aria-hidden="true" />{t("delivery.signIn")}
          </button>
        ) : null}
        {onOpenExternal ? (
          <p className="downloads-sign-plans">
            <span>{t("delivery.plansPrompt")}</span>
            <button className="delivery-link" type="button" onClick={() => void onOpenExternal(patreonPageUrl)}>
              {t("delivery.joinPatreon")}
            </button>
          </p>
        ) : null}
      </section>
    );
  } else if (pending === "restoring") {
    body = <p className="downloads-note downloads-restoring" role="status">{t("delivery.signingIn")}</p>;
  } else if (view) {
    body = (
      <DownloadLists
        gateway={gateway}
        catalogGateway={catalogGateway}
        view={view}
        retrying={pending === "retrying"}
        onOpenWork={onOpenWork}
        onOpenInstallation={onOpenInstallation}
        onOpenCatalog={onOpenCatalog}
      />
    );
  }

  return (
    <main className="downloads-page">
      <section className="page-masthead has-actions">
        <div className="page-masthead-title">
          <span className="page-eyebrow"><CloudDownload aria-hidden="true" />{t("delivery.eyebrow")}</span>
          <h1>{t("delivery.title")}</h1>
        </div>
        {listed && onOpenSettings ? (
          <button
            className="downloads-icon-button"
            type="button"
            aria-label={t("delivery.settings")}
            title={t("delivery.settings")}
            onClick={onOpenSettings}
          >
            <Settings aria-hidden="true" />
          </button>
        ) : null}
      </section>
      <div className="downloads-body">{body}</div>
    </main>
  );
}

function DownloadLists({
  gateway,
  catalogGateway,
  view,
  retrying,
  onOpenWork,
  onOpenInstallation,
  onOpenCatalog,
}: {
  gateway: DeliveryGateway;
  catalogGateway: Pick<CatalogDetailGateway, "readWorks">;
  view: DeliveryView;
  retrying: boolean;
  onOpenWork: (code: string) => void;
  onOpenInstallation: (installationId: string) => void;
  onOpenCatalog?: () => void;
}) {
  const { t, locale } = usePresentation();
  const queryClient = useQueryClient();
  const [failure, setFailure] = useState<DeliveryFailure | null>(null);
  const [clearing, setClearing] = useState(false);
  const jobs = view.jobs;
  const codes = [...new Set(jobs.map((job) => job.workCode))];
  const works = useQuery({
    queryKey: catalogKeys.works(codes),
    queryFn: () => catalogGateway.readWorks(codes),
    enabled: codes.length > 0,
    placeholderData: keepPreviousData,
  });
  const work = (code: string) => works.data?.find((candidate) => candidate.code === code);
  const paused = jobs.filter((job) => job.status === "paused").sort(newestFirst);
  const current = jobs.find((job) => job.status === "downloading" || job.status === "installing") ?? paused[0] ?? null;
  const upNext = [
    ...jobs.filter((job) => job.status === "queued").sort(oldestFirst),
    ...paused.filter((job) => job !== current),
    ...jobs.filter((job) => job.status === "failed").sort(newestFirst),
  ];
  const finished = jobs
    .filter((job) => job.status === "installed" || job.status === "needs_review")
    .sort(newestFirst);
  // A row that needs a review still wants something from the player.
  const clearable = finished.filter((job) => job.status !== "needs_review");
  const count = (value: number) => value.toLocaleString(locale);
  // The cover grows into the cover of the page it opens.
  const openWork: OpenWork = (event, code) => {
    markCoverSource(
      event.currentTarget.closest(".downloads-item, .downloads-current")?.querySelector<HTMLElement>(".work-card-image") ?? null,
    );
    onOpenWork(code);
  };
  const clear = async () => {
    setClearing(true);
    setFailure(null);
    try {
      for (const job of clearable) acceptDeliveryView(queryClient, await gateway.remove(job.id));
    } catch (error) {
      setFailure(deliveryFailure(error));
    } finally {
      setClearing(false);
    }
  };

  return (
    <>
      {retrying ? <p className="downloads-note" role="status">{t("delivery.page.retrying")}</p> : null}
      {jobs.length === 0 ? (
        <section className="downloads-empty">
          <span className="downloads-mark"><CloudDownload aria-hidden="true" /></span>
          <p>{t("delivery.empty")}</p>
          {onOpenCatalog ? (
            <button className="app-button is-quiet" type="button" onClick={onOpenCatalog}>
              {t("delivery.page.browseCatalog")}
            </button>
          ) : null}
        </section>
      ) : null}
      {current ? (
        <CurrentDownload
          gateway={gateway}
          job={current}
          progress={view.progress}
          work={work(current.workCode)}
          onOpenWork={openWork}
        />
      ) : null}
      {upNext.length > 0 ? (
        <section className="downloads-section" aria-labelledby="downloads-up-next">
          <header className="downloads-section-head">
            <h2 id="downloads-up-next">{t("delivery.page.upNext")}{" "}<span className="downloads-count">{count(upNext.length)}</span></h2>
          </header>
          <ul className="downloads-list">
            {upNext.map((job) => (
              <DownloadRow
                key={job.id}
                gateway={gateway}
                job={job}
                progress={view.progress}
                work={work(job.workCode)}
                onOpenWork={openWork}
              />
            ))}
          </ul>
        </section>
      ) : null}
      {finished.length > 0 ? (
        <section className="downloads-section" aria-labelledby="downloads-finished">
          <header className="downloads-section-head">
            <h2 id="downloads-finished">{t("delivery.page.finished")}{" "}<span className="downloads-count">{count(finished.length)}</span></h2>
            {clearable.length > 0 ? (
              <button className="app-button is-quiet is-ghost" type="button" disabled={clearing} onClick={() => void clear()}>
                <Trash2 aria-hidden="true" />{t("delivery.page.clearList")}
              </button>
            ) : null}
          </header>
          {failure ? <p className="delivery-problem" role="alert">{problemText(t, failure.problem)}</p> : null}
          <ul className="downloads-list">
            {finished.map((job) => (
              <DownloadRow
                key={job.id}
                gateway={gateway}
                job={job}
                progress={view.progress}
                work={work(job.workCode)}
                onOpenWork={openWork}
              >
                {(job.status === "installed" || job.status === "needs_review") && job.installationId && (
                  <button className="delivery-link" type="button" onClick={() => onOpenInstallation(job.installationId!)}>
                    {job.status === "installed" ? t("delivery.openLibrary") : t("library.setUp")}
                  </button>
                )}
              </DownloadRow>
            ))}
          </ul>
        </section>
      ) : null}
    </>
  );
}

/** The cover, as a second way to the work page that only the pointer uses. */
function Cover({ job, title, work, className, onOpenWork }: {
  job: DeliveryJob;
  title: string;
  work: CatalogWork | undefined;
  className: string;
  onOpenWork: OpenWork;
}) {
  return (
    <button
      className={`${className} cover-hover-trigger`}
      type="button"
      tabIndex={-1}
      aria-hidden="true"
      onClick={(event) => onOpenWork(event, job.workCode)}
    >
      <WorkCardImage
        code={job.workCode}
        title={title}
        mainImageUrls={work?.mainImageUrls ?? []}
        thumbnailUrls={work?.thumbnailUrls ?? []}
      />
    </button>
  );
}

function WorkHeading({ job, title, onOpenWork }: { job: DeliveryJob; title: string; onOpenWork: OpenWork }) {
  return (
    <header className="downloads-heading">
      <button className="delivery-link" type="button" title={title} onClick={(event) => onOpenWork(event, job.workCode)}>
        <span className="downloads-title">{title}</span>
      </button>
      <span className="downloads-code">
        {job.workCode}{job.version ? ` · v${job.version}` : ""}{job.updateDate ? ` · ${job.updateDate}` : ""}
      </span>
    </header>
  );
}

function DownloadRow({ gateway, job, progress, work, onOpenWork, children }: {
  gateway: DeliveryGateway;
  job: DeliveryJob;
  progress: DeliveryProgress | null;
  work: CatalogWork | undefined;
  onOpenWork: OpenWork;
  children?: ReactNode;
}) {
  const title = work?.title ?? job.workCode;
  return (
    <li className="downloads-item">
      <Cover job={job} title={title} work={work} className="downloads-cover" onOpenWork={onOpenWork} />
      <div className="downloads-item-body">
        <WorkHeading job={job} title={title} onOpenWork={onOpenWork} />
        <DeliveryJobControls gateway={gateway} job={job} progress={progress}>{children}</DeliveryJobControls>
      </div>
    </li>
  );
}

/**
 * The download that runs now, or the newest paused one. While files arrive
 * it shows the speed now, the fastest of this download since the launcher
 * started, the time left, and the speed over time.
 */
function CurrentDownload({ gateway, job, progress, work, onOpenWork }: {
  gateway: DeliveryGateway;
  job: DeliveryJob;
  progress: DeliveryProgress | null;
  work: CatalogWork | undefined;
  onOpenWork: OpenWork;
}) {
  const { t, locale } = usePresentation();
  const { failure, pending, run, cancel, question } = useJobAction(gateway, job, progress);
  const title = work?.title ?? job.workCode;
  const live = progress?.jobId === job.id ? progress : null;
  const receiving = job.status === "downloading" && (live === null || live.phase === "receiving");
  const stats = useTransferStats(receiving && live ? job.id : null, receiving && live ? "receiving" : null);
  const total = totalBytes(job);
  const received = Math.min(receivedBytes(job, progress), total);
  const fraction = jobProgressFraction(job, progress);
  const percent = Math.floor(fraction * 100);
  const size = t("delivery.panel.size", { received: formatByteSize(received, locale), total: formatByteSize(total, locale) });
  const paused = job.status === "paused";
  let status = jobStatusText(t, locale, job, progress);
  if (receiving) status = t("delivery.panel.downloading", { percent });
  if (paused) status = t("delivery.panel.paused", { percent });
  const unpacking = job.status === "installing" && live?.phase === "unpacking";
  const left = stats ? leftText(t, total - received, stats.average) : null;
  const unknown = "–";

  return (
    <section className="downloads-current" aria-label={t("delivery.page.current")}>
      <Cover job={job} title={title} work={work} className="downloads-cover downloads-current-cover" onOpenWork={onOpenWork} />
      <div className="downloads-current-body">
        <div className="downloads-current-top">
          <WorkHeading job={job} title={title} onOpenWork={onOpenWork} />
          <div className="downloads-current-actions">
            {job.status === "downloading" ? (
              <button
                className="downloads-icon-button"
                type="button"
                aria-label={t("delivery.pause")}
                title={t("delivery.pause")}
                disabled={pending}
                onClick={() => void run(gateway.pause)}
              >
                <Pause aria-hidden="true" />
              </button>
            ) : null}
            {paused ? (
              <button
                className="downloads-icon-button"
                type="button"
                aria-label={t("delivery.resume")}
                title={t("delivery.resume")}
                disabled={pending}
                onClick={() => void run(gateway.resume)}
              >
                <Play aria-hidden="true" />
              </button>
            ) : null}
            {job.status === "downloading" || paused ? (
              <button
                className="downloads-icon-button is-danger"
                type="button"
                aria-label={t("delivery.cancel")}
                title={t("delivery.cancel")}
                disabled={pending}
                onClick={cancel}
              >
                <X aria-hidden="true" />
              </button>
            ) : null}
          </div>
        </div>
        {stats ? (
          <div className="downloads-speed">
            <dl className="downloads-stats">
              <div>
                <dt>{t("delivery.stat.now")}</dt>
                <dd>{stats.now === null ? unknown : speedText(t, locale, stats.now)}</dd>
              </div>
              <div>
                <dt>{t("delivery.stat.fastest")}</dt>
                <dd>{stats.fastest > 0 ? speedText(t, locale, stats.fastest) : unknown}</dd>
              </div>
              <div>
                <dt>{t("delivery.stat.left")}</dt>
                <dd>{left ?? unknown}</dd>
              </div>
            </dl>
            <SpeedGraph points={stats.points} step={stats.step} />
          </div>
        ) : null}
        <ProgressBar
          percent={job.status === "installing" && !unpacking ? null : fraction * 100}
          state={paused ? "paused" : "running"}
          label={t("delivery.progressLabel", { code: job.workCode })}
        />
        <div className="downloads-current-status">
          <p role="status">{status}</p>
          {receiving || paused ? <p>{size}</p> : null}
        </div>
        {failure ? <p className="delivery-problem" role="alert">{problemText(t, failure.problem)}</p> : null}
      </div>
      {question}
    </section>
  );
}

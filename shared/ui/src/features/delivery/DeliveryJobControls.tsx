import { Pause, Play, RotateCcw, Trash2, X } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";

import { ProgressBar } from "../../app/ProgressBar";
import { usePresentation } from "../../preferences/PresentationProvider";
import { CancelDownloadDialog } from "./CancelDownloadDialog";
import { jobProgressFraction, jobStatusText, problemText } from "./deliveryText";
import { acceptDeliveryView } from "./useDelivery";
import {
  deliveryFailure,
  receivedBytes,
  type DeliveryFailure,
  type DeliveryGateway,
  type DeliveryJob,
  type DeliveryProgress,
  type DeliveryStatus,
} from "./types";

/**
 * Runs one action on a job, keeping the newest view and what went wrong.
 * `cancel` asks first once something of the job has arrived, because
 * cancelling deletes it; `question` is that question while it is open. A
 * job that changes meanwhile closes it without cancelling.
 */
export function useJobAction(gateway: DeliveryGateway, job: DeliveryJob, progress: DeliveryProgress | null) {
  const queryClient = useQueryClient();
  const [failure, setFailure] = useState<DeliveryFailure | null>(null);
  const [pending, setPending] = useState(false);
  const [asked, setAsked] = useState<{ id: string; status: DeliveryStatus } | null>(null);
  if (asked && (asked.id !== job.id || asked.status !== job.status)) setAsked(null);
  const run = async (action: DeliveryGateway["pause"]) => {
    setPending(true);
    setFailure(null);
    try {
      acceptDeliveryView(queryClient, await action(job.id));
    } catch (error) {
      setFailure(deliveryFailure(error));
    } finally {
      setPending(false);
    }
  };
  const received = receivedBytes(job, progress) > 0 || job.archives.some((archive) => archive.complete);
  const cancel = () => {
    if (received) setAsked({ id: job.id, status: job.status });
    else void run(gateway.cancel);
  };
  const question = asked ? (
    <CancelDownloadDialog
      onKeep={() => setAsked(null)}
      onCancel={() => {
        setAsked(null);
        void run(gateway.cancel);
      }}
    />
  ) : null;
  return { failure, pending, run, cancel, question };
}

/** A job's status line, progress bar and the actions its state allows. */
export function DeliveryJobControls({
  gateway,
  job,
  progress,
  children,
}: {
  gateway: DeliveryGateway;
  job: DeliveryJob;
  progress: DeliveryProgress | null;
  /** What the place showing the job adds after the job's own actions. */
  children?: ReactNode;
}) {
  const { t, locale } = usePresentation();
  const { failure, pending, run, cancel, question } = useJobAction(gateway, job, progress);
  const fraction = jobProgressFraction(job, progress);
  const running = job.status === "queued" || job.status === "downloading";
  const stopped = job.status === "paused" || job.status === "failed";
  const finished = job.status === "installed" || job.status === "needs_review";
  return (
    <div className={`delivery-job delivery-job-${job.status}`}>
      <p className="delivery-job-status" role="status">{jobStatusText(t, locale, job, progress)}</p>
      {(running || job.status === "installing" || job.status === "paused") && (
        <ProgressBar
          percent={job.status === "installing" ? null : fraction * 100}
          state={job.status === "paused" ? "paused" : job.status === "queued" ? "waiting" : "running"}
          label={t("delivery.progressLabel", { code: job.workCode })}
        />
      )}
      {job.status === "failed" && job.detail && (job.problem === "install" || job.problem === "unavailable") && (
        <p className="delivery-job-detail">{t("common.technicalDetail", { detail: job.detail })}</p>
      )}
      {job.status === "needs_review" && job.detail && (
        <p className="delivery-job-detail">{t("common.technicalDetail", { detail: job.detail })}</p>
      )}
      <div className="delivery-job-actions">
        {running && (
          <button className="app-button is-quiet" type="button" disabled={pending} onClick={() => void run(gateway.pause)}>
            <Pause aria-hidden="true" />{t("delivery.pause")}
          </button>
        )}
        {stopped && (
          <button className="app-button is-quiet" type="button" disabled={pending} onClick={() => void run(gateway.resume)}>
            {job.status === "failed" ? <RotateCcw aria-hidden="true" /> : <Play aria-hidden="true" />}
            {job.status === "failed" ? t("delivery.retry") : t("delivery.resume")}
          </button>
        )}
        {(running || stopped) && (
          <button className="app-button is-quiet is-danger" type="button" disabled={pending} onClick={cancel}>
            <X aria-hidden="true" />{t("delivery.cancel")}
          </button>
        )}
        {finished && (
          <button className="app-button is-quiet" type="button" disabled={pending} onClick={() => void run(gateway.remove)}>
            <Trash2 aria-hidden="true" />{t("delivery.remove")}
          </button>
        )}
        {children}
      </div>
      {failure && <p className="delivery-problem" role="alert">{problemText(t, failure.problem)}</p>}
      {question}
    </div>
  );
}

import { Pause, Play, RotateCcw, Trash2, X } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";

import { ProgressBar } from "../../app/ProgressBar";
import { usePresentation } from "../../preferences/PresentationProvider";
import { jobProgressFraction, jobStatusText, problemText } from "./deliveryText";
import { acceptDeliveryView } from "./useDelivery";
import {
  deliveryFailure,
  type DeliveryFailure,
  type DeliveryGateway,
  type DeliveryJob,
  type DeliveryProgress,
  type DeliveryView,
} from "./types";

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
  const queryClient = useQueryClient();
  const [failure, setFailure] = useState<DeliveryFailure | null>(null);
  const [pending, setPending] = useState(false);
  const run = async (action: (jobId: string) => Promise<DeliveryView>) => {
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
  const fraction = jobProgressFraction(job, progress);
  const running = job.status === "queued" || job.status === "downloading";
  const stopped = job.status === "paused" || job.status === "failed";
  const finished = job.status === "installed" || job.status === "needs_review" || job.status === "cancelled";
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
          <button className="app-button is-quiet is-danger" type="button" disabled={pending} onClick={() => void run(gateway.cancel)}>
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
    </div>
  );
}

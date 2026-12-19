import {
  AlertTriangle,
  Archive,
  Check,
  CheckCircle2,
  File,
  Folder,
  LoaderCircle,
  RefreshCw,
} from "lucide-react";
import { useId, useState } from "react";

import { ActionMenu } from "../../app/ActionMenu";
import { errorMessage } from "../../app/errorMessage";
import { basename } from "../../basename";
import { ProgressBar } from "../../app/ProgressBar";
import { displayPath } from "../../displayPath";
import { usePresentation } from "../../preferences/PresentationProvider";
import { CatalogWorkPicker } from "../catalog/CatalogWorkPicker";
import type { CatalogDetailGateway, CatalogWork } from "../catalog/types";
import { WorkCardImage } from "../catalog/WorkCardImage";
import { GameUpdateDialog } from "../delivery/GameUpdateDialog";
import { localizedName, workTitle } from "../catalog/localizedNames";
import { AddonBaseStatus, addonWaitReason } from "../library/AddonParts";
import { addonTypeKey, type AddonBaseShown } from "../library/addons";
import { versionLabel } from "../library/GameCheatsTab";
import type { ManageTab } from "../library/LibraryManageDrawer";
import type { AddonNeed, PackagePreparationProgress } from "../library/types";
import { packagePreparationPercent, unpackingSetupText } from "../library/usePackagePreparationProgress";
import type { SearchGateway } from "../search/types";
import { findingConfidence, findingName, findingRelease, findingSizeText, refusalKey } from "./scanFindings";
import type {
  AddScanFinding,
  ScanFinding,
  ScanFindingRefusal,
  ScanInstall,
} from "./types";

export type RowOutcome =
  | { kind: "added"; installationId: string; workCode: string | null }
  | { kind: "installing"; installationId: string; workCode: string | null }
  /** The archive is updating, or has updated, the work in the Library. */
  | { kind: "updating"; installationId: string; workCode: string | null }
  | { kind: "refused"; refusal: ScanFindingRefusal };

type RowStatus =
  | "open"
  | "added"
  | "queued"
  | "installing"
  | "installed"
  | "updated"
  | "needs_review"
  | "failed"
  | "cancelled"
  | "refused"
  | "in_library"
  | "ignored";

export function ScanFindingRow({
  finding,
  rootPath,
  works,
  addonNeeds,
  addonBases,
  outcome,
  install,
  progress,
  busy,
  isNew = false,
  catalogGateway,
  searchGateway,
  onAdd,
  onUpdate,
  onIgnore,
  onUndo,
  onManage,
  onShowInLibrary,
  onOpenWork,
}: {
  finding: ScanFinding;
  rootPath: string;
  works: ReadonlyMap<string, CatalogWork>;
  /** The add-ons among the listed works, by their codes in lower case (ADR 0106). */
  addonNeeds?: ReadonlyMap<string, AddonNeed>;
  /** Where each add-on's base stands as the page sees it, by the add-on's code in lower case. */
  addonBases?: ReadonlyMap<string, AddonBaseShown>;
  outcome: RowOutcome | undefined;
  install: ScanInstall | undefined;
  progress: PackagePreparationProgress | null;
  busy: boolean;
  /** Found since the user last had this folder's list on screen. */
  isNew?: boolean;
  catalogGateway: Pick<CatalogDetailGateway, "readWorks">;
  searchGateway?: Pick<SearchGateway, "search">;
  onAdd: (item: AddScanFinding) => void;
  /** Updates the work in the Library from this archive; absent where that can't be done. */
  onUpdate?: (keepOld: boolean) => Promise<void>;
  onIgnore: (ignored: boolean) => void;
  onUndo: () => void;
  onManage: (installationId: string, tab: ManageTab) => void;
  onShowInLibrary: (installationId: string) => void;
  /** Opens a work's catalog page, such as the base an add-on needs. */
  onOpenWork?: (code: string) => void;
}) {
  const { locale, t } = usePresentation();
  const preferEnglish = locale !== "ja-JP";
  const needId = useId();
  const [picking, setPicking] = useState(false);
  const [picked, setPicked] = useState<CatalogWork | null>(null);
  const [asking, setAsking] = useState(false);
  const [updating, setUpdating] = useState(false);
  const [updateProblem, setUpdateProblem] = useState<string | null>(null);

  const status = rowStatus(finding, outcome, install);
  const release = findingRelease(finding);
  // After an update that did not go through, the archive is still the newer one.
  const canUpdate = Boolean(onUpdate && finding.inLibrary?.update)
    && (status === "in_library" || (outcome?.kind === "updating"
      && ["failed", "cancelled"].includes(status)));
  const update = async (keepOld: boolean) => {
    setUpdating(true);
    setUpdateProblem(null);
    try {
      await onUpdate!(keepOld);
      setAsking(false);
    } catch (error) {
      setUpdateProblem(errorMessage(error));
    } finally {
      setUpdating(false);
    }
  };
  const workCode = (outcome && outcome.kind !== "refused" ? outcome.workCode : null)
    ?? (outcome ? null : finding.inLibrary?.workCode)
    ?? finding.workCode;
  const work = workCode ? works.get(workCode) : undefined;
  const need = workCode ? addonNeeds?.get(workCode.toLocaleLowerCase()) : undefined;
  const baseState = need ? addonBases?.get(need.workCode.toLocaleLowerCase()) ?? need.baseState : undefined;
  // The Library takes an add-on only once its base is installed.
  const waitsForBase = need && baseState ? addonWaitReason(t, need, baseState, preferEnglish) : null;
  const name = findingName(finding, rootPath);
  const title = work ? workTitle(work, preferEnglish) : name;
  const circle = work?.circles[0];
  const confidence = findingConfidence(finding);
  const installationId = outcome && outcome.kind !== "refused"
    ? outcome.installationId
    : finding.inLibrary?.installationId;
  const verb = t(finding.kind === "archive" ? "scanner.install" : "scanner.add");
  const choosing = status === "open"
    && (finding.state === "choose" || finding.state === "unknown" || picking);

  return (
    <article className={`scan-finding is-${finding.state} is-${status.replace("_", "-")}`}>
      <span className="scan-finding-art" aria-hidden="true">
        {work ? (
          <WorkCardImage
            code={work.code}
            title={title}
            mainImageUrls={work.mainImageUrls}
            thumbnailUrls={work.thumbnailUrls}
          />
        ) : (
          <span className="scan-finding-glyph">
            {finding.kind === "archive" ? <Archive /> : finding.kind === "file" ? <File /> : <Folder />}
          </span>
        )}
      </span>

      <div className="scan-finding-copy">
        <div className="scan-finding-title">
          <strong>{title}</strong>
          {circle ? <span>{localizedName(circle.name, circle.nameEnglish, preferEnglish)}</span> : null}
          {finding.state === "unknown" && !work ? <em>{t("scanner.unknownWork")}</em> : null}
        </div>
        <div className="scan-finding-facts">
          {isNew ? <span className="scan-finding-chip is-newer">{t("scanner.new")}</span> : null}
          <span className="scan-finding-chip">{findingSizeText(t, locale, finding)}</span>
          {need ? <span className="scan-finding-chip">{t(addonTypeKey(need.base.relationType))}</span> : null}
          {finding.state === "ready" && confidence ? (
            <span className="scan-finding-chip is-match">
              {t(confidence === "exact" ? "scanner.match.exact" : "scanner.match.strong")}
            </span>
          ) : null}
          {finding.release ? (
            <span className={`scan-finding-chip${release === "newer" ? " is-newer" : ""}`}>
              {t(release === "newer"
                ? "scanner.release.newer"
                : release === "older" ? "scanner.release.older" : "scanner.release.version", {
                version: versionLabel(finding.release),
              })}
            </span>
          ) : null}
          {workCode ? <code>{workCode}</code> : null}
        </div>
        {need ? <AddonBaseStatus need={need} state={baseState} id={needId} onOpenBase={onOpenWork} /> : null}
        <code className="scan-finding-path" title={finding.relativePath || displayPath(rootPath)}>
          {finding.relativePath || displayPath(rootPath)}
        </code>
      </div>

      <div className="scan-finding-actions">
        {status === "open" && finding.state === "ready" ? (
          <>
            <button
              className="app-button is-primary"
              type="button"
              disabled={busy || Boolean(waitsForBase)}
              title={waitsForBase ?? undefined}
              aria-describedby={waitsForBase ? needId : undefined}
              onClick={() => onAdd({ key: finding.key })}
            >
              {verb}
            </button>
            <ActionMenu
              label={t("scanner.more", { name: title })}
              items={[
                { label: t("scanner.pickAnother"), onSelect: () => setPicking(true) },
                { label: t("scanner.ignore"), onSelect: () => onIgnore(true) },
              ]}
            />
          </>
        ) : null}

        {status === "open" && finding.state !== "ready" ? (
          <button className="scan-text-button" type="button" disabled={busy} onClick={() => onIgnore(true)}>
            {t("scanner.ignore")}
          </button>
        ) : null}

        {canUpdate ? (
          <button className="app-button is-primary" type="button" disabled={busy} onClick={() => setAsking(true)}>
            <RefreshCw aria-hidden="true" />
            {t("update.update")}
          </button>
        ) : null}

        {status === "in_library" && !canUpdate && release === "older" ? (
          <span className="scan-finding-status">{t("scanner.status.olderVersion")}</span>
        ) : null}

        {status === "added" || status === "installed" || status === "updated"
          || (status === "in_library" && !canUpdate && release !== "older") ? (
          <span className="scan-finding-status is-done">
            <CheckCircle2 aria-hidden="true" />
            {t(status === "installed"
              ? "scanner.status.installed"
              : status === "updated"
                ? "scanner.status.updated"
                : status === "in_library" && !finding.inLibrary?.sameFiles && release !== "same"
                  ? "scanner.status.anotherCopy"
                  : "scanner.status.added")}
          </span>
        ) : null}

        {status === "needs_review" ? (
          <span className="scan-finding-status is-attention">
            <AlertTriangle aria-hidden="true" />
            {t("scanner.status.needsReview")}
          </span>
        ) : null}

        {status === "queued" || status === "installing" ? (
          <InstallProgress status={status} progress={progress} />
        ) : null}

        {status === "failed" || status === "refused" || status === "cancelled" ? (
          <span className={`scan-finding-status ${status === "cancelled" ? "" : "is-problem"}`.trim()}>
            {status === "cancelled" ? null : <AlertTriangle aria-hidden="true" />}
            {status === "failed"
              ? t(install?.refusal ? refusalKey(install.refusal) : "scanner.status.failed")
              : status === "cancelled"
                ? t("scanner.status.cancelled")
                : t(refusalKey(outcome?.kind === "refused" ? outcome.refusal : "failed"))}
          </span>
        ) : null}

        {status === "ignored" ? (
          <>
            <span className="scan-finding-status">{t("scanner.status.ignored")}</span>
            <button className="scan-text-button" type="button" disabled={busy} onClick={() => onIgnore(false)}>
              {t("scanner.showAgain")}
            </button>
          </>
        ) : null}

        {["added", "installed", "needs_review", "queued", "installing"].includes(status)
          && outcome && outcome.kind !== "updating" ? (
          <button className="scan-text-button" type="button" disabled={busy} onClick={onUndo}>
            {t(status === "queued" || status === "installing" ? "scanner.cancelInstall" : "scanner.undo")}
          </button>
        ) : null}

        {installationId && ["added", "installed", "updated", "needs_review", "in_library"].includes(status) ? (
          <ActionMenu
            label={t("scanner.more", { name: title })}
            items={[
              { label: t("workMenu.edit"), onSelect: () => onManage(installationId, "general") },
              { label: t("workMenu.show"), onSelect: () => onShowInLibrary(installationId) },
              { label: t("workMenu.remove"), onSelect: () => onManage(installationId, "files"), danger: true },
            ]}
          />
        ) : null}

        {(status === "failed" || status === "refused" || status === "cancelled") && outcome?.kind !== "updating" ? (
          <button
            className="scan-text-button"
            type="button"
            disabled={busy || Boolean(waitsForBase)}
            title={waitsForBase ?? undefined}
            aria-describedby={waitsForBase ? needId : undefined}
            onClick={() => onAdd({ key: finding.key })}
          >
            {t("scanner.tryAgain")}
          </button>
        ) : null}
      </div>

      {asking && finding.release && finding.inLibrary?.installed ? (
        <GameUpdateDialog
          workTitle={title}
          newest={versionLabel(finding.release)}
          installed={versionLabel(finding.inLibrary.installed)}
          sources={[{
            id: "file",
            icon: <Archive aria-hidden="true" />,
            title: t("update.sourceThisPc"),
            detail: t("update.sourceThisPcDetail", { name, folder: basename(rootPath) }),
          }]}
          pending={updating}
          problem={updateProblem}
          onClose={() => {
            setAsking(false);
            setUpdateProblem(null);
          }}
          onConfirm={(_, keepOld) => void update(keepOld)}
        />
      ) : null}
      {outcome?.kind === "updating" && (status === "failed" || status === "needs_review") && install?.detail ? (
        <p className="scan-finding-note is-problem">{t("common.technicalDetail", { detail: install.detail })}</p>
      ) : null}

      {status === "failed" && install?.conflict ? (
        <p className="scan-finding-note is-problem">
          {t("folderTaken.message", { name: install.conflict.folderName })}{" "}
          <button className="scan-text-button" type="button" onClick={() => onManage(install.installationId, "files")}>
            {t("folderTaken.choose")}
          </button>
        </p>
      ) : status === "failed" && install?.detail && !install.refusal && outcome?.kind !== "updating" ? (
        <p className="scan-finding-note is-problem">{t("common.technicalDetail", { detail: install.detail })}</p>
      ) : null}

      {status === "open" && (finding.state === "mixed" || finding.state === "incomplete") ? (
        <p className="scan-finding-note">
          {t(finding.state === "mixed" ? "scanner.mixedHelp" : "scanner.incompleteHelp")}
        </p>
      ) : null}
      {status === "open" && finding.state === "incomplete" && finding.incompleteSet ? (
        <ul className="scan-finding-volumes">
          {finding.incompleteSet.renames.map((rename) => (
            <li key={rename.from}>{t("scanner.incompleteRename", { from: rename.from, to: rename.to })}</li>
          ))}
          {finding.incompleteSet.missingParts.length ? (
            <li>{t("scanner.incompleteMissing", {
              parts: finding.incompleteSet.missingParts.map((part) => part.toLocaleString(locale)).join(", "),
            })}</li>
          ) : null}
        </ul>
      ) : null}

      {choosing ? (
        <div className="scan-finding-choose">
          <p>{t(finding.state === "choose" ? "scanner.chooseHelp" : finding.state === "unknown" ? "scanner.unknownHelp" : "scanner.pickAnotherHelp")}</p>
          {finding.state === "choose" ? (
            <div className="scan-finding-candidates" role="radiogroup" aria-label={t("scanner.chooseHelp")}>
              {finding.candidates.map((candidate) => {
                const candidateWork = works.get(candidate.workCode);
                const selected = picked?.code === candidate.workCode;
                const candidateTitle = candidateWork ? workTitle(candidateWork, preferEnglish) : candidate.workCode;
                return (
                  <button
                    className={`scan-candidate${selected ? " is-selected" : ""}`}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    disabled={!candidateWork}
                    key={candidate.workCode}
                    onClick={() => candidateWork && setPicked(candidateWork)}
                  >
                    <span className="scan-candidate-cover" aria-hidden="true">
                      {candidateWork ? (
                        <WorkCardImage
                          code={candidateWork.code}
                          title={candidateTitle}
                          mainImageUrls={candidateWork.mainImageUrls}
                          thumbnailUrls={candidateWork.thumbnailUrls}
                        />
                      ) : null}
                    </span>
                    <span className="scan-candidate-copy">
                      <strong>{candidateTitle}</strong>
                      <small>{candidateCircle(candidateWork, preferEnglish)}{candidate.workCode}</small>
                    </span>
                    {selected ? <Check className="scan-candidate-check" aria-hidden="true" /> : null}
                  </button>
                );
              })}
            </div>
          ) : null}
          {picked && !finding.candidates.some((candidate) => candidate.workCode === picked.code) ? (
            <div className="scan-finding-candidates">
              <span className="scan-candidate is-selected">
                <span className="scan-candidate-copy">
                  <strong>{workTitle(picked, preferEnglish)}</strong>
                  <small>{candidateCircle(picked, preferEnglish)}{picked.code}</small>
                </span>
                <Check className="scan-candidate-check" aria-hidden="true" />
              </span>
            </div>
          ) : null}
          <details className="scan-finding-search" open={finding.state !== "choose"}>
            <summary>{t("scanner.searchCatalog")}</summary>
            <CatalogWorkPicker
              catalogGateway={catalogGateway}
              searchGateway={searchGateway}
              onPick={setPicked}
            />
          </details>
          <div className="scan-finding-choose-actions">
            <button
              className="app-button is-primary"
              type="button"
              disabled={busy || !picked}
              onClick={() => picked && onAdd({ key: finding.key, workCode: picked.code })}
            >
              {verb}
            </button>
            {finding.state === "ready" ? (
              <button
                className="scan-text-button"
                type="button"
                onClick={() => {
                  setPicking(false);
                  setPicked(null);
                }}
              >
                {t("common.cancel")}
              </button>
            ) : (
              <button
                className="app-button"
                type="button"
                disabled={busy}
                onClick={() => onAdd({ key: finding.key, unknown: true })}
              >
                {t("scanner.addAsUnknown")}
              </button>
            )}
          </div>
        </div>
      ) : null}
    </article>
  );
}

function InstallProgress({
  status,
  progress,
}: {
  status: "queued" | "installing";
  progress: PackagePreparationProgress | null;
}) {
  const { t } = usePresentation();
  const percent = status === "installing" && progress ? packagePreparationPercent(progress) : null;
  return (
    <span className="scan-finding-progress">
      <span>
        <LoaderCircle className="app-spin" aria-hidden="true" />
        {status === "queued"
          ? t("scanner.status.queued")
          : unpackingSetupText(t, progress, percent) ?? (percent === null
            ? t("scanner.status.installing")
            : t("scanner.status.installingPercent", { percent }))}
      </span>
      <ProgressBar
        percent={percent}
        state={status === "queued" ? "waiting" : "running"}
        size="slim"
        label={t("scanner.status.installing")}
      />
    </span>
  );
}

function rowStatus(
  finding: ScanFinding,
  outcome: RowOutcome | undefined,
  install: ScanInstall | undefined,
): RowStatus {
  if (outcome?.kind === "added") return "added";
  if (outcome?.kind === "refused") return "refused";
  if (outcome?.kind === "installing") return install?.status ?? "queued";
  if (outcome?.kind === "updating") {
    return install?.status === "installed" ? "updated" : install?.status ?? "queued";
  }
  if (finding.inLibrary) return "in_library";
  if (finding.ignored) return "ignored";
  return "open";
}

function candidateCircle(work: CatalogWork | undefined, preferEnglish: boolean): string {
  const circle = work?.circles[0];
  if (!circle) return "";
  return `${localizedName(circle.name, circle.nameEnglish, preferEnglish)} · `;
}

import { useQuery } from "@tanstack/react-query";
import { Check, Copy, ExternalLink, FileText, Info, LoaderCircle, Package, Users, X } from "lucide-react";
import { useId, useRef, useState } from "react";
import { createPortal } from "react-dom";

import { useCopyFeedback } from "../app/useCopyFeedback";
import { useModalDialog } from "../app/useModalDialog";
import { BrandMark } from "../app/BrandMark";
import { formatByteSize } from "../features/importer/CatalogImportPage";
import { DeveloperEffect } from "../preferences/DeveloperEffect";
import { developers } from "../preferences/developers";
import { usePresentation } from "../preferences/PresentationProvider";
import { SettingsSection } from "../preferences/SettingsSection";
import type { SystemGateway, SystemReport } from "../preferences/systemReport";
import type { WindowGateway } from "../preferences/windowSizing";

/** A program the launcher's package installs beside it, with its licenses. */
export interface IncludedSoftware {
  name: string;
  version: string;
  author: string;
  licenses: string;
  /** The license text the build carries for it, by its id in `LicenseGateway`. */
  licenseTextId?: string;
}

export interface LicenseText {
  id: string;
  text: string;
}

/** The license texts of the included software, as compiled into the build. */
export interface LicenseGateway {
  readLicenseTexts(): Promise<readonly LicenseText[]>;
}

export function AboutPage({
  systemGateway,
  windowGateway,
  licenseGateway,
  onOpenProject,
  version = "",
  includedSoftware = [],
}: {
  systemGateway?: SystemGateway;
  windowGateway?: WindowGateway;
  licenseGateway?: LicenseGateway;
  onOpenProject?: () => void | Promise<void>;
  version?: string;
  includedSoftware?: readonly IncludedSoftware[];
}) {
  const { t } = usePresentation();
  return (
    <main className="about-page">
      <header className="page-masthead">
        <span className="page-eyebrow">{t("settings.eyebrow")}</span>
        <h1>{t("nav.about")}</h1>
      </header>
      <div className="about-page-body">
        <CreditsSection onOpenProject={onOpenProject} />
        <AboutBuildSection
          gateway={systemGateway}
          windowGateway={windowGateway}
          version={version}
        />
        {includedSoftware.length > 0 ? (
          <IncludedSoftwareSection programs={includedSoftware} gateway={licenseGateway} />
        ) : null}
      </div>
    </main>
  );
}

function CreditsSection({
  onOpenProject,
}: {
  onOpenProject?: () => void | Promise<void>;
}) {
  const { t } = usePresentation();
  return (
    <SettingsSection
      icon={<Users aria-hidden="true" />}
      title={t("settings.credits")}
      description={t("settings.creditsHelp")}
      action={onOpenProject ? <OpenProjectButton onOpen={onOpenProject} /> : undefined}
    >
      <div className="settings-crew">
        {developers.map((developer, index) => (
          <div
            className={`settings-developer is-${developer.effect}${index % 2 === 1 ? " is-right" : ""}`}
            key={developer.id}
          >
            <DeveloperEffect effect={developer.effect} side={index % 2 === 1 ? "right" : "left"} />
            <span className="settings-portrait">
              <img src={developer.portrait} alt="" width={84} height={84} loading="lazy" />
            </span>
            <span className="settings-developer-copy">
              <small>{t("settings.developer")}</small>
              <strong>{developer.name}</strong>
              <span className="settings-developer-quote">
                {developer.quote}
                {developer.quoteEmoji ? (
                  <>
                    {" "}
                    <span className="settings-developer-emoji">{developer.quoteEmoji}</span>
                  </>
                ) : null}
              </span>
            </span>
          </div>
        ))}
      </div>
    </SettingsSection>
  );
}

function AboutBuildSection({
  gateway,
  windowGateway,
  version,
}: {
  gateway?: SystemGateway;
  windowGateway?: WindowGateway;
  version: string;
}) {
  const { locale, t } = usePresentation();
  const system = useQuery({
    queryKey: ["about", "system-report"],
    queryFn: () => gateway!.readSystemReport(),
    enabled: Boolean(gateway),
  });
  const metrics = useQuery({
    queryKey: ["settings", "window-metrics"],
    queryFn: () => windowGateway!.readWindowMetrics(),
    enabled: Boolean(windowGateway),
  });
  const unknown = t("settings.factUnknown");
  const report = system.data;
  const screen = metrics.data
    ? `${metrics.data.workAreaWidth} × ${metrics.data.workAreaHeight}`
    : unknown;
  const cores = report && report.cpuCores > 0
    ? t("settings.factCores", { count: report.cpuCores.toLocaleString(locale) })
    : "";
  const processor = report?.cpu
    ? cores ? `${report.cpu} · ${cores}` : report.cpu
    : cores || unknown;
  const facts: Array<[string, string]> = [
    [t("settings.factVersion"), version || unknown],
    [t("settings.factSystem"), buildSystemLabel(report, unknown)],
    [t("settings.factKernel"), report?.kernel || unknown],
    [t("settings.factProcessor"), processor],
    [t("settings.factMemory"), report && report.memoryBytes > 0 ? formatByteSize(report.memoryBytes, locale) : unknown],
    [t("settings.factScreen"), screen],
    [t("settings.factRenderer"), report?.webview || unknown],
  ];

  return (
    <SettingsSection
      className="settings-about-build"
      icon={<Info aria-hidden="true" />}
      title={t("settings.aboutBuild")}
      description={t("settings.aboutBuildDescription")}
      action={<CopyBuildInfoButton facts={facts} />}
    >
      <div className="settings-brand-line">
        <BrandMark />
        <div>
          <strong>DLA Launcher</strong>
          <span>{t("settings.appTagline")}</span>
        </div>
      </div>
      <dl className="settings-facts">
        {facts.map(([label, value]) => (
          <div key={label}>
            <dt>{label}</dt>
            <dd>{value}</dd>
          </div>
        ))}
      </dl>
      {system.isPending && gateway ? (
        <p className="settings-note settings-loading">
          <LoaderCircle className="app-spin" aria-hidden="true" />
          {t("settings.systemLoading")}
        </p>
      ) : null}
      {system.error ? (
        <p className="app-callout" role="alert">
          {t("common.requestFailed", { error: String(system.error) })}
        </p>
      ) : null}
    </SettingsSection>
  );
}

function IncludedSoftwareSection({
  programs,
  gateway,
}: {
  programs: readonly IncludedSoftware[];
  gateway?: LicenseGateway;
}) {
  const { t } = usePresentation();
  const texts = useQuery({
    queryKey: ["about", "license-texts"],
    queryFn: () => gateway!.readLicenseTexts(),
    enabled: Boolean(gateway),
    staleTime: Infinity,
  });
  const [reading, setReading] = useState<{ title: string; text: string } | null>(null);
  const textOf = (program: IncludedSoftware) =>
    program.licenseTextId ? texts.data?.find((text) => text.id === program.licenseTextId)?.text : undefined;

  return (
    <SettingsSection
      icon={<Package aria-hidden="true" />}
      title={t("settings.includedSoftware")}
      description={t("settings.includedSoftwareHelp")}
    >
      <ul className="settings-included">
        {programs.map((program) => {
          const title = `${program.name} ${program.version}`;
          const text = textOf(program);
          return (
            <li key={program.name}>
              <div>
                <strong>{title}</strong>
                <span>{program.author}</span>
                <span>{program.licenses}</span>
              </div>
              {text ? (
                <button
                  className="app-button is-quiet"
                  type="button"
                  aria-label={t("settings.licenseOf", { name: program.name })}
                  onClick={() => setReading({ title, text })}
                >
                  <FileText aria-hidden="true" />
                  {t("settings.license")}
                </button>
              ) : null}
            </li>
          );
        })}
      </ul>
      {reading ? <LicenseDialog {...reading} onClose={() => setReading(null)} /> : null}
    </SettingsSection>
  );
}

function LicenseDialog({ title, text, onClose }: { title: string; text: string; onClose: () => void }) {
  const { t } = usePresentation();
  const headingId = useId();
  const panel = useRef<HTMLDivElement>(null);
  const body = useRef<HTMLDivElement>(null);
  useModalDialog({ dialog: panel, onClose, initialFocus: () => body.current });

  return createPortal(
    <div className="translation-help-backdrop" onClick={onClose}>
      <div
        ref={panel}
        className="translation-help settings-license"
        role="dialog"
        aria-modal="true"
        aria-labelledby={headingId}
        tabIndex={-1}
        onClick={(event) => event.stopPropagation()}
      >
        <header className="translation-help-head">
          <h2 id={headingId}>{title}</h2>
          <button className="library-manage-close" type="button" aria-label={t("settings.licenseClose")} onClick={onClose}>
            <X aria-hidden="true" />
          </button>
        </header>
        <div ref={body} className="translation-help-body" role="region" aria-labelledby={headingId} tabIndex={0}>
          <pre className="settings-license-text">{text}</pre>
        </div>
      </div>
    </div>,
    document.body,
  );
}

function OpenProjectButton({ onOpen }: { onOpen: () => void | Promise<void> }) {
  const { t } = usePresentation();
  const open = async () => {
    try {
      await onOpen();
    } catch {
      return;
    }
  };

  return (
    <button className="app-button is-quiet" type="button" onClick={() => void open()}>
      <ExternalLink aria-hidden="true" />
      {t("support.visitGitHub")}
    </button>
  );
}

function CopyBuildInfoButton({ facts }: { facts: Array<[string, string]> }) {
  const { t } = usePresentation();
  const { result, copy } = useCopyFeedback(2_000);
  const copied = result === "copied";

  return (
    <button
      className="app-button is-quiet"
      type="button"
      onClick={() => copy(facts.map(([label, value]) => `${label}: ${value}`).join("\n"))}
    >
      {copied ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
      {t(copied ? "settings.copiedBuildInfo" : "settings.copyBuildInfo")}
    </button>
  );
}

function buildSystemLabel(report: SystemReport | undefined, fallback: string): string {
  if (!report) return fallback;
  const name = report.osVersion || report.os;
  return report.arch ? `${name} · ${report.arch}` : name || fallback;
}

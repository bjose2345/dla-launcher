import type { ReactNode } from "react";

import type { CatalogWork } from "../catalog";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { MessageKey } from "../../preferences/preferences";
import { LibraryArtwork } from "./LibraryArtwork";
import { LibraryCoverFlags } from "./LibraryCoverFlags";
import type { ManageTab } from "./LibraryManageDrawer";
import { LibraryWorkMenu } from "./LibraryWorkMenu";
import { ContentCarousel } from "../../carousel/ContentCarousel";
import { LaunchIcon, launchLabelKey } from "./LibraryEntryAction";
import {
  dayLabel,
  lastPlayedDay,
  launchTotalsByInstallation,
  libraryContentKind,
  libraryDisplayTitle,
  resumePercent,
  resumePlaceLabel,
  shortDate,
} from "./libraryHome";
import { playTimeLabel } from "./LibraryPlayTime";
import { addonPrimaryAction } from "./addons";
import { effectiveIdentity } from "./libraryPresentation";
import { useOwnWork } from "./ownWorkDetails";
import { installationPrimaryAction } from "./mediaSession";
import type {
  AddonRelationType,
  Installation,
  LaunchActionKind,
  LibraryRecentActivity,
  LibraryShelves as LibraryShelvesModel,
  MediaResume,
  PreparedPackageInstallation,
} from "./types";

interface LibraryShelvesProps {
  shelves: LibraryShelvesModel;
  workByCode: Map<string, CatalogWork>;
  preparedByInstallation: Map<string, PreparedPackageInstallation | null>;
  inLens: (installationId: string) => boolean;
  blockedExecutableInstallations: ReadonlySet<string>;
  /** What each add-on is; add-ons start only what the player chose (ADR 0106). */
  addonTypes?: ReadonlyMap<string, AddonRelationType>;
  /** The add-ons that are in their game, each with the installation of the game. */
  addonsInGames?: ReadonlyMap<string, string>;
  /** The game each add-on stands with, where the page shows that game. */
  gamesOfAddons?: ReadonlyMap<string, string>;
  /** The game an add-on that is in it plays, by the add-on's installation. */
  gamesPlayed?: ReadonlyMap<string, { installationId: string; title: string }>;
  /** The work shown in the featured spot, marked on its card. */
  selectedId?: string | null;
  onSelect: (installationId: string) => void;
  onActivate: (installationId: string, action: LaunchActionKind | null) => void;
  onManage: (installationId: string, tab: ManageTab) => void;
  onOpenWork: (code: string) => void | Promise<void>;
  onBrowse?: (installationId: string) => void;
}

interface ShelfDefinition {
  key: string;
  title: MessageKey;
  /** Wide cards with the place and Resume in sight, instead of covers with their words on them. */
  wide?: boolean;
  content: ReactNode[];
}

export function LibraryShelves({
  shelves,
  workByCode,
  preparedByInstallation,
  inLens,
  blockedExecutableInstallations,
  addonTypes,
  addonsInGames,
  gamesOfAddons,
  gamesPlayed,
  selectedId,
  onSelect,
  onActivate,
  onManage,
  onOpenWork,
  onBrowse,
}: LibraryShelvesProps) {
  const { locale, showPlayTime, t } = usePresentation();
  const own = useOwnWork();
  const totals = launchTotalsByInstallation(shelves.launchTotals);
  const addon = (installation: Installation) => addonTypes?.has(installation.id) ?? false;
  const opensFolder = (installation: Installation, action: LaunchActionKind | null) => (
    action === null && addon(installation) && installation.status === "ready" && Boolean(onBrowse)
  );
  const withMenu = (
    installation: Installation,
    key: string,
    card: ReactNode,
    launch: { action: LaunchActionKind | null; disabled: boolean; resume?: boolean },
  ) => {
    const work = workForInstallation(installation, workByCode);
    const game = launch.action === null ? gamesPlayed?.get(installation.id) : undefined;
    const inFolder = !game && opensFolder(installation, launch.action);
    const shownAction = game ? "launch_executable" : launch.action;
    const actionLabel = t(launch.resume ? "library.home.resume" : launchLabelKey(shownAction, inFolder));
    const label = game ? t("addon.game.play", { base: game.title }) : t("library.launchFor", {
      action: actionLabel,
      title: libraryDisplayTitle(installation, work, locale !== "ja-JP"),
    });
    return (
      <div
        className={launch.resume ? "library-shelf-item is-wide" : "library-shelf-item"}
        data-library-kind={libraryContentKind(installation, launch.action)}
        key={key}
      >
        {card}
        <button
          className="library-shelf-card-launch"
          type="button"
          aria-label={label}
          title={label}
          disabled={launch.disabled || (game !== undefined && blockedExecutableInstallations.has(game.installationId))}
          onClick={() => onActivate(installation.id, launch.action)}
        >
          <LaunchIcon action={shownAction} opensFolder={inFolder} />
          <span aria-hidden="true">{actionLabel}</span>
        </button>
        <LibraryWorkMenu
          className="library-shelf-item-menu"
          title={libraryDisplayTitle(installation, work, locale !== "ja-JP")}
          onOpenWork={work
            ? () => void onOpenWork(work.code)
            : own.openPage ? () => own.openPage!(installation.id) : undefined}
          ownWork={!work}
          onManage={(tab) => onManage(installation.id, tab)}
          onBrowse={onBrowse ? () => onBrowse(installation.id) : undefined}
        />
      </div>
    );
  };
  const installations = new Map(shelves.installations.map((installation) => [installation.id, installation]));
  const started = resolveResumes(shelves.unfinished, installations).filter(({ installation }) => (
    inLens(installation.id)
  ));
  const continued = new Set(started.map(({ installation }) => installation.id));
  const recent = shelves.recent.flatMap((activity) => {
    const installation = installations.get(activity.installationId);
    return installation && inLens(installation.id) && !continued.has(installation.id)
      ? [{ activity, installation }]
      : [];
  });
  const neverLaunched = shelves.neverLaunched.flatMap((installationId) => {
    const installation = installations.get(installationId);
    // An add-on is found with its game: on its card, in the list and in the grid.
    return installation && inLens(installation.id) && !gamesOfAddons?.has(installation.id) ? [installation] : [];
  });
  const recentFact = (activity: LibraryRecentActivity) => {
    if (activity.active) return <b>{t("library.launchStatus.running")}</b>;
    const day = dayLabel(activity.occurredAt, locale, t);
    const played = showPlayTime ? totals.get(activity.installationId) : undefined;
    return played ? `${playTimeLabel(played.totalDurationMs, t)} · ${day}` : day;
  };
  const addedFact = ({ discoveredAt }: Installation) => {
    const day = lastPlayedDay(discoveredAt, new Date());
    return day === "today"
      ? t("library.shelf.addedToday")
      : day === "yesterday"
        ? t("library.shelf.addedYesterday")
        : t("library.shelf.addedOn", { date: shortDate(discoveredAt, locale) });
  };
  const cardOf = (installation: Installation, action: LaunchActionKind | null, more: {
    fact: ReactNode;
    resume?: MediaResume;
  }) => (
    <ShelfCard
      installation={installation}
      action={action}
      work={workForInstallation(installation, workByCode)}
      addonType={addonTypes?.get(installation.id)}
      inGame={addonsInGames?.has(installation.id)}
      selected={selectedId === installation.id}
      onSelect={() => onSelect(installation.id)}
      {...more}
    />
  );
  const definitions: ShelfDefinition[] = [
    {
      key: "continue",
      title: "library.shelf.continue",
      wide: true,
      content: started.map(({ resume, installation }) => withMenu(
        installation,
        `${installation.id}:${resume.action}`,
        cardOf(installation, resume.action, {
          fact: resumePlaceLabel(resume.action, resume.relativePath, resume.positionMs, resume.durationMs, t),
          resume,
        }),
        { action: resume.action, disabled: false, resume: true },
      )),
    },
    {
      key: "recent",
      title: "library.shelf.recent",
      content: recent.map(({ activity, installation }) => {
        const action = addon(installation) ? addonPrimaryAction(installation) : activity.action;
        return withMenu(
          installation,
          installation.id,
          cardOf(installation, action, { fact: recentFact(activity) }),
          {
            action,
            disabled: blockedExecutableInstallations.has(installation.id)
              || (activity.kind === "executable_launch" && activity.active),
          },
        );
      }),
    },
    {
      key: "never-launched",
      title: "library.shelf.neverLaunched",
      content: neverLaunched.map((installation) => {
        const action = addon(installation)
          ? addonPrimaryAction(installation)
          : installationPrimaryAction(installation, preparedByInstallation.get(installation.id));
        return withMenu(
          installation,
          installation.id,
          cardOf(installation, action, { fact: addedFact(installation) }),
          { action, disabled: blockedExecutableInstallations.has(installation.id) },
        );
      }),
    },
  ];

  return (
    <section className="library-shelves" aria-label={t("library.shelves")}>
      {definitions.filter((definition) => definition.content.length > 0).map((definition) => (
        <section className={definition.wide ? "library-shelf is-wide" : "library-shelf"} key={definition.key}>
          <h2>{t(definition.title)}</h2>
          <ContentCarousel label={t(definition.title)}>{definition.content}</ContentCarousel>
        </section>
      ))}
    </section>
  );
}

/** A work on a shelf, chosen for the featured spot by a click: its cover, its title and one fact. */
function ShelfCard({
  installation,
  action,
  work,
  fact,
  resume,
  addonType,
  inGame,
  selected,
  onSelect,
}: {
  installation: Installation;
  action: LaunchActionKind | null;
  work?: CatalogWork;
  fact: ReactNode;
  /** Where a started work stands, for a wide card. */
  resume?: MediaResume;
  addonType?: AddonRelationType;
  inGame?: boolean;
  selected: boolean;
  onSelect: () => void;
}) {
  const { locale, t } = usePresentation();
  const own = useOwnWork();
  const kind = libraryContentKind(installation, action);
  const title = libraryDisplayTitle(installation, work, locale !== "ja-JP");
  const percent = resume ? resumePercent(resume) : null;
  return (
    <button className="library-shelf-card" type="button" title={title} aria-current={selected || undefined} onClick={onSelect}>
      <span className="library-shelf-card-art">
        <LibraryArtwork kind={kind} title={title} work={work} cover={own.coverUrl(installation.id)} />
        {resume ? null : <span className="library-shelf-card-overlay" aria-hidden="true" />}
        <LibraryCoverFlags kind={kind} code={effectiveIdentity(installation)} addonType={addonType} inGame={inGame} />
      </span>
      <span className="library-shelf-card-copy">
        <strong>{title}</strong>
        <span className="library-shelf-card-fact">{fact}</span>
        {percent === null ? null : (
          <span className="library-shelf-progress" aria-label={t("library.shelf.progress", { percent })}>
            <span className="library-bar"><i style={{ width: `${percent}%` }} /></span>
            <b aria-hidden="true">{percent}%</b>
          </span>
        )}
      </span>
    </button>
  );
}

function workForInstallation(
  installation: Installation,
  workByCode: Map<string, CatalogWork>,
): CatalogWork | undefined {
  const code = effectiveIdentity(installation);
  return code ? workByCode.get(code) : undefined;
}

function resolveResumes(
  resumes: MediaResume[],
  installations: Map<string, Installation>,
): Array<{ resume: MediaResume; installation: Installation }> {
  return resumes.flatMap((resume) => {
    const installation = installations.get(resume.installationId);
    return installation ? [{ resume, installation }] : [];
  });
}

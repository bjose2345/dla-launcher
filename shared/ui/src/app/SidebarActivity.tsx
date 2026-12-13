import type { LucideIcon } from "lucide-react";
import type { ReactNode } from "react";

import { ProgressBar } from "./ProgressBar";

/**
 * A job running in the sidebar while the rest of the app stays usable: an
 * icon, the work's title, a line or two of status and a slim progress bar.
 * The whole entry opens the page that owns the job. `hidden` folds it away
 * while that page is on screen and shows the job itself.
 */
export function SidebarActivity({
  icon: Icon,
  title,
  label,
  percent,
  hidden = false,
  onOpen,
  children,
}: {
  icon: LucideIcon;
  title: string;
  label: string;
  percent: number | null;
  hidden?: boolean;
  onOpen: () => void;
  children?: ReactNode;
}) {
  return (
    <div
      className={`sidebar-activity-reveal${hidden ? " is-hidden" : ""}`}
      aria-hidden={hidden || undefined}
      inert={hidden}
    >
      <div>
        <button className="sidebar-activity" type="button" onClick={onOpen} aria-label={label}>
          <Icon className="sidebar-activity-icon" aria-hidden="true" />
          <span className="sidebar-activity-text">
            <strong>{title}</strong>
            {children}
          </span>
          <ProgressBar className="sidebar-activity-progress" percent={percent} size="slim" />
        </button>
      </div>
    </div>
  );
}

import { Captions, Images, ListMusic, SlidersVertical, type LucideIcon } from "lucide-react";
import { useRef, useState, type KeyboardEvent, type PointerEvent } from "react";

import type { MessageKey } from "../../i18n/catalogs";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { AudioDrawerTab } from "./audioPanel";

const TABS: Record<AudioDrawerTab, { label: MessageKey; icon: LucideIcon }> = {
  tracks: { label: "media.tracks", icon: ListMusic },
  text: { label: "media.subtitles.text", icon: Captions },
  soundRoom: { label: "media.soundRoom.title", icon: SlidersVertical },
  pictures: { label: "media.pictures.title", icon: Images },
};

/**
 * The drawer's tabs as icons (ADR 0109). The selected tab shows its name, and
 * so does the one the mouse was last moved onto, until it leaves the row; a
 * tab that slides under a resting pointer as a name opens or closes does not
 * count. Only the selected tab takes the keyboard focus, so a focused tab
 * shows its name too.
 */
export function AudioPlayerTabs({ tabs, selected, counts, soundRoomInUse, tabId, panelId, onSelect }: {
  tabs: readonly AudioDrawerTab[];
  selected: AudioDrawerTab;
  counts: Partial<Record<AudioDrawerTab, number>>;
  soundRoomInUse: boolean;
  tabId: (tab: AudioDrawerTab) => string;
  panelId: (tab: AudioDrawerTab) => string;
  onSelect: (tab: AudioDrawerTab, focus: boolean) => void;
}) {
  const { t } = usePresentation();
  const [pointed, setPointed] = useState<AudioDrawerTab | null>(null);
  const pointerRef = useRef<{ x: number; y: number } | null>(null);

  const followPointer = (event: PointerEvent<HTMLButtonElement>, tab: AudioDrawerTab) => {
    if (event.pointerType === "touch") return;
    const last = pointerRef.current;
    pointerRef.current = { x: event.clientX, y: event.clientY };
    if (last && last.x === event.clientX && last.y === event.clientY) return;
    setPointed(tab);
  };

  const moveFocus = (event: KeyboardEvent<HTMLButtonElement>, from: AudioDrawerTab) => {
    const index = tabs.indexOf(from);
    let next: AudioDrawerTab | undefined;
    if (event.key === "ArrowRight") next = tabs[(index + 1) % tabs.length];
    if (event.key === "ArrowLeft") next = tabs[(index - 1 + tabs.length) % tabs.length];
    if (event.key === "Home") next = tabs[0];
    if (event.key === "End") next = tabs[tabs.length - 1];
    if (!next) return;
    event.preventDefault();
    onSelect(next, true);
  };

  return (
    <div
      className="audio-player-tabs"
      role="tablist"
      aria-label={t("media.soundRoom.tabs")}
      onPointerLeave={() => {
        pointerRef.current = null;
        setPointed(null);
      }}
    >
      {tabs.map((tab) => {
        const { label, icon: Icon } = TABS[tab];
        const name = t(label);
        const count = counts[tab];
        return (
          <button
            type="button"
            role="tab"
            id={tabId(tab)}
            aria-controls={panelId(tab)}
            aria-selected={selected === tab}
            tabIndex={selected === tab ? 0 : -1}
            title={count === undefined ? name : `${name} (${count})`}
            data-open={selected === tab || pointed === tab ? "" : undefined}
            data-pointed={pointed === tab ? "" : undefined}
            key={tab}
            onClick={() => onSelect(tab, false)}
            onKeyDown={(event) => moveFocus(event, tab)}
            onPointerMove={(event) => followPointer(event, tab)}
          >
            <Icon aria-hidden="true" />
            <span className="audio-player-tab-name"><span>{name}</span></span>
            {count === undefined ? null : <>{" "}<strong>({count})</strong></>}
            {tab === "soundRoom" && soundRoomInUse ? <i className="audio-player-tab-dot" aria-hidden="true" /> : null}
          </button>
        );
      })}
    </div>
  );
}

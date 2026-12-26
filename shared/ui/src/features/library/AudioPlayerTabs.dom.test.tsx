// @vitest-environment jsdom

import { cleanup, createEvent, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { AudioPlayerTabs } from "./AudioPlayerTabs";
import { AUDIO_DRAWER_TABS, type AudioDrawerTab } from "./audioPanel";

afterEach(cleanup);

function Row() {
  const [selected, setSelected] = useState<AudioDrawerTab>("tracks");
  return (
    <PresentationProvider>
      <AudioPlayerTabs
        tabs={AUDIO_DRAWER_TABS}
        selected={selected}
        counts={{ tracks: 24, pictures: 48 }}
        soundRoomInUse
        tabId={(tab) => `tab-${tab}`}
        panelId={(tab) => `panel-${tab}`}
        onSelect={(tab, focus) => {
          setSelected(tab);
          if (focus) document.getElementById(`tab-${tab}`)?.focus();
        }}
      />
    </PresentationProvider>
  );
}

const tab = (name: string) => screen.getByRole("tab", { name });
const open = () => screen.getAllByRole("tab").filter((entry) => "open" in entry.dataset).map((entry) => entry.title);

function pointAt(target: HTMLElement, x: number, pointerType = "mouse") {
  const event = createEvent.pointerMove(target);
  Object.defineProperties(event, {
    pointerType: { value: pointerType },
    clientX: { value: x },
    clientY: { value: 20 },
  });
  fireEvent(target, event);
}

describe("audio player tabs", () => {
  it("shows an icon, the whole name for a screen reader, a tooltip, the counts and the dot on every tab", () => {
    render(<Row />);

    expect(screen.getAllByRole("tab").map((entry) => entry.title))
      .toEqual(["Tracks (24)", "Text", "Sound room", "Pictures (48)"]);
    for (const name of ["Tracks (24)", "Text", "Sound room", "Pictures (48)"]) {
      expect(tab(name).querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
    }
    expect(tab("Sound room").querySelector(".audio-player-tab-dot")).not.toBeNull();
    expect(open()).toEqual(["Tracks (24)"]);
  });

  it("opens the name the mouse moves onto, one at a time, until it leaves the row", () => {
    render(<Row />);

    pointAt(tab("Text"), 100);
    expect(open()).toEqual(["Tracks (24)", "Text"]);
    pointAt(tab("Sound room"), 130);
    expect(open()).toEqual(["Tracks (24)", "Sound room"]);

    fireEvent.pointerLeave(screen.getByRole("tablist"));
    expect(open()).toEqual(["Tracks (24)"]);
  });

  it("keeps the open name when another tab slides under a resting pointer", () => {
    render(<Row />);
    pointAt(tab("Sound room"), 180);

    pointAt(tab("Pictures (48)"), 180);
    expect(open()).toEqual(["Tracks (24)", "Sound room"]);

    pointAt(tab("Pictures (48)"), 181);
    expect(open()).toEqual(["Tracks (24)", "Pictures (48)"]);
  });

  it("selects and opens with a tap, and never opens a name for a finger passing over", () => {
    render(<Row />);

    pointAt(tab("Text"), 100, "touch");
    expect(open()).toEqual(["Tracks (24)"]);

    fireEvent.click(tab("Pictures (48)"));
    expect(tab("Pictures (48)").getAttribute("aria-selected")).toBe("true");
    expect(open()).toEqual(["Pictures (48)"]);
  });

  it("opens the focused tab's name with the arrow, Home and End keys", () => {
    render(<Row />);
    tab("Tracks (24)").focus();

    for (const [key, name] of [["ArrowLeft", "Pictures (48)"], ["ArrowRight", "Tracks (24)"], ["End", "Pictures (48)"],
      ["Home", "Tracks (24)"], ["ArrowRight", "Text"]] as const) {
      fireEvent.keyDown(document.activeElement!, { key });
      expect(document.activeElement).toBe(tab(name));
      expect(open()).toEqual([name]);
      expect(screen.getAllByRole("tab").filter((entry) => entry.tabIndex === 0)).toEqual([tab(name)]);
    }
  });
});

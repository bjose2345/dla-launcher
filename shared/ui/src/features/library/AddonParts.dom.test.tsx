// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider, usePresentation } from "../../preferences/PresentationProvider";
import { AddonBaseStatus, AddonForLine, AddonNotice, AddonRequiresRow, addonWaitReason, InstalledAddonsRow } from "./AddonParts";
import type { AddonBaseShown } from "./addons";
import type { AddonWork, InstalledAddon } from "./types";

afterEach(cleanup);

const base: AddonWork = {
  code: "RJ09000001",
  title: "本編タイトル",
  titleEnglish: "Sample Base",
  relationType: "dlc",
  thumbnailUrls: [],
};

function addon(code: string, installationId: string, thumbnailUrls: string[] = []): InstalledAddon {
  return { code, title: `追加 ${code}`, titleEnglish: `Extra ${code}`, thumbnailUrls, installationId };
}

describe("add-on parts", () => {
  it("puts one Requires row in the Work data: the base's title and an arrow, a link to its page", () => {
    const openBase = vi.fn();
    render(
      <PresentationProvider>
        <dl><AddonRequiresRow base={base} onOpenBase={openBase} /></dl>
      </PresentationProvider>,
    );

    const row = document.querySelector(".addon-requires-row");
    expect(row?.classList.contains("work-data-wide")).toBe(true);
    expect(row?.querySelector("dt")?.textContent).toBe("Requires");
    expect(row?.querySelector("dd")?.textContent).toBe("Sample Base→");
    const link = screen.getByRole("button", { name: "Sample Base" });
    expect(link.classList.contains("addon-requires-link")).toBe(true);
    expect(link.getAttribute("title")).toBe("Sample Base");
    fireEvent.click(link);
    expect(openBase).toHaveBeenCalledWith("RJ09000001");
  });

  it("names the base by its code when the catalog has no title, and never by its type", () => {
    const openBase = vi.fn();
    render(
      <PresentationProvider>
        <dl>
          <AddonRequiresRow
            base={{ ...base, relationType: "live2d_patch", title: "", titleEnglish: "" }}
            onOpenBase={openBase}
          />
        </dl>
      </PresentationProvider>,
    );

    expect(document.querySelector(".addon-requires-row dd")?.textContent).toBe("RJ09000001→");
    expect(screen.queryByText(/Live2D patch/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "RJ09000001" }));
    expect(openBase).toHaveBeenCalledWith("RJ09000001");
  });

  it.each<[AddonWork["relationType"], string, string]>([
    ["dlc", "DLC for Sample Base", "dlc"],
    ["patch", "Patch for Sample Base", "patch"],
    ["live2d_patch", "Live2D patch for Sample Base", "patch"],
    ["ai_translation", "AI translation for Sample Base", "text"],
  ])("says in one line what a %s belongs to, a link to its base", (relationType, line, family) => {
    const open = vi.fn();
    const shown = (inGame: boolean) => (
      <PresentationProvider>
        <AddonForLine base={{ ...base, relationType }} inGame={inGame} onOpen={open} />
      </PresentationProvider>
    );
    const { rerender } = render(shown(false));
    const link = screen.getByRole("button", { name: line });
    expect(link.textContent).toBe(line);
    expect(link.getAttribute("data-family")).toBe(family);
    expect(link.querySelector(".addon-for-mark")).toBeNull();
    fireEvent.click(link);
    expect(open).toHaveBeenCalledWith("RJ09000001");

    rerender(shown(true));
    const held = screen.getByRole("button", { name: `${line}, installed` });
    expect(held.textContent).toBe(line);
    expect(held.querySelector(".addon-for-mark")).not.toBeNull();
  });

  it("draws the store's thumbnail of an add-on, and the reduced cover when it is gone", () => {
    const picture = (name: string) => `https://img.example.test/${name}.webp`;
    const thumbnailUrls = ["RJ09000001_img_main_240x240", "RJ09000001_img_sam@2x", "RJ09000001_img_sam"].map(picture);
    const { container } = render(
      <PresentationProvider>
        <InstalledAddonsRow addons={[addon("RJ09000002", "first", thumbnailUrls)]} inGame={new Set()} onOpen={vi.fn()} />
      </PresentationProvider>,
    );
    const drawn = () => [...container.querySelectorAll("img")].map((image) => image.getAttribute("src"));
    for (const name of ["RJ09000001_img_sam@2x", "RJ09000001_img_sam", "RJ09000001_img_main_240x240"]) {
      expect(drawn()).toEqual([picture(name)]);
      container.querySelectorAll("img").forEach((image) => fireEvent.error(image));
    }
    expect(drawn()).toEqual([]);
  });

  it("says where the base stands in four states, by the base's title or its code", () => {
    const openBase = vi.fn();
    const need = { workCode: "RJ09000002", base, baseState: "installed" as const };
    const status = (state: AddonBaseShown) => (
      <PresentationProvider>
        <AddonBaseStatus need={need} state={state} onOpenBase={openBase} />
      </PresentationProvider>
    );
    const { rerender } = render(status("installed"));
    expect(document.querySelector(".addon-base-status")?.textContent)
      .toBe("Requires Sample Base · In your Library");
    expect(document.querySelector(".addon-base-held svg")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Sample Base" }));
    expect(openBase).toHaveBeenCalledWith("RJ09000001");

    rerender(status("queued"));
    expect(document.querySelector(".addon-base-status")?.textContent).toBe("Requires Sample Base · Waiting to install");
    rerender(status("installing"));
    expect(document.querySelector(".addon-base-status")?.textContent).toBe("Requires Sample Base · Installing…");
    expect(document.querySelector(".addon-base-held")).toBeNull();
    rerender(status("not_installed"));
    expect(document.querySelector(".addon-base-status")?.textContent).toBe("Requires Sample Base · Not installed yet");
    expect(document.querySelector(".addon-base-missing")).toBeTruthy();

    rerender(
      <PresentationProvider>
        <AddonBaseStatus need={{
          workCode: "RJ09000002",
          base: { ...base, title: "", titleEnglish: "" },
          baseState: "missing",
        }}
        />
      </PresentationProvider>,
    );
    expect(document.querySelector(".addon-base-status")?.textContent)
      .toBe("Requires RJ09000001 · Not in your Library");
    expect(document.querySelector(".addon-base-missing")).toBeTruthy();
  });

  it("gives a short reason while the base is not installed", () => {
    const need = { workCode: "RJ09000002", base, baseState: "missing" as const };
    function Reasons() {
      const { t } = usePresentation();
      const states: AddonBaseShown[] = ["installed", "queued", "installing", "not_installed", "missing"];
      return <ul>{states.map((state) => <li key={state}>{addonWaitReason(t, need, state, true) ?? "none"}</li>)}</ul>;
    }
    render(<PresentationProvider><Reasons /></PresentationProvider>);

    expect(screen.getAllByRole("listitem").map((item) => item.textContent)).toEqual([
      "none",
      "Sample Base is still installing",
      "Sample Base is still installing",
      "Add Sample Base to your Library first",
      "Add Sample Base to your Library first",
    ]);
  });

  it("tells where an installed add-on's files go, and names its readme only when there is one", () => {
    const { rerender } = render(
      <PresentationProvider>
        <AddonNotice base={base} hasReadme={false} />
      </PresentationProvider>,
    );
    expect(screen.getByRole("note").textContent).toBe("Copy its files into Sample Base.");

    rerender(
      <PresentationProvider>
        <AddonNotice base={base} hasReadme />
      </PresentationProvider>,
    );
    expect(screen.getByRole("note").textContent).toBe("Copy its files into Sample Base. The steps are in its readme.");
  });

  it("keeps a long base title and the mark after it on one line, in the guide and where the base stands", () => {
    const openBase = vi.fn();
    const title = "The Sample Base with a Title Far Too Long for One Line of the Card";
    const long = { ...base, titleEnglish: title };
    const need = { workCode: "RJ09000002", base: long, baseState: "missing" as const };
    const line = () => document.querySelector(".addon-place-base");
    const { rerender } = render(
      <PresentationProvider><AddonNotice base={long} hasReadme onOpenBase={openBase} /></PresentationProvider>,
    );
    expect(line()?.querySelector(".middle-cut-name-whole")?.textContent).toBe(title);
    expect(line()?.lastChild?.textContent).toBe(".");
    expect(line()?.nextSibling?.textContent).toBe(" The steps are in its readme.");
    fireEvent.click(screen.getByRole("button", { name: title }));
    expect(openBase).toHaveBeenCalledWith("RJ09000001");

    rerender(
      <PresentationProvider><AddonBaseStatus need={need} onOpenBase={openBase} /></PresentationProvider>,
    );
    expect(line()?.textContent).toContain(title);
    fireEvent.click(screen.getByRole("button", { name: title }));
    expect(openBase).toHaveBeenCalledTimes(2);

    rerender(<PresentationProvider><AddonNotice base={long} hasReadme={false} /></PresentationProvider>);
    expect(screen.queryByRole("button")).toBeNull();
    expect(document.querySelector("strong")?.textContent).toBe(title);
    expect(screen.getByRole("note").textContent).toBe(`Copy its files into ${title}.`);
  });

  it("lists the installed add-ons of a base as small pictures that open their entries", () => {
    const open = vi.fn();
    const { container } = render(
      <PresentationProvider>
        <InstalledAddonsRow inGame={new Set()}
          addons={[addon("RJ09000002", "first", ["https://img.example.test/a.jpg"]), addon("RJ09000003", "second")]}
          onOpen={open}
        />
      </PresentationProvider>,
    );

    const row = screen.getByRole("group", { name: "Add-ons" });
    expect(row.querySelectorAll("img")).toHaveLength(1);
    expect(container.querySelectorAll(".addon-row-placeholder")).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "Extra RJ09000003" }));
    expect(open).toHaveBeenCalledWith("second");
  });

  it("names the only add-on of a base, and counts several", () => {
    const open = vi.fn();
    const row = (count: number) => (
      <PresentationProvider>
        <InstalledAddonsRow
          addons={Array.from({ length: count }, (_, index) => addon(`RJ0900001${index}`, `extra-${index}`))}
          inGame={new Set(["extra-0"])}
          onOpen={open}
        />
      </PresentationProvider>
    );
    const { rerender } = render(row(1));
    const only = screen.getByRole("button", { name: "Extra RJ09000010, installed" });
    expect(only.textContent).toContain("Add-on");
    expect(only.textContent).not.toContain("installed");
    expect(only.querySelector(".addon-row-thumb")!.getAttribute("title")).toBe("Extra RJ09000010, installed");
    expect(only.querySelector(".addon-row-thumb .addon-row-mark")).not.toBeNull();
    fireEvent.click(only);
    expect(open).toHaveBeenLastCalledWith("extra-0");

    rerender(row(5));
    expect(screen.getByRole("group", { name: "Add-ons" }).textContent).toBe("5 add-ons");
    expect(screen.getAllByRole("button")).toHaveLength(5);
    expect(screen.getByRole("button", { name: "Extra RJ09000010, installed" }).textContent).toBe("");
    expect(screen.getByRole("button", { name: "Extra RJ09000011" }).querySelector(".addon-row-mark")).toBeNull();

    rerender(row(7));
    expect(screen.getAllByRole("button")).toHaveLength(5);
    fireEvent.click(screen.getByRole("button", { name: "Show 3 more" }));
    expect(screen.getAllByRole("button")).toHaveLength(7);
    fireEvent.click(screen.getByRole("button", { name: "Extra RJ09000016" }));
    expect(open).toHaveBeenLastCalledWith("extra-6");
  });

  it("shows nothing for a base with no add-on installed", () => {
    const { container } = render(
      <PresentationProvider>
        <InstalledAddonsRow inGame={new Set()} addons={[]} onOpen={() => undefined} />
      </PresentationProvider>,
    );

    expect(container.textContent).toBe("");
  });
});

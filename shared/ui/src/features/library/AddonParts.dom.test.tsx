// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider, usePresentation } from "../../preferences/PresentationProvider";
import { AddonBaseStatus, AddonNotice, AddonRequiresRow, addonWaitReason, InstalledAddonsRow, RequiredBaseRow } from "./AddonParts";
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

  it("shows the base as a small picture after Requires, or the no-preview mark", () => {
    const open = vi.fn();
    const { container, rerender } = render(
      <PresentationProvider>
        <RequiredBaseRow base={{ ...base, thumbnailUrls: ["https://img.example.test/base.jpg"] }} onOpen={open} />
      </PresentationProvider>,
    );
    const row = screen.getByRole("group", { name: "Requires" });
    expect(row.querySelectorAll("img")).toHaveLength(1);
    const thumb = screen.getByRole("button", { name: "Sample Base" });
    expect(thumb.getAttribute("title")).toBe("Sample Base");
    fireEvent.click(thumb);
    expect(open).toHaveBeenCalledWith("RJ09000001");

    rerender(
      <PresentationProvider>
        <RequiredBaseRow base={base} onOpen={open} />
      </PresentationProvider>,
    );
    expect(container.querySelectorAll("img")).toHaveLength(0);
    expect(container.querySelectorAll(".addon-row-placeholder")).toHaveLength(1);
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

  it("lists the installed add-ons of a base as small pictures that open their entries", () => {
    const open = vi.fn();
    const { container } = render(
      <PresentationProvider>
        <InstalledAddonsRow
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

  it("shows nothing for a base with no add-on installed", () => {
    const { container } = render(
      <PresentationProvider>
        <InstalledAddonsRow addons={[]} onOpen={() => undefined} />
      </PresentationProvider>,
    );

    expect(container.textContent).toBe("");
  });
});

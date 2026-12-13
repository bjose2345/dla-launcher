// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { LibraryWorkMenu } from "./LibraryWorkMenu";

afterEach(() => {
  cleanup();
});

function artwork(name: string, picture = true) {
  return (
    <span className="library-artwork">
      {picture ? <span className="work-card-image" data-testid={name} /> : null}
    </span>
  );
}

function openWorkPage(title: string) {
  fireEvent.click(screen.getByRole("button", { name: `More for ${title}` }));
  fireEvent.click(screen.getByRole("menuitem", { name: "Catalog page" }));
}

describe("LibraryWorkMenu", () => {
  it("opens the catalog page first when the work is in the catalog", () => {
    const onOpenWork = vi.fn();
    render(
      <PresentationProvider>
        <LibraryWorkMenu title="Goblin Burrow" onOpenWork={onOpenWork} onManage={vi.fn()} onBrowse={vi.fn()} />
      </PresentationProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "More for Goblin Burrow" }));
    expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
      "Catalog page",
      "Edit details…",
      "Browse files…",
      "Remove from Library…",
    ]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Catalog page" }));
    expect(onOpenWork).toHaveBeenCalledOnce();
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("leaves out what the work or platform cannot do", () => {
    render(
      <PresentationProvider>
        <LibraryWorkMenu title="old_backup" onManage={vi.fn()} />
      </PresentationProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "More for old_backup" }));
    expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
      "Edit details…",
      "Remove from Library…",
    ]);
  });

  it("offers Remove fix before Remove from Library only while a fix is applied, and acts on one click", () => {
    const onRemoveFix = vi.fn();
    render(
      <PresentationProvider>
        <LibraryWorkMenu title="Fixed" onManage={vi.fn()} onRemoveFix={onRemoveFix} />
      </PresentationProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "More for Fixed" }));
    expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
      "Edit details…",
      "Remove fix",
      "Remove from Library…",
    ]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Remove fix" }));
    expect(onRemoveFix).toHaveBeenCalledOnce();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("names its own work's cover for the page it opens, not a neighbour's or a backdrop's", () => {
    const named: Array<string | null> = [];
    const onOpenWork = vi.fn(() => {
      named.push(
        document.querySelector<HTMLElement>('[style*="view-transition-name"]')?.dataset.testid ?? null,
      );
    });
    render(
      <PresentationProvider>
        <div>
          <article>{artwork("neighbour")}</article>
          <article>
            <div aria-hidden="true">{artwork("backdrop")}</div>
            <div>{artwork("own")}</div>
            <div>
              <LibraryWorkMenu title="Second" onOpenWork={onOpenWork} onManage={vi.fn()} />
            </div>
          </article>
        </div>
      </PresentationProvider>,
    );

    openWorkPage("Second");

    expect(onOpenWork).toHaveBeenCalledOnce();
    expect(named).toEqual(["own"]);
  });

  it("opens the page of a work without a cover and names nothing", () => {
    const onOpenWork = vi.fn();
    render(
      <PresentationProvider>
        <div>
          <article>{artwork("neighbour")}</article>
          <article>
            {artwork("own", false)}
            <LibraryWorkMenu title="Second" onOpenWork={onOpenWork} onManage={vi.fn()} />
          </article>
        </div>
      </PresentationProvider>,
    );

    openWorkPage("Second");

    expect(onOpenWork).toHaveBeenCalledOnce();
    expect(document.querySelector('[style*="view-transition-name"]')).toBeNull();
  });
});

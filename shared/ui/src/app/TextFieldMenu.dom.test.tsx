// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState, type InputHTMLAttributes, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../preferences/PresentationProvider";
import { installClipboardReader, installClipboardWriter } from "./clipboard";
import { TextFieldMenu } from "./TextFieldMenu";

const labels = ["Cut", "Copy", "Paste", "Select all"];

let written: string[];

beforeEach(() => {
  written = [];
  installClipboardWriter(async (text) => {
    written.push(text);
  });
  installClipboardReader(async () => "from the clipboard");
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  Reflect.deleteProperty(document, "execCommand");
});

function renderWith(field: ReactNode) {
  return render(
    <PresentationProvider>
      <TextFieldMenu />
      {field}
    </PresentationProvider>,
  );
}

function rightClick(element: Element, clientX = 40, clientY = 30): boolean {
  return fireEvent.contextMenu(element, { button: 2, clientX, clientY });
}

function menu(): HTMLElement | null {
  return screen.queryByRole("menu", { name: "Edit" });
}

function enabledItems(): string[] {
  return screen.getAllByRole("menuitem")
    .filter((item) => !(item as HTMLButtonElement).disabled)
    .map((item) => item.querySelector("span")!.textContent!);
}

function activeItem(): string | undefined {
  return screen.getAllByRole("menuitem").find((item) => item.hasAttribute("data-active"))?.querySelector("span")?.textContent ?? undefined;
}

function item(label: string): HTMLButtonElement {
  return screen.getAllByRole("menuitem").find((element) => element.querySelector("span")?.textContent === label) as HTMLButtonElement;
}

function ControlledField({ onValue, ...props }: { onValue: (value: string) => void } & InputHTMLAttributes<HTMLInputElement>) {
  const [value, setValue] = useState(String(props.defaultValue ?? ""));
  return (
    <input
      aria-label="Field"
      {...props}
      defaultValue={undefined}
      value={value}
      onChange={(event) => {
        setValue(event.target.value);
        onValue(event.target.value);
      }}
    />
  );
}

describe("TextFieldMenu items", () => {
  it("offers Paste and Select all in a field with text and no selection", () => {
    renderWith(<input aria-label="Field" defaultValue="hello" />);
    const field = screen.getByLabelText("Field") as HTMLInputElement;
    field.focus();
    field.setSelectionRange(2, 2);

    expect(rightClick(field)).toBe(false);

    expect(screen.getAllByRole("menuitem").map((element) => element.querySelector("span")!.textContent)).toEqual(labels);
    expect(enabledItems()).toEqual(["Paste", "Select all"]);
  });

  it("offers every item over a selection, and only Paste in an empty field", () => {
    const { unmount } = renderWith(<input aria-label="Field" defaultValue="hello world" />);
    const field = screen.getByLabelText("Field") as HTMLInputElement;
    field.focus();
    field.setSelectionRange(0, 5);
    rightClick(field);
    expect(enabledItems()).toEqual(labels);
    unmount();

    renderWith(<textarea aria-label="Notes" />);
    rightClick(screen.getByLabelText("Notes"));
    expect(enabledItems()).toEqual(["Paste"]);
  });

  it("offers only Copy and Select all in a read-only field", () => {
    renderWith(<input aria-label="Field" defaultValue="read only" readOnly />);
    const field = screen.getByLabelText("Field") as HTMLInputElement;
    field.focus();
    field.setSelectionRange(0, 4);
    rightClick(field);

    expect(enabledItems()).toEqual(["Copy", "Select all"]);
  });

  it("never offers Cut or Copy in a password field, but Paste", () => {
    renderWith(<input aria-label="Password" type="password" defaultValue="secret" />);
    const field = screen.getByLabelText("Password") as HTMLInputElement;
    field.focus();
    field.select();
    rightClick(field);

    expect(enabledItems()).toEqual(["Paste", "Select all"]);
  });

  it("serves an editable element by its outermost editing host", () => {
    renderWith(<div aria-label="Editor" contentEditable suppressContentEditableWarning><b>bold</b> text</div>);
    const editor = screen.getByLabelText("Editor");
    const range = document.createRange();
    range.selectNodeContents(editor.querySelector("b")!);
    window.getSelection()!.removeAllRanges();
    window.getSelection()!.addRange(range);

    expect(rightClick(editor.querySelector("b")!)).toBe(false);
    expect(enabledItems()).toEqual(labels);
  });

  it("leaves other controls and disabled fields alone", () => {
    renderWith(
      <>
        <input aria-label="Box" type="checkbox" />
        <input aria-label="Count" type="number" defaultValue="3" />
        <input aria-label="Off" defaultValue="x" disabled />
        <p>Plain text</p>
      </>,
    );
    for (const element of [screen.getByLabelText("Box"), screen.getByLabelText("Count"), screen.getByLabelText("Off"), screen.getByText("Plain text")]) {
      rightClick(element);
      expect(menu()).toBeNull();
    }
  });
});

describe("TextFieldMenu opening and keys", () => {
  it("opens at the pointer and stays inside the window", () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return this.getAttribute("role") === "menu"
        ? new DOMRect(0, 0, 190, 150)
        : new DOMRect(0, 0, 0, 0);
    });
    renderWith(<input aria-label="Field" defaultValue="hello" />);
    const field = screen.getByLabelText("Field");

    rightClick(field, 100, 60);
    expect(menu()!.style.left).toBe("100px");
    expect(menu()!.style.top).toBe("62px");

    fireEvent.pointerDown(document.body);
    rightClick(field, window.innerWidth - 20, window.innerHeight - 10);
    expect(menu()!.style.left).toBe(`${window.innerWidth - 8 - 190}px`);
    expect(menu()!.style.top).toBe(`${window.innerHeight - 10 - 2 - 150}px`);
  });

  it("opens on the Menu key and Shift+F10 at the focused field, with the first item it can run active", () => {
    renderWith(<input aria-label="Field" defaultValue="hello" />);
    const field = screen.getByLabelText("Field") as HTMLInputElement;
    field.focus();
    field.setSelectionRange(5, 5);

    expect(fireEvent.keyDown(field, { key: "ContextMenu" })).toBe(false);
    expect(menu()).not.toBeNull();
    expect(activeItem()).toBe("Paste");

    fireEvent.keyDown(field, { key: "Escape" });
    expect(menu()).toBeNull();
    expect(fireEvent.keyDown(field, { key: "F10", shiftKey: true })).toBe(false);
    expect(activeItem()).toBe("Paste");
    expect(document.activeElement).toBe(field);
  });

  it("moves over the items it can run with the arrows and runs one with Enter", async () => {
    renderWith(<input aria-label="Field" defaultValue="hello world" />);
    const field = screen.getByLabelText("Field") as HTMLInputElement;
    field.focus();
    field.setSelectionRange(0, 5);
    fireEvent.keyDown(field, { key: "ContextMenu" });
    expect(activeItem()).toBe("Cut");

    fireEvent.keyDown(field, { key: "ArrowDown" });
    expect(activeItem()).toBe("Copy");
    fireEvent.keyDown(field, { key: "ArrowUp" });
    fireEvent.keyDown(field, { key: "ArrowUp" });
    expect(activeItem()).toBe("Select all");
    fireEvent.keyDown(field, { key: "Home" });
    fireEvent.keyDown(field, { key: "ArrowDown" });
    expect(activeItem()).toBe("Copy");

    const reachedPage = vi.fn();
    window.addEventListener("keydown", reachedPage);
    expect(fireEvent.keyDown(field, { key: "Enter" })).toBe(false);
    window.removeEventListener("keydown", reachedPage);

    expect(reachedPage).not.toHaveBeenCalled();
    expect(menu()).toBeNull();
    await waitFor(() => expect(written).toEqual(["hello"]));
  });

  it("skips items it cannot run", () => {
    renderWith(<input aria-label="Field" defaultValue="hello" />);
    const field = screen.getByLabelText("Field") as HTMLInputElement;
    field.focus();
    field.setSelectionRange(1, 1);
    fireEvent.keyDown(field, { key: "ContextMenu" });

    fireEvent.keyDown(field, { key: "ArrowDown" });
    expect(activeItem()).toBe("Select all");
    fireEvent.keyDown(field, { key: "ArrowDown" });
    expect(activeItem()).toBe("Paste");
  });

  it("takes Escape before the window it belongs to", () => {
    const dialogEscape = vi.fn();
    window.addEventListener("keydown", dialogEscape);
    renderWith(<input aria-label="Field" defaultValue="hello" />);
    const field = screen.getByLabelText("Field");
    rightClick(field);

    fireEvent.keyDown(field, { key: "Escape" });
    window.removeEventListener("keydown", dialogEscape);

    expect(menu()).toBeNull();
    expect(dialogEscape).not.toHaveBeenCalled();
  });

  it("closes and lets a typed key through to the field", () => {
    renderWith(<input aria-label="Field" defaultValue="hello" />);
    const field = screen.getByLabelText("Field");
    rightClick(field);

    expect(fireEvent.keyDown(field, { key: "a" })).toBe(true);
    expect(menu()).toBeNull();
  });
});

describe("TextFieldMenu closing and focus", () => {
  it("keeps the focus and the selection in the field while it is used", () => {
    renderWith(<input aria-label="Field" defaultValue="hello world" />);
    const field = screen.getByLabelText("Field") as HTMLInputElement;
    field.focus();
    field.setSelectionRange(6, 11);
    rightClick(field);

    expect(fireEvent.mouseDown(item("Copy"))).toBe(false);
    expect(fireEvent.pointerDown(item("Copy"))).toBe(true);
    expect(menu()).not.toBeNull();
    expect(document.activeElement).toBe(field);
    expect([field.selectionStart, field.selectionEnd]).toEqual([6, 11]);
  });

  it("closes on a press elsewhere, on a scroll, on a resize and when the focus moves on", () => {
    renderWith(
      <>
        <input aria-label="Field" defaultValue="hello" />
        <button type="button">Elsewhere</button>
      </>,
    );
    const field = screen.getByLabelText("Field");
    const open = () => {
      rightClick(field);
      expect(menu()).not.toBeNull();
    };

    open();
    fireEvent.pointerDown(field);
    expect(menu()).toBeNull();

    open();
    fireEvent.scroll(document);
    expect(menu()).toBeNull();

    open();
    fireEvent(window, new Event("resize"));
    expect(menu()).toBeNull();

    open();
    act(() => screen.getByText("Elsewhere").focus());
    expect(menu()).toBeNull();
  });

  it("closes when the window loses the focus, but not on the blur a press brings on CEF", () => {
    vi.useFakeTimers();
    try {
      let now = 10_000;
      vi.spyOn(performance, "now").mockImplementation(() => now);
      renderWith(<input aria-label="Field" defaultValue="hello" />);
      const field = screen.getByLabelText("Field");

      fireEvent.pointerDown(field);
      rightClick(field);
      now += 40;
      fireEvent.blur(window);
      act(() => vi.advanceTimersByTime(1000));
      expect(menu()).not.toBeNull();

      now += 2000;
      fireEvent.blur(window);
      act(() => vi.advanceTimersByTime(1000));
      expect(menu()).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("TextFieldMenu commands", () => {
  it("pastes into a controlled field the way typing does, within its length limit", async () => {
    const values: string[] = [];
    renderWith(<ControlledField defaultValue="ab" maxLength={10} onValue={(value) => values.push(value)} />);
    const field = screen.getByLabelText("Field") as HTMLInputElement;
    field.focus();
    field.setSelectionRange(1, 1);
    rightClick(field);

    fireEvent.click(item("Paste"));

    await waitFor(() => expect(values).toEqual(["afrom theb"]));
    expect(field.value).toBe("afrom theb");
    expect(field.selectionStart).toBe(9);
    expect(menu()).toBeNull();
  });

  it("pastes through the engine's editing command where it has one", async () => {
    const execCommand = vi.fn((command: string, _ui: boolean, value: string) => {
      const field = document.activeElement as HTMLInputElement;
      if (command !== "insertText") return false;
      field.setRangeText(value, field.selectionStart!, field.selectionEnd!, "end");
      field.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText", data: value }));
      return true;
    });
    Object.defineProperty(document, "execCommand", { configurable: true, value: execCommand });
    const values: string[] = [];
    renderWith(<ControlledField type="password" onValue={(value) => values.push(value)} />);
    const field = screen.getByLabelText("Field") as HTMLInputElement;
    rightClick(field);

    fireEvent.click(item("Paste"));

    await waitFor(() => expect(values).toEqual(["from the clipboard"]));
    expect(execCommand).toHaveBeenCalledTimes(1);
    expect(execCommand).toHaveBeenCalledWith("insertText", false, "from the clipboard");
    expect(document.activeElement).toBe(field);
  });

  it("does nothing on Paste when the clipboard holds no text", async () => {
    installClipboardReader(() => Promise.reject(new Error("no text")));
    const values: string[] = [];
    renderWith(<ControlledField defaultValue="kept" onValue={(value) => values.push(value)} />);
    const field = screen.getByLabelText("Field") as HTMLInputElement;
    rightClick(field);

    await act(async () => {
      fireEvent.click(item("Paste"));
    });

    expect(field.value).toBe("kept");
    expect(values).toEqual([]);
  });

  it("cuts the selection into the clipboard, and keeps it when the clipboard refuses", async () => {
    const values: string[] = [];
    renderWith(<ControlledField defaultValue="hello world" onValue={(value) => values.push(value)} />);
    const field = screen.getByLabelText("Field") as HTMLInputElement;
    field.focus();
    field.setSelectionRange(5, 11);
    rightClick(field);
    fireEvent.click(item("Cut"));

    await waitFor(() => expect(values).toEqual(["hello"]));
    expect(written).toEqual([" world"]);

    installClipboardWriter(() => Promise.reject(new Error("refused")));
    field.setSelectionRange(0, 5);
    rightClick(field);
    await act(async () => {
      fireEvent.click(item("Cut"));
    });
    expect(field.value).toBe("hello");
  });

  it("copies the selection and selects all", async () => {
    renderWith(<textarea aria-label="Notes" defaultValue={"line one\nline two"} />);
    const field = screen.getByLabelText("Notes") as HTMLTextAreaElement;
    field.focus();
    field.setSelectionRange(5, 13);
    rightClick(field);
    fireEvent.click(item("Copy"));
    await waitFor(() => expect(written).toEqual(["one\nline"]));

    rightClick(field);
    fireEvent.click(item("Select all"));
    expect([field.selectionStart, field.selectionEnd]).toEqual([0, field.value.length]);
    expect(document.activeElement).toBe(field);
  });

  it("ignores a disabled item", () => {
    renderWith(<input aria-label="Field" defaultValue="hello" />);
    const field = screen.getByLabelText("Field") as HTMLInputElement;
    field.focus();
    field.setSelectionRange(0, 0);
    rightClick(field);

    fireEvent.click(item("Cut"));

    expect(menu()).not.toBeNull();
    expect(field.value).toBe("hello");
  });
});

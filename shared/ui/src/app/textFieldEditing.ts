import { copyText, readClipboardText } from "./clipboard";

export type TextFieldCommand = "cut" | "copy" | "paste" | "selectAll";

export type TextField = HTMLInputElement | HTMLTextAreaElement | HTMLElement;

type TextControl = HTMLInputElement | HTMLTextAreaElement;

type FieldSelection =
  | { start: number; end: number; direction: "forward" | "backward" | "none" }
  | Range
  | null;

/** A field and the selection it had when its menu opened. */
export interface TextFieldTarget {
  field: TextField;
  selection: FieldSelection;
}

// The input kinds whose text and selection a page can read and replace.
const textInputTypes = new Set(["text", "search", "url", "tel", "password"]);

export function textFieldOf(target: EventTarget | null): TextField | null {
  if (target instanceof HTMLInputElement) {
    return textInputTypes.has(target.type) && !target.disabled ? target : null;
  }
  if (target instanceof HTMLTextAreaElement) return target.disabled ? null : target;
  if (!(target instanceof Element)) return null;
  let host = editableHost(target);
  while (host?.parentElement) {
    const outer = editableHost(host.parentElement);
    if (!outer) break;
    host = outer;
  }
  return host;
}

export function captureTextField(field: TextField): TextFieldTarget {
  if (isTextControl(field)) {
    const { selectionStart, selectionEnd, selectionDirection } = field;
    return {
      field,
      selection: selectionStart === null || selectionEnd === null
        ? null
        : { start: selectionStart, end: selectionEnd, direction: selectionDirection ?? "none" },
    };
  }
  const selection = window.getSelection();
  const range = selection?.rangeCount ? selection.getRangeAt(0) : null;
  return { field, selection: range && field.contains(range.commonAncestorContainer) ? range.cloneRange() : null };
}

export function availableTextFieldCommands(field: TextField): Record<TextFieldCommand, boolean> {
  const hidden = field instanceof HTMLInputElement && field.type === "password";
  const writable = isTextControl(field) ? !field.readOnly : true;
  const selected = selectedText(field).length > 0;
  const hasText = (isTextControl(field) ? field.value : field.textContent ?? "").length > 0;
  return {
    cut: writable && !hidden && selected,
    copy: !hidden && selected,
    paste: writable,
    selectAll: hasText,
  };
}

/**
 * Runs one menu command on the field. Cut and Paste go through the engine's
 * editing commands where it has them, so the change reaches the page as
 * typing does and Undo treats it as it treats typing.
 */
export async function runTextFieldCommand(target: TextFieldTarget, command: TextFieldCommand): Promise<void> {
  const { field } = target;
  if (!field.isConnected) return;
  regainField(target);
  if (command === "selectAll") {
    selectAll(field);
  } else if (command === "copy") {
    const text = selectedText(field);
    if (text) await copyText(text);
  } else if (command === "cut") {
    const text = selectedText(field);
    if (!text) return;
    await copyText(text);
    if (!field.isConnected) return;
    regainField(target);
    replaceSelection(field, "");
  } else {
    const text = await readClipboardText();
    if (!text || !field.isConnected) return;
    regainField(target);
    replaceSelection(field, text);
  }
}

function editableHost(element: Element): HTMLElement | null {
  const host = element.closest<HTMLElement>("[contenteditable]");
  if (!host) return null;
  const value = host.getAttribute("contenteditable")?.toLowerCase();
  return value === "" || value === "true" || value === "plaintext-only" ? host : null;
}

function isTextControl(field: TextField): field is TextControl {
  return field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement;
}

function selectedText(field: TextField): string {
  if (isTextControl(field)) {
    const { selectionStart, selectionEnd } = field;
    return selectionStart === null || selectionEnd === null ? "" : field.value.slice(selectionStart, selectionEnd);
  }
  const selection = window.getSelection();
  if (!selection?.rangeCount || selection.isCollapsed) return "";
  return field.contains(selection.getRangeAt(0).commonAncestorContainer) ? selection.toString() : "";
}

// The menu never takes the focus, but something else may have while the
// clipboard was read; the field then gets it back with its selection.
function regainField({ field, selection }: TextFieldTarget): void {
  if (document.activeElement === field) return;
  field.focus({ preventScroll: true });
  if (!selection) return;
  if (selection instanceof Range) {
    const current = window.getSelection();
    current?.removeAllRanges();
    current?.addRange(selection);
  } else if (isTextControl(field)) {
    field.setSelectionRange(selection.start, selection.end, selection.direction);
  }
}

function selectAll(field: TextField): void {
  if (isTextControl(field)) {
    field.select();
    return;
  }
  const range = document.createRange();
  range.selectNodeContents(field);
  const selection = window.getSelection();
  selection?.removeAllRanges();
  selection?.addRange(range);
}

function replaceSelection(field: TextField, text: string): void {
  const before = isTextControl(field) ? field.value : field.innerHTML;
  if (editingCommand(text ? "insertText" : "delete", text)
    && before !== (isTextControl(field) ? field.value : field.innerHTML)) return;
  const inputType = text ? "insertFromPaste" : "deleteByCut";
  if (isTextControl(field)) {
    const start = field.selectionStart ?? field.value.length;
    const end = field.selectionEnd ?? start;
    const room = field.maxLength >= 0 ? field.maxLength - field.value.length + (end - start) : text.length;
    const inserted = text.slice(0, Math.max(0, room));
    field.setRangeText(inserted, start, end, "end");
    field.dispatchEvent(new InputEvent("input", { bubbles: true, inputType, data: inserted || null }));
    return;
  }
  const selection = window.getSelection();
  if (!selection?.rangeCount) return;
  const range = selection.getRangeAt(0);
  range.deleteContents();
  if (text) {
    const node = document.createTextNode(text);
    range.insertNode(node);
    range.setStartAfter(node);
    range.collapse(true);
    selection.removeAllRanges();
    selection.addRange(range);
  }
  field.dispatchEvent(new InputEvent("input", { bubbles: true, inputType, data: text || null }));
}

function editingCommand(command: "insertText" | "delete", value: string): boolean {
  if (typeof document.execCommand !== "function") return false;
  try {
    return document.execCommand(command, false, value);
  } catch {
    return false;
  }
}

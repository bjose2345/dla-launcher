type ClipboardWriter = (text: string) => Promise<void>;
type ClipboardReader = () => Promise<string>;

let writer: ClipboardWriter = (text) => navigator.clipboard
  ? navigator.clipboard.writeText(text)
  : Promise.reject(new Error("The clipboard is unavailable."));

let reader: ClipboardReader = () => navigator.clipboard
  ? navigator.clipboard.readText()
  : Promise.reject(new Error("The clipboard is unavailable."));

/**
 * Lets the app copy through its own clipboard (Tauri's clipboard plugin). The
 * page's clipboard API is the fallback, and Chromium refuses it while the page
 * has no focus, as on the first click after coming back from another app.
 */
export function installClipboardWriter(write: ClipboardWriter): void {
  writer = write;
}

/**
 * Lets the app paste through its own clipboard too (ADR 0105). The page may
 * not read the clipboard by itself: CEF waits for a permission prompt the
 * launcher never answers and WebKitGTK refuses.
 */
export function installClipboardReader(read: ClipboardReader): void {
  reader = read;
}

export function copyText(text: string): Promise<void> {
  return writer(text);
}

export function readClipboardText(): Promise<string> {
  return reader();
}

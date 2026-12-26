/**
 * What fills the screen: the element the webview shows full screen, or the
 * frame a page marks while the app's window itself is full screen
 * (playerFullscreen.ts).
 */
export function fullscreenElement(): HTMLElement | null {
  if (document.fullscreenElement instanceof HTMLElement) return document.fullscreenElement;
  return document.querySelector<HTMLElement>("[data-fullscreen]");
}

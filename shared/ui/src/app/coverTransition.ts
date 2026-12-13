/**
 * A cover that grows from a card into the cover of the page the card opens,
 * with the browser's view transitions. The card names its picture with
 * `markCoverSource`, the code that navigates runs the navigation through
 * `withCoverTransition`, and the page that opens carries `data-cover-target`
 * on its cover, which the styles give the same name. Where the browser has no
 * view transitions, or the user asked for less motion, the navigation just
 * runs.
 */
const NAME = "work-cover";
const TARGET = "[data-cover-target]";
/** How long the old page is held for the new page's cover to be there. */
const ARRIVAL_WAIT_MS = 350;

type TransitionDocument = Document & {
  startViewTransition?: (update: () => void | Promise<void>) => { finished: Promise<void> };
};

let marked: HTMLElement | null = null;
/** Counts the transitions started; the flag belongs to the latest. */
let started = 0;

function unname(picture: HTMLElement | null): void {
  picture?.style.removeProperty("view-transition-name");
}

/**
 * Names the picture the navigation about to start grows from. A navigation
 * that does not pick the name up at once leaves no trace of it.
 */
export function markCoverSource(picture: HTMLElement | null): void {
  unname(marked);
  marked = picture;
  if (!picture) return;
  picture.style.setProperty("view-transition-name", NAME);
  window.setTimeout(() => {
    if (marked !== picture) return;
    marked = null;
    unname(picture);
  }, 0);
}

/** The covers a page shows, with the picture each one has. */
function covers(): Map<Element, string | null> {
  const found = new Map<Element, string | null>();
  document.querySelectorAll(TARGET).forEach((cover) => found.set(cover, cover.getAttribute("src")));
  return found;
}

/**
 * Waits for the new page's cover. A page that already had a cover (a work's
 * page, under the search) may keep the element and only change its picture.
 */
function coverArrived(before: Map<Element, string | null>): Promise<void> {
  return new Promise((resolve) => {
    const started = performance.now();
    const look = () => {
      const target = document.querySelector(TARGET);
      const ready = target !== null
        && before.get(target) !== target.getAttribute("src")
        && (!(target instanceof HTMLImageElement) || target.complete);
      if (ready || performance.now() - started >= ARRIVAL_WAIT_MS) resolve();
      // Frames are not drawn while the old page is held; timers still run.
      else window.setTimeout(look, 16);
    };
    look();
  });
}

/** Runs a navigation; the picture named just before grows into the new page's cover. */
export function withCoverTransition(navigate: () => void | Promise<void>): void {
  const source = marked;
  marked = null;
  const start = (document as TransitionDocument).startViewTransition?.bind(document);
  const lessMotion = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
  if (!source?.isConnected || !start || lessMotion) {
    unname(source);
    void navigate();
    return;
  }
  const root = document.documentElement;
  root.dataset.coverTransition = "";
  const mine = ++started;
  // Two pictures may not share the name: a cover the old page has itself
  // gives it up while the old page is captured.
  const before = covers();
  const others = [...before.keys()].filter((cover): cover is HTMLElement => (
    cover instanceof HTMLElement && cover !== source
  ));
  others.forEach((cover) => cover.style.setProperty("view-transition-name", "none"));
  const transition = start(async () => {
    // The new page's cover has the name from here on.
    unname(source);
    others.forEach(unname);
    await navigate();
    await coverArrived(before);
  });
  void transition.finished.catch(() => undefined).then(() => {
    // A transition started since then still holds the flag.
    if (mine === started) delete root.dataset.coverTransition;
  });
}

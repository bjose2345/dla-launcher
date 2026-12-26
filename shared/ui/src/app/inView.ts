/** How far out of view an element already counts as in view, so it moves before it can be seen. */
const NEAR = "120px";

/** Says whether the element is in or near the view, at first and on every change. */
export function watchInView(element: Element, onChange: (inView: boolean) => void): () => void {
  // The margin counts only from the element that scrolls, not from the window.
  const observer = new IntersectionObserver((entries) => {
    const last = entries.at(-1);
    if (last) onChange(last.isIntersecting);
  }, { root: scrollerOf(element), rootMargin: NEAR });
  observer.observe(element);
  return () => observer.disconnect();
}

/** Calls `draw` every frame while the element is in view and the window is shown. */
export function animateInView(element: Element, draw: (time: number) => void): () => void {
  let inView = true;
  let frameId = 0;
  const frame = (time: number) => {
    draw(time);
    frameId = window.requestAnimationFrame(frame);
  };
  const update = () => {
    const runs = inView && !document.hidden;
    if (runs === (frameId !== 0)) return;
    if (runs) {
      frameId = window.requestAnimationFrame(frame);
    } else {
      window.cancelAnimationFrame(frameId);
      frameId = 0;
    }
  };
  const unwatch = watchInView(element, (next) => {
    inView = next;
    update();
  });
  document.addEventListener("visibilitychange", update);
  update();
  return () => {
    unwatch();
    document.removeEventListener("visibilitychange", update);
    window.cancelAnimationFrame(frameId);
  };
}

function scrollerOf(element: Element): Element | null {
  for (let parent = element.parentElement; parent; parent = parent.parentElement) {
    if (/auto|scroll/.test(getComputedStyle(parent).overflowY)) return parent;
  }
  return null;
}

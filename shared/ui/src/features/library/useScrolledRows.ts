import { useLayoutEffect, useRef, useState } from "react";

/**
 * What the Library page's recycled rows need to know: the page that scrolls
 * them, how far down it they start, and how many columns their width holds.
 */
export function useScrolledRows<Rows extends HTMLElement>(
  /** The element exists only with entries, so it is measured again when it appears. */
  shown: boolean,
  columnsFor: (width: number) => number = oneColumn,
) {
  const rowsRef = useRef<Rows>(null);
  const [scrollElement, setScrollElement] = useState<HTMLElement | null>(null);
  const [columnCount, setColumnCount] = useState(1);
  const [scrollMargin, setScrollMargin] = useState(0);

  useLayoutEffect(() => {
    const rows = rowsRef.current;
    if (!rows) return;
    const scroller = rows.closest<HTMLElement>(".library-page");
    setScrollElement(scroller);
    const measure = () => {
      const box = rows.getBoundingClientRect();
      setColumnCount(columnsFor(box.width));
      if (scroller) setScrollMargin(box.top - scroller.getBoundingClientRect().top + scroller.scrollTop);
    };
    measure();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    observer?.observe(rows);
    if (scroller) observer?.observe(scroller);
    // The featured card above grows and shrinks with the work it shows.
    const content = rows.closest(".library-home-content");
    if (content) observer?.observe(content);
    window.addEventListener("resize", measure);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", measure);
    };
  }, [shown, columnsFor]);

  return { rowsRef, scrollElement, columnCount, scrollMargin };
}

function oneColumn(): number {
  return 1;
}

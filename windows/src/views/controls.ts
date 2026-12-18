// Shared calm UI controls: PillSlider (volume, brightness) with drag, wheel & keyboard support.

import { h, svg } from "./dom";

export interface PillSliderHandle {
  el: HTMLElement;
  setValue(pct: number): void;
}

export function pillSlider(
  iconPath: string,
  initialPct: number,
  label: string,
  onChange: (pct: number) => void,
): PillSliderHandle {
  let value = Math.max(0, Math.min(100, Math.round(initialPct)));
  const fill = h("i", { class: "fill" });
  const out = h("output", { text: `${value}%` });
  const el = h(
    "div",
    {
      class: "pill-slider",
      role: "slider",
      tabindex: "0",
      "aria-label": label,
      "aria-valuemin": "0",
      "aria-valuemax": "100",
      "aria-valuenow": String(value),
    },
    fill,
    svg(iconPath, 16, { stroke: 1.8 }),
    out,
  );

  function apply(next: number, notify: boolean) {
    const clamped = Math.max(0, Math.min(100, Math.round(next)));
    value = clamped;
    el.style.setProperty("--value", `${clamped}%`);
    el.setAttribute("aria-valuenow", String(clamped));
    out.textContent = `${clamped}%`;
    if (notify) onChange(clamped);
  }
  apply(value, false);

  let dragging = false;
  function updateFromPointer(clientX: number) {
    const rect = el.getBoundingClientRect();
    const frac = Math.max(0, Math.min(1, (clientX - rect.left) / Math.max(1, rect.width)));
    apply(frac * 100, true);
  }

  el.addEventListener("pointerdown", (e) => {
    dragging = true;
    el.setPointerCapture(e.pointerId);
    updateFromPointer(e.clientX);
  });
  el.addEventListener("pointermove", (e) => {
    if (dragging) updateFromPointer(e.clientX);
  });
  el.addEventListener("pointerup", (e) => {
    if (dragging) {
      dragging = false;
      el.releasePointerCapture(e.pointerId);
    }
  });
  el.addEventListener(
    "wheel",
    (e) => {
      e.preventDefault();
      e.stopPropagation();
      apply(value + (e.deltaY < 0 ? 2 : -2), true);
    },
    { passive: false },
  );
  el.addEventListener("keydown", (e) => {
    const k = (e as KeyboardEvent).key;
    if (k === "ArrowRight" || k === "ArrowUp") {
      e.preventDefault();
      apply(value + 2, true);
    } else if (k === "ArrowLeft" || k === "ArrowDown") {
      e.preventDefault();
      apply(value - 2, true);
    }
  });

  return {
    el,
    setValue(pct: number) {
      if (!dragging) apply(pct, false);
    },
  };
}

// Clipboard tab view — 300px tall, x >= 92 content column (.tool-panel),
// sticky day headers, 36px rows, Up/Down/Enter/Ctrl+Delete/Esc keyboard nav,
// and privacy-respecting empty/disabled state centred in the content column.

import { Bridge } from "../core/bridge";
import { groupClipboardByDay, type ClipboardEntry } from "../core/clipboard";
import { Sound } from "../core/sound";
import { State } from "../core/state";
import { language, t, tl } from "../i18n/i18n";
import { clear, h, svg } from "./dom";
import { ICONS } from "./icons";
import type { ViewActions, ViewHost } from "./views";

function formatClipTime(ms: number): string {
  if (!(ms > 0)) return "";
  return new Date(ms).toLocaleTimeString(language() || undefined, {
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function buildClipboardView(actions: ViewActions): ViewHost {
  const search = h("input", {
    type: "text",
    class: "clip-search",
    placeholder: tl("Search clipboard history…"),
    spellcheck: "false",
  }) as HTMLInputElement;
  const searchBox = h("div", { class: "clip-top" }, svg(ICONS.magnifier, 14), search);

  const list = h("div", { class: "clip-list" });

  const clearAllBtn = h("button", {
    class: "clip-clear-btn",
    text: tl("Clear all"),
    onclick: () => {
      Sound.play("blip");
      void Bridge.clipboardClear(false).then(() => void refresh());
    },
  });
  const footer = h(
    "div",
    { class: "clip-footer" },
    h("span", { class: "clip-hints", text: tl("↑↓ Choose · ↵ Copy · Ctrl+Del Remove · Esc") }),
    clearAllBtn,
  );

  const el = h(
    "div",
    { class: "view clip-view" },
    h(
      "div",
      { class: "card clip-card" },
      h("div", { class: "tool-panel" }, searchBox, list, footer),
    ),
  );

  let flat: ClipboardEntry[] = [];
  let selectedIdx = 0;
  let loadedOnce = false;

  async function refresh() {
    const entries = await Bridge.clipboardList(search.value.trim() || undefined);
    if (entries) State.clipboardEntries = entries;
    renderList();
  }

  function filtered(): ClipboardEntry[] {
    const q = search.value.trim().toLowerCase();
    const all = State.clipboardEntries;
    if (!q) return all;
    return all.filter(
      (e) => e.text.toLowerCase().includes(q) || e.preview.toLowerCase().includes(q) || e.dayKey.includes(q),
    );
  }

  function renderList() {
    clear(list);
    flat = filtered();
    if (selectedIdx >= flat.length) selectedIdx = Math.max(0, flat.length - 1);

    if (!State.settings.clipboard.enabled && flat.length === 0) {
      list.append(
        h(
          "div",
          { class: "tool-empty" },
          h("div", { class: "tool-empty-icon" }, svg(ICONS.clipboard, 24, { stroke: 1.8 })),
          h("div", { class: "tool-empty-title", text: t("Clipboard history is off") }),
          h("div", { class: "tool-empty-sub", text: t("Turn it on in Settings → Clipboard to keep copied text in memory.") }),
        ),
      );
      clearAllBtn.style.display = "none";
      return;
    }

    if (flat.length === 0) {
      list.append(
        h(
          "div",
          { class: "tool-empty" },
          h("div", { class: "tool-empty-icon" }, svg(ICONS.clipboard, 24, { stroke: 1.8 })),
          h("div", { class: "tool-empty-title", text: search.value.trim() ? t("No matching clips") : t("Nothing copied yet") }),
          h("div", {
            class: "tool-empty-sub",
            text: search.value.trim()
              ? t("Try a different keyword or press Esc to clear.")
              : t("Copy text or links and they will appear here grouped by day."),
          }),
        ),
      );
      clearAllBtn.style.display = "none";
      return;
    }

    clearAllBtn.style.display = "";
    const groups = groupClipboardByDay(
      flat,
      new Date(),
      { today: t("Today"), yesterday: t("Yesterday") },
      language(),
    );

    let idxCounter = 0;
    for (const g of groups) {
      list.append(h("div", { class: "clip-day", text: g.label }));
      for (const entry of g.entries) {
        const idx = idxCounter++;
        const keepBtn = h(
          "button",
          {
            class: entry.kept ? "round-btn sm clip-act kept" : "round-btn sm clip-act",
            title: entry.kept ? t("Unpin") : t("Keep"),
            onclick: (e: Event) => {
              e.stopPropagation();
              void Bridge.clipboardToggleKeep(entry.id).then(() => void refresh());
            },
          },
          svg(ICONS.star, 14),
        );
        const delBtn = h(
          "button",
          {
            class: "round-btn sm clip-act",
            title: t("Delete"),
            onclick: (e: Event) => {
              e.stopPropagation();
              void Bridge.clipboardDelete(entry.id).then(() => void refresh());
            },
          },
          svg(ICONS.trash, 14, { stroke: 1.8 }),
        );
        const lead = entry.imageDataUrl
          ? h("img", { class: "clip-thumb", src: entry.imageDataUrl, alt: "" })
          : h("div", { class: "clip-kind-ico" }, svg(entry.kind === "link" ? ICONS.link : ICONS.textDoc, 15, { stroke: 1.8 }));

        const timeStr = formatClipTime(entry.createdAt);
        const metaText = timeStr ? `${t("Clipboard")} · ${timeStr}` : t("Clipboard");

        const row = h(
          "div",
          {
            class: idx === selectedIdx ? "clip-row on" : "clip-row",
            onclick: () => void activate(entry),
          },
          lead,
          h(
            "div",
            { class: "clip-row-main" },
            h("div", { class: "clip-text", text: entry.preview }),
            h("div", { class: "clip-meta", text: metaText }),
          ),
          h("div", { class: "clip-row-acts" }, keepBtn, delBtn),
        );
        list.append(row);
      }
    }
    const activeRow = list.querySelector(".clip-row.on") as HTMLElement | null;
    activeRow?.scrollIntoView({ block: "nearest" });
  }

  async function activate(entry: ClipboardEntry) {
    Sound.play("blip");
    const paste = State.settings.clipboard.pasteOnEnter;
    await Bridge.clipboardCopy(entry.id, paste);
    actions.collapse();
  }

  search.addEventListener("input", () => {
    selectedIdx = 0;
    renderList();
  });

  search.addEventListener("keydown", (e) => {
    const ke = e as KeyboardEvent;
    const key = ke.key;
    if (key === "ArrowDown") {
      e.preventDefault();
      if (flat.length > 0) {
        selectedIdx = Math.min(flat.length - 1, selectedIdx + 1);
        renderList();
      }
      e.stopPropagation();
    } else if (key === "ArrowUp") {
      e.preventDefault();
      if (flat.length > 0) {
        selectedIdx = Math.max(0, selectedIdx - 1);
        renderList();
      }
      e.stopPropagation();
    } else if (key === "Enter") {
      e.preventDefault();
      const target = flat[selectedIdx];
      if (target) void activate(target);
      e.stopPropagation();
    } else if (ke.ctrlKey && key.toLowerCase() === "delete") {
      const target = flat[selectedIdx];
      if (target) {
        e.preventDefault();
        void Bridge.clipboardDelete(target.id).then(() => void refresh());
        e.stopPropagation();
      }
    } else if (key === "Escape") {
      if (search.value) {
        e.preventDefault();
        e.stopPropagation();
        search.value = "";
        selectedIdx = 0;
        renderList();
      }
    } else {
      e.stopPropagation();
    }
  });

  return {
    el,
    sync() {
      if (!loadedOnce && State.view === "clipboard") {
        loadedOnce = true;
        void refresh();
      } else {
        renderList();
      }
    },
    focus() {
      selectedIdx = 0;
      void refresh();
      window.setTimeout(() => search.focus(), 0);
    },
  };
}

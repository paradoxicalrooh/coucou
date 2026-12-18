// Capture tab view — Full Screen, Area Selection, Screen Recording (FFmpeg),
// Capture Card actions (Copy, Open, Ask Mochi), and 30-day capture history inside `.tool-panel`.

import { Bridge } from "../core/bridge";
import { formatBytes, formatRecClock, type CaptureItem } from "../core/capture";
import { Sound } from "../core/sound";
import { State } from "../core/state";
import { t, tl } from "../i18n/i18n";
import { clear, h, svg } from "./dom";
import { ICONS } from "./icons";
import type { ViewActions, ViewHost } from "./views";

export function buildCaptureView(actions: ViewActions): ViewHost {
  const fullBtn = h("button", {
    class: "cap-act",
    onclick: () => {
      Sound.play("blip");
      errNote.textContent = "";
      actions.collapse();
      void Bridge.captureFullscreen().catch((e) => {
        errNote.textContent = e instanceof Error ? e.message : String(e);
        actions.setView("capture");
      });
    },
  }, svg(ICONS.camera, 15, { stroke: 1.8 }), h("span", { text: tl("Full Screen") }));

  const areaBtn = h("button", {
    class: "cap-act",
    onclick: () => {
      Sound.play("blip");
      errNote.textContent = "";
      actions.collapse();
      void Bridge.captureArea().catch((e) => {
        errNote.textContent = e instanceof Error ? e.message : String(e);
        actions.setView("capture");
      });
    },
  }, svg(ICONS.chevronUpDown, 15, { stroke: 1.8 }), h("span", { text: tl("Area") }));

  const recLabel = h("span", { text: tl("Record Screen") });
  const recBtn = h("button", {
    class: "cap-act rec",
    onclick: () => {
      Sound.play("blip");
      errNote.textContent = "";
      if (State.recorderStatus.recording) {
        void Bridge.captureRecordStop().then((item) => {
          if (item) State.lastCapture = item;
          void refreshHistory();
        }).catch((e) => {
          errNote.textContent = e instanceof Error ? e.message : String(e);
          render();
        });
      } else {
        void Bridge.captureRecordStart().then((st) => {
          State.recorderStatus = st;
          render();
        }).catch((e) => {
          errNote.textContent = e instanceof Error ? e.message : String(e);
          render();
        });
      }
    },
  }, svg(ICONS.play, 13), recLabel);

  const errNote = h("div", { class: "cap-err" });
  const latestBox = h("div", { class: "cap-latest" });
  const listBox = h("div", { class: "cap-list" });

  const el = h(
    "div",
    { class: "view cap-view" },
    h(
      "div",
      { class: "card cap-card" },
      h(
        "div",
        { class: "tool-panel" },
        h("div", { class: "cap-actions" }, fullBtn, areaBtn, recBtn),
        errNote,
        latestBox,
        listBox,
      ),
    ),
  );

  let hydrated = false;
  async function refreshHistory() {
    const [items, rec] = await Promise.all([
      Bridge.captureHistoryList(),
      Bridge.captureRecorderStatus(),
    ]);
    if (items) {
      State.captureItems = items;
      if (!State.lastCapture && items.length > 0) State.lastCapture = items[0];
    }
    if (rec) State.recorderStatus = rec;
    render();
  }

  function renderCaptureCard(item: CaptureItem): HTMLElement {
    const meta = item.width > 0
      ? `${item.width}×${item.height} · ${formatBytes(item.sizeBytes)}`
      : formatBytes(item.sizeBytes);
    const copyBtn = item.kind === "screenshot"
      ? h("button", {
        class: "cap-chip-btn",
        title: tl("Copy"),
        onclick: () => {
          void Bridge.captureCopyImage(item.path).then(() => {
            Sound.play("blip");
          }).catch((e) => {
            errNote.textContent = e instanceof Error ? e.message : String(e);
          });
        },
      }, svg(ICONS.copy, 13), h("span", { text: t("Copy") }))
      : null;

    const askBtn = h("button", {
      class: "cap-chip-btn primary",
      onclick: () => {
        Sound.play("blip");
        State.promptContext = { kind: "file", name: item.fileName, path: item.path };
        actions.setView("prompt");
      },
    }, svg(ICONS.bubbleRound, 13), h("span", { text: t("Ask Mochi") }));

    const openBtn = h("button", {
      class: "round-btn sm",
      title: tl("Open"),
      onclick: () => void Bridge.captureOpenFile(item.path),
    }, svg(ICONS.arrowUpRight, 14));

    const delBtn = h("button", {
      class: "round-btn sm",
      title: tl("Delete"),
      onclick: () => {
        void Bridge.captureDelete(item.id).then((items) => {
          if (items) State.captureItems = items;
          if (State.lastCapture?.id === item.id) State.lastCapture = State.captureItems[0] ?? null;
          render();
        });
      },
    }, svg(ICONS.trash, 14, { stroke: 1.8 }));

    return h("div", { class: "cap-hero" },
      h("div", { class: "cap-hero-info" },
        h("div", { class: "cap-hero-name", text: item.fileName }),
        h("div", { class: "cap-hero-meta", text: meta }),
      ),
      h("div", { class: "cap-hero-btns" }, copyBtn, askBtn, openBtn, delBtn),
    );
  }

  function render() {
    const rec = State.recorderStatus;
    recBtn.classList.toggle("active", rec.recording);
    recLabel.textContent = rec.recording
      ? `${t("Stop")} ${formatRecClock(rec.elapsedSeconds)}`
      : t("Record Screen");

    clear(latestBox);
    const activeItem = State.lastCapture ?? State.captureItems[0] ?? null;
    if (activeItem) latestBox.append(renderCaptureCard(activeItem));

    clear(listBox);
    const rest = activeItem
      ? State.captureItems.filter((x) => x.id !== activeItem.id)
      : State.captureItems;
    if (State.captureItems.length === 0) {
      listBox.append(
        h(
          "div",
          { class: "tool-empty" },
          h("div", { class: "tool-empty-icon" }, svg(ICONS.camera, 24, { stroke: 1.8 })),
          h("div", { class: "tool-empty-title", text: t("No captures yet") }),
          h("div", { class: "tool-empty-sub", text: t("Captures stay for 30 days") }),
        ),
      );
    } else {
      for (const item of rest.slice(0, 16)) {
        listBox.append(
          h("div", {
            class: "cap-row",
            onclick: () => {
              State.lastCapture = item;
              render();
            },
          },
            h("span", { class: "cap-badge", text: item.kind === "recording" ? "MP4" : "PNG" }),
            h("span", { class: "cap-row-name", text: item.fileName }),
            h("span", { class: "cap-row-meta", text: formatBytes(item.sizeBytes) }),
          ),
        );
      }
    }
  }

  return {
    el,
    sync() {
      if (!hydrated && State.view === "capture") {
        hydrated = true;
        void refreshHistory();
      } else {
        render();
      }
    },
    focus() {
      void refreshHistory();
    },
  };
}

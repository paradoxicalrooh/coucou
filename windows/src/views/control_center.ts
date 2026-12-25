// Dedicated iOS / One UI 9-inspired Control Center tab inside `.tool-panel` (x >= 92).
// - 2x2 Connectivity hero card: Wi-Fi, Bluetooth (+ device battery drawer), Flight Mode, Hotspot
// - Smooth throttled Volume & Brightness PillSliders
// - 4-mode Display Projection selector (DisplaySwitch.exe)
// - Utility chips: Night Light, Focus, Lock PC (2-tap confirm), Windows Settings
// - Compact live telemetry strip (CPU · RAM · Battery)

import { Bridge } from "../core/bridge";
import { Sound } from "../core/sound";
import { State, type ControlCenterSnapshot } from "../core/state";
import { t, tl } from "../i18n/i18n";
import { pillSlider } from "./controls";
import { clear, h, svg } from "./dom";
import { ICONS } from "./icons";
import type { ViewActions, ViewHost } from "./views";

const DEFAULT_SNAP: ControlCenterSnapshot = {
  wifiAvailable: false,
  wifiOn: false,
  wifiSsid: null,
  bluetoothAvailable: false,
  bluetoothOn: false,
  flightMode: false,
  hotspotAvailable: false,
  hotspotOn: false,
  hotspotClients: 0,
  hotspotError: null,
  displayMode: "internal",
  monitorCount: 1,
  volume: 50,
  brightness: 70,
};

export function buildControlCenterView(actions: ViewActions): ViewHost {
  let snap: ControlCenterSnapshot = { ...DEFAULT_SNAP };
  let btDrawerOpen = false;
  let busyKey: string | null = null;
  let errorText = "";
  let lockArmed = false;
  let lockTimer: number | null = null;
  let hydrated = false;

  // ── Left column: 2×2 Connectivity Grid ──
  const wifiSub = h("span", { class: "cc-tile-sub" });
  const wifiTile = h(
    "button",
    {
      class: "cc-tile cc-wifi",
      title: tl("Click to toggle · Right-click for Wi-Fi settings"),
      onclick: () => void runAction("wifi", () => Bridge.ccSetWifi(!snap.wifiOn)),
      oncontextmenu: (e) => { e.preventDefault(); void Bridge.ccOpenSettings("ms-settings:network-wifi"); },
    },
    h("span", { class: "cc-badge" }, svg(ICONS.wifi, 16, { stroke: 1.9 })),
    h("span", { class: "cc-tile-meta" }, h("span", { class: "cc-tile-label", text: tl("Wi-Fi") }), wifiSub),
  );

  const btSub = h("span", { class: "cc-tile-sub" });
  const btMoreBtn = h(
    "span",
    {
      class: "cc-bt-more",
      title: tl("Show Bluetooth devices"),
      onclick: (e) => {
        e.stopPropagation();
        btDrawerOpen = !btDrawerOpen;
        if (btDrawerOpen) {
          void Bridge.bluetoothDevices().then((list) => {
            if (list) State.bluetoothDevices = list;
            renderRightColumn();
          });
        }
        renderRightColumn();
      },
    },
    svg(ICONS.chevronRight, 12, { stroke: 2 }),
  );
  const btTile = h(
    "button",
    {
      class: "cc-tile cc-bt",
      title: tl("Click to toggle · Right-click for Bluetooth settings"),
      onclick: () => void runAction("bt", () => Bridge.ccSetBluetooth(!snap.bluetoothOn)),
      oncontextmenu: (e) => { e.preventDefault(); void Bridge.ccOpenSettings("ms-settings:bluetooth"); },
    },
    h("span", { class: "cc-badge" }, svg(ICONS.bluetooth, 16, { stroke: 1.9 })),
    h("span", { class: "cc-tile-meta" }, h("span", { class: "cc-tile-label", text: tl("Bluetooth") }), btSub),
    btMoreBtn,
  );

  const flightSub = h("span", { class: "cc-tile-sub" });
  const flightTile = h(
    "button",
    {
      class: "cc-tile cc-flight",
      title: tl("Toggles Wi-Fi & Bluetooth · Right-click for Airplane settings"),
      onclick: () => void runAction("flight", () => Bridge.ccSetFlightMode(!snap.flightMode)),
      oncontextmenu: (e) => { e.preventDefault(); void Bridge.ccOpenSettings("ms-settings:network-airplanemode"); },
    },
    h("span", { class: "cc-badge" }, svg(ICONS.plane, 16, { stroke: 1.8 })),
    h("span", { class: "cc-tile-meta" }, h("span", { class: "cc-tile-label", text: tl("Flight Mode") }), flightSub),
  );

  const hotspotSub = h("span", { class: "cc-tile-sub" });
  const hotspotTile = h(
    "button",
    {
      class: "cc-tile cc-hotspot",
      title: tl("Click to toggle · Right-click for Hotspot settings"),
      onclick: () => void runAction("hotspot", () => Bridge.ccSetHotspot(!snap.hotspotOn)),
      oncontextmenu: (e) => { e.preventDefault(); void Bridge.ccOpenSettings("ms-settings:network-mobilehotspot"); },
    },
    h("span", { class: "cc-badge" }, svg(ICONS.hotspot, 16, { stroke: 1.8 })),
    h("span", { class: "cc-tile-meta" }, h("span", { class: "cc-tile-label", text: tl("Hotspot") }), hotspotSub),
  );

  const connGrid = h("div", { class: "cc-conn-grid" }, wifiTile, btTile, flightTile, hotspotTile);

  // ── Right column: Sliders + Project OR Bluetooth devices drawer ──
  let volTimer: number | null = null;
  let pendingVol = 50;
  const volSlider = pillSlider(ICONS.volume2, 50, t("Volume"), (v) => {
    pendingVol = v;
    if (volTimer !== null) return;
    volTimer = window.setTimeout(() => {
      volTimer = null;
      void Bridge.setSystemVolume(pendingVol);
    }, 120);
  });

  let brightTimer: number | null = null;
  let pendingBright = 70;
  const brightSlider = pillSlider(ICONS.sun, 70, t("Brightness"), (v) => {
    State.brightnessPercent = v;
    pendingBright = v;
    if (brightTimer !== null) return;
    brightTimer = window.setTimeout(() => {
      brightTimer = null;
      void Bridge.setBrightness(pendingBright);
    }, 120);
  });

  const sliderCard = h("div", { class: "cc-card cc-sliders" }, volSlider.el, brightSlider.el);

  const projModes: { id: "internal" | "clone" | "extend" | "external"; label: string }[] = [
    { id: "internal", label: t("PC") },
    { id: "clone", label: t("Dup") },
    { id: "extend", label: t("Extend") },
    { id: "external", label: t("2nd") },
  ];
  const projBtns = projModes.map((m) =>
    h("button", {
      class: "cc-proj-btn",
      text: m.label,
      title: m.label,
      onclick: () => void runAction(`proj:${m.id}`, () => Bridge.ccSetProjection(m.id)),
    }),
  );
  const projCard = h(
    "div",
    { class: "cc-card cc-proj-card" },
    h("div", { class: "cc-proj-head" }, svg(ICONS.monitor, 13, { stroke: 1.8 }), h("span", { text: tl("Project") })),
    h("div", { class: "cc-proj-seg" }, ...projBtns),
  );

  const btDrawerList = h("div", { class: "cc-bt-list" });
  const btDrawer = h(
    "div",
    { class: "cc-card cc-bt-drawer" },
    h(
      "div",
      { class: "cc-bt-head" },
      h("button", {
        class: "cc-bt-back",
        title: tl("Back"),
        onclick: () => { btDrawerOpen = false; renderRightColumn(); },
      }, svg(ICONS.chevronLeft, 14, { stroke: 2 })),
      h("span", { text: tl("Bluetooth devices") }),
      h("button", {
        class: "cc-bt-settings",
        title: tl("Open Settings"),
        onclick: () => void Bridge.ccOpenSettings("ms-settings:bluetooth"),
      }, svg(ICONS.gearLine, 13, { stroke: 1.7 })),
    ),
    btDrawerList,
  );

  const rightCol = h("div", { class: "cc-right" }, sliderCard, projCard);

  // ── Quick utility row ──
  const lockBtnLabel = h("span", { text: tl("Lock") });
  const lockBtn = h(
    "button",
    {
      class: "cc-chip",
      title: tl("Click twice to lock your PC"),
      onclick: () => {
        if (!lockArmed) {
          lockArmed = true;
          lockBtn.classList.add("armed");
          lockBtnLabel.textContent = t("Lock?");
          if (lockTimer !== null) window.clearTimeout(lockTimer);
          lockTimer = window.setTimeout(() => {
            lockArmed = false;
            lockTimer = null;
            lockBtn.classList.remove("armed");
            lockBtnLabel.textContent = t("Lock");
          }, 3000);
          return;
        }
        lockArmed = false;
        if (lockTimer !== null) { window.clearTimeout(lockTimer); lockTimer = null; }
        lockBtn.classList.remove("armed");
        lockBtnLabel.textContent = t("Lock");
        void Bridge.ccLockPc();
      },
    },
    svg(ICONS.lock, 13, { stroke: 1.8 }),
    lockBtnLabel,
  );

  const utilsRow = h(
    "div",
    { class: "cc-utils" },
    h("button", {
      class: "cc-chip",
      onclick: () => void Bridge.ccOpenSettings("ms-settings:nightlight"),
    }, svg(ICONS.moon, 13, { stroke: 1.8 }), h("span", { text: tl("Night Light") })),
    h("button", {
      class: "cc-chip",
      onclick: () => { actions.blip(); actions.setView("bell"); },
    }, svg(ICONS.bell, 13, { stroke: 1.8 }), h("span", { text: tl("Focus") })),
    lockBtn,
    h("button", {
      class: "cc-chip",
      onclick: () => void Bridge.ccOpenSettings("ms-settings:"),
    }, svg(ICONS.gearLine, 13, { stroke: 1.7 }), h("span", { text: tl("Win Settings") })),
  );

  const footerEl = h("div", { class: "cc-footer" });
  const errorEl = h("div", { class: "cc-error" });

  const el = h(
    "div",
    { class: "view cc-view" },
    h(
      "div",
      { class: "card cc-shell" },
      h(
        "div",
        { class: "tool-panel cc-panel" },
        h("div", { class: "cc-grid" }, connGrid, rightCol),
        utilsRow,
        h("div", { class: "cc-bottom" }, footerEl, errorEl),
      ),
    ),
  );

  async function runAction(key: string, fn: () => Promise<ControlCenterSnapshot>) {
    if (busyKey) return;
    busyKey = key;
    errorText = "";
    Sound.play("blip");
    renderAll();
    try {
      const next = await fn();
      snap = next;
    } catch (e) {
      errorText = String(e).replace(/^Error:\s*/, "");
    } finally {
      busyKey = null;
      renderAll();
    }
  }

  async function hydrate() {
    const [s, bt] = await Promise.all([
      Bridge.ccSnapshot(),
      Bridge.bluetoothDevices(),
    ]);
    if (s) snap = s;
    if (bt) State.bluetoothDevices = bt;
    renderAll();
  }

  function renderRightColumn() {
    clear(rightCol);
    if (btDrawerOpen) {
      clear(btDrawerList);
      const devs = State.bluetoothDevices ?? [];
      if (devs.length === 0) {
        btDrawerList.append(h("div", { class: "cc-bt-empty", text: t("No Bluetooth devices connected") }));
      } else {
        for (const d of devs) {
          btDrawerList.append(
            h(
              "div",
              { class: "cc-bt-row" },
              h("span", { class: "cc-bt-name", text: d.name }),
              h("span", {
                class: "cc-bt-batt",
                text: d.batteryPercent != null ? `${d.batteryPercent}%` : d.connected ? t("Connected") : t("Paired"),
              }),
            ),
          );
        }
      }
      rightCol.append(btDrawer);
      return;
    }
    rightCol.append(sliderCard, projCard);
  }

  function renderAll() {
    // Wi-Fi
    wifiTile.classList.toggle("on", snap.wifiOn);
    wifiTile.classList.toggle("busy", busyKey === "wifi");
    wifiSub.textContent = !snap.wifiAvailable
      ? t("Unavailable")
      : snap.wifiOn
        ? (snap.wifiSsid || t("On"))
        : t("Off");

    // Bluetooth
    const btConnected = (State.bluetoothDevices ?? []).filter((d) => d.connected).length;
    btTile.classList.toggle("on", snap.bluetoothOn);
    btTile.classList.toggle("busy", busyKey === "bt");
    btSub.textContent = !snap.bluetoothAvailable
      ? t("Unavailable")
      : snap.bluetoothOn
        ? (btConnected > 0 ? t("{0} connected", { 0: btConnected }) : t("On"))
        : t("Off");

    // Flight Mode
    flightTile.classList.toggle("on", snap.flightMode);
    flightTile.classList.toggle("busy", busyKey === "flight");
    flightSub.textContent = snap.flightMode ? t("On") : t("Off");

    // Hotspot
    hotspotTile.classList.toggle("on", snap.hotspotOn);
    hotspotTile.classList.toggle("busy", busyKey === "hotspot");
    hotspotSub.textContent = !snap.hotspotAvailable
      ? t("Unavailable")
      : snap.hotspotOn
        ? (snap.hotspotClients > 0 ? t("{0} device", { 0: snap.hotspotClients }) : t("On"))
        : t("Off");

    // Sliders
    if (snap.volume != null) volSlider.setValue(snap.volume);
    if (snap.brightness != null) {
      State.brightnessPercent = snap.brightness;
      brightSlider.setValue(snap.brightness);
    }

    // Projection
    projModes.forEach((m, idx) => {
      projBtns[idx].classList.toggle("on", snap.displayMode === m.id);
    });

    renderRightColumn();

    // Footer telemetry
    const parts: string[] = [];
    const st = State.systemStats;
    if (st) {
      parts.push(`CPU ${Math.round(st.cpuPercent)}%`);
      parts.push(`RAM ${Math.round(st.memoryPercent)}%`);
      if (st.battery?.present) {
        parts.push(`${t("Battery")} ${st.battery.percent}%${st.battery.isCharging ? " ⚡" : ""}`);
      }
    }
    const budWithBatt = (State.bluetoothDevices ?? []).find((d) => d.connected && d.batteryPercent != null);
    if (budWithBatt) parts.push(`${budWithBatt.name} ${budWithBatt.batteryPercent}%`);
    footerEl.textContent = parts.join(" · ");

    errorEl.textContent = errorText || (!snap.hotspotAvailable && snap.hotspotError ? "" : "");
    errorEl.style.display = errorText ? "" : "none";
  }

  return {
    el,
    sync() {
      if (!hydrated && State.view === "control") {
        hydrated = true;
        void hydrate();
      } else {
        renderAll();
      }
    },
    focus() {
      void hydrate();
    },
  };
}

// Bell Hub view — Cleanly split into 4 calm sub-tabs inside `.tool-panel` (x >= 92):
//   1. Notifications (Windows toast list, count, Clear all, 1 centred empty/permission state)
//   2. Focus (Coucoudoro 120px SVG ring, 44/34 round buttons, Focus|Stopwatch switch, presets & task list)
//   3. System (Volume & Brightness PillSliders + connected Bluetooth battery chips)
//   4. Weather (standalone Open-Meteo summary + refresh, off until user enables it)

import { Bridge } from "../core/bridge";
import { focusProgress, formatFocusClock, formatStopwatch, type CoucoudoroPhase } from "../core/focus";
import { Sound } from "../core/sound";
import { State } from "../core/state";
import { language, t, tl } from "../i18n/i18n";
import { pillSlider } from "./controls";
import { clear, h, svg } from "./dom";
import { ICONS } from "./icons";
import type { ViewActions, ViewHost } from "./views";

type BellSubTab = "notifications" | "focus" | "system" | "weather";

function phaseText(phase: CoucoudoroPhase): string {
  switch (phase) {
    case "work": return t("Work");
    case "shortBreak": return t("Break");
    case "longBreak": return t("Long break");
    default: return t("Work");
  }
}

function formatNotifTime(tsSecs: number): string {
  if (!(tsSecs > 0)) return "";
  return new Date(tsSecs * 1000).toLocaleTimeString(language() || undefined, {
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function buildBellView(actions: ViewActions): ViewHost {
  let subTab: BellSubTab = "notifications";
  let focusMode: "focus" | "stopwatch" = "focus";
  let dismissedIds = new Set<number>();

  // ── Sub-tab switch bar ──
  const subBtns: Record<BellSubTab, HTMLElement> = {
    notifications: h("button", { class: "bell-sub-btn on", text: tl("Notifications"), onclick: () => setSub("notifications") }),
    focus: h("button", { class: "bell-sub-btn", text: tl("Focus"), onclick: () => setSub("focus") }),
    system: h("button", { class: "bell-sub-btn", text: tl("System"), onclick: () => setSub("system") }),
    weather: h("button", { class: "bell-sub-btn", text: tl("Weather"), onclick: () => setSub("weather") }),
  };
  const subNav = h(
    "div",
    { class: "bell-subnav" },
    subBtns.notifications,
    subBtns.focus,
    subBtns.system,
    subBtns.weather,
  );

  // ── 1. Notifications pane ──
  const notifCount = h("span", { class: "bell-count", text: "0" });
  const notifClearBtn = h("button", {
    class: "bell-text-btn",
    text: tl("Clear all"),
    onclick: () => {
      for (const n of State.winNotifications) dismissedIds.add(n.id);
      renderNotifications();
    },
  });
  const notifHeader = h(
    "div",
    { class: "bell-pane-head" },
    h("div", { class: "bell-pane-title-wrap" }, h("span", { class: "bell-pane-title", text: tl("Notifications") }), notifCount),
    notifClearBtn,
  );
  const notifList = h("div", { class: "bell-list" });
  const notifPane = h("div", { class: "bell-pane" }, notifHeader, notifList);

  // ── 2. Focus pane ──
  const modeFocusBtn = h("button", {
    class: "seg-btn on",
    text: tl("Focus"),
    onclick: () => { focusMode = "focus"; renderFocus(); },
  });
  const modeSwBtn = h("button", {
    class: "seg-btn",
    text: tl("Stopwatch"),
    onclick: () => { focusMode = "stopwatch"; renderFocus(); },
  });
  const modeSwitch = h("div", { class: "seg-switch" }, modeFocusBtn, modeSwBtn);

  const presetChips = [
    { label: "25m", work: 25, rest: 5 },
    { label: "45m", work: 45, rest: 10 },
    { label: "15m", work: 15, rest: 5 },
  ].map((p) =>
    h("button", {
      class: "bell-preset",
      text: p.label,
      onclick: () => {
        actions.blip();
        State.settings.focus.workMinutes = p.work;
        State.settings.focus.shortBreakMinutes = p.rest;
        void Bridge.saveSettings(State.settings).then(() => void Bridge.focusReset().then((s) => {
          if (s) { State.focusSnapshot = s; renderFocus(); }
        }));
      },
    }),
  );
  const focusTopBar = h("div", { class: "focus-topbar" }, modeSwitch, h("div", { class: "focus-presets" }, ...presetChips));

  // 86px SVG progress ring (r=36, stroke=6) so toggle + ring + buttons fit cleanly
  const NS = "http://www.w3.org/2000/svg";
  const CIRC = 2 * Math.PI * 36;
  const ringSvg = document.createElementNS(NS, "svg");
  ringSvg.setAttribute("viewBox", "0 0 86 86");
  ringSvg.setAttribute("class", "focus-ring-svg");
  const bgCircle = document.createElementNS(NS, "circle");
  bgCircle.setAttribute("cx", "43");
  bgCircle.setAttribute("cy", "43");
  bgCircle.setAttribute("r", "36");
  bgCircle.setAttribute("class", "focus-ring-bg");
  const fgCircle = document.createElementNS(NS, "circle");
  fgCircle.setAttribute("cx", "43");
  fgCircle.setAttribute("cy", "43");
  fgCircle.setAttribute("r", "36");
  fgCircle.setAttribute("stroke-dasharray", String(CIRC));
  fgCircle.setAttribute("stroke-dashoffset", String(CIRC));
  fgCircle.setAttribute("class", "focus-ring-fg");
  ringSvg.append(bgCircle, fgCircle);

  const ringTime = h("div", { class: "focus-ring-time", text: "25:00" });
  const ringPhase = h("div", { class: "focus-ring-phase", text: tl("Work") });
  const ringWrap = h("div", { class: "focus-ring-wrap" }, ringSvg, h("div", { class: "focus-ring-center" }, ringTime, ringPhase));

  const focusResetBtn = h("button", {
    class: "round-btn",
    title: tl("Reset"),
    onclick: () => {
      actions.blip();
      const fn = focusMode === "stopwatch" ? Bridge.stopwatchReset : Bridge.focusReset;
      void fn().then((fresh) => { if (fresh) { State.focusSnapshot = fresh; renderFocus(); } });
    },
  }, svg(ICONS.arrowClockwise, 16, { stroke: 1.8 }));

  const focusPlayBtn = h("button", {
    class: "round-btn primary",
    title: tl("Start"),
    onclick: () => {
      actions.blip();
      if (focusMode === "stopwatch") {
        void Bridge.stopwatchToggle().then((fresh) => { if (fresh) { State.focusSnapshot = fresh; renderFocus(); } });
        return;
      }
      const fn = State.focusSnapshot?.running ? Bridge.focusPause : Bridge.focusStart;
      void fn().then((fresh) => { if (fresh) { State.focusSnapshot = fresh; renderFocus(); } });
    },
  }, svg(ICONS.play, 20));

  const focusSkipBtn = h("button", {
    class: "round-btn",
    title: tl("Skip phase"),
    onclick: () => {
      actions.blip();
      void Bridge.focusSkip().then((fresh) => { if (fresh) { State.focusSnapshot = fresh; renderFocus(); } });
    },
  }, svg(ICONS.forward, 16));

  const focusLeftCol = h(
    "div",
    { class: "focus-left" },
    ringWrap,
    h("div", { class: "focus-ctrls" }, focusResetBtn, focusPlayBtn, focusSkipBtn),
  );

  const taskInput = h("input", {
    type: "text",
    class: "focus-task-input",
    placeholder: tl("Add focus task…"),
    spellcheck: "false",
  }) as HTMLInputElement;
  taskInput.addEventListener("keydown", (e) => {
    const k = (e as KeyboardEvent).key;
    if (k === "Enter") {
      e.preventDefault();
      e.stopPropagation();
      const title = taskInput.value.trim();
      if (!title) return;
      taskInput.value = "";
      Sound.play("blip");
      void Bridge.focusAddTask(title).then((fresh) => {
        if (fresh) { State.focusSnapshot = fresh; renderFocus(); }
      });
    } else if (k !== "Escape") {
      e.stopPropagation();
    }
  });
  const taskList = h("div", { class: "focus-task-list" });
  const focusRightCol = h("div", { class: "focus-right" }, taskInput, taskList);
  const focusPane = h("div", { class: "bell-pane focus-pane" }, focusTopBar, h("div", { class: "focus-cols" }, focusLeftCol, focusRightCol));

  // ── 3. System pane (throttled Volume & Brightness PillSliders + Bluetooth) ──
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
  const btList = h("div", { class: "sys-bt-list" });
  const sysPane = h(
    "div",
    { class: "bell-pane sys-pane" },
    h("div", { class: "sys-sliders" }, volSlider.el, brightSlider.el),
    h("div", { class: "sys-bt-head", text: tl("Bluetooth devices") }),
    btList,
  );

  // ── 4. Weather pane ──
  const weatherCard = h("div", { class: "weather-body" });
  const weatherPane = h("div", { class: "bell-pane weather-pane" }, weatherCard);

  const el = h(
    "div",
    { class: "view bell-view" },
    h(
      "div",
      { class: "card bell-card" },
      h("div", { class: "tool-panel" }, subNav, notifPane, focusPane, sysPane, weatherPane),
    ),
  );

  function setSub(next: BellSubTab) {
    subTab = next;
    actions.blip();
    for (const k of Object.keys(subBtns) as BellSubTab[]) {
      subBtns[k].classList.toggle("on", k === next);
    }
    if (next === "weather" && State.settings.weather.enabled && !State.weatherInfo) {
      void Bridge.weatherFetch(true).then((res) => {
        if (res) State.weatherInfo = res;
        renderWeather();
      });
    }
    renderActivePane();
  }

  let hydrated = false;
  async function hydrate() {
    const [focus, bt, notifs, status, weather, vol, bright, priv] = await Promise.all([
      Bridge.focusState(),
      Bridge.bluetoothDevices(),
      Bridge.notificationList(),
      Bridge.toastListenerStatus(),
      State.settings.weather.enabled ? Bridge.weatherFetch(false) : Promise.resolve(null),
      Bridge.getSystemVolume(),
      Bridge.getBrightness(),
      Bridge.privacyIndicators(),
    ]);
    if (focus) State.focusSnapshot = focus;
    if (bt) State.bluetoothDevices = bt;
    if (notifs) State.winNotifications = notifs;
    if (status) State.toastListenerStatus = status;
    if (weather) State.weatherInfo = weather;
    if (vol != null) volSlider.setValue(vol);
    if (bright != null) {
      State.brightnessPercent = bright;
      brightSlider.setValue(bright);
    }
    if (priv) State.privacyIndicators = priv;
    renderActivePane();
  }

  function renderNotifications() {
    clear(notifList);
    const notifs = State.winNotifications.filter((n) => !dismissedIds.has(n.id));
    notifCount.textContent = String(notifs.length);
    const status = State.toastListenerStatus;

    if (!status.available) {
      notifClearBtn.style.display = "none";
      notifList.append(
        h(
          "div",
          { class: "tool-empty" },
          h("div", { class: "tool-empty-icon" }, svg(ICONS.bell, 24, { stroke: 1.8 })),
          h("div", { class: "tool-empty-title", text: t("Notifications unavailable") }),
          h("div", { class: "tool-empty-sub", text: status.reason ?? t("Windows notifications require notification access permission.") }),
        ),
      );
      return;
    }

    if (notifs.length === 0) {
      notifClearBtn.style.display = "none";
      notifList.append(
        h(
          "div",
          { class: "tool-empty" },
          h("div", { class: "tool-empty-icon" }, svg(ICONS.bell, 24, { stroke: 1.8 })),
          h("div", { class: "tool-empty-title", text: t("No recent notifications") }),
          h("div", { class: "tool-empty-sub", text: t("Windows alerts will appear here and briefly on the island.") }),
        ),
      );
      return;
    }

    notifClearBtn.style.display = "";
    for (const n of notifs.slice(0, 12)) {
      notifList.append(
        h(
          "div",
          { class: "notif-row" },
          h("div", { class: "notif-app-ico" }, svg(ICONS.bell, 14, { stroke: 1.8 })),
          h(
            "div",
            { class: "notif-main" },
            h(
              "div",
              { class: "notif-meta" },
              h("span", { class: "notif-app", text: n.appName }),
              h("span", { class: "notif-time", text: formatNotifTime(n.timestamp) }),
            ),
            n.title ? h("div", { class: "notif-title", text: n.title }) : null,
            n.body ? h("div", { class: "notif-body", text: n.body }) : null,
          ),
        ),
      );
    }
  }

  function renderFocus() {
    modeFocusBtn.classList.toggle("on", focusMode === "focus");
    modeSwBtn.classList.toggle("on", focusMode === "stopwatch");
    focusSkipBtn.style.display = focusMode === "focus" ? "" : "none";

    const snap = State.focusSnapshot;
    const isRunning = focusMode === "stopwatch" ? snap?.stopwatch.running === true : snap?.running === true;

    if (focusMode === "stopwatch") {
      ringTime.textContent = formatStopwatch(snap?.stopwatch.elapsedMs ?? 0);
      ringPhase.textContent = t("Stopwatch");
      fgCircle.setAttribute("stroke-dashoffset", String(CIRC * 0.25));
      fgCircle.classList.remove("rest");
    } else {
      const rem = snap?.remainingSeconds ?? State.settings.focus.workMinutes * 60;
      const tot = snap?.totalSeconds ?? State.settings.focus.workMinutes * 60;
      ringTime.textContent = formatFocusClock(rem);
      ringPhase.textContent = phaseText(snap?.phase ?? "idle");
      const prog = focusProgress({ remainingSeconds: rem, totalSeconds: tot });
      fgCircle.setAttribute("stroke-dashoffset", String(CIRC * (1 - prog)));
      fgCircle.classList.toggle("rest", snap?.phase === "shortBreak" || snap?.phase === "longBreak");
    }

    clear(focusPlayBtn);
    focusPlayBtn.append(svg(isRunning ? ICONS.pause : ICONS.play, 20));
    focusPlayBtn.title = isRunning ? t("Pause") : t("Start");

    clear(taskList);
    const tasks = snap?.tasks ?? [];
    if (tasks.length === 0) {
      taskList.append(
        h(
          "div",
          { class: "tool-empty compact" },
          h("div", { class: "tool-empty-title", text: t("No focus tasks yet") }),
          h("div", { class: "tool-empty-sub", text: t("Type a task above and press Enter.") }),
        ),
      );
    } else {
      for (const item of tasks) {
        const chk = h("button", {
          class: item.done ? "focus-chk on" : "focus-chk",
          onclick: () => {
            void Bridge.focusToggleTask(item.id).then((fresh) => {
              if (fresh) { State.focusSnapshot = fresh; renderFocus(); }
            });
          },
        }, item.done ? svg(ICONS.check, 10, { stroke: 2.5 }) : null);
        const del = h("button", {
          class: "round-btn sm focus-del",
          title: t("Delete"),
          onclick: () => {
            void Bridge.focusDeleteTask(item.id).then((fresh) => {
              if (fresh) { State.focusSnapshot = fresh; renderFocus(); }
            });
          },
        }, svg(ICONS.trash, 13, { stroke: 1.8 }));
        taskList.append(
          h("div", { class: item.done ? "focus-task done" : "focus-task" }, chk, h("span", { class: "focus-task-title", text: item.title }), del),
        );
      }
    }
  }

  function renderSystem() {
    brightSlider.el.style.display = State.brightnessPercent == null ? "none" : "flex";
    clear(btList);
    const devs = State.bluetoothDevices;
    if (devs.length === 0) {
      btList.append(
        h(
          "div",
          { class: "tool-empty compact" },
          h("div", { class: "tool-empty-title", text: t("No Bluetooth devices found") }),
          h("div", { class: "tool-empty-sub", text: t("Connected headphones and earbuds show battery here.") }),
        ),
      );
      return;
    }
    for (const dev of devs.slice(0, 6)) {
      const bat = dev.batteryPercent != null ? `${dev.batteryPercent}%` : dev.connected ? t("Connected") : t("Paired");
      btList.append(
        h(
          "div",
          { class: dev.connected ? "bt-row on" : "bt-row" },
          svg(ICONS.bluetooth, 15, { stroke: 1.8 }),
          h("span", { class: "bt-name", text: dev.name }),
          h("span", { class: "bt-badge", text: bat }),
        ),
      );
    }
  }

  function renderWeather() {
    clear(weatherCard);
    if (!State.settings.weather.enabled) {
      weatherCard.append(
        h(
          "div",
          { class: "tool-empty" },
          h("div", { class: "tool-empty-icon" }, svg(ICONS.sun, 24, { stroke: 1.8 })),
          h("div", { class: "tool-empty-title", text: t("Weather is turned off") }),
          h("div", { class: "tool-empty-sub", text: t("Enable Weather in Settings → Weather to fetch Open-Meteo forecasts.") }),
        ),
      );
      return;
    }
    const w = State.weatherInfo;
    if (!w) {
      const configuredCity = (State.settings.weather.city ?? "").trim();
      const subText = configuredCity
        ? t("Fetching weather for {0}…", { 0: configuredCity })
        : State.settings.weather.autoLocate
          ? t("Auto-locating city… click refresh to retry.")
          : t("Set a city in Settings → Weather or refresh below.");
      weatherCard.append(
        h(
          "div",
          { class: "tool-empty" },
          h("div", { class: "tool-empty-icon" }, svg(ICONS.sun, 24, { stroke: 1.8 })),
          h("div", { class: "tool-empty-title", text: configuredCity || t("No weather data yet") }),
          h("div", { class: "tool-empty-sub", text: subText }),
          h("button", {
            class: "round-btn",
            title: tl("Refresh weather"),
            onclick: () => void Bridge.weatherFetch(true).then((res) => { if (res) { State.weatherInfo = res; renderWeather(); } }),
          }, svg(ICONS.arrowClockwise, 16, { stroke: 1.8 })),
        ),
      );
      return;
    }
    const deg = State.settings.weather.unit === "f" ? `${Math.round(w.temperatureF)}°F` : `${Math.round(w.temperatureC)}°C`;
    weatherCard.append(
      h(
        "div",
        { class: "weather-hero" },
        h("div", { class: "weather-temp", text: deg }),
        h(
          "div",
          { class: "weather-meta" },
          h("div", { class: "weather-city", text: w.city }),
          h("div", { class: "weather-cond", text: `${w.conditionLabel} · ${Math.round(w.windKmh)} km/h` }),
        ),
        h("button", {
          class: "round-btn",
          title: tl("Refresh weather"),
          onclick: () => void Bridge.weatherFetch(true).then((res) => { if (res) { State.weatherInfo = res; renderWeather(); } }),
        }, svg(ICONS.arrowClockwise, 16, { stroke: 1.8 })),
      ),
    );
  }

  function renderActivePane() {
    notifPane.classList.toggle("on", subTab === "notifications");
    focusPane.classList.toggle("on", subTab === "focus");
    sysPane.classList.toggle("on", subTab === "system");
    weatherPane.classList.toggle("on", subTab === "weather");

    if (subTab === "notifications") renderNotifications();
    else if (subTab === "focus") renderFocus();
    else if (subTab === "system") renderSystem();
    else renderWeather();
  }

  return {
    el,
    sync() {
      if (!hydrated && State.view === "bell") {
        hydrated = true;
        void hydrate();
      } else {
        renderActivePane();
      }
    },
    focus() {
      void hydrate();
    },
  };
}

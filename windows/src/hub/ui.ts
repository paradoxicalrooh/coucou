// Small pieces the Coucou window's pages are drawn with: icons, rows, cards,
// switches, segmented controls. Same look as the Mac's (FlowHub.swift).

import { h, clear } from "../views/dom";
import { t } from "../i18n/i18n";
import { Bridge, type ModelInfo } from "../core/bridge";
import { activeModel, isModelMultimodal, providerDef, rememberModelCapabilities } from "../core/providers";
import type { Settings } from "../core/state";
import type { FlowKeyId } from "../core/flow";

/** Stroke icons on a 24×24 grid, standing in for the Mac's SF Symbols. */
export const HUB_ICONS: Record<string, string> = {
  mic: "M12 3a3 3 0 0 0-3 3v6a3 3 0 0 0 6 0V6a3 3 0 0 0-3-3zM5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3",
  record: "M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z",
  chart: "M5 20v-7M10 20V6M15 20v-9M20 20V9",
  book: "M5 4.5h10a3 3 0 0 1 3 3V20H8a3 3 0 0 1-3-3V4.5zM5 17a3 3 0 0 1 3-3h10",
  bolt: "M13 3 5 13h6l-1 8 8-10h-6l1-8z",
  text: "M3.5 18 8 6l4.5 12M5 14h6M17.5 11a2.8 2.8 0 1 0 0 5.6 2.8 2.8 0 0 0 0-5.6zM20.3 10.8V18",
  sliders: "M4 7h9M17 7h3M4 17h3M11 17h9M15 5v4M9 15v4",
  gear: "M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM12 2.8v2.4M12 18.8v2.4M2.8 12h2.4M18.8 12h2.4M5.5 5.5l1.7 1.7M16.8 16.8l1.7 1.7M5.5 18.5l1.7-1.7M16.8 7.2l1.7-1.7",
  grid: "M4.5 4.5h6v6h-6zM13.5 4.5h6v6h-6zM4.5 13.5h6v6h-6zM13.5 13.5h6v6h-6z",
  terminal: "M3.5 5.5h17v13h-17zM7 10l3 2.5L7 15M12.5 15H17",
  chat: "M4 5.5h16v10H10l-4 3.5v-3.5H4z",
  puzzle: "M9 4h4v2a1.8 1.8 0 1 0 3.6 0V4H20v5.5h-2a1.8 1.8 0 1 0 0 3.6h2V20h-5.5v-2a1.8 1.8 0 1 0-3.6 0v2H4v-6.4h2a1.8 1.8 0 1 0 0-3.6H4V4h5z",
  phone: "M8 2.8h8a1.6 1.6 0 0 1 1.6 1.6v15.2a1.6 1.6 0 0 1-1.6 1.6H8a1.6 1.6 0 0 1-1.6-1.6V4.4A1.6 1.6 0 0 1 8 2.8zM11 18h2",
  wave: "M4 10v4M8 7v10M12 4v16M16 7v10M20 10v4",
  music: "M10 18.5a2.5 2.5 0 1 1-2.5-2.5A2.5 2.5 0 0 1 10 18.5zm9-2a2.5 2.5 0 1 1-2.5-2.5A2.5 2.5 0 0 1 19 16.5zM10 16V6l9-2v10",
  clipboard: "M9 4h6v2H9zM7 5H5.5A1.5 1.5 0 0 0 4 6.5v13A1.5 1.5 0 0 0 5.5 21h13a1.5 1.5 0 0 0 1.5-1.5v-13A1.5 1.5 0 0 0 18.5 5H17",
  bell: "M12 3.5a5 5 0 0 0-5 5v3.8l-1.5 2.4h13L17 12.3V8.5a5 5 0 0 0-5-5zm-2 14.3a2 2 0 0 0 4 0",
  clock: "M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zm0 3.5v4.8l3 1.8",
  sun: "M12 7.5a4.5 4.5 0 1 0 0 9 4.5 4.5 0 0 0 0-9zM12 2.5v2M12 19.5v2M4.5 12h-2M21.5 12h-2M5.8 5.8l1.4 1.4M16.8 16.8l1.4 1.4M18.2 5.8l-1.4 1.4M7.2 16.8l-1.4 1.4",
  camera: "M4 7.5a2 2 0 0 1 2-2h2.2l1.4-1.8h4.8l1.4 1.8H18a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2zM12 9.5a3.2 3.2 0 1 0 0 6.4 3.2 3.2 0 0 0 0-6.4z",
  keyboard: "M3 6.5h18v11H3zM6.5 10h1M10 10h1M13.5 10h1M17 10h.5M7 14h10",
  copy: "M8.5 8.5h11v11.5h-11zM5 15.5V4h11",
  trash: "M5 7h14M10 4h4M7 7l1 13h8l1-13M10 11v6M14 11v6",
  x: "M6.5 6.5l11 11M17.5 6.5l-11 11",
  plus: "M12 5v14M5 12h14",
  pencil: "M4.5 19.5l4-1 10.5-10.5-3-3L5.5 15.5l-1 4z",
  download: "M12 4v11M7 10l5 5 5-5M5 20h14",
  check: "M5 12.5 9.5 17 19 7.5",
  dots: "M6 12h.01M12 12h.01M18 12h.01",
  lock: "M6.5 11h11v9h-11zM8.5 11V8a3.5 3.5 0 0 1 7 0v3",
  window: "M3.5 5h17v14h-17zM3.5 9h17",
  tray: "M3.5 13.5 6 5h12l2.5 8.5V19h-17zM3.5 13.5h5a3.5 3.5 0 0 0 7 0h5",
  filter: "M4 7h16M7 12h10M10 17h4",
  nosign: "M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17zM6 6l12 12",
  star: "M12 3.5l2.6 5.3 5.9.9-4.3 4.1 1 5.8L12 16.9l-5.2 2.7 1-5.8-4.3-4.1 5.9-.9z",
  search: "M10.5 3a7.5 7.5 0 0 1 5.96 12.06l4.24 4.24-1.4 1.4-4.24-4.24A7.5 7.5 0 1 1 10.5 3zm0 2a5.5 5.5 0 1 0 0 11 5.5 5.5 0 0 0 0-11z",
};

export function icon(name: string): SVGSVGElement {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
  path.setAttribute("d", HUB_ICONS[name] ?? "");
  svg.append(path);
  return svg;
}

export function iconButton(name: string, title: string, onclick: () => void): HTMLElement {
  const b = h("button", { class: "hub-icon", title, "aria-label": title, onclick });
  b.append(icon(name));
  return b;
}

export function label(text: string): HTMLElement {
  return h("div", { class: "hub-label", text });
}

export function card(...children: (HTMLElement | null | false)[]): HTMLElement {
  const el = h("div", { class: "hub-card" });
  for (const c of children) if (c) el.append(c);
  return el;
}

/** Sets a data-anchor on an element so settings search can scroll to it and glow. */
export function anchor<T extends HTMLElement>(id: string, el: T): T {
  el.dataset.anchor = id;
  return el;
}

export function divider(): HTMLElement {
  return h("div", { class: "hub-divider" });
}

export function row(title: string, detail: string | null, ...trailing: (HTMLElement | null)[]): HTMLElement {
  const text = h("div", { class: "text" }, h("div", { class: "title", text: title }));
  if (detail) text.append(h("div", { class: "detail", text: detail }));
  const el = h("div", { class: "hub-row" }, text);
  for (const t of trailing) if (t) el.append(t);
  return el;
}

export function keycap(text: string): HTMLElement {
  return h("span", { class: "hub-keycap", text });
}

export function button(text: string, onclick: () => void, kind: "" | "primary" | "danger" = "", small = false): HTMLButtonElement {
  return h("button", {
    class: ["hub-btn", kind, small ? "small" : ""].filter(Boolean).join(" "),
    text,
    onclick,
  }) as HTMLButtonElement;
}

/** The settings window's switch, so both windows look alike. */
export function toggle(on: boolean, onChange: (v: boolean) => void): HTMLElement {
  const el = h("button", { class: on ? "switch on" : "switch", "aria-pressed": on });
  el.addEventListener("click", () => {
    const next = !el.classList.contains("on");
    el.classList.toggle("on", next);
    el.setAttribute("aria-pressed", String(next));
    onChange(next);
  });
  return el;
}

export function segmented<T extends string>(options: [T, string][], value: T, onChange: (v: T) => void): HTMLElement {
  const el = h("div", { class: "hub-segmented" });
  for (const [id, text] of options) {
    const b = h("button", { class: id === value ? "on" : "", text });
    b.addEventListener("click", () => {
      for (const other of el.querySelectorAll("button")) other.classList.toggle("on", other === b);
      onChange(id);
    });
    el.append(b);
  }
  return el;
}

export function select<T extends string>(options: [T, string][], value: T, onChange: (v: T) => void): HTMLSelectElement {
  const el = h("select", { class: "hub-select" }) as HTMLSelectElement;
  for (const [id, text] of options) el.append(h("option", { value: id, text }));
  el.value = value;
  el.addEventListener("change", () => onChange(el.value as T));
  return el;
}

/** One key of a shortcut, as it is printed on the keyboard. */
export function codeLabel(code: string, platform: "windows" | "linux" = "windows"): string {
  if (code.startsWith("Control")) return "Ctrl";
  if (code.startsWith("Alt")) return "Alt";
  if (code.startsWith("Shift")) return "Shift";
  if (code.startsWith("Meta")) return platform === "windows" ? "Win" : "Super";
  if (code.startsWith("Key")) return code.slice(3);
  if (code.startsWith("Digit")) return code.slice(5);
  const named: Record<string, string> = {
    Space: t("Space"), Backquote: "`", Insert: "Inser", Pause: "Pause", ScrollLock: "Scroll Lock",
    CapsLock: "Caps Lock", ContextMenu: "Menu",
  };
  return named[code] ?? code;
}

/** "Right Ctrl", "Ctrl + Win", "Alt + Shift + F"… */
export function keyLabel(key: FlowKeyId, platform: "windows" | "linux" = "windows"): string {
  if (key.startsWith("custom:")) {
    const codes = key.slice(7).split("+").filter(Boolean);
    if (codes.length === 0) return t("Right {0}", { 0: "Ctrl" });
    // One modifier alone keeps its side, as the other choices do.
    if (codes.length === 1 && /(Left|Right)$/.test(codes[0])) {
      const side = codes[0].endsWith("Left") ? t("Left {0}", { 0: codeLabel(codes[0], platform) }) : t("Right {0}", { 0: codeLabel(codes[0], platform) });
      return side;
    }
    return codes.map((c) => codeLabel(c, platform)).join(" + ");
  }
  switch (key) {
    case "right_alt":
      return t("Right {0}", { 0: "Alt" });
    case "right_shift":
      return t("Right {0}", { 0: "Shift" });
    case "left_ctrl":
      return t("Left {0}", { 0: "Ctrl" });
    case "left_alt":
      return t("Left {0}", { 0: "Alt" });
    case "left_shift":
      return t("Left {0}", { 0: "Shift" });
    case "left_ctrl_super":
      return platform === "windows" ? "Ctrl + Win" : "Ctrl + Super";
    case "wayland":
      // Held by the desktop (GlobalShortcuts portal): the keys Coucou suggests.
      return "Ctrl+Alt+V";
    default:
      return t("Right {0}", { 0: "Ctrl" });
  }
}

/** The key written as keycaps: "Right Ctrl" twice for hands-free. */
export function keyKeycap(key: FlowKeyId, platform: "windows" | "linux", twice = false): HTMLElement {
  const label = keyLabel(key, platform);
  // A shortcut of several keys twice in a row reads better as "×2".
  return keycap(twice ? (label.includes(" + ") ? `${label} ×2` : `${label} ${label}`) : label);
}

/** A number written the way the language writes it. */
export function number(n: number, digits = 0): string {
  try {
    return new Intl.NumberFormat(document.documentElement.lang || undefined, { maximumFractionDigits: digits }).format(n);
  } catch {
    return String(Math.round(n));
  }
}

/** 36 800 → "36.8 k": short numbers for the stat cards. */
export function shortCount(n: number): string {
  if (n < 10_000) return number(n);
  const k = n / 1000;
  return `${number(k >= 100 ? Math.round(k) : Math.round(k * 10) / 10, 1)} k`;
}

const uiModelCache = new Map<string, ModelInfo[]>();

/** Clears cached provider model lists after saving or removing an API key. */
export function invalidateModelCache(providerId?: string): void {
  if (providerId) {
    uiModelCache.delete(providerId);
  } else {
    uiModelCache.clear();
  }
}

/** Single-role active model badge shown at the top of each settings card. */
export function activeRoleBadge(
  roleLabel: string,
  providerName: string,
  modelId: string,
  note?: string,
  tone: "ok" | "warn" | "neutral" = "ok",
): HTMLElement {
  const color = tone === "ok" ? "#34d399" : tone === "warn" ? "#f7b32b" : "var(--dim)";
  return h("div", {
    style: "display:flex;flex-wrap:wrap;align-items:baseline;justify-content:space-between;gap:8px;padding:8px 10px;border-radius:10px;border:1px solid var(--hairline);background:rgba(255,255,255,.03);font-size:11.5px;line-height:1.45",
  },
    h("span", { style: "font-weight:600;color:var(--ink-2);flex-shrink:0", text: roleLabel }),
    h("span", {
      style: `color:${color};font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;text-align:right`,
      text: note ? `${providerName} / ${modelId} · ${note}` : `${providerName} / ${modelId}`,
    }),
  );
}

/** Distinct active-model summary banner showing Chat, Voice, and Computer & MCP roles. */
export function modelRolesBanner(settings: Settings): HTMLElement {
  const chatProvider = providerDef(settings.chatProvider ?? "anthropic");
  const chatModel = activeModel(settings);

  const voiceProvId = settings.voiceProvider?.trim() || "";
  const voiceModelId = settings.voiceModel?.trim() || "";
  const voiceLabel = !voiceProvId && !voiceModelId
    ? t("Follows Chat ({0})", { 0: `${chatProvider.name} / ${chatModel}` })
    : `${providerDef((voiceProvId || settings.chatProvider) as typeof settings.chatProvider).name} / ${voiceModelId || chatModel}`;

  const ctrlProvId = settings.controlProvider?.trim() || "";
  const ctrlModelId = settings.controlModel?.trim() || "";
  const ctrlLabel = !ctrlProvId && !ctrlModelId
    ? t("Follows Chat ({0})", { 0: `${chatProvider.name} / ${chatModel}` })
    : `${providerDef((ctrlProvId || settings.chatProvider) as typeof settings.chatProvider).name} / ${ctrlModelId || chatModel}`;

  const line = (role: string, val: string) =>
    h("div", { style: "display:flex;align-items:baseline;justify-content:space-between;gap:10px;font-size:11.5px;line-height:1.45" },
      h("span", { style: "font-weight:600;color:var(--ink-2);flex-shrink:0", text: role }),
      h("span", { style: "color:var(--dim);overflow:hidden;text-overflow:ellipsis;white-space:nowrap;text-align:right", text: val }),
    );

  return h("div", {
    style: "display:flex;flex-direction:column;gap:4px;padding:8px 10px;border-radius:10px;border:1px solid var(--hairline);background:rgba(255,255,255,.03)",
  },
    line(t("Chat model"), `${chatProvider.name} / ${chatModel}`),
    line(t("Voice model"), voiceLabel),
    line(t("Computer & MCP model"), ctrlLabel),
  );
}

/** Searchable model input with scrollable Browse dropdown (non-squashing rows). */
export function searchableModelField(
  getProvider: () => string,
  initialValue: string,
  placeholder: string,
  onPick: (val: string) => void,
  widthPx = 260,
): HTMLElement {
  let open = false;
  let loading = false;
  let loadError = "";

  const input = h("input", {
    class: "hub-input",
    type: "search",
    value: initialValue,
    placeholder,
    style: "flex:1;min-width:0",
  }) as HTMLInputElement;

  const browseBtn = button(t("Browse"), () => {
    open = !open;
    dropdown.style.display = open ? "flex" : "none";
    if (open) void ensureModels(false);
  });
  browseBtn.style.padding = "5px 10px";
  browseBtn.style.fontSize = "12px";

  const refreshBtn = button("↻", () => {
    open = true;
    dropdown.style.display = "flex";
    void ensureModels(true);
  });
  refreshBtn.title = t("Refresh");
  refreshBtn.setAttribute("aria-label", t("Refresh"));
  refreshBtn.style.padding = "5px 8px";
  refreshBtn.style.fontSize = "12px";

  const dropdown = h("div", {
    style: "display:none;flex-direction:column;gap:2px;max-height:175px;overflow-y:auto;border:1px solid var(--hairline);border-radius:10px;padding:4px;background:var(--card, #18181b)",
  });

  function renderDropdown() {
    clear(dropdown);
    const provider = getProvider();
    if (loading) {
      dropdown.append(h("div", { class: "hub-hint", style: "padding:6px;text-align:center", text: t("Loading models…") }));
      return;
    }
    if (loadError) {
      dropdown.append(h("div", { class: "hub-hint", style: "padding:6px", text: t("No models available — type model ID manually.") }));
      return;
    }
    const models = uiModelCache.get(provider) ?? [];
    const q = (input.value ?? "").trim().toLowerCase();
    const filtered = q
      ? models.filter((m) => m.label.toLowerCase().includes(q) || m.id.toLowerCase().includes(q))
      : models;

    if (filtered.length === 0) {
      dropdown.append(h("div", {
        class: "hub-hint",
        style: "padding:6px;text-align:center",
        text: q ? t("No models match \"{0}\"", { 0: input.value.trim() }) : t("No models available — type model ID manually."),
      }));
      return;
    }

    for (const m of filtered) {
      const mm = m.multimodal ?? isModelMultimodal(provider, m.id);
      const item = h("button", {
        type: "button",
        style: "display:flex;flex-shrink:0;min-height:28px;align-items:center;justify-content:space-between;gap:8px;padding:5px 8px;font-size:12px;border-radius:7px;width:100%;border:0;background:transparent;color:var(--ink);text-align:left;cursor:pointer",
      });
      item.append(
        h("span", { style: "overflow:hidden;text-overflow:ellipsis;white-space:nowrap", text: m.label }),
        h("span", { style: "font-size:10.5px;opacity:.7;flex-shrink:0", text: mm ? t("Multimodal") : t("Text-only") }),
      );
      item.addEventListener("click", () => {
        input.value = m.id;
        onPick(m.id);
        open = false;
        dropdown.style.display = "none";
      });
      dropdown.append(item);
    }
  }

  async function ensureModels(force: boolean) {
    const provider = getProvider();
    if (!force && uiModelCache.has(provider)) {
      loadError = "";
      renderDropdown();
      return;
    }
    loading = true;
    loadError = "";
    renderDropdown();
    try {
      const models = await Bridge.chatModels(provider);
      rememberModelCapabilities(provider, models);
      uiModelCache.set(provider, models);
    } catch (err) {
      loadError = String(err);
    } finally {
      loading = false;
      renderDropdown();
    }
  }

  input.addEventListener("change", () => {
    onPick(input.value.trim());
  });
  input.addEventListener("input", () => {
    if (open) renderDropdown();
  });

  return h("div", { style: `display:flex;flex-direction:column;gap:4px;width:${widthPx}px` },
    h("div", { style: "display:flex;gap:6px;align-items:center" }, input, browseBtn, refreshBtn),
    dropdown,
  );
}

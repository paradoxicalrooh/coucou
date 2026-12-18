// Settings → Computer & MCP: DeskDive-style gated UI Automation, capture,
// physical kill-switch guardrails, Multimodal/Limited Mode status, and stdio MCP config.

import { h, clear } from "../views/dom";
import { t } from "../i18n/i18n";
import { Bridge } from "../core/bridge";
import { FlowBridge } from "../core/flow";
import type { Settings } from "../core/state";
import { PROVIDERS } from "../core/providers";
import { button, card, divider, label, modelRolesBanner, row, searchableModelField, segmented, select, toggle } from "../hub/ui";

export function controlSection(settings: Settings, save: () => Promise<void>): HTMLElement[] {
  const dc = settings.desktopControl;
  const routeBox = h("div", { class: "hub-note", text: t("Checking active model capabilities…") });
  const rolesContainer = h("div");
  const refreshBanner = () => {
    clear(rolesContainer);
    rolesContainer.append(modelRolesBanner(settings));
    void FlowBridge.voiceRouteInfo("control").then((info) => {
      clear(routeBox);
      if (!info) return;
      const tag = info.limitedTextOnly
        ? h("span", {
            style: "color:#f7b32b;font-weight:600",
            text: t("Limited Text-Only Mode ({0}/{1}): screenshots and visual click actions are paused; switch to a multimodal model for full control.", {
              0: info.providerId,
              1: info.model || "default",
            }),
          })
        : h("span", {
            style: "color:#34d399;font-weight:600",
            text: t("Multimodal Active ({0}/{1}): vision + UI Automation ready.", {
              0: info.providerId,
              1: info.model || "default",
            }),
          });
      routeBox.append(tag);
    });
  };
  refreshBanner();

  const controlProviders: [string, string][] = [
    ["", t("Follow Chat model")],
    ...PROVIDERS.map((p): [string, string] => [p.id, p.name]),
  ];
  let currentCtrlProvider = settings.controlProvider ?? "";
  const controlModelPicker = searchableModelField(
    () => currentCtrlProvider || settings.chatProvider || "anthropic",
    settings.controlModel ?? "",
    t("Follow Chat model"),
    (val) => {
      settings.controlModel = val;
      void save().then(refreshBanner);
    },
    250,
  );

  const snapOut = h("div", { class: "hub-note", style: "margin-top:6px", text: "" });
  const testTree = button(t("Inspect window"), () => {
    snapOut.textContent = t("Reading UI tree…");
    void Bridge.desktopControlSnapshot().then((snap) => {
      if (!snap) {
        snapOut.textContent = t("Could not read foreground window.");
        return;
      }
      const elev = snap.elevated ? t("Elevated (Admin/UAC)") : t("Standard");
      snapOut.textContent = `${snap.windowTitle || "(none)"} · ${elev} · ${snap.nodes.length} controls`;
    });
  }, "", true);

  const mcpBox = h("pre", {
    class: "hub-note",
    style: "margin:8px 0 0;padding:8px 10px;border-radius:8px;background:rgba(255,255,255,0.04);overflow:auto;font-size:11px;line-height:1.4",
    text: t("Loading MCP config…"),
  });
  let cachedMcp = "";
  void Bridge.mcpConfigJson().then((cfg) => {
    cachedMcp = cfg ?? "";
    mcpBox.textContent = cachedMcp || "{}";
  });
  const copyMcp = button(t("Copy MCP config"), () => {
    if (!cachedMcp) return;
    void navigator.clipboard?.writeText(cachedMcp);
    copyMcp.textContent = t("Copied");
    window.setTimeout(() => { copyMcp.textContent = t("Copy MCP config"); }, 1600);
  }, "primary", true);

  return [
    label(t("Desktop access & model gate")),
    card(
      rolesContainer,
      divider(),
      routeBox,
      divider(),
      row(
        t("Computer & MCP provider"),
        t("Optional dedicated provider for Computer Control & MCP; defaults to your Chat provider."),
        select(controlProviders, currentCtrlProvider, (v) => {
          currentCtrlProvider = v;
          settings.controlProvider = v;
          void save().then(refreshBanner);
        }),
      ),
      divider(),
      row(
        t("Computer & MCP model"),
        t("Pick a multimodal vision model for screen control, or leave empty to follow Chat."),
        controlModelPicker,
      ),
      divider(),
      row(
        t("Enable guarded computer control"),
        t("Allows multimodal voice or MCP agents to read UI controls and request clicks/typing."),
        toggle(dc.enabled, (on) => {
          settings.desktopControl = { ...dc, enabled: on };
          void save();
        }),
      ),
      divider(),
      row(
        t("Confirmation gate"),
        t("Auto runs normal browser/editor clicks and typing without prompting (still guards Win+R, Alt+F4, terminals, and passwords); Balanced confirms clicks/typing; Strict confirms every input."),
        segmented<"auto" | "balanced" | "strict">(
          [["auto", t("Auto")], ["balanced", t("Balanced")], ["strict", t("Strict")]],
          dc.mode === "strict" ? "strict" : dc.mode === "auto" ? "auto" : "balanced",
          (mode) => {
            settings.desktopControl = { ...settings.desktopControl, mode };
            void save();
          },
        ),
      ),
      divider(),
      row(
        t("Hide Coucou HUD from captures"),
        t("Applies Windows capture exclusion to Coucou windows so the model sees only your apps."),
        toggle(dc.excludeCoucouWindows, (on) => {
          settings.desktopControl = { ...settings.desktopControl, excludeCoucouWindows: on };
          void save();
        }),
      ),
    ),
    label(t("Safety guardrails & emergency stop")),
    card(
      row(
        t("Physical takeover & UAC guardrail"),
        t("Moving the mouse or double-tapping Esc aborts automation. Admin/UAC windows always require manual control."),
        button(t("Abort active run"), () => void Bridge.desktopControlAbort(), "danger", true),
      ),
      divider(),
      row(t("Foreground UI Automation check"), t("Verify what controls Coucou can read on the active window."), testTree),
      snapOut,
    ),
    label(t("MCP Server (stdio)")),
    card(
      row(t("Expose Coucou tools via stdio MCP"), t("Let Claude Code, Codex, VS Code, or Cursor connect with coucou.exe --mcp."), copyMcp),
      mcpBox,
    ),
  ];
}

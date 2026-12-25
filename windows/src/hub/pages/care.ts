// Dedicated PC Care & Doctor page (DeskDive 1-Click Doctor + OpenUltron PC Care).
// All scans run strictly on-demand (zero background polling).

import { h, clear } from "../../views/dom";
import { t } from "../../i18n/i18n";
import { Bridge, type DoctorReport, type ProcessStat, type StartupItem } from "../../core/bridge";
import type { HubContext, PageId } from "../shell";
import { button, card, divider, label, row, toggle } from "../ui";

export async function carePage(page: HTMLElement, ctx: HubContext) {
  page.append(
    ctx.hero(
      "care",
      t("PC Care & Doctor"),
      t("On-demand system health diagnostics, top memory apps, startup programs and safe temp cleanup."),
    ),
  );

  const boot = await Bridge.boot();
  let settings = boot?.settings ?? null;

  const savePatch = async (patch: Record<string, unknown>) => {
    const fresh = (await Bridge.boot())?.settings ?? settings;
    if (!fresh) return;
    settings = { ...fresh, ...patch };
    await Bridge.saveSettings(settings);
  };

  // ── 1. Startup Scan Preferences ──
  const startupCard = card(
    row(
      t("Startup PC scan"),
      t("Run a single quick vitals check 3 seconds after launch and show a brief Mochi placard (zero polling afterwards)."),
      toggle(settings?.startupScanEnabled !== false, (on) => void savePatch({ startupScanEnabled: on })),
    ),
    divider(),
    row(
      t("Speak startup brief"),
      t("Also read the startup summary aloud when Voice output is turned on."),
      toggle(Boolean(settings?.startupScanSpeak), (on) => void savePatch({ startupScanSpeak: on })),
    ),
  );

  // ── 2. 1-Click System & AI Doctor ──
  const doctorBody = h("div", { style: "padding:10px 14px" },
    h("div", { class: "hub-note", text: t("Click Run Check to verify microphone, STT, Voice ID, AI model, PC control and FFmpeg.") }),
  );
  const runDoctor = button(t("Run Check"), async () => {
    clear(doctorBody);
    doctorBody.append(h("div", { class: "hub-note", text: t("Checking system and AI setup…") }));
    const report: DoctorReport | null = await Bridge.systemDoctor();
    clear(doctorBody);
    if (!report) {
      doctorBody.append(h("div", { class: "hub-note", style: "color:#f87171", text: t("Doctor check failed.") }));
      return;
    }
    for (const c of report.checks) {
      const color = c.status === "ok" ? "#34d399" : c.status === "warn" ? "#fbbf24" : "#f87171";
      const fixBtn = c.fixPage
        ? button(t("Open"), () => ctx.navigate(c.fixPage as PageId), "", true)
        : null;
      doctorBody.append(
        h("div", { style: "display:flex;align-items:center;gap:10px;padding:6px 0;border-bottom:1px solid rgba(255,255,255,.06)" },
          h("span", { style: `width:8px;height:8px;border-radius:50%;flex:0 0 8px;background:${color}` }),
          h("div", { style: "flex:1;min-width:0" },
            h("div", { style: "font-size:12.5px;font-weight:600", text: c.title }),
            h("div", { class: "hub-note", text: c.detail }),
          ),
          fixBtn,
        ),
      );
    }
  }, "primary", true);

  // ── 3. PC Care: Top RAM Processes, Startup Apps, %TEMP% ──
  const procsBox = h("div", { style: "padding:10px 14px" });
  const startupsBox = h("div", { style: "padding:10px 14px" });
  const tempInfo = h("div", { class: "hub-note", text: t("Not scanned yet.") });
  let armedTemp = false;
  const cleanBtn = button(t("Clean old temp files"), async () => {
    if (!armedTemp) {
      armedTemp = true;
      cleanBtn.textContent = t("Confirm cleanup?");
      window.setTimeout(() => {
        armedTemp = false;
        cleanBtn.textContent = t("Clean old temp files");
      }, 3500);
      return;
    }
    armedTemp = false;
    cleanBtn.textContent = t("Cleaning…");
    try {
      const res = await Bridge.pcCareCleanTemp(true);
      tempInfo.textContent = res.message;
    } catch (e) {
      tempInfo.textContent = String(e);
    } finally {
      cleanBtn.textContent = t("Clean old temp files");
    }
  }, "", true);

  async function refreshCare() {
    clear(procsBox);
    clear(startupsBox);
    procsBox.append(h("div", { class: "hub-note", text: t("Scanning…") }));
    const [procs, startups, tempMb] = await Promise.all([
      Bridge.pcCareTopProcesses(8),
      Bridge.pcCareStartupApps(),
      Bridge.pcCareTempSizeMb(),
    ]);
    clear(procsBox);
    const list: ProcessStat[] = procs ?? [];
    if (list.length === 0) {
      procsBox.append(h("div", { class: "hub-note", text: t("No process data available.") }));
    } else {
      for (const p of list) {
        let armedClose = false;
        const closeBtn = button(t("Close"), async () => {
          if (!armedClose) {
            armedClose = true;
            closeBtn.textContent = t("Confirm?");
            window.setTimeout(() => { armedClose = false; closeBtn.textContent = t("Close"); }, 3000);
            return;
          }
          try {
            await Bridge.pcCareCloseProcess(p.pid, p.name, true);
            void refreshCare();
          } catch (e) {
            closeBtn.textContent = t("Blocked");
            closeBtn.title = String(e);
          }
        }, "", true);
        procsBox.append(
          h("div", { style: "display:flex;align-items:center;gap:10px;padding:5px 0;border-bottom:1px solid rgba(255,255,255,.06)" },
            h("span", { style: "flex:1;font-size:12.5px;font-weight:500", text: p.name }),
            h("span", { class: "hub-note", style: "font-variant-numeric:tabular-nums", text: `${p.memoryMb.toFixed(0)} MB` }),
            closeBtn,
          ),
        );
      }
    }

    clear(startupsBox);
    const sList: StartupItem[] = startups ?? [];
    if (sList.length === 0) {
      startupsBox.append(h("div", { class: "hub-note", text: t("No startup entries found.") }));
    } else {
      for (const s of sList) {
        startupsBox.append(
          h("div", { style: "display:flex;align-items:center;gap:10px;padding:4px 0;border-bottom:1px solid rgba(255,255,255,.06)" },
            h("span", { style: "font-size:12.5px;font-weight:500;min-width:140px", text: s.name }),
            h("span", { class: "hub-note", style: "flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap", text: s.source }),
          ),
        );
      }
    }

    tempInfo.textContent = `${t("Estimated temp folder size:")} ${(tempMb ?? 0).toFixed(1)} MB (${t("only files older than 24 h are removed")})`;
  }

  const scanBtn = button(t("Scan PC now"), () => void refreshCare(), "", true);

  page.append(
    label(t("Startup health brief")),
    startupCard,
    label(t("System & AI Doctor")),
    card(
      row(t("1-Click diagnostic check"), t("Checks audio, STT, Voice ID, model routing, Live key, PC control and FFmpeg."), runDoctor),
      divider(),
      doctorBody,
    ),
    label(t("PC Care")),
    card(
      row(t("Temporary files (%TEMP%)"), t("Read-only scan with confirmed cleanup of files older than 24 hours."), h("div", { style: "display:flex;gap:8px" }, scanBtn, cleanBtn)),
      h("div", { style: "padding:0 14px 10px" }, tempInfo),
      divider(),
      h("div", { style: "padding:10px 14px 0;font-size:12px;font-weight:600", text: t("Top memory apps") }),
      procsBox,
      divider(),
      h("div", { style: "padding:10px 14px 0;font-size:12px;font-weight:600", text: t("Startup apps (read-only)") }),
      startupsBox,
    ),
  );
}

// Dedicated Local Voice ID (CAM++ Speaker Verification) trainer page.
// Reuses the 28.2 MB `embedding.onnx` model already pinned for the Notetaker diarizer.
// Embedded inside Onboarding Step 5 via `buildVoiceIdSection()`.

import { h, clear } from "../../views/dom";
import { t } from "../../i18n/i18n";
import { onEvent } from "../../core/bridge";
import { FlowBridge, type VoiceIdStatus } from "../../core/flow";
import type { HubContext } from "../shell";
import { button, card, divider, label, row, toggle } from "../ui";

const PROMPTS = [
  "Hey Minerva, what is my system status right now?",
  "Open my browser and check the weather for today.",
  "Pause the music and start a focus timer.",
];

export async function buildVoiceIdSection(
  ctx: HubContext,
  opts: { compact?: boolean; onUpdate?: () => void } = {},
): Promise<{ el: HTMLElement; dispose: () => void }> {
  const wrap = h("div", { style: "display:flex;flex-direction:column;gap:12px" });
  let recording = false;
  let testing = false;
  let statusMsg = "";
  let testMsg = "";
  let testMatched: boolean | null = null;
  let testScore = 0;
  let liveHint = "";
  let status: VoiceIdStatus = (await FlowBridge.voiceIdStatus()) ?? {
    modelPresent: false,
    modelDownloading: false,
    downloadProgress: 0,
    downloadError: null,
    enrolled: false,
    samplesCount: 0,
    pendingSamples: 0,
    updatedAt: null,
    enabled: false,
    threshold: 0.5,
  };

  const offStatus = await onEvent<VoiceIdStatus>("voice-id-status", (s) => {
    status = s;
    render();
    opts.onUpdate?.();
  });
  const offMatch = await onEvent<{ matched: boolean; score: number }>("coucou://voice-id-event", (ev) => {
    liveHint = ev.matched
      ? `${t("Voice verified")} (${Math.round(ev.score * 100)}%)`
      : `${t("Background voice ignored")} (${Math.round(ev.score * 100)}%)`;
    render();
  });

  function render() {
    clear(wrap);
    const badgeColor = status.enrolled && status.enabled
      ? "#34d399"
      : status.modelPresent
        ? "#fbbf24"
        : "#9ca3af";
    const badgeText = status.enrolled
      ? (status.enabled ? t("Active · Trained ({n}/3)", { n: status.samplesCount }) : t("Trained · Paused"))
      : status.modelPresent
        ? t("Model ready · Not trained")
        : status.modelDownloading
          ? t("Downloading {pct}%…", { pct: Math.round(status.downloadProgress * 100) })
          : t("Not downloaded");

    const topCard = card(
      row(
        t("Voice ID status"),
        t("Only your voiceprint vector is stored locally — raw audio is never saved."),
        h("span", {
          style: `font-size:12px;font-weight:600;color:${badgeColor};padding:4px 10px;border-radius:999px;background:rgba(255,255,255,.06)`,
          text: badgeText,
        }),
      ),
      divider(),
      row(
        t("Require my voice"),
        t("Ignore TV, YouTube, and other speakers when listening for your wake phrase."),
        toggle(Boolean(status.enabled), (on) => {
          void ctx.setPrefs((p) => (p.voiceIdEnabled = on)).then(() => {
            status = { ...status, enabled: on };
            render();
          });
        }),
      ),
    );
    wrap.append(topCard);

    if (!status.modelPresent) {
      const dlBtn = button(
        status.modelDownloading ? t("Downloading…") : t("Download Voice ID (28 MB)"),
        () => {
          if (status.modelDownloading) return;
          void FlowBridge.voiceIdDownloadModel();
        },
        "primary",
      );
      if (status.modelDownloading) dlBtn.setAttribute("disabled", "true");
      wrap.append(
        label(t("Step 1 · Download speaker model")),
        card(
          row(
            t("CAM++ voiceprint model"),
            t("Offline ONNX speaker embedding (28 MB). Reuses the Notetaker model if already installed."),
            dlBtn,
          ),
          status.downloadError
            ? h("div", { class: "hub-note", style: "color:#f87171;padding:6px 14px 10px", text: status.downloadError })
            : null,
        ),
      );
      return;
    }

    const sampleIdx = status.pendingSamples;
    const promptLine = PROMPTS[Math.min(sampleIdx, PROMPTS.length - 1)];
    const recBtn = button(
      recording
        ? t("Listening (3 s)…")
        : status.enrolled && sampleIdx === 0
          ? t("Retrain sample 1/3")
          : t("Record sample {n}/3", { n: sampleIdx + 1 }),
      async () => {
        if (recording || testing) return;
        recording = true;
        statusMsg = t("Speak clearly now…");
        render();
        const res = await FlowBridge.voiceIdRecordSample(ctx.status.prefs.mic || "");
        recording = false;
        if (!res) {
          statusMsg = t("Could not reach microphone.");
        } else if (!res.ok) {
          statusMsg = res.error || t("Sample rejected — try speaking closer.");
        } else if (res.enrolled) {
          statusMsg = t("Voice ID trained and enabled!");
        } else {
          statusMsg = t("Saved sample {n}/3 — record the next phrase.", { n: res.sampleIndex });
        }
        render();
      },
      "primary",
    );
    if (recording || testing) recBtn.setAttribute("disabled", "true");

    const dots = h("div", { style: "display:flex;gap:8px;align-items:center" });
    for (let i = 0; i < 3; i++) {
      const done = status.enrolled ? sampleIdx === 0 || i < sampleIdx : i < sampleIdx;
      dots.append(
        h("span", {
          style: `width:10px;height:10px;border-radius:50%;background:${done ? "#34d399" : "rgba(255,255,255,.16)"}`,
        }),
      );
    }

    const trainCard = card(
      row(
        t("3-Sample voice training"),
        `${t("Say:")} “${promptLine}”`,
        h("div", { style: "display:flex;align-items:center;gap:12px" }, dots, recBtn),
      ),
      statusMsg ? h("div", { class: "hub-note", style: "padding:4px 14px 10px", text: statusMsg }) : null,
    );
    wrap.append(label(t("Train your voice")), trainCard);

    if (!opts.compact || status.enrolled) {
      const thresholdSlider = h("input", {
        type: "range",
        min: "0.35",
        max: "0.70",
        step: "0.02",
        value: String(status.threshold ?? 0.5),
        style: "width:150px",
      }) as HTMLInputElement;
      const thLabel = h("span", {
        class: "hub-note",
        style: "min-width:96px;text-align:right",
        text: thresholdDesc(status.threshold ?? 0.5),
      });
      thresholdSlider.addEventListener("input", () => {
        const val = Number(thresholdSlider.value);
        thLabel.textContent = thresholdDesc(val);
        status = { ...status, threshold: val };
      });
      thresholdSlider.addEventListener("change", () => {
        const val = Number(thresholdSlider.value);
        void ctx.setPrefs((p) => (p.voiceIdThreshold = val));
      });

      const testBtn = button(
        testing ? t("Testing (2.5 s)…") : t("Test my voice"),
        async () => {
          if (testing || recording) return;
          testing = true;
          testMsg = t("Say a short phrase…");
          testMatched = null;
          render();
          const res = await FlowBridge.voiceIdTestSample(ctx.status.prefs.mic || "");
          testing = false;
          if (!res || !res.ok) {
            testMsg = res?.error || t("Test failed.");
            testMatched = false;
          } else {
            testScore = res.score;
            testMatched = res.matched;
            testMsg = res.matched
              ? `${t("Matched your voice")} (${Math.round(res.score * 100)}%)`
              : `${t("Rejected — voice did not match")} (${Math.round(res.score * 100)}%)`;
          }
          render();
        },
        "",
        true,
      );
      if (!status.enrolled || testing || recording) testBtn.setAttribute("disabled", "true");

      const resetBtn = status.enrolled
        ? button(t("Delete voiceprint"), () => {
            void FlowBridge.voiceIdReset().then(() => {
              statusMsg = "";
              testMsg = "";
              testMatched = null;
              render();
            });
          }, "", true)
        : null;

      const scoreBar = testMatched !== null
        ? h("div", {
            style: "margin:0 14px 10px;height:6px;border-radius:999px;background:rgba(255,255,255,.1);overflow:hidden",
          }, h("div", {
            style: `height:100%;width:${Math.round(Math.max(0, Math.min(1, testScore)) * 100)}%;background:${testMatched ? "#34d399" : "#f87171"}`,
          }))
        : null;

      wrap.append(
        label(t("Test & sensitivity")),
        card(
          row(
            t("Match sensitivity"),
            t("Higher values block more background voices but require clearer speech."),
            h("div", { style: "display:flex;align-items:center;gap:8px" }, thresholdSlider, thLabel),
          ),
          divider(),
          row(
            t("Verify your voice"),
            testMsg || liveHint || t("Test against your saved voiceprint or play background speech to confirm rejection."),
            h("div", { style: "display:flex;align-items:center;gap:8px" }, testBtn, resetBtn),
          ),
          scoreBar,
        ),
      );
    }
  }

  render();
  return {
    el: wrap,
    dispose: () => {
      offStatus();
      offMatch();
    },
  };
}

function thresholdDesc(v: number): string {
  if (v <= 0.42) return `${t("Relaxed")} (${v.toFixed(2)})`;
  if (v >= 0.58) return `${t("Strict")} (${v.toFixed(2)})`;
  return `${t("Balanced")} (${v.toFixed(2)})`;
}

export async function voiceIdPage(page: HTMLElement, ctx: HubContext) {
  await ctx.refresh();
  page.append(
    ctx.hero(
      "voiceId",
      t("Voice ID"),
      t("Train Coucou to recognize your voice offline so TV and background voices never trigger commands."),
    ),
  );
  const sec = await buildVoiceIdSection(ctx);
  page.append(sec.el);
  ctx.onLeave = () => sec.dispose();
}

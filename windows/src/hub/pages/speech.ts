// Speech & STT engine configuration: local Parakeet (670 MB), local Whisper
// (Base ~160 MB / Small ~375 MB via sherpa-onnx), or BYOK Cloud STT (0 MB RAM).

import { h, clear } from "../../views/dom";
import { t } from "../../i18n/i18n";
import { Bridge, onEvent } from "../../core/bridge";
import { FlowBridge, type ModelState, type ModelsStatus, type SttBackend } from "../../core/flow";
import type { HubContext } from "../shell";
import { button, card, divider, label, row, select, toggle } from "../ui";

const KEY_STORE = navigator.userAgent.includes("Windows") ? "Windows Credential Manager" : "Secret Service (GNOME Keyring, KWallet)";

function keyEditor(secretKey: string, placeholder: string): HTMLElement {
  const box = h("div", { style: "display:flex;align-items:center;gap:8px" });
  const draw = async () => {
    const present = (await Bridge.secretPresent(secretKey)) ?? false;
    clear(box);
    if (present) {
      box.append(
        h("span", { class: "hub-note", style: "color:var(--hub-green)", text: `✓ ${t("Key saved in the {store}.", { store: KEY_STORE })}` }),
        button(t("Remove"), () => void Bridge.secretClear(secretKey).then(draw), "", true),
      );
      return;
    }
    const input = h("input", {
      class: "hub-input",
      type: "password",
      placeholder,
      autocomplete: "off",
      spellcheck: "false",
      style: "width:210px",
    }) as HTMLInputElement;
    const save = button(t("Save key"), () => {
      const value = input.value.trim();
      if (!value) return;
      void Bridge.secretSet(secretKey, value).then(draw, () => input.classList.add("err"));
    }, "primary", true);
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") save.click();
    });
    box.append(input, save);
  };
  void draw();
  return box;
}

function modelDownloadControl(
  ctx: HubContext,
  kind: "kws" | "parakeet" | "whisper_base" | "whisper_small",
  pick: (m: ModelsStatus) => ModelState | undefined,
): HTMLElement {
  const el = h("div", { style: "display:flex;align-items:center;gap:8px" });
  let confirming = false;
  const draw = (models: ModelsStatus) => {
    clear(el);
    const m = pick(models) ?? { state: "missing" };
    if (m.state === "missing") {
      el.append(button(t("Download"), () => void FlowBridge.downloadKind(kind), "primary"));
    } else if (m.state === "downloading") {
      const bar = h("div", { class: "hub-progress" }, h("i", { style: `width:${Math.round(m.fraction * 100)}%` }));
      el.append(bar, h("span", { class: "hub-note", text: `${Math.round(m.fraction * 100)} %` }));
    } else if (m.state === "failed") {
      el.append(
        h("span", { class: "hub-note", text: m.error, title: m.error, style: "max-width:200px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap" }),
        button(t("Retry"), () => void FlowBridge.downloadKind(kind)),
      );
    } else if (confirming) {
      el.append(
        button(t("Remove"), () => {
          confirming = false;
          void FlowBridge.removeModelsKind(kind);
        }, "danger", true),
        button(t("Cancel"), () => {
          confirming = false;
          draw(ctx.status.models);
        }, "", true),
      );
    } else {
      el.append(
        h("span", { class: "hub-note", style: "color:var(--hub-green)", text: `✓ ${t("Installed")}` }),
        button(t("Remove"), () => {
          confirming = true;
          draw(ctx.status.models);
        }, "", true),
      );
    }
  };
  draw(ctx.status.models);
  void onEvent<ModelsStatus>("speech-models", (models) => {
    if (!el.isConnected) return;
    ctx.status.models = models;
    draw(models);
  });
  return el;
}

export async function speechPage(page: HTMLElement, ctx: HubContext) {
  const status = await ctx.refresh();
  const prefs = status.prefs;
  const backend: SttBackend = prefs.sttBackend ?? "parakeet";

  page.append(ctx.hero("speech", t("Speech & STT"), t("Choose local offline speech models or bring your own transcription API key.")));

  const backendOptions: [SttBackend, string][] = [
    ["parakeet", t("Parakeet Local (25 languages)")],
    ["whisper_base", t("Whisper Base Local (~160 MB)")],
    ["whisper_small", t("Whisper Small Local (~375 MB)")],
    ["openai_api", t("OpenAI Transcribe API (BYOK)")],
    ["groq_api", t("Groq Whisper API (BYOK)")],
    ["custom_stt", t("Custom OpenAI-Compatible STT")],
  ];

  const cloudModels: [string, string][] = backend === "groq_api"
    ? [
        ["whisper-large-v3-turbo", "whisper-large-v3-turbo"],
        ["whisper-large-v3", "whisper-large-v3"],
      ]
    : [
        ["gpt-4o-mini-transcribe", "gpt-4o-mini-transcribe"],
        ["gpt-4o-transcribe", "gpt-4o-transcribe"],
        ["whisper-1", "whisper-1"],
      ];

  const unloadInput = h("input", {
    class: "hub-input",
    type: "number",
    min: "1",
    max: "120",
    step: "1",
    value: String(prefs.voiceModelUnloadMinutes ?? 5),
    style: "width:72px",
  }) as HTMLInputElement;
  unloadInput.disabled = Boolean(prefs.keepVoiceModelInMemory);
  unloadInput.addEventListener("change", () => {
    const mins = Math.max(1, Math.min(120, Math.round(Number(unloadInput.value) || 5)));
    unloadInput.value = String(mins);
    void ctx.setPrefs((p) => (p.voiceModelUnloadMinutes = mins));
  });

  page.append(label(t("Speech engine")));
  const engineCard = card(
    row(
      t("Speech recognition backend"),
      t("Used by Flow dictation, Voice Chat, and Notetaker."),
      select(backendOptions, backend, (v) =>
        void ctx.setPrefs((p) => (p.sttBackend = v)).then(() => ctx.navigate("speech"))),
    ),
  );

  if (backend === "openai_api" || backend === "groq_api" || backend === "custom_stt") {
    const currentModel = prefs.sttCloudModel || (backend === "groq_api" ? "whisper-large-v3-turbo" : "gpt-4o-mini-transcribe");
    if (backend === "custom_stt") {
      const urlInput = h("input", {
        class: "hub-input",
        type: "text",
        value: prefs.sttCustomUrl ?? "",
        placeholder: "http://127.0.0.1:8080/v1/audio/transcriptions",
        style: "width:260px",
      }) as HTMLInputElement;
      urlInput.addEventListener("change", () => {
        void ctx.setPrefs((p) => (p.sttCustomUrl = urlInput.value.trim()));
      });
      engineCard.append(divider(), row(t("STT server URL"), t("OpenAI-compatible /v1/audio/transcriptions endpoint."), urlInput));
    } else {
      engineCard.append(
        divider(),
        row(
          t("Transcription model"),
          null,
          select(cloudModels, currentModel, (m) => void ctx.setPrefs((p) => (p.sttCloudModel = m))),
        ),
      );
    }
    const keyName = backend === "groq_api" ? "groq-api-key" : "stt-api-key";
    const keyTitle = backend === "groq_api" ? t("Groq API key") : t("Dedicated STT key (optional if OpenAI key is set)");
    engineCard.append(divider(), row(keyTitle, t("Stored in your OS credential store."), keyEditor(keyName, "sk-…")));
    engineCard.append(
      h("div", {
        class: "hub-note",
        text: t("Privacy guard: always-on wake word never sends room audio to paid cloud STT; use push-to-talk or Chat voice toggle."),
      }),
    );
  } else {
    engineCard.append(
      divider(),
      row(
        t("Keep voice model in memory"),
        t("Keep the 670 MB model loaded permanently in RAM for zero start delay (uses ~800 MB RAM)."),
        toggle(prefs.keepVoiceModelInMemory ?? false, (on) =>
          void ctx.setPrefs((p) => (p.keepVoiceModelInMemory = on)).then(() => ctx.navigate("speech"))),
      ),
      divider(),
      row(t("Auto-unload model after (minutes)"), t("Frees RAM after inactivity when Keep voice model in memory is off."), unloadInput),
    );
  }
  page.append(engineCard);

  page.append(label(t("Local offline models")));
  page.append(
    card(
      row(
        t("Wake Spotter KWS (~{0} MB)", { 0: status.models.kwsMb ?? 16 }),
        t("Tiny offline streaming wake-word detector (~5 MB on disk, <1% CPU). Recommended over Whisper Base."),
        modelDownloadControl(ctx, "kws", (m) => m.kws),
      ),
      divider(),
      row(
        t("Parakeet TDT 0.6B (~{0} MB)", { 0: status.models.downloadMb }),
        t("Fast NVIDIA model (25 languages) + speaker diarizer. Remove anytime if unused."),
        modelDownloadControl(ctx, "parakeet", (m) => m.parakeet),
      ),
      divider(),
      row(
        t("Whisper Base ONNX (~{0} MB)", { 0: status.models.whisperBaseMb ?? 160 }),
        t("Lightweight 99-language offline Whisper inside sherpa-onnx. Remove anytime if unused."),
        modelDownloadControl(ctx, "whisper_base", (m) => m.whisperBase),
      ),
      divider(),
      row(
        t("Whisper Small ONNX (~{0} MB)", { 0: status.models.whisperSmallMb ?? 375 }),
        t("Higher-accuracy 99-language offline Whisper. Remove anytime if unused."),
        modelDownloadControl(ctx, "whisper_small", (m) => m.whisperSmall),
      ),
    ),
  );
}

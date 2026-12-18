// Voice & Live Engine: always-on local Wake Phrase, Voice Chat transport
// (Standard 2-Tier Rust Router vs Provider-Agnostic Bidirectional Live),
// Eloquent Flow polish provider routing, and speech answer options.

import { h, clear } from "../../views/dom";
import { t } from "../../i18n/i18n";
import { Bridge } from "../../core/bridge";
import { PROVIDERS } from "../../core/providers";
import { FlowBridge, type LiveDriver, type VoiceOutput, type VoiceTransport } from "../../core/flow";
import type { HubContext } from "../shell";
import { button, card, divider, label, modelRolesBanner, row, searchableModelField, segmented, select, toggle } from "../ui";
import { modelsControl } from "./flowsettings";

const ELEVEN = "elevenlabs-api-key";
const LIVE_KEY = "live-api-key";
const KEY_STORE = navigator.userAgent.includes("Windows") ? "Windows Credential Manager" : "Secret Service (GNOME Keyring, KWallet)";

function secretKeyEditor(secretKey: string, placeholder: string): HTMLElement {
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
    const input = h("input", { class: "hub-input", type: "password", placeholder, autocomplete: "off", spellcheck: "false", style: "width:210px" }) as HTMLInputElement;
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

export async function voicePage(page: HTMLElement, ctx: HubContext) {
  const status = await ctx.refresh();
  const prefs = status.prefs;
  page.append(ctx.hero("voice", t("Voice & Live"), t("Use local wake phrases, provider-agnostic Live audio, or offline Eloquent rewriting.")));

  const transport: VoiceTransport = prefs.voiceTransport ?? "standard";
  const driver: LiveDriver = prefs.liveDriver ?? "gemini_live";
  const boot = await Bridge.boot();
  let bootSettings = boot?.settings;
  const activeChatProvider = bootSettings?.chatProvider ?? "anthropic";

  const rolesBannerBox = h("div");
  const routeNote = h("div", { class: "hub-note", text: t("Checking active voice route…") });
  const refreshVoiceBanner = () => {
    if (bootSettings) {
      clear(rolesBannerBox);
      rolesBannerBox.append(modelRolesBanner(bootSettings));
    }
    void FlowBridge.voiceRouteInfo("voice").then((info) => {
      clear(routeNote);
      if (!info) return;
      routeNote.append(
        h("span", {
          style: `color:${info.limitedTextOnly ? "#f7b32b" : "#34d399"};font-weight:600`,
          text: info.limitedTextOnly
            ? t("Active model ({0}/{1}) is text-only: Chat & Voice-to-Chat active, screen capture disabled.", {
                0: info.providerId,
                1: info.model || "default",
              })
            : t("Active model ({0}/{1}) supports vision + voice tools.", {
                0: info.providerId,
                1: info.model || "default",
              }),
        }),
      );
    });
  };
  refreshVoiceBanner();

  if (bootSettings) {
    const voiceProviders: [string, string][] = [
      ["", t("Follow Chat model")],
      ...PROVIDERS.map((p): [string, string] => [p.id, p.name]),
    ];
    let currentVoiceProvider = bootSettings.voiceProvider ?? "";
    const voiceModelPicker = searchableModelField(
      () => currentVoiceProvider || activeChatProvider,
      bootSettings.voiceModel ?? "",
      t("Follow Chat model"),
      (val) => {
        if (!bootSettings) return;
        bootSettings = { ...bootSettings, voiceModel: val };
        void Bridge.saveSettings(bootSettings).then(refreshVoiceBanner);
      },
      250,
    );
    page.append(label(t("Voice brain model")));
    page.append(
      card(
        rolesBannerBox,
        divider(),
        row(
          t("Voice provider"),
          t("Optional dedicated provider for Voice answers; defaults to your Chat provider."),
          select(voiceProviders, currentVoiceProvider, (v) => {
            currentVoiceProvider = v;
            if (!bootSettings) return;
            bootSettings = { ...bootSettings, voiceProvider: v };
            void Bridge.saveSettings(bootSettings).then(refreshVoiceBanner);
          }),
        ),
        divider(),
        row(
          t("Voice model"),
          t("Search and pick a dedicated model for Voice, or leave empty to follow Chat."),
          voiceModelPicker,
        ),
      ),
    );
  }

  // ── Voice Transport & Bidirectional Live ──
  page.append(label(t("Voice transport & Live API")));
  const liveCard = card(
    routeNote,
    divider(),
    row(
      t("Voice engine mode"),
      t("Standard uses your chosen STT + 2-tier Rust router; Live streams real-time audio with barge-in."),
      segmented<VoiceTransport>(
        [["standard", t("Standard (Router)")], ["live", t("Bidirectional Live")]],
        transport,
        (v) => void ctx.setPrefs((p) => (p.voiceTransport = v)).then(() => ctx.navigate("voice")),
      ),
    ),
  );

  if (transport === "live") {
    const drivers: [LiveDriver, string][] = [
      ["gemini_live", t("Gemini Live (Google Free / Paid Key)")],
      ["openai_realtime", t("OpenAI Realtime API (BYOK)")],
      ["custom_ws", t("Custom Realtime WebSocket URL")],
    ];
    const liveModelInput = h("input", {
      class: "hub-input",
      type: "text",
      value: prefs.liveModel ?? (driver === "openai_realtime" ? "gpt-4o-realtime-preview" : "gemini-2.5-flash-native-audio-preview-09-2025"),
      placeholder: "gemini-2.5-flash-native-audio-preview-09-2025",
      style: "width:260px",
    }) as HTMLInputElement;
    liveModelInput.addEventListener("change", () => {
      void ctx.setPrefs((p) => (p.liveModel = liveModelInput.value.trim()));
    });

    const geminiPresets: [string, string][] = [
      ["gemini-2.5-flash-native-audio-preview-09-2025", "Gemini 2.5 Flash Native Audio (09-2025)"],
      ["gemini-2.0-flash-live-001", "Gemini 2.0 Flash Live (001)"],
      ["gemini-2.5-flash-preview-native-audio-dialog", "Gemini 2.5 Flash Native Audio Dialog"],
    ];
    const presetSel = driver === "gemini_live"
      ? select(
          geminiPresets,
          geminiPresets.some(([id]) => id === liveModelInput.value) ? liveModelInput.value : geminiPresets[0][0],
          (val) => {
            liveModelInput.value = val;
            void ctx.setPrefs((p) => (p.liveModel = val));
          },
        )
      : null;

    liveCard.append(
      divider(),
      row(t("Bidirectional Live driver"), t("Not locked to a single vendor: bring any Gemini Live, OpenAI Realtime, or custom WebSocket server."), select(drivers, driver, (d) =>
        void ctx.setPrefs((p) => {
          p.liveDriver = d;
          if (d === "openai_realtime" && (!p.liveModel || p.liveModel.includes("gemini"))) {
            p.liveModel = "gpt-4o-realtime-preview";
          } else if (d === "gemini_live" && (!p.liveModel || p.liveModel.includes("gpt-4o"))) {
            p.liveModel = "gemini-2.5-flash-native-audio-preview-09-2025";
          }
        }).then(() => ctx.navigate("voice")))),
      ...(presetSel ? [divider(), row(t("Google Live preset"), t("Pick a supported Gemini Live model ID or enter a custom one below."), presetSel)] : []),
      divider(),
      row(t("Live model"), null, liveModelInput),
    );
    if (driver === "custom_ws") {
      const wsInput = h("input", {
        class: "hub-input",
        type: "text",
        value: prefs.liveCustomUrl ?? "",
        placeholder: "wss://localhost:8080/realtime",
        style: "width:260px",
      }) as HTMLInputElement;
      wsInput.addEventListener("change", () => {
        void ctx.setPrefs((p) => (p.liveCustomUrl = wsInput.value.trim()));
      });
      liveCard.append(divider(), row(t("Custom WebSocket URL"), t("Supports ws://localhost or wss:// endpoints."), wsInput));
    }
    liveCard.append(
      divider(),
      row(t("Dedicated Live API key (optional)"), t("Overrides your Google/OpenAI chat key when set."), secretKeyEditor(LIVE_KEY, "AIza… / sk-…")),
      divider(),
      row(t("Share screen frames in Live session"), t("Opt-in: only sent on multimodal models when Chat Live is active."), toggle(Boolean(prefs.liveScreenShare), (on) =>
        void ctx.setPrefs((p) => (p.liveScreenShare = on)))),
      h("div", { class: "hub-note", text: t("Privacy guard: Live mode turns off always-on wake word, runs only via the Chat mic button, and disconnects after 120 s of silence.") }),
    );
  }
  page.append(liveCard);

  // ── Eloquent Flow Cleanup & 2-Tier Command Router ──
  const cleanupProviders: [string, string][] = [
    ["", t("Follow active Chat provider")],
    ["ollama", "Ollama (Local Gemma / Qwen)"],
    ["lmstudio", "LM Studio (Local)"],
    ["google", "Google Gemini"],
    ["openrouter", "OpenRouter"],
    ["openai", "OpenAI"],
    ["anthropic", "Anthropic (Claude)"],
  ];
  let currentCleanupProvider = prefs.cleanupProvider ?? "";
  const cleanupModelInput = searchableModelField(
    () => currentCleanupProvider || activeChatProvider,
    prefs.cleanupModel ?? "",
    "gemma3:4b",
    (val) => {
      void ctx.setPrefs((p) => (p.cleanupModel = val));
    },
    250,
  );

  const routerFastInput = searchableModelField(
    () => bootSettings?.voiceProvider || activeChatProvider,
    prefs.routerFastModel ?? "",
    t("Optional fast model override"),
    (val) => {
      void ctx.setPrefs((p) => (p.routerFastModel = val));
    },
    250,
  );

  page.append(label(t("Eloquent Polish & 2-Tier Router")));
  page.append(
    card(
      row(
        t("Dictation polish provider"),
        t("Runs offline Eloquent clean-up (or uses your BYOK key) when Flow Clean-up is enabled."),
        select(cleanupProviders, currentCleanupProvider, (v) => {
          currentCleanupProvider = v;
          void ctx.setPrefs((p) => (p.cleanupProvider = v));
        }),
      ),
      divider(),
      row(t("Polish / Eloquent model override"), t("E.g. gemma3:4b on Ollama for zero-cost offline prose cleanup."), cleanupModelInput),
      divider(),
      row(t("Fast voice router model (optional)"), t("Overrides heavy reasoning models like Nemotron Ultra for snappy voice replies."), routerFastInput),
    ),
  );

  // ── Wake Phrase & Local Microphone ──
  const wakeInput = h("input", {
    class: "hub-input",
    type: "text",
    value: prefs.wakePhrase || "Minerva",
    placeholder: "Minerva",
    style: "width:180px",
  }) as HTMLInputElement;
  const saveWake = () => {
    const val = wakeInput.value.trim() || "Minerva";
    wakeInput.value = val;
    void ctx.setPrefs((p) => (p.wakePhrase = val));
  };
  wakeInput.addEventListener("change", saveWake);
  wakeInput.addEventListener("blur", saveWake);

  const sensInput = h("input", {
    type: "range",
    min: "0.1",
    max: "1.0",
    step: "0.05",
    value: String(prefs.wakeSensitivity ?? 0.5),
    style: "width:140px",
  }) as HTMLInputElement;
  sensInput.addEventListener("change", () => {
    const v = Math.max(0.1, Math.min(1.0, Number(sensInput.value) || 0.5));
    void ctx.setPrefs((p) => (p.wakeSensitivity = v));
  });

  const micSelect = h("select", { class: "hub-select" }) as HTMLSelectElement;
  micSelect.append(h("option", { value: "", text: t("System default microphone") }));
  for (const m of status.mics ?? []) {
    micSelect.append(h("option", { value: m.name, text: m.name }));
  }
  micSelect.value = prefs.mic || "";
  micSelect.addEventListener("change", () => {
    void ctx.setPrefs((p) => (p.mic = micSelect.value)).then(() => ctx.navigate("voice"));
  });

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

  const localSttReady = status.models.parakeet.state === "ready" || status.models.whisperBase?.state === "ready" || status.models.whisperSmall?.state === "ready";
  page.append(label(t("Listening")));
  const main = card(
    row(t("Listen for « Wake Phrase »"), t("Requires a local offline model (Parakeet/Whisper) and Standard mode for privacy."),
      toggle(prefs.voice, (on) => void ctx.setPrefs((p) => (p.voice = on)).then(() => ctx.navigate("voice")))),
    divider(),
    row(t("Wake phrase"), t("Custom words Coucou listens for to wake locally."), wakeInput),
    divider(),
    row(t("Wake sensitivity"), t("Higher values pick up quieter speech faster."), sensInput),
    divider(),
    row(t("Voice microphone"), t("Input device used while listening for voice commands."), micSelect),
    divider(),
    row(t("Local model"), t("Download Parakeet or Whisper in Speech & STT."), modelsControl(ctx, () => ctx.navigate("voice"))),
    divider(),
    row(t("Keep voice model in memory"), t("Keep the 670 MB model loaded permanently in RAM for zero start delay (uses ~800 MB RAM)."),
      toggle(prefs.keepVoiceModelInMemory ?? false, (on) => void ctx.setPrefs((p) => (p.keepVoiceModelInMemory = on)).then(() => ctx.navigate("voice")))),
    divider(),
    row(t("Auto-unload model after (minutes)"), t("Frees RAM after inactivity when Keep voice model in memory is off."), unloadInput),
  );
  if (prefs.voice && transport === "live") {
    main.append(h("div", { class: "hub-warn", text: t("Always-on wake listening is paused while Bidirectional Live mode is selected.") }));
  } else if (prefs.voice && !(status.hasVoiceKey ?? status.hasClaudeKey)) {
    main.append(h("div", { class: "hub-warn", text: t("Add an AI provider key or connect Ollama in Notch → Chat.") }));
  } else if (prefs.voice && !localSttReady) {
    main.append(h("div", { class: "hub-warn", text: t("Download Parakeet or Whisper in Voice & AI → Speech & STT first.") }));
  }
  page.append(main);

  page.append(label(t("Answers")));
  const outputs: [VoiceOutput, string][] = [["system", t("System voice")], ["elevenlabs", "ElevenLabs"], ["off", t("Text only")]];
  const answers = card(
    row(t("Coucou answers out loud"), null, segmented(outputs, prefs.voiceOutput, (v) => void ctx.setPrefs((p) => (p.voiceOutput = v)).then(() => ctx.navigate("voice")))),
  );
  if (prefs.voiceOutput === "elevenlabs") {
    answers.append(
      divider(),
      row(t("Voice"), null, segmented([["female", t("Female")], ["male", t("Male")]], prefs.voiceGender, (g) => void ctx.setPrefs((p) => (p.voiceGender = g)))),
      divider(),
      row(t("ElevenLabs key"), null, secretKeyEditor(ELEVEN, t("ElevenLabs key"))),
    );
  }
  page.append(answers);
}


// Voice & Live Engine: always-on local Wake Phrase, Voice Chat transport
// (Standard 2-Tier Rust Router vs Provider-Agnostic Bidirectional Live),
// Eloquent Flow polish provider routing, and speech answer options.

import { h, clear } from "../../views/dom";
import { t } from "../../i18n/i18n";
import { Bridge } from "../../core/bridge";
import { PROVIDERS, providerDef } from "../../core/providers";
import { FlowBridge, type LiveDriver, type VoiceOutput, type VoiceTransport } from "../../core/flow";
import type { HubContext } from "../shell";
import { activeRoleBadge, button, card, divider, invalidateModelCache, label, row, searchableModelField, segmented, select, toggle } from "../ui";
import { modelsControl } from "./flowsettings";

const ELEVEN = "elevenlabs-api-key";
const LIVE_KEY = "live-api-key";
const KEY_STORE = navigator.userAgent.includes("Windows") ? "Windows Credential Manager" : "Secret Service (GNOME Keyring, KWallet)";

function secretKeyEditor(secretKey: string, placeholder: string, onChanged?: () => void): HTMLElement {
  const box = h("div", { style: "display:flex;align-items:center;gap:8px" });
  const draw = async () => {
    const present = (await Bridge.secretPresent(secretKey)) ?? false;
    clear(box);
    if (present) {
      box.append(
        h("span", { class: "hub-note", style: "color:var(--hub-green)", text: `✓ ${t("Key saved in the {store}.", { store: KEY_STORE })}` }),
        button(t("Remove"), () => void Bridge.secretClear(secretKey).then(() => { onChanged?.(); return draw(); }), "", true),
      );
      return;
    }
    const input = h("input", { class: "hub-input", type: "password", placeholder, autocomplete: "off", spellcheck: "false", style: "width:210px" }) as HTMLInputElement;
    const save = button(t("Save key"), () => {
      const value = input.value.trim();
      if (!value) return;
      void Bridge.secretSet(secretKey, value).then(() => { onChanged?.(); return draw(); }, () => input.classList.add("err"));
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

  const saveVoiceSettings = async (patch: { voiceProvider?: string; voiceModel?: string }) => {
    const fresh = (await Bridge.boot())?.settings ?? bootSettings;
    if (!fresh) return;
    bootSettings = { ...fresh, ...patch };
    await Bridge.saveSettings(bootSettings);
  };

  const rolesBannerBox = h("div");
  const routeNote = h("div");
  const voiceKeyBox = h("div");

  const refreshVoiceBanner = () => {
    void FlowBridge.voiceRouteInfo("voice").then((info) => {
      clear(rolesBannerBox);
      clear(routeNote);
      if (!info) return;
      const pName = providerDef(info.providerId).name;
      const mName = info.model || "default";
      const note = info.usedFallback
        ? (info.fallbackReason ?? t("Fallback active"))
        : info.limitedTextOnly
          ? t("Text-only")
          : t("Multimodal");
      rolesBannerBox.append(
        activeRoleBadge(
          t("Active Voice model"),
          pName,
          mName,
          note,
          info.usedFallback || info.limitedTextOnly ? "warn" : "ok",
        ),
      );
      if (transport === "live") {
        const driverName = driver === "openai_realtime"
          ? "OpenAI Realtime"
          : driver === "custom_ws"
            ? "Custom WebSocket"
            : "Google Gemini Live";
        const liveModelName = prefs.liveModel || (driver === "openai_realtime" ? "gpt-4o-realtime-preview" : "gemini-2.5-flash-native-audio-preview-09-2025");
        routeNote.append(activeRoleBadge(t("Active Live model"), driverName, liveModelName, t("Bidirectional Live"), "ok"));
      } else {
        routeNote.append(
          activeRoleBadge(
            t("Active Standard model"),
            pName,
            mName,
            info.limitedTextOnly ? t("Text-only") : t("Multimodal"),
            info.limitedTextOnly ? "warn" : "ok",
          ),
        );
      }
    });
  };
  refreshVoiceBanner();

  if (bootSettings) {
    const voiceProviders: [string, string][] = [
      ["", t("Follow Chat model")],
      ...PROVIDERS.map((p): [string, string] => [p.id, p.name]),
    ];
    let currentVoiceProvider = bootSettings.voiceProvider ?? "";
    const renderVoiceKeyRow = () => {
      clear(voiceKeyBox);
      if (!currentVoiceProvider) return;
      const pDef = providerDef(currentVoiceProvider);
      if (!pDef.key) return;
      const ed = secretKeyEditor(pDef.key, t("Optional API key for {name}", { name: pDef.name }), () => {
        invalidateModelCache(pDef.id);
        refreshVoiceBanner();
      });
      voiceKeyBox.append(
        divider(),
        row(
          t("{name} API key", { name: pDef.name }),
          t("Optional key stored in the system keychain for this Voice provider."),
          ed,
        ),
      );
    };
    renderVoiceKeyRow();

    const voiceModelPicker = searchableModelField(
      () => currentVoiceProvider || activeChatProvider,
      bootSettings.voiceModel ?? "",
      t("Follow Chat model"),
      (val) => {
        void saveVoiceSettings({ voiceModel: val }).then(refreshVoiceBanner);
      },
      250,
    );
    page.append(label(t("Voice brain model")));
    const perRoleBox = h("div", { style: "display:flex;flex-direction:column;gap:0" });
    const drawPerRole = () => {
      clear(perRoleBox);
      if (bootSettings?.useSingleModel !== false) {
        perRoleBox.append(
          divider(),
          h("div", {
            class: "hub-note",
            style: "padding:10px 14px",
            text: t("Sharing your Chat model across Voice and Computer & MCP. Turn off the switch above to pick separate models per role."),
          }),
        );
        return;
      }
      perRoleBox.append(
        divider(),
        row(
          t("Voice provider"),
          t("Optional dedicated provider for Voice answers; defaults to your Chat provider."),
          select(voiceProviders, currentVoiceProvider, (v) => {
            currentVoiceProvider = v;
            renderVoiceKeyRow();
            void saveVoiceSettings({ voiceProvider: v }).then(refreshVoiceBanner);
          }),
        ),
        voiceKeyBox,
        divider(),
        row(
          t("Voice model"),
          t("Search and pick a dedicated model for Voice, or leave empty to follow Chat."),
          voiceModelPicker,
        ),
      );
    };
    drawPerRole();
    page.append(
      card(
        rolesBannerBox,
        divider(),
        row(
          t("Use one shared model everywhere"),
          t("Use the same active Chat model for Standard Voice and Computer & MCP (like DeskDive)."),
          toggle(bootSettings.useSingleModel !== false, (on) => {
            if (!bootSettings) return;
            bootSettings = { ...bootSettings, useSingleModel: on };
            void Bridge.saveSettings(bootSettings).then(() => {
              drawPerRole();
              refreshVoiceBanner();
            });
          }),
        ),
        perRoleBox,
      ),
    );
    page.append(
      card(
        row(
          t("Voice ID (speaker filter)"),
          t("Train your voice offline so background voices and TV never trigger commands."),
          button(t("Open Voice ID…"), () => ctx.navigate("voiceId"), "", true),
        ),
      ),
    );
  }

  // ── Voice Transport & Bidirectional Live ──
  page.append(label(t("Voice transport & Live API")));
  const activeProvDef = providerDef(activeChatProvider);
  const autoPresetMsg = h("div", { class: "hub-note", style: "padding:4px 14px 8px;color:#34d399;display:none" });
  const autoPresetLabel = activeChatProvider === "google"
    ? t("Use Gemini Live (Google)")
    : activeChatProvider === "openai"
      ? t("Use OpenAI Realtime")
      : t("Auto-configure for {name}", { name: activeProvDef.name });
  const autoPresetBtn = button(autoPresetLabel, () => {
    void FlowBridge.voiceApplyRecommended(activeChatProvider).then((res) => {
      if (!res) return;
      autoPresetMsg.style.display = "";
      autoPresetMsg.textContent = res.message;
      window.setTimeout(() => ctx.navigate("voice"), 650);
    });
  }, "primary", true);

  const hybridActive = transport === "live"
    && bootSettings?.useSingleModel === false
    && Boolean(bootSettings?.controlProvider || bootSettings?.controlModel);
  const modeHint = transport === "live"
    ? (hybridActive
      ? t("Hybrid Split active: Live handles fluent voice & quick actions, and delegates complex GUI tasks to your Computer & MCP model.")
      : t("Unified Live active: one WebSocket powers fluent voice, capped JPEG vision and desktop actions (DeskDive style)."))
    : t("Standard mode: STT → Brain → TTS (best for Claude, OpenRouter, Ollama & local models).");

  const liveCard = card(
    routeNote,
    divider(),
    row(
      t("One-click provider preset"),
      modeHint,
      autoPresetBtn,
    ),
    autoPresetMsg,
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
      ["__custom__", t("Custom model ID")],
    ];
    const presetSel = driver === "gemini_live"
      ? select(
          geminiPresets,
          geminiPresets.some(([id]) => id === liveModelInput.value) ? liveModelInput.value : "__custom__",
          (val) => {
            if (val === "__custom__") return;
            liveModelInput.value = val;
            void ctx.setPrefs((p) => (p.liveModel = val)).then(refreshVoiceBanner);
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

  const localSttReady = status.models.kws?.state === "ready" || status.models.parakeet.state === "ready" || status.models.whisperBase?.state === "ready" || status.models.whisperSmall?.state === "ready";
  page.append(label(t("Listening")));
  const main = card(
    row(t("Listen for « Wake Phrase »"), t("Requires a local offline model (Parakeet/Whisper) and Standard mode for privacy."),
      toggle(prefs.voice, (on) => void ctx.setPrefs((p) => (p.voice = on)).then(() => ctx.navigate("voice")))),
    divider(),
    row(t("Wake phrase"), t("Custom words Coucou listens for to wake locally."), wakeInput),
    divider(),
    row(t("Speech language"), t("Locks Live transcription to avoid random foreign scripts on noise."), select(
      [
        ["en_hi", t("English & Hindi (India)")],
        ["hi", t("Hindi")],
        ["en_in", t("English (India)")],
        ["en", t("English (US)")],
        ["auto", t("Unrestricted auto-detect")],
      ],
      prefs.sttLanguage ?? "en_hi",
      (v) => void ctx.setPrefs((p) => (p.sttLanguage = v as "en_hi" | "hi" | "en_in" | "en" | "auto")),
    )),
    divider(),
    row(
      t("Echo cancellation gate"),
      t("Keep ON for speakers so Coucou doesn't hear itself. Turn OFF when using headphones for smoother interruption (barge-in)."),
      toggle(prefs.echoGate ?? true, (on) => void ctx.setPrefs((p) => (p.echoGate = on))),
    ),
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
    const instantLiveBtn = button(t("Switch to Instant Live (Recommended)"), () => {
      void (async () => {
        await ctx.setPrefs((p) => {
          p.voice = false;
          p.liveScreenShare = true;
          p.voiceIdEnabled = false;
        });
        const fresh = (await Bridge.boot())?.settings ?? bootSettings;
        if (fresh) {
          await Bridge.saveSettings({
            ...fresh,
            startupScanSpeak: false,
            desktopControl: {
              ...fresh.desktopControl,
              excludeCoucouWindows: true,
            },
          });
        }
        ctx.navigate("voice");
      })();
    }, "primary", true);
    main.append(
      h("div", {
        class: "hub-warn",
        style: "display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap",
      },
        h("span", {
          text: t("Always-on Whisper wake is running alongside Live mode, which adds noise hallucinations and delays responses. Press ● directly for instant Live audio instead."),
        }),
        instantLiveBtn,
      ),
    );
  } else if (prefs.voice && !(status.hasVoiceKey ?? status.hasClaudeKey) && transport !== "live") {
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


// First-run 6-step Setup Walkthrough for the Desktop Companion:
// 1. Welcome & character  2. Speech & Mic  3. AI Providers & Role Models
// 4. Wake Phrase & Language  5. PC Control & Safety  6. Summary & Finish

import { h, clear } from "../../views/dom";
import { t } from "../../i18n/i18n";
import { Bridge, onEvent } from "../../core/bridge";
import { FlowBridge, type LiveDriver, type VoiceTransport } from "../../core/flow";
import { PROVIDERS, activeModel, providerDef, withModel } from "../../core/providers";
import type { HubContext } from "../shell";
import { activeRoleBadge, button, card, divider, invalidateModelCache, label, row, searchableModelField, segmented, select, toggle } from "../ui";
import { modelsControl } from "./flowsettings";
import { buildVoiceIdSection } from "./voice_id";

const TOTAL_STEPS = 7;

const CLOUD_PROVIDERS = [
  { id: "anthropic" as const, name: "Anthropic (Claude)", placeholder: "sk-ant-…" },
  { id: "google" as const, name: "Google AI", placeholder: "AIza…" },
  { id: "openai" as const, name: "OpenAI", placeholder: "sk-…" },
  { id: "openrouter" as const, name: "OpenRouter", placeholder: "sk-or-…" },
];

export async function onboardingPage(page: HTMLElement, ctx: HubContext) {
  let step = 0;
  let wakeHeard = "";
  let offWake: (() => void) | null = null;
  let singleModelMode = true;
  let micLevel = 0;
  let micStream: MediaStream | null = null;
  let micTimer: number | null = null;
  let disposeVoiceId: (() => void) | null = null;

  const stopMicMeter = () => {
    if (micTimer !== null) {
      window.clearInterval(micTimer);
      micTimer = null;
    }
    if (micStream) {
      micStream.getTracks().forEach((tr) => tr.stop());
      micStream = null;
    }
    micLevel = 0;
  };

  ctx.onLeave = () => {
    offWake?.();
    offWake = null;
    disposeVoiceId?.();
    disposeVoiceId = null;
    stopMicMeter();
  };

  const unlistenWake = await onEvent<{ phrase?: string; heard?: string }>("coucou://wake-word-detected", (ev) => {
    wakeHeard = ev?.heard || ev?.phrase || "OK";
    if (step === 3) draw();
  });
  offWake = unlistenWake;

  const body = h("div", { style: "display:flex;flex-direction:column;gap:14px" });
  const stepper = h("div", { style: "display:flex;flex-wrap:wrap;gap:6px;margin-bottom:4px" });
  const navBar = h("div", { style: "display:flex;align-items:center;justify-content:space-between;gap:10px;margin-top:8px" });

  page.append(
    ctx.hero("onboarding", t("Setup Walkthrough"), t("Configure your voice companion, AI providers, and safety rules in a minute.")),
    stepper,
    body,
    navBar,
  );

  const stepTitles = [
    () => t("1. Welcome"),
    () => t("2. Speech & Mic"),
    () => t("3. AI Models"),
    () => t("4. Wake Phrase"),
    () => t("5. Voice ID"),
    () => t("6. PC Control"),
    () => t("7. Ready"),
  ];

  async function loadSettings() {
    return (await Bridge.boot())?.settings ?? null;
  }

  async function patchSettings(patch: Record<string, unknown>) {
    const latest = await loadSettings();
    if (!latest) return null;
    const next = { ...latest, ...patch };
    await Bridge.saveSettings(next);
    return next;
  }

  function renderStepper() {
    clear(stepper);
    for (let i = 0; i < TOTAL_STEPS; i++) {
      const active = i === step;
      const done = i < step;
      const chip = h("button", {
        type: "button",
        style: [
          "padding:5px 10px",
          "border-radius:999px",
          "font-size:11.5px",
          "border:1px solid var(--hairline)",
          "cursor:pointer",
          active ? "background:var(--accent, #6467f2);color:#fff;font-weight:600" : done ? "background:rgba(52,211,153,.14);color:#34d399" : "background:rgba(255,255,255,.04);color:var(--dim)",
        ].join(";"),
        text: stepTitles[i](),
        onclick: () => {
          stopMicMeter();
          step = i;
          void draw();
        },
      });
      stepper.append(chip);
    }
  }

  function renderNav() {
    clear(navBar);
    const left = h("div", { style: "display:flex;gap:8px" });
    if (step > 0) {
      left.append(button(t("Back"), () => {
        stopMicMeter();
        step--;
        void draw();
      }));
    }
    left.append(button(t("Skip for now"), () => {
      stopMicMeter();
      void patchSettings({ onboardingCompleted: true }).then(() => ctx.navigate("voice"));
    }));

    const right = h("div", { style: "display:flex;gap:8px" });
    if (step < TOTAL_STEPS - 1) {
      right.append(button(t("Next"), () => {
        stopMicMeter();
        step++;
        void draw();
      }, "primary"));
    } else {
      right.append(button(t("Finish & Start Companion"), () => {
        stopMicMeter();
        void patchSettings({ onboardingCompleted: true }).then(() => ctx.navigate("voice"));
      }, "primary"));
    }
    navBar.append(left, right);
  }

  async function draw() {
    renderStepper();
    renderNav();
    clear(body);
    const status = await ctx.refresh();
    const prefs = status.prefs;
    const settings = await loadSettings();
    if (!settings) return;

    if (step === 0) {
      body.append(
        label(t("Choose your companion look")),
        card(
          row(
            t("Character"),
            t("Pick the animated companion living at the top of your screen."),
            segmented<"mochi" | "visor">(
              [["mochi", "Mochi"], ["visor", "Visor"]],
              settings.botCharacter === "visor" ? "visor" : "mochi",
              (v) => void patchSettings({ botCharacter: v }),
            ),
          ),
          divider(),
          row(
            t("ASCII Terminal Theme"),
            t("Optional square terminal styling and ASCII companion."),
            toggle(Boolean(settings.terminalTheme), (on) => void patchSettings({ terminalTheme: on })),
          ),
        ),
        card(
          h("div", { class: "hub-note", text: t("This guide helps you turn on speech recognition, connect your AI keys, test your wake phrase, and choose how freely the companion can control your PC.") }),
        ),
      );
      return;
    }

    if (step === 1) {
      const micSelect = h("select", { class: "hub-select" }) as HTMLSelectElement;
      micSelect.append(h("option", { value: "", text: t("System default microphone") }));
      for (const m of status.mics ?? []) {
        micSelect.append(h("option", { value: m.name, text: m.name }));
      }
      micSelect.value = prefs.mic || "";
      micSelect.addEventListener("change", () => {
        void ctx.setPrefs((p) => (p.mic = micSelect.value));
      });

      const meterFill = h("div", { style: "height:100%;width:0%;background:#34d399;border-radius:999px;transition:width .08s linear" });
      const meterBar = h("div", { style: "height:8px;width:160px;border-radius:999px;background:rgba(255,255,255,.1);overflow:hidden" }, meterFill);
      const testMicBtn = button(t("Test mic"), async () => {
        if (micTimer !== null) {
          stopMicMeter();
          testMicBtn.textContent = t("Test mic");
          meterFill.style.width = "0%";
          return;
        }
        try {
          micStream = await navigator.mediaDevices.getUserMedia({ audio: true });
          const ac = new AudioContext();
          const src = ac.createMediaStreamSource(micStream);
          const analyser = ac.createAnalyser();
          analyser.fftSize = 256;
          src.connect(analyser);
          const buf = new Uint8Array(analyser.frequencyBinCount);
          testMicBtn.textContent = t("Stop test");
          micTimer = window.setInterval(() => {
            analyser.getByteTimeDomainData(buf);
            let sum = 0;
            for (const b of buf) {
              const v = (b - 128) / 128;
              sum += v * v;
            }
            micLevel = Math.min(1, Math.sqrt(sum / buf.length) * 4);
            meterFill.style.width = `${Math.round(micLevel * 100)}%`;
          }, 80);
        } catch {
          testMicBtn.textContent = t("Mic blocked");
        }
      });

      body.append(
        label(t("Offline speech recognition & microphone")),
        card(
          row(
            t("Local model"),
            t("Parakeet is fast for English/EU; Whisper Small is best for Hindi & Hinglish."),
            modelsControl(ctx, () => void draw()),
          ),
          divider(),
          row(t("Voice microphone"), t("Choose the microphone used for wake phrase and live voice."), micSelect),
          divider(),
          row(t("Microphone level check"), t("Speak normally to confirm your mic signal is reaching the app."), h("div", { style: "display:flex;align-items:center;gap:10px" }, meterBar, testMicBtn)),
        ),
      );
      return;
    }

    if (step === 2) {
      const keyRows = h("div", { style: "display:flex;flex-direction:column;gap:10px" });
      for (const cp of CLOUD_PROVIDERS) {
        const pDef = providerDef(cp.id);
        const keyName = pDef.key!;
        const present = (await Bridge.secretPresent(keyName)) ?? false;
        const input = h("input", {
          class: "hub-input",
          type: "password",
          placeholder: present ? t("(stored)") : cp.placeholder,
          style: "flex:1;min-width:140px",
        }) as HTMLInputElement;
        const statusDot = h("span", {
          class: "hub-note",
          style: `color:${present ? "#34d399" : "var(--dim)"};min-width:60px;text-align:right`,
          text: present ? t("Saved") : t("Not set"),
        });
        const saveBtn = button(t("Save"), () => {
          const val = input.value.trim();
          if (!val) return;
          void Bridge.secretSet(keyName, val).then(() => {
            invalidateModelCache(cp.id);
            void draw();
          });
        }, "primary", true);
        const rmBtn = present ? button(t("Remove"), () => {
          void Bridge.secretClear(keyName).then(() => {
            invalidateModelCache(cp.id);
            void draw();
          });
        }, "", true) : null;
        keyRows.append(
          h("div", { style: "display:flex;align-items:center;gap:8px;flex-wrap:wrap" },
            h("span", { style: "min-width:130px;font-weight:600;font-size:12.5px", text: cp.name }),
            input,
            saveBtn,
            rmBtn,
            statusDot,
          ),
        );
      }

      const activeChatProv = providerDef(settings.chatProvider ?? "anthropic");
      const chatPicker = searchableModelField(
        () => settings.chatProvider ?? "anthropic",
        activeModel(settings),
        activeChatProv.defaultModel || t("Search models…"),
        (val) => {
          const next = withModel(settings, settings.chatProvider ?? "anthropic", val);
          const patch: Record<string, unknown> = { model: next.model, chatModels: next.chatModels };
          if (singleModelMode) {
            patch.voiceProvider = "";
            patch.voiceModel = "";
            patch.controlProvider = "";
            patch.controlModel = "";
          }
          void patchSettings(patch).then(() => void draw());
        },
        250,
      );

      const provSelect = select(
        PROVIDERS.map((p): [string, string] => [p.id, p.name]),
        settings.chatProvider ?? "anthropic",
        (v) => void patchSettings({ chatProvider: v }).then(() => void draw()),
      );

      body.append(
        label(t("Connect your AI providers & models")),
        card(
          activeRoleBadge(t("Active Chat model"), activeChatProv.name, activeModel(settings)),
          divider(),
          keyRows,
          divider(),
          row(t("Primary provider"), t("Pick which connected provider answers by default."), provSelect),
          divider(),
          row(t("Primary model"), t("Use Browse or type a model ID."), chatPicker),
          divider(),
          row(
            t("Use this model for Chat, Voice & PC Control"),
            t("Turn off if you want to assign different models for Voice or Computer & MCP later."),
            toggle(singleModelMode, (on) => {
              singleModelMode = on;
              if (on) {
                void patchSettings({ voiceProvider: "", voiceModel: "", controlProvider: "", controlModel: "" }).then(() => void draw());
              } else {
                void draw();
              }
            }),
          ),
        ),
      );
      return;
    }

    if (step === 3) {
      const transport: VoiceTransport = prefs.voiceTransport ?? "standard";
      const driver: LiveDriver = prefs.liveDriver ?? "gemini_live";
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
        wakeHeard = "";
        void ctx.setPrefs((p) => (p.wakePhrase = val));
      };
      wakeInput.addEventListener("change", saveWake);
      wakeInput.addEventListener("blur", saveWake);

      const langSel = select(
        [
          ["en_hi", t("English & Hindi (India)")],
          ["hi", t("Hindi")],
          ["en_in", t("English (India)")],
          ["en", t("English (US)")],
          ["auto", t("Unrestricted auto-detect")],
        ],
        prefs.sttLanguage ?? "en_hi",
        (v) => void ctx.setPrefs((p) => (p.sttLanguage = v as "en_hi" | "hi" | "en_in" | "en" | "auto")),
      );

      const liveCard = card(
        row(
          t("Listen for « Wake Phrase »"),
          t("Keep local wake listening active so your companion responds hands-free."),
          toggle(prefs.voice, (on) => void ctx.setPrefs((p) => (p.voice = on)).then(() => void draw())),
        ),
        divider(),
        row(t("Wake phrase"), t("Any name you want (default: Minerva)."), wakeInput),
        divider(),
        row(t("Speech language"), t("Locks Live transcription to avoid random foreign scripts on noise."), langSel),
        divider(),
        row(
          t("Echo cancellation gate"),
          t("Keep ON for speakers so Coucou doesn't hear itself. Turn OFF when using headphones for smoother interruption (barge-in)."),
          toggle(prefs.echoGate ?? true, (on) => void ctx.setPrefs((p) => (p.echoGate = on))),
        ),
        divider(),
        row(
          t("Voice engine mode"),
          t("Standard uses local STT + your chosen model; Live streams real-time audio with barge-in."),
          segmented<VoiceTransport>(
            [["standard", t("Standard")], ["live", t("Bidirectional Live")]],
            transport,
            (v) => void ctx.setPrefs((p) => (p.voiceTransport = v)).then(() => void draw()),
          ),
        ),
      );
      if (transport === "live") {
        const livePresets: [string, string][] = [
          ["gemini-2.5-flash-native-audio-preview-09-2025", "Gemini 2.5 Flash Native Audio (09-2025)"],
          ["gemini-2.0-flash-live-001", "Gemini 2.0 Flash Live (001)"],
          ["gpt-4o-realtime-preview", "OpenAI GPT-4o Realtime"],
        ];
        liveCard.append(
          divider(),
          row(
            t("Live preset"),
            driver === "gemini_live" ? t("Select a supported Google AI Studio Live model.") : t("Select a Live model."),
            select(livePresets, prefs.liveModel || livePresets[0][0], (v) => void ctx.setPrefs((p) => {
              p.liveModel = v;
              p.liveDriver = v.includes("gpt-4o") ? "openai_realtime" : "gemini_live";
            })),
          ),
        );
      }
      liveCard.append(
        divider(),
        h("div", {
          style: `padding:8px 10px;border-radius:8px;font-size:12px;background:rgba(255,255,255,.04);color:${wakeHeard ? "#34d399" : "var(--dim)"}`,
          text: wakeHeard
            ? t("✓ Wake phrase heard: \"{0}\"", { 0: wakeHeard })
            : t("Say \"{0}\" aloud to test wake detection.", { 0: prefs.wakePhrase || "Minerva" }),
        }),
      );
      body.append(label(t("Wake phrase & voice engine")), liveCard);
      return;
    }

    if (step === 4) {
      disposeVoiceId?.();
      disposeVoiceId = null;
      body.append(label(t("Voice ID (optional)")));
      const sec = await buildVoiceIdSection(ctx, { compact: true });
      disposeVoiceId = sec.dispose;
      body.append(
        sec.el,
        h("div", {
          class: "hub-note",
          text: t("Training your voice prevents TV, YouTube, or other speakers from triggering commands. You can also skip this and train later in Voice & AI → Voice ID."),
        }),
      );
      return;
    }

    if (step === 5) {
      disposeVoiceId?.();
      disposeVoiceId = null;
      const dc = settings.desktopControl;
      const snapOut = h("div", { class: "hub-note", text: "" });
      const testBtn = button(t("Inspect window"), () => {
        void Bridge.desktopControlSnapshot().then((snap) => {
          snapOut.textContent = snap
            ? `${snap.windowTitle || "(none)"} · ${snap.nodes.length} controls`
            : t("Could not read foreground window.");
        });
      });
      body.append(
        label(t("Desktop control & safety gate")),
        card(
          row(
            t("Enable guarded computer control"),
            t("Lets multimodal voice or MCP read UI controls, click, type, and run shortcuts."),
            toggle(dc.enabled, (on) => void patchSettings({ desktopControl: { ...dc, enabled: on } }).then(() => void draw())),
          ),
          divider(),
          row(
            t("Confirmation gate"),
            t("Auto runs normal browser/editor actions smoothly; Balanced confirms clicks/typing; Strict confirms everything."),
            segmented<"auto" | "balanced" | "strict">(
              [["auto", t("Auto")], ["balanced", t("Balanced")], ["strict", t("Strict")]],
              dc.mode === "strict" ? "strict" : dc.mode === "auto" ? "auto" : "balanced",
              (mode) => void patchSettings({ desktopControl: { ...dc, mode } }).then(() => void draw()),
            ),
          ),
          divider(),
          row(t("Foreground UI Automation check"), t("Verify your companion can read controls on the active window."), testBtn),
          snapOut,
          divider(),
          h("div", { class: "hub-note", text: t("Emergency stop: moving your physical mouse or double-tapping Esc aborts automation instantly.") }),
        ),
      );
      return;
    }

    // Step 5: Summary & Finish
    const localSttReady =
      status.models.parakeet.state === "ready" ||
      status.models.whisperBase?.state === "ready" ||
      status.models.whisperSmall?.state === "ready";
    const route = await FlowBridge.voiceRouteInfo("voice");
    const check = (title: string, ok: boolean, detail: string) =>
      row(
        `${ok ? "✓" : "!"} ${title}`,
        detail,
        h("span", { style: `color:${ok ? "#34d399" : "#f7b32b"};font-weight:600;font-size:12px`, text: ok ? t("Ready") : t("Optional") }),
      );

    body.append(
      label(t("Setup checklist")),
      card(
        check(t("Speech recognition model"), localSttReady, localSttReady ? t("Offline model installed") : t("Download in Speech & STT anytime")),
        divider(),
        check(t("Active AI model"), Boolean(route && !route.usedFallback), route ? `${route.providerId} / ${route.model}` : t("No provider key yet")),
        divider(),
        check(t("Wake phrase listening"), prefs.voice, `${prefs.wakePhrase || "Minerva"} · ${prefs.voiceTransport === "live" ? "Live" : "Standard"}`),
        divider(),
        check(t("Computer control"), settings.desktopControl.enabled, settings.desktopControl.mode.toUpperCase()),
      ),
    );
  }

  await draw();
}

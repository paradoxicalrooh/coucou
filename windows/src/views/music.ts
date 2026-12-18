// Music tab view — full-card blurred album art backdrop, extracted accent
// palette, canvas seekbar (Static / String Wave / Wave Aurora / Wave Spectrum),
// separate round controls, source chip, and optional live lyrics.

import { Bridge } from "../core/bridge";
import { activeLyricAt, type TrackLyrics } from "../core/lyrics";
import { DEFAULT_ACCENTS, drawSeekbarCanvas, extractArtworkColors } from "../core/music_art";
import { currentArtwork, formatTime, isAd, spotifyPosition, Spotify } from "../core/spotify";
import { normalizeArtworkStyle, State } from "../core/state";
import { t, tl } from "../i18n/i18n";
import { clear, h, svg } from "./dom";
import { ICONS } from "./icons";
import { togglePlay } from "./spotify";
import type { ViewHost } from "./views";

const lyricsCache = new Map<string, TrackLyrics | null>();
const lyricsInFlight = new Set<string>();

function styleLabel(style: string): string {
  switch (normalizeArtworkStyle(style)) {
    case "static": return t("Static");
    case "string": return t("String wave");
    case "spectrum": return t("Wave spectrum");
    default: return t("Wave aurora");
  }
}

export function buildMusicView(): ViewHost {
  const bgImg = h("img", { class: "music-bg-img", alt: "", draggable: "false" }) as HTMLImageElement;
  const bgScrim = h("div", { class: "music-bg-scrim" });

  // Empty state: live seekbar preview of selected style + centred message
  const emptyPreviewSeek = h("canvas", { class: "music-empty-seek", width: "220", height: "26" }) as HTMLCanvasElement;
  const emptyStylePill = h("span", { class: "music-style-pill" });
  const emptyBox = h(
    "div",
    { class: "music-empty" },
    h("div", { class: "music-empty-art" }, svg(ICONS.musicNote, 24)),
    emptyPreviewSeek,
    emptyStylePill,
    h("div", { class: "music-empty-title", text: tl("Nothing playing") }),
    h("div", { class: "music-empty-sub", text: tl("Play something in Spotify, Apple Music, VLC or your browser.") }),
  );

  // Title (slow marquee when overflowing), Artist, Source chip + 3 EQ bars
  const titleInner = h("span", { class: "music-title-inner" });
  const titleEl = h("div", { class: "music-title" }, titleInner);
  const artistEl = h("div", { class: "music-artist" });
  const sourceText = h("span", { class: "music-source-name" });
  const eqBars = h(
    "span",
    { class: "music-eq" },
    h("i"), h("i"), h("i"),
  );
  const sourceChip = h(
    "div",
    { class: "music-source-chip" },
    h("i", { class: "music-source-dot" }),
    sourceText,
    eqBars,
  );
  const activeStylePill = h("span", { class: "music-style-pill" });
  const metaRow = h("div", { class: "music-meta-row" }, sourceChip, activeStylePill);

  // Canvas seek bar (height 28: Static / String Wave / Wave Aurora / Wave Spectrum)
  const waveCanvas = h("canvas", { class: "music-wave-canvas", width: "300", height: "28" }) as HTMLCanvasElement;
  const waveWrap = h("div", { class: "music-wave" }, waveCanvas);

  const elapsedEl = h("span", { class: "music-time" });
  const totalEl = h("span", { class: "music-time" });
  const timesRow = h("div", { class: "music-times" }, elapsedEl, totalEl);

  // Separate round buttons: shuffle 28, prev 32, play 42, next 32, repeat 28, gap 10
  const shuffleBtn = h("button", {
    class: "round-btn sm music-ctrl-toggle",
    title: tl("Shuffle"),
    onclick: () => void Bridge.spotifyControl("shuffle"),
  }, svg(ICONS.shuffle, 14, { stroke: 1.8 }));
  const prevBtn = h("button", {
    class: "round-btn med",
    title: tl("Previous"),
    onclick: () => void Bridge.spotifyControl("previous"),
  }, svg(ICONS.backward, 15));
  const playBtn = h("button", {
    class: "round-btn primary music-play",
    onclick: togglePlay,
  });
  const nextBtn = h("button", {
    class: "round-btn med",
    title: tl("Next"),
    onclick: () => void Bridge.spotifyControl("next"),
  }, svg(ICONS.forward, 15));
  const repeatBtn = h("button", {
    class: "round-btn sm music-ctrl-toggle",
    title: tl("Repeat"),
    onclick: () => void Bridge.spotifyControl("repeat"),
  }, svg(ICONS.repeat, 14, { stroke: 1.8 }));
  const controlsRow = h("div", { class: "music-controls" }, shuffleBtn, prevBtn, playBtn, nextBtn, repeatBtn);

  const centerCol = h(
    "div",
    { class: "music-center" },
    titleEl,
    artistEl,
    metaRow,
    waveWrap,
    timesRow,
    controlsRow,
  );

  const lyricsBox = h("div", { class: "music-lyrics" });
  const playingBody = h("div", { class: "music-body" }, centerCol, lyricsBox);

  const volBarFill = h("i");
  const volPctText = h("span", { class: "music-vol-pct" });
  const volPill = h("div", { class: "music-vol-pill" }, svg(ICONS.volume2, 13, { stroke: 1.8 }), h("div", { class: "music-vol-track" }, volBarFill), volPctText);

  const card = h(
    "div",
    { class: "card music-card" },
    bgImg,
    bgScrim,
    h("div", { class: "tool-panel music-panel" }, emptyBox, playingBody),
    volPill,
  );
  const el = h("div", { class: "view music-view" }, card);

  let activeTrackKey = "";
  let renderedLyricsKey = "";
  let lastLineIdx = -2;
  let lastWordIdx = -2;
  let playState: boolean | null = null;
  let rafId: number | null = null;
  let lastFrameTs = 0;
  let wavePhase = 0;
  let lastArtUrl = "";
  let lineEls: HTMLElement[] = [];
  let wordEls: HTMLElement[][] = [];
  let lastVizWanted = false;
  let accentA = DEFAULT_ACCENTS[0];
  let accentB = DEFAULT_ACCENTS[1];

  function applyAccents(c1: string, c2: string) {
    accentA = c1;
    accentB = c2;
    card.style.setProperty("--accent", c1);
    card.style.setProperty("--accent-2", c2);
  }
  applyAccents(DEFAULT_ACCENTS[0], DEFAULT_ACCENTS[1]);

  bgImg.addEventListener("load", () => {
    const [c1, c2] = extractArtworkColors(bgImg);
    applyAccents(c1, c2);
  });

  // Drag / click to seek on the wave seek bar
  let seeking = false;
  function seekAt(clientX: number) {
    const track = Spotify.state.track;
    if (!track || track.duration <= 0 || isAd(track)) return;
    const rect = waveWrap.getBoundingClientRect();
    const frac = Math.min(1, Math.max(0, (clientX - rect.left) / Math.max(1, rect.width)));
    const target = frac * track.duration;
    Spotify.state = { ...Spotify.state, position: target, positionAt: Date.now() };
    void Bridge.spotifyControl("seek", target);
    paintTimeline(0);
  }
  waveWrap.addEventListener("pointerdown", (e) => {
    seeking = true;
    waveWrap.setPointerCapture(e.pointerId);
    seekAt(e.clientX);
  });
  waveWrap.addEventListener("pointermove", (e) => {
    if (seeking) seekAt(e.clientX);
  });
  waveWrap.addEventListener("pointerup", (e) => {
    if (seeking) {
      seeking = false;
      waveWrap.releasePointerCapture(e.pointerId);
    }
  });

  function requestLyricsIfNeeded() {
    const track = Spotify.state.track;
    if (!State.settings.music.liveLyricsEnabled || !track || isAd(track) || !track.title) {
      activeTrackKey = "";
      return;
    }
    const key = `${track.artist}\0${track.title}`;
    activeTrackKey = key;
    if (lyricsCache.has(key) || lyricsInFlight.has(key)) return;
    lyricsInFlight.add(key);
    void Bridge.getTrackLyrics(track.artist, track.title, track.album || null, track.duration > 0 ? track.duration : null)
      .then((res) => {
        lyricsCache.set(key, res ?? null);
      })
      .finally(() => {
        lyricsInFlight.delete(key);
        renderedLyricsKey = "";
        State.notify();
      });
  }

  function hasUsableLyrics(): TrackLyrics | null {
    if (!State.settings.music.liveLyricsEnabled || !activeTrackKey) return null;
    const lyr = lyricsCache.get(activeTrackKey) ?? null;
    if (!lyr) return null;
    if (lyr.lines.length === 0 && !lyr.plainLyrics) return null;
    return lyr;
  }

  function renderLyricsStructure() {
    const lyr = hasUsableLyrics();
    const showLyrics = lyr != null;
    lyricsBox.style.display = showLyrics ? "" : "none";
    playingBody.classList.toggle("no-lyrics", !showLyrics);

    const key = `${activeTrackKey}|${State.settings.music.liveLyricsEnabled}|${State.settings.music.wordByWordLyricsEnabled}|${showLyrics}`;
    if (key === renderedLyricsKey) return;
    renderedLyricsKey = key;
    lastLineIdx = -2;
    lastWordIdx = -2;
    lineEls = [];
    wordEls = [];
    clear(lyricsBox);

    if (!lyr) return;
    if (lyr.lines.length === 0 && lyr.plainLyrics) {
      for (const ln of lyr.plainLyrics.split("\n").slice(0, 40)) {
        const line = h("div", { class: "lyric-line plain", text: ln.trim() || "♪" });
        lyricsBox.append(line);
      }
      return;
    }
    for (const ln of lyr.lines) {
      const row = h("div", { class: "lyric-line" });
      const wEls: HTMLElement[] = [];
      if (State.settings.music.wordByWordLyricsEnabled && ln.words.length > 0) {
        for (let i = 0; i < ln.words.length; i++) {
          const wSpan = h("span", { class: "lyric-word", text: ln.words[i].text + (i < ln.words.length - 1 ? " " : "") });
          wEls.push(wSpan);
          row.append(wSpan);
        }
      } else {
        row.textContent = ln.text || "♪";
      }
      lineEls.push(row);
      wordEls.push(wEls);
      lyricsBox.append(row);
    }
  }

  function paintTimeline(dtSec: number) {
    const s = Spotify.state;
    const track = s.track;
    const playing = s.playing && track != null && !isAd(track);
    const artStyle = normalizeArtworkStyle(State.settings.music.artworkStyle);

    if ((playing || (track == null && artStyle !== "static")) && dtSec > 0) {
      // Drifts 30 px/s; wavelength = 22 -> 2*PI*30/22 rad/s
      wavePhase = (wavePhase + (dtSec * 30 * 2 * Math.PI) / 22) % (Math.PI * 200);
    }

    const emptyCtx = emptyPreviewSeek.getContext("2d");
    if (emptyCtx) {
      drawSeekbarCanvas(
        emptyCtx,
        emptyPreviewSeek.width,
        emptyPreviewSeek.height,
        0.58,
        artStyle,
        artStyle !== "static",
        [],
        wavePhase,
        DEFAULT_ACCENTS[0],
        DEFAULT_ACCENTS[1],
      );
    }

    const cssW = Math.max(140, Math.round(waveWrap.clientWidth || 300));
    const cssH = 28;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    if (waveCanvas.width !== Math.round(cssW * dpr) || waveCanvas.height !== Math.round(cssH * dpr)) {
      waveCanvas.width = Math.round(cssW * dpr);
      waveCanvas.height = Math.round(cssH * dpr);
    }
    const ctx = waveCanvas.getContext("2d");

    if (!track || isAd(track)) {
      elapsedEl.textContent = "0:00";
      totalEl.textContent = "0:00";
      if (ctx) {
        ctx.save();
        ctx.scale(dpr, dpr);
        drawSeekbarCanvas(ctx, cssW, cssH, 0, artStyle, false, [], wavePhase, accentA, accentB);
        ctx.restore();
      }
      return;
    }

    const pos = spotifyPosition(s, Date.now());
    const dur = Math.max(0, track.duration);
    const frac = dur > 0 ? Math.min(1, Math.max(0, pos / dur)) : 0;

    elapsedEl.textContent = formatTime(pos);
    totalEl.textContent = formatTime(dur);

    if (ctx) {
      ctx.save();
      ctx.scale(dpr, dpr);
      drawSeekbarCanvas(ctx, cssW, cssH, frac, artStyle, playing, State.musicBands, wavePhase, accentA, accentB);
      ctx.restore();
    }

    const lyr = activeTrackKey ? lyricsCache.get(activeTrackKey) : null;
    if (lyr && lyr.lines.length > 0 && State.settings.music.liveLyricsEnabled) {
      const { lineIndex, wordIndex } = activeLyricAt(lyr, pos);
      if (lineIndex !== lastLineIdx) {
        if (lastLineIdx >= 0 && lineEls[lastLineIdx]) {
          lineEls[lastLineIdx].classList.remove("on");
          for (const we of wordEls[lastLineIdx] ?? []) we.classList.remove("lit");
        }
        lastLineIdx = lineIndex;
        lastWordIdx = -2;
        if (lineIndex >= 0 && lineEls[lineIndex]) {
          lineEls[lineIndex].classList.add("on");
          lineEls[lineIndex].scrollIntoView({ block: "center", behavior: "smooth" });
        }
      }
      if (lineIndex >= 0 && wordIndex !== lastWordIdx) {
        lastWordIdx = wordIndex;
        const wList = wordEls[lineIndex] ?? [];
        for (let i = 0; i < wList.length; i++) {
          wList[i].classList.toggle("lit", wordIndex >= 0 && i <= wordIndex);
        }
      }
    }
  }

  function startRaf() {
    if (rafId != null) return;
    lastFrameTs = performance.now();
    const step = (now: number) => {
      const visible = State.mode === "expanded" && State.view === "music";
      const s = Spotify.state;
      const hasTrack = s.track != null && !isAd(s.track) && Boolean(s.track.title);
      const playing = s.playing && hasTrack;
      const artStyle = normalizeArtworkStyle(State.settings.music.artworkStyle);
      const animated = artStyle !== "static";
      if (!visible || (!playing && !( !hasTrack && animated))) {
        if (!visible && lastVizWanted) {
          lastVizWanted = false;
          void Bridge.setMusicVisualizerActive(false);
        }
        rafId = null;
        return;
      }
      const dt = Math.min(0.1, Math.max(0, (now - lastFrameTs) / 1000));
      lastFrameTs = now;
      paintTimeline(dt);
      rafId = requestAnimationFrame(step);
    };
    rafId = requestAnimationFrame(step);
  }

  return {
    el,
    sync() {
      const s = Spotify.state;
      const track = s.track;
      const art = currentArtwork(s);
      const hasTrack = track != null && !isAd(track) && Boolean(track.title);

      emptyBox.style.display = hasTrack ? "none" : "flex";
      playingBody.style.display = hasTrack ? "flex" : "none";
      bgImg.style.display = hasTrack && art ? "block" : "none";
      bgScrim.style.display = hasTrack ? "block" : "none";
      lyricsBox.style.display = State.settings.music.liveLyricsEnabled ? "flex" : "none";

      if (art && art !== lastArtUrl) {
        lastArtUrl = art;
        bgImg.src = art;
      } else if (!art) {
        lastArtUrl = "";
        bgImg.removeAttribute("src");
        applyAccents(DEFAULT_ACCENTS[0], DEFAULT_ACCENTS[1]);
      }

      const artStyle = normalizeArtworkStyle(State.settings.music.artworkStyle);
      const activePlaying = s.playing && hasTrack;
      const label = styleLabel(artStyle);
      emptyStylePill.textContent = label;
      activeStylePill.textContent = label;
      const vizWanted =
        (artStyle === "aurora" || artStyle === "spectrum") &&
        State.mode === "expanded" &&
        State.view === "music" &&
        activePlaying;
      if (vizWanted !== lastVizWanted) {
        lastVizWanted = vizWanted;
        void Bridge.setMusicVisualizerActive(vizWanted);
      }

      if (hasTrack && track) {
        titleInner.textContent = track.title;
        titleEl.classList.toggle("marquee", track.title.length > 26);
        artistEl.textContent = track.artist || "";
        sourceText.textContent = s.sourceLabel || "Media";
        eqBars.classList.toggle("on", s.playing);
      }

      if (playState !== s.playing) {
        playState = s.playing;
        clear(playBtn);
        playBtn.append(svg(s.playing ? ICONS.pause : ICONS.play, 18));
        playBtn.title = s.playing ? t("Pause") : t("Play");
      }

      shuffleBtn.classList.toggle("on", s.shuffle);
      repeatBtn.classList.toggle("on", s.repeat);

      const hud = State.volumeHud;
      const hudOn = hud != null && hud.until > Date.now();
      volPill.classList.toggle("on", hudOn);
      if (hudOn && hud) {
        volBarFill.style.width = `${Math.max(0, Math.min(100, hud.percent))}%`;
        volPctText.textContent = `${hud.percent}%`;
      }

      requestLyricsIfNeeded();
      renderLyricsStructure();
      paintTimeline(0);

      if (
        State.mode === "expanded" &&
        State.view === "music" &&
        (s.playing || (!hasTrack && artStyle !== "static"))
      ) {
        startRaf();
      }
    },
  };
}

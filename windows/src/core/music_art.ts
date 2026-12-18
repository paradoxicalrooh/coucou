// One UI 9 Music helpers: wave seek bar SVG path + 24x24 artwork palette extractor.

export const DEFAULT_ACCENTS: readonly [string, string] = ["#6366f1", "#f472b6"];

export function wavePath(
  x0: number,
  x1: number,
  y: number,
  amp: number,
  len: number,
  phase: number,
): string {
  if (x1 <= x0 + 0.5) return `M ${x0} ${y}`;
  let d = `M ${x0} ${y}`;
  for (let x = x0 + 1; x <= x1; x += 2) {
    const ease = Math.min(1, (x - x0) / 10, (x1 - x) / 10);
    const py = y + amp * ease * Math.sin(((x - x0) / len) * 2 * Math.PI - phase);
    d += ` L ${x.toFixed(1)} ${py.toFixed(2)}`;
  }
  return d;
}

/**
 * Draws the Music seekbar directly on a 2D canvas in one of four styles:
 * - "static": flat progress bar + vertical pill thumb
 * - "string": animated sine wave on the played segment + vertical pill thumb
 * - "aurora": layered glowing aurora waves along the played segment + glowing ring thumb
 * - "spectrum": equalizer bars along the seekbar colored by played/unplayed position
 */
export function drawSeekbarCanvas(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  frac: number,
  style: "static" | "string" | "aurora" | "spectrum",
  playing: boolean,
  bands: number[],
  phase: number,
  c1: string,
  c2: string,
) {
  ctx.clearRect(0, 0, w, h);
  if (w <= 0 || h <= 0) return;

  const clamped = Math.max(0, Math.min(1, frac));
  const splitX = clamped * w;
  const midY = Math.round(h * 0.58);

  let maxBand = 0;
  for (let i = 0; i < 20; i++) {
    const v = bands[i] ?? 0;
    if (v > maxBand) maxBand = v;
  }
  const hasLive = maxBand > 0.015;
  const bandAt = (idx: number) => {
    if (!playing) return 0;
    if (hasLive) return Math.min(1, Math.pow((bands[idx % 20] ?? 0) * 2.4, 0.68));
    return 0.28 + 0.55 * Math.abs(Math.sin(phase * 0.65 + idx * 0.55) * Math.cos(phase * 0.25 + idx * 0.2));
  };

  const grad = ctx.createLinearGradient(0, 0, Math.max(12, splitX), 0);
  grad.addColorStop(0, c1);
  grad.addColorStop(1, c2);

  if (style === "spectrum") {
    const barW = 3;
    const gap = 2.5;
    const step = barW + gap;
    const count = Math.max(8, Math.floor((w - 4) / step));
    const startX = (w - (count * step - gap)) / 2;
    for (let i = 0; i < count; i++) {
      const bx = startX + i * step;
      const center = bx + barW * 0.5;
      const played = center <= splitX;
      const level = playing ? Math.max(0.14, bandAt(i)) : 0.14;
      const bh = Math.max(3, level * (h * 0.68));
      const by = midY - bh * 0.65;
      ctx.fillStyle = played ? grad : "rgba(255, 255, 255, 0.2)";
      ctx.beginPath();
      ctx.roundRect(bx, by, barW, bh, 1.5);
      ctx.fill();
    }
    // Crisp thumb marker
    const tx = Math.max(2, Math.min(w - 2, splitX));
    ctx.fillStyle = "#ffffff";
    ctx.beginPath();
    ctx.roundRect(tx - 1.5, midY - 6, 3, 12, 1.5);
    ctx.fill();
    return;
  }

  // Unplayed straight track
  if (splitX < w) {
    ctx.strokeStyle = "rgba(255, 255, 255, 0.24)";
    ctx.lineWidth = 2.5;
    ctx.lineCap = "round";
    ctx.beginPath();
    ctx.moveTo(splitX, midY);
    ctx.lineTo(w - 1, midY);
    ctx.stroke();
  }

  if (style === "aurora") {
    if (splitX > 2) {
      ctx.save();
      ctx.beginPath();
      ctx.rect(0, 0, splitX, h);
      ctx.clip();

      const maxPeak = h * 0.48;
      const layers = [
        { freq: 1.8, shift: 0.0, scale: 1.0, alpha: 0.52, color: c1 },
        { freq: 2.6, shift: 1.7, scale: 0.85, alpha: 0.68, color: c2 },
        { freq: 3.4, shift: 3.1, scale: 0.62, alpha: 0.45, color: "#ffffff" },
      ];
      for (let l = 0; l < layers.length; l++) {
        const layer = layers[l];
        const energy = playing ? 0.45 + 0.55 * bandAt(l * 5 + 2) : 0.22;
        const layerGrad = ctx.createLinearGradient(0, midY - maxPeak, splitX, midY);
        layerGrad.addColorStop(0, "rgba(255,255,255,0.18)");
        layerGrad.addColorStop(0.5, layer.color);
        layerGrad.addColorStop(1, c2);

        ctx.fillStyle = layerGrad;
        ctx.globalAlpha = layer.alpha;
        ctx.shadowColor = c2;
        ctx.shadowBlur = 10;
        ctx.beginPath();
        ctx.moveTo(0, midY);
        for (let x = 0; x <= splitX; x += 2) {
          const t = x / Math.max(1, splitX);
          const env = Math.sin(t * Math.PI);
          const ripple = 0.55 + 0.45 * Math.sin(t * Math.PI * layer.freq - phase * 0.6 + layer.shift);
          const rise = env * ripple * maxPeak * layer.scale * energy;
          ctx.lineTo(x, midY - rise);
        }
        ctx.lineTo(splitX, midY);
        ctx.closePath();
        ctx.fill();
      }

      // Bright core line along baseline
      ctx.globalAlpha = 0.95;
      ctx.shadowBlur = 6;
      ctx.strokeStyle = "#ffffff";
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.moveTo(1, midY);
      ctx.lineTo(splitX, midY);
      ctx.stroke();
      ctx.restore();
    }

    // Glowing ring thumb (One UI 9 style)
    const tx = Math.max(6, Math.min(w - 6, splitX));
    ctx.save();
    ctx.shadowColor = c2;
    ctx.shadowBlur = 12;
    ctx.fillStyle = "rgba(18, 18, 22, 0.85)";
    ctx.strokeStyle = "#ffffff";
    ctx.lineWidth = 2.4;
    ctx.beginPath();
    ctx.arc(tx, midY, 5, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
    ctx.restore();
    return;
  }

  if (style === "string") {
    // Pink / accent squiggly string wave on played segment + vertical pill thumb
    const amp = playing ? 3.5 : 0;
    ctx.save();
    ctx.strokeStyle = "rgba(255, 255, 255, 0.94)";
    ctx.lineWidth = 2.6;
    ctx.lineCap = "round";
    ctx.lineJoin = "round";
    ctx.beginPath();
    ctx.moveTo(1, midY);
    for (let x = 2; x <= splitX; x += 2) {
      const ease = Math.min(1, x / 10, (splitX - x) / 10);
      const py = midY + amp * ease * Math.sin((x / 22) * 2 * Math.PI - phase);
      ctx.lineTo(x, py);
    }
    ctx.stroke();
    ctx.restore();

    const tx = Math.max(2, Math.min(w - 2, splitX));
    ctx.fillStyle = "#ffffff";
    ctx.beginPath();
    ctx.roundRect(tx - 1.75, midY - 7, 3.5, 14, 1.75);
    ctx.fill();
    return;
  }

  // "static": clean straight gradient line + vertical pill thumb
  if (splitX > 1) {
    ctx.strokeStyle = grad;
    ctx.lineWidth = 3;
    ctx.lineCap = "round";
    ctx.beginPath();
    ctx.moveTo(1, midY);
    ctx.lineTo(splitX, midY);
    ctx.stroke();
  }
  const tx = Math.max(2, Math.min(w - 2, splitX));
  ctx.fillStyle = "#ffffff";
  ctx.beginPath();
  ctx.roundRect(tx - 2, midY - 6, 4, 12, 2);
  ctx.fill();
}

function rgbToHsv(r: number, g: number, b: number): [number, number, number] {
  const rn = r / 255;
  const gn = g / 255;
  const bn = b / 255;
  const max = Math.max(rn, gn, bn);
  const min = Math.min(rn, gn, bn);
  const d = max - min;
  const v = max;
  const s = max === 0 ? 0 : d / max;
  let h = 0;
  if (d > 0) {
    if (max === rn) h = ((gn - bn) / d) % 6;
    else if (max === gn) h = (bn - rn) / d + 2;
    else h = (rn - gn) / d + 4;
    h *= 60;
    if (h < 0) h += 360;
  }
  return [h, s, v];
}

function hslToHex(h: number, s: number, l: number): string {
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = l - c / 2;
  let r = 0;
  let g = 0;
  let b = 0;
  if (h < 60) [r, g, b] = [c, x, 0];
  else if (h < 120) [r, g, b] = [x, c, 0];
  else if (h < 180) [r, g, b] = [0, c, x];
  else if (h < 240) [r, g, b] = [0, x, c];
  else if (h < 300) [r, g, b] = [x, 0, c];
  else [r, g, b] = [c, 0, x];
  const hex = (n: number) => Math.round((n + m) * 255).toString(16).padStart(2, "0");
  return `#${hex(r)}${hex(g)}${hex(b)}`;
}

export function extractColorsFromPixels(rgba: Uint8ClampedArray | number[]): [string, string] {
  const buckets = Array.from({ length: 12 }, () => ({ w: 0, hSum: 0, sSum: 0, lSum: 0 }));

  for (let i = 0; i + 3 < rgba.length; i += 4) {
    if (rgba[i + 3] < 128) continue;
    const [h, s, v] = rgbToHsv(rgba[i], rgba[i + 1], rgba[i + 2]);
    // Ignore near-black, near-white, and grey pixels.
    if (v < 0.16 || s < 0.18 || (v > 0.92 && s < 0.25)) continue;
    const idx = Math.floor(h / 30) % 12;
    const weight = s * v;
    const l = v * (1 - s / 2);
    buckets[idx].w += weight;
    buckets[idx].hSum += h * weight;
    buckets[idx].sSum += s * weight;
    buckets[idx].lSum += l * weight;
  }

  const ranked = buckets
    .map((b, i) => ({ ...b, i }))
    .filter((b) => b.w > 0)
    .sort((a, b) => b.w - a.w);

  if (ranked.length === 0) return [DEFAULT_ACCENTS[0], DEFAULT_ACCENTS[1]];

  const pick = (b: (typeof ranked)[number]) => {
    const avgH = b.hSum / b.w;
    const avgS = Math.max(0.55, Math.min(0.9, b.sSum / b.w));
    const avgL = Math.max(0.62, Math.min(0.76, b.lSum / b.w));
    return hslToHex(avgH, avgS, avgL);
  };

  const c1 = pick(ranked[0]);
  const second = ranked.find((b) => {
    const diff = Math.abs(b.i - ranked[0].i);
    return Math.min(diff, 12 - diff) >= 2;
  }) ?? ranked[1];
  const c2 = second ? pick(second) : hslToHex((ranked[0].hSum / ranked[0].w + 42) % 360, 0.72, 0.66);
  return [c1, c2];
}

export function extractArtworkColors(img: HTMLImageElement): [string, string] {
  if (!img.complete || img.naturalWidth === 0) return [DEFAULT_ACCENTS[0], DEFAULT_ACCENTS[1]];
  try {
    const canvas = document.createElement("canvas");
    canvas.width = 24;
    canvas.height = 24;
    const ctx = canvas.getContext("2d");
    if (!ctx) return [DEFAULT_ACCENTS[0], DEFAULT_ACCENTS[1]];
    ctx.drawImage(img, 0, 0, 24, 24);
    const data = ctx.getImageData(0, 0, 24, 24).data;
    return extractColorsFromPixels(data);
  } catch {
    return [DEFAULT_ACCENTS[0], DEFAULT_ACCENTS[1]];
  }
}

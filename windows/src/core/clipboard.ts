// Clipboard history grouping & day-label formatting (pure, unit-tested).

export interface ClipboardEntry {
  id: string;
  kind: "text" | "link" | "image";
  text: string;
  preview: string;
  imageDataUrl: string | null;
  contentHash: string;
  dayKey: string;
  createdAt: number;
  kept: boolean;
}

export interface ClipboardDayGroup {
  dayKey: string;
  label: string;
  entries: ClipboardEntry[];
}

export function localDayKey(date: Date): string {
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, "0");
  const d = String(date.getDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

export function formatDayHeader(
  dayKey: string,
  now: Date,
  labels: { today: string; yesterday: string },
  locale?: string,
): string {
  const today = localDayKey(now);
  if (dayKey === today) return labels.today;
  const yest = new Date(now.getTime() - 86_400_000);
  if (dayKey === localDayKey(yest)) return labels.yesterday;
  const [yy, mm, dd] = dayKey.split("-").map(Number);
  if (!yy || !mm || !dd) return dayKey;
  const dt = new Date(yy, mm - 1, dd);
  return dt.toLocaleDateString(locale || undefined, { month: "short", day: "numeric", year: "numeric" });
}

export function groupClipboardByDay(
  entries: readonly ClipboardEntry[],
  now: Date,
  labels: { today: string; yesterday: string },
  locale?: string,
): ClipboardDayGroup[] {
  const map = new Map<string, ClipboardEntry[]>();
  for (const e of entries) {
    const list = map.get(e.dayKey);
    if (list) list.push(e);
    else map.set(e.dayKey, [e]);
  }
  const out: ClipboardDayGroup[] = [];
  for (const [dayKey, list] of map) {
    out.push({
      dayKey,
      label: formatDayHeader(dayKey, now, labels, locale),
      entries: list,
    });
  }
  return out;
}

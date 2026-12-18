import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { formatDayHeader, groupClipboardByDay } from "../src/core/clipboard.ts";

describe("clipboard helpers", () => {
  const labels = { today: "Today", yesterday: "Yesterday" };
  const now = new Date("2026-12-04T15:00:00");

  it("formats today, yesterday, and older day keys", () => {
    assert.equal(formatDayHeader("2026-12-04", now, labels, "en"), "Today");
    assert.equal(formatDayHeader("2026-12-03", now, labels, "en"), "Yesterday");
    const older = formatDayHeader("2026-12-01", now, labels, "en");
    assert.ok(older.length > 0 && older !== "Today" && older !== "Yesterday");
  });

  it("groups entries preserving order within day buckets", () => {
    const entries = [
      { id: "1", kind: "text", text: "first", preview: "first", imageDataUrl: null, contentHash: "h1", dayKey: "2026-12-04", createdAt: 10, kept: false },
      { id: "2", kind: "link", text: "https://example.com", preview: "https://example.com", imageDataUrl: null, contentHash: "h2", dayKey: "2026-12-04", createdAt: 9, kept: true },
      { id: "3", kind: "text", text: "old", preview: "old", imageDataUrl: null, contentHash: "h3", dayKey: "2026-12-03", createdAt: 8, kept: false },
    ];
    const groups = groupClipboardByDay(entries, now, labels, "en");
    assert.equal(groups.length, 2);
    assert.equal(groups[0].label, "Today");
    assert.deepEqual(groups[0].entries.map((e) => e.id), ["1", "2"]);
    assert.equal(groups[1].label, "Yesterday");
    assert.deepEqual(groups[1].entries.map((e) => e.id), ["3"]);
  });
});

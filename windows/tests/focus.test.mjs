import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { focusProgress, formatFocusClock, formatStopwatch } from "../src/core/focus.ts";

describe("Coucoudoro focus helpers", () => {
  it("formats countdown MM:SS clocks cleanly", () => {
    assert.equal(formatFocusClock(1500), "25:00");
    assert.equal(formatFocusClock(65), "01:05");
    assert.equal(formatFocusClock(0), "00:00");
    assert.equal(formatFocusClock(-10), "00:00");
  });

  it("formats stopwatch with optional hours", () => {
    assert.equal(formatStopwatch(0), "00:00");
    assert.equal(formatStopwatch(125_000), "02:05");
    assert.equal(formatStopwatch(3_665_000), "1:01:05");
  });

  it("computes clamped progress ratio", () => {
    assert.equal(focusProgress({ remainingSeconds: 750, totalSeconds: 1500 }), 0.5);
    assert.equal(focusProgress({ remainingSeconds: 0, totalSeconds: 1500 }), 1);
    assert.equal(focusProgress({ remainingSeconds: 10, totalSeconds: 0 }), 0);
  });
});

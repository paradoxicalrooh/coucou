import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { formatBytes, formatRecClock } from "../src/core/capture.ts";

describe("capture helpers", () => {
  it("formats recording clock MM:SS", () => {
    assert.equal(formatRecClock(0), "00:00");
    assert.equal(formatRecClock(75), "01:15");
    assert.equal(formatRecClock(-5), "00:00");
  });

  it("formats capture file sizes", () => {
    assert.equal(formatBytes(0), "0 B");
    assert.equal(formatBytes(512), "512 B");
    assert.equal(formatBytes(2048), "2 KB");
    assert.equal(formatBytes(1_572_864), "1.5 MB");
  });
});

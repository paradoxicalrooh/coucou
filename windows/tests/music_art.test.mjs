import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { DEFAULT_ACCENTS, extractColorsFromPixels, wavePath } from "../src/core/music_art.ts";

describe("One UI 9 Music helpers", () => {
  it("generates smooth wave paths eased at both ends", () => {
    const empty = wavePath(0, 0, 10, 3, 22, 0);
    assert.equal(empty, "M 0 10");

    const path = wavePath(0, 100, 10, 3, 22, 0.5);
    assert.ok(path.startsWith("M 0 10 L 1.0 "));
    assert.ok(path.includes(" L 51.0 "));
  });

  it("extracts dominant vibrant colors and falls back for grey/black/white", () => {
    const grey = new Uint8ClampedArray([120, 120, 120, 255, 250, 250, 250, 255, 10, 10, 10, 255]);
    assert.deepEqual(extractColorsFromPixels(grey), [DEFAULT_ACCENTS[0], DEFAULT_ACCENTS[1]]);

    const vibrant = new Uint8ClampedArray([
      240, 40, 40, 255, // red
      240, 40, 40, 255,
      40, 160, 250, 255, // blue
    ]);
    const [c1, c2] = extractColorsFromPixels(vibrant);
    assert.match(c1, /^#[0-9a-f]{6}$/);
    assert.match(c2, /^#[0-9a-f]{6}$/);
    assert.notEqual(c1, c2);
  });
});

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { asciiMochiFrame, asciiRowsForCols, mapBotStateToAsciiMood } from "../src/mochi/ascii.ts";

describe("ASCII Mochi renderer", () => {
  it("maps BotStateName values to AsciiMood", () => {
    assert.equal(mapBotStateToAsciiMood("idle"), "idle");
    assert.equal(mapBotStateToAsciiMood("working"), "working");
    assert.equal(mapBotStateToAsciiMood("searching"), "working");
    assert.equal(mapBotStateToAsciiMood("thinking"), "thinking");
    assert.equal(mapBotStateToAsciiMood("approval"), "approval");
    assert.equal(mapBotStateToAsciiMood("finished"), "finished");
    assert.equal(mapBotStateToAsciiMood("sleeping"), "sleeping");
  });

  it("produces deterministic grids across moods without throwing", () => {
    const cols = 18;
    const rows = asciiRowsForCols(cols);
    for (const mood of ["idle", "working", "thinking", "approval", "finished", "sleeping"]) {
      const a = asciiMochiFrame(mood, 1.25, cols, rows, 0);
      const b = asciiMochiFrame(mood, 1.25, cols, rows, 0);
      assert.equal(a.cols, cols);
      assert.equal(a.rows, rows);
      assert.equal(a.text, b.text);
      assert.ok(a.text.trim().length > 0);
    }
  });
});

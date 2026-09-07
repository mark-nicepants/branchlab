import { describe, expect, it } from "vitest";
import { segmentBlocks } from "./turnSegments";
import type { Block } from "./types";

const tool = (id: string, name = "read"): Block => ({
  type: "tool",
  blockId: id,
  callId: `c-${id}`,
  name,
  title: null,
  status: "completed",
  input: name === "todowrite" ? { todos: [] } : {},
  output: null,
  diff: null,
});
const text = (id: string): Block => ({ type: "text", blockId: id, text: "hi" });
const thought = (id: string): Block => ({
  type: "reasoning",
  blockId: id,
  text: "…",
});

describe("segmentBlocks", () => {
  it("keeps transcript order: work, prose, then a new work section", () => {
    const segs = segmentBlocks([
      thought("r1"),
      tool("t1"),
      text("m1"),
      tool("t2"),
      tool("t3"),
      text("m2"),
    ]);
    expect(segs.map((s) => s.kind)).toEqual(["work", "prose", "work", "prose"]);
    expect(
      segs[0].kind === "work" && segs[0].blocks.map((b) => b.blockId),
    ).toEqual(["r1", "t1"]);
    expect(
      segs[2].kind === "work" && segs[2].blocks.map((b) => b.blockId),
    ).toEqual(["t2", "t3"]);
  });

  it("drops todo tool calls without splitting the run", () => {
    const segs = segmentBlocks([
      tool("t1"),
      tool("todo", "todowrite"),
      tool("t2"),
    ]);
    expect(segs).toHaveLength(1);
    expect(
      segs[0].kind === "work" && segs[0].blocks.map((b) => b.blockId),
    ).toEqual(["t1", "t2"]);
  });

  it("treats a subagent's user messages as prose, splitting the work run", () => {
    const user: Block = { type: "user", blockId: "u1", text: "steer" };
    const segs = segmentBlocks([tool("t1"), user, tool("t2")]);
    expect(segs.map((s) => s.kind)).toEqual(["work", "prose", "work"]);
    expect(segs[1].kind === "prose" && segs[1].block.blockId).toBe("u1");
  });

  it("returns nothing for an empty turn", () => {
    expect(segmentBlocks([])).toEqual([]);
  });
});

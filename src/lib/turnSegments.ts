// Split an assistant turn's blocks into transcript-order segments: runs of
// "work" (thoughts + tool steps, rendered as one collapsible section) and the
// prose in between. Rendering work and prose as two separate lists put a
// mid-turn message below the whole work box and then appended later steps
// above it, so a long turn read out of order.

import type { Block } from "./types";

export type TurnSegment =
  { kind: "work"; blocks: Block[] } | { kind: "prose"; block: Block };

/** Whether a block is "work" (a step row) vs. prose. */
export function isWorkBlock(b: Block): boolean {
  return b.type === "reasoning" || b.type === "tool";
}

/** Todo-list updates render in the ActiveTodoStrip above the composer, not the transcript. */
export function isTodoTool(b: Block): boolean {
  if (b.type !== "tool") return false;
  const input = (b.input ?? {}) as Record<string, unknown>;
  return (
    input.todos !== undefined || b.name === "todowrite" || b.name === "todo"
  );
}

export function segmentBlocks(blocks: Block[]): TurnSegment[] {
  const out: TurnSegment[] = [];
  for (const b of blocks) {
    if (isTodoTool(b)) continue;
    if (!isWorkBlock(b)) {
      out.push({ kind: "prose", block: b });
      continue;
    }
    const last = out[out.length - 1];
    if (last?.kind === "work") last.blocks.push(b);
    else out.push({ kind: "work", blocks: [b] });
  }
  return out;
}

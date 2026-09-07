// Synthetic load for the browser harness (`dev:browser`), driven by URL params:
//   ?stress=200         seed 200 user/assistant pairs of realistic markdown
//   &blocks=40          ...each assistant turn carrying 40 realistic tool
//                       blocks (edits with ~2 KB diffs, bash with ~4 KB
//                       output, reads) plus a few thoughts/messages
//   &tokens=300         stream the next reply as 300 full-block re-sends
//   &cadence=16         ...one every 16 ms (backend token cadence)
//   ?fixture=<name>     seed `public/bench-fixtures/<name>.json` (gitignored
//                       export of a real session) instead of stress entries
//   &full=1             skip `lighten()` — ship full blocks like the old snapshot
// Used by scripts/bench/ui-latency.playwright.js to measure transcript
// rendering cost; no effect unless `stress`/`fixture` is present.

import type {
  AssistantEntry,
  Block,
  Entry,
  ToolBlock,
  UserEntry,
} from "./types";

const params = new URLSearchParams(location.search);
const num = (k: string, d: number) => Number(params.get(k)) || d;

export const STRESS = {
  entries: num("stress", 0),
  blocks: num("blocks", 0),
  tokens: num("tokens", 300),
  cadence: num("cadence", 16),
  fixture: params.get("fixture"),
  full: params.get("full") === "1",
};

const PROSE = `Here's what I found in \`src/config.rs\` while chasing the failing test:

1. **Trailing newline** — \`read_config\` trims the file before parsing, but the
   fixture expects it to survive the round trip.
2. The three call sites (\`server.rs\`, \`setup.rs\`, \`commands.rs\`) all pass the
   text straight through, so normalizing in one place is safe.
3. See [the tracking issue](https://github.com/acme/repo/issues/61) for context.

\`\`\`rust
pub fn read_config(path: &Path) -> Result<Config, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    parse(&text)
}
\`\`\`

| Site | Behavior | Change |
| --- | --- | --- |
| server.rs | passes through | none |
| setup.rs | trims | remove trim |

> Normalizing is safer because it keeps the fixture honest.
`;

// ── Light blocks (mirror of the backend contract) ──

const lines = (t: string) => (t === "" ? 0 : t.split("\n").length);

/** Strip the heavy fields off a tool block and leave a `summary` for the
 *  collapsed row — exactly what `chat_open`/`chat_history` ship. Recurses into
 *  a subagent's nested tool blocks. */
export function lightenBlock(b: Block): Block {
  if (b.type !== "tool") return b;
  const diff = b.diff
    ? {
        path: b.diff.path,
        add: lines(b.diff.newText),
        del: lines(b.diff.oldText ?? ""),
      }
    : null;
  const out = b.output ?? "";
  return {
    ...b,
    output: null,
    rawOutput: undefined,
    diff: null,
    light: true,
    summary: { outputLines: lines(out), outputBytes: out.length, diff },
    subagent: b.subagent
      ? { ...b.subagent, blocks: b.subagent.blocks.map(lightenBlock) }
      : b.subagent,
  };
}

export function lightenEntries(entries: Entry[]): Entry[] {
  return entries.map((e) =>
    e.type === "assistant" ? { ...e, blocks: e.blocks.map(lightenBlock) } : e,
  );
}

/** The full block `blockId` in entry `seq` — top-level or nested in a
 *  subagent — from the unlightened source entries (`chat_block_detail`). */
export function findBlock(
  entries: Entry[],
  seq: number,
  blockId: string,
): ToolBlock | undefined {
  const e = entries.find((x) => x.seq === seq);
  if (e?.type !== "assistant") return undefined;
  const walk = (blocks: Block[]): ToolBlock | undefined => {
    for (const b of blocks) {
      if (b.type !== "tool") continue;
      if (b.blockId === blockId) return b;
      const nested = b.subagent && walk(b.subagent.blocks);
      if (nested) return nested;
    }
    return undefined;
  };
  return walk(e.blocks);
}

/** `public/bench-fixtures/<name>.json`: an exported real session (full
 *  blocks). Fetched once; the mock lightens a copy for the snapshot. */
let fixtureCache: Promise<Entry[]> | null = null;
export function fixtureEntries(name: string): Promise<Entry[]> {
  fixtureCache ??= fetch(`/bench-fixtures/${name}.json`).then((r) =>
    r.ok
      ? (r.json() as Promise<Entry[]>)
      : Promise.reject(new Error(`fixture ${name}: HTTP ${r.status}`)),
  );
  return fixtureCache;
}

// ── Synthetic entries ──

/** Deterministic filler so sizes are stable run to run (no Math.random). */
const filler = (seed: number, bytes: number, width = 70): string => {
  const words = ["config", "parse", "trim", "fixture", "newline", "test", "ok"];
  let s = "";
  let i = seed;
  while (s.length < bytes) {
    let line = "";
    while (line.length < width) line += words[i++ % words.length] + " ";
    s += line.trimEnd() + "\n";
  }
  return s.slice(0, bytes);
};

/** M tool blocks with realistic payload sizes, interleaved with a thought
 *  every 6th step and a mid-turn message every 15th — the shape of a real
 *  long turn (edit-heavy, see the exported fixture). */
function stressBlocks(seq: number, m: number, t0: number): Block[] {
  const out: Block[] = [];
  for (let j = 0; j < m; j++) {
    const id = `${seq}-${j}`;
    if (j % 6 === 0) {
      out.push({
        type: "reasoning",
        blockId: `sr-${id}`,
        text: `Step ${j}: checking how \`content\` is consumed here.\n\n${filler(j, 300)}`,
      });
    }
    if (j > 0 && j % 15 === 0) {
      out.push({ type: "text", blockId: `sm-${id}`, text: PROSE.slice(0, 400) });
    }
    const base = {
      type: "tool" as const,
      blockId: `st-${id}`,
      callId: `sc-${id}`,
      status: "completed" as const,
      startedAt: t0 + j * 1000,
      endedAt: t0 + j * 1000 + 700,
    };
    const kind = j % 3;
    if (kind === 0) {
      const file = `src-tauri/src/mod${j % 7}.rs`;
      out.push({
        ...base,
        name: "edit",
        title: `Edit ${file}`,
        input: { filePath: file, oldString: "a", newString: "b" },
        output: null,
        diff: { path: file, oldText: filler(j, 1000), newText: filler(j + 1, 1100) },
        locations: [{ path: file, line: 40 + j }],
      });
    } else if (kind === 1) {
      out.push({
        ...base,
        name: "bash",
        title: "cargo test --lib",
        input: { command: `cargo test --lib config::tests::case_${j}` },
        output: filler(j, 4000),
        rawOutput: { exit: 0 },
        diff: null,
      });
    } else {
      const file = `src-tauri/src/config${j % 5}.rs`;
      out.push({
        ...base,
        name: "read",
        title: `Read ${file}`,
        input: { filePath: file, offset: j * 10, limit: 40 },
        output: filler(j, 1500),
        diff: null,
        locations: [{ path: file, line: j * 10 }],
      });
    }
  }
  return out;
}

/** N conversational pairs, seq 1..2N, so `chatOpen` can seed a long transcript. */
export function stressEntries(n: number, blocksPerTurn = 0): Entry[] {
  const out: Entry[] = [];
  const t0 = Date.now() - n * 60_000;
  for (let i = 0; i < n; i++) {
    const seq = i * 2 + 1;
    const at = t0 + i * 60_000;
    const user: UserEntry = {
      type: "user",
      seq,
      entryId: `su-${seq}`,
      display: `Question ${i + 1}: why does the config test fail on trailing newlines?`,
      sent: "",
      attachments: [],
      model: null,
      variant: null,
      agent: null,
      origin: "user",
      createdAt: at,
    };
    const work: Block[] = blocksPerTurn
      ? stressBlocks(seq, blocksPerTurn, at + 500)
      : [
          {
            type: "tool",
            blockId: `st-${seq}`,
            callId: `sc-${seq}`,
            name: "read",
            title: "Read config.rs",
            status: "completed",
            input: { filePath: "src-tauri/src/config.rs" },
            output: "…52 lines…",
            diff: null,
            startedAt: at + 500,
            endedAt: at + 900,
          },
        ];
    const assistant: AssistantEntry = {
      type: "assistant",
      seq: seq + 1,
      entryId: `sa-${seq + 1}`,
      status: "completed",
      origin: "user",
      blocks: [...work, { type: "text", blockId: `sm-${seq}`, text: PROSE }],
      summary: {
        collapsed: true,
        stepCount: work.length,
        filesEdited: [],
        commandsRun: 0,
        headline: "Read the config parser",
      },
      usage: { input: 1200, output: 340 },
      startedAt: at + 400,
      endedAt: at + 9000,
    };
    out.push(user, assistant);
  }
  return out;
}

/** Stream `tokens` growing prefixes of a long answer, each a full block (the
 *  backend's delivery contract), then call `done`. */
export function stressStream(
  emitBlock: (b: Block) => void,
  done: () => void,
): void {
  const full = PROSE.repeat(3);
  const step = Math.max(1, Math.ceil(full.length / STRESS.tokens));
  let i = 0;
  const tick = () => {
    i++;
    emitBlock({
      type: "text",
      blockId: "stress-m",
      text: full.slice(0, i * step),
    });
    if (i * step < full.length) setTimeout(tick, STRESS.cadence);
    else done();
  };
  setTimeout(tick, STRESS.cadence);
}

// Synthetic load for the browser harness (`dev:browser`), driven by URL params:
//   ?stress=200         seed 200 user/assistant pairs of realistic markdown
//   &tokens=300         stream the next reply as 300 full-block re-sends
//   &cadence=16         ...one every 16 ms (backend token cadence)
// Used by scripts/bench/ui-latency.playwright.js to measure transcript
// rendering cost; no effect unless `stress` is present.

import type { AssistantEntry, Block, Entry, UserEntry } from "./types";

const params = new URLSearchParams(location.search);
const num = (k: string, d: number) => Number(params.get(k)) || d;

export const STRESS = {
  entries: num("stress", 0),
  tokens: num("tokens", 300),
  cadence: num("cadence", 16),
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

/** N conversational pairs, seq 1..2N, so `chatOpen` can seed a long transcript. */
export function stressEntries(n: number): Entry[] {
  const out: Entry[] = [];
  const t0 = Date.now() - n * 60_000;
  for (let i = 0; i < n; i++) {
    const seq = i * 2 + 1;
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
      createdAt: t0 + i * 60_000,
    };
    const tool: Block = {
      type: "tool",
      blockId: `st-${seq}`,
      callId: `sc-${seq}`,
      name: "read",
      title: "Read config.rs",
      status: "completed",
      input: { filePath: "src-tauri/src/config.rs" },
      output: "…52 lines…",
      diff: null,
      startedAt: t0 + i * 60_000 + 500,
      endedAt: t0 + i * 60_000 + 900,
    };
    const assistant: AssistantEntry = {
      type: "assistant",
      seq: seq + 1,
      entryId: `sa-${seq + 1}`,
      status: "completed",
      origin: "user",
      blocks: [tool, { type: "text", blockId: `sm-${seq}`, text: PROSE }],
      summary: {
        collapsed: true,
        stepCount: 1,
        filesEdited: [],
        commandsRun: 0,
        headline: "Read the config parser",
      },
      usage: { input: 1200, output: 340 },
      startedAt: t0 + i * 60_000 + 400,
      endedAt: t0 + i * 60_000 + 9000,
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

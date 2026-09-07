# AGENTS.md

Guidance for AI coding agents and human contributors working in this repo.
Keep changes small, typed, and consistent with what's already here.

## What this is

BranchLab is a Tauri 2 desktop app (React 19 + TypeScript frontend, Rust
backend) that drives the `opencode` CLI across git-worktree workspaces. See
[README.md](README.md) for the user-facing overview and architecture diagram.

## Browser-only visual debugging

When a change is purely visual (layout, colors, truncation, hover states,
etc.), you don't need a running Tauri backend. Use the browser dev harness:

```bash
npm run dev:browser
```

This serves the React frontend at `http://localhost:5173` with a mocked
Tauri backend (`src/lib/api.mock.ts`). The mock includes sample projects
with deliberately long names and realistic diff stats so truncation and
overflow bugs are easy to spot.

To inspect or validate the rendered UI, use the **Playwright MCP**
(`playwright-mcp`) pointed at `http://localhost:5173`. Take screenshots,
measure element boxes, and verify text-overflow behavior without launching
the desktop app.

How the harness works:

- `index.browser.html` loads `src/main.browser.tsx` instead of `src/main.tsx`.
- `main.browser.tsx` stubs `window.__TAURI_INTERNALS__` and renders `<App />`
  with the same providers.
- `vite.config.ts` aliases `./lib/api` to `./src/lib/api.mock.ts` when
  `mode === "browser"`, so every component uses mock data.

Limitations: filesystem/git/server lifecycle flows still require
`npm run tauri dev`. The browser harness is for UI/visual verification only.

### UI latency benchmark

The harness doubles as a perf rig. `?stress=100&tokens=300&cadence=16` on the
harness URL seeds 100 markdown-heavy turn pairs and streams the next reply as
300 full-block re-sends at token cadence (`src/lib/stress.mock.ts`). To
measure against a production bundle rather than dev mode:

```bash
npx vite build --mode browser -c scripts/vite.bench.config.ts   # -> dist-bench/
npx vite preview -c scripts/vite.bench.config.ts                # :4173
```

then run `scripts/bench/ui-latency.playwright.js` through the Playwright MCP
(`browser_run_code_unsafe` with `filename`). It reports, per scenario, long
tasks and click/keydown event durations for: opening a workspace, sending
while typing during the stream, and switching My work / Home. Budget: zero
long tasks (>50 ms) and every interaction painting within one frame.

## Commands

```bash
npm install                   # install frontend deps
npm run tauri dev             # run the app (hot reload)
npm run dev:browser           # run the frontend in a browser with mocked backend
npm run build                 # tsc type-check + vite production build
npm test                      # frontend unit tests (Vitest, run once)
npm run test:watch            # Vitest watch mode
npm run test:integration      # real-engine ACP e2e (spawns `opencode acp`; needs auth+network, costs tokens)
cd src-tauri && cargo test --lib   # Rust unit tests
cd src-tauri && cargo build        # backend build
```

### Checks the CI runs

`.github/workflows/ci.yml` gates every push/PR. Run the same checks locally
before pushing — they must all pass:

```bash
# Frontend
npm run build                 # tsc strict type-check + vite build (our JS/TS lint gate)
npm run lint                  # ESLint — React Hooks rules only
npm test

# Rust (from src-tauri/)
cargo fmt --all --check       # formatting (config in src-tauri/rustfmt.toml)
cargo clippy --all-targets -- -D warnings
cargo test --lib

# Dependency security audits
npm audit --audit-level=high
cargo audit                   # from src-tauri/; needs `cargo install cargo-audit`
```

TypeScript `strict` (incl. `noUnusedLocals`/`noUnusedParameters`) is the main
frontend gate. (`noUncheckedIndexedAccess` is deliberately **off**: turning it on
produces ~90 errors across 18 files — mostly `grid[ci][ri]`-style board indexing,
`parts[0]` parser code, and test assertions — so it's a standalone cleanup, not a
free flip.) ESLint (`eslint.config.js`,
run by `npm run lint` and in CI) exists purely for what tsc can't see: it runs
`eslint-plugin-react-hooks`'s `recommended` set (rules-of-hooks, exhaustive-deps
and the React Compiler rules: `set-state-in-effect`, `refs`, `purity`,
`preserve-manual-memoization`, …) — no stylistic rules. `set-state-in-effect`
and `refs` are `warn` for now (legacy sites listed by `npm run lint`); fix a
site with `useEffectEvent`/derived state when you touch it rather than adding
disables. The **React Compiler** (`babel-plugin-react-compiler` via
`@rolldown/plugin-babel` in `vite.config.ts`) auto-memoizes components in the
build; the compiler lint rules flag what makes it bail out. Prettier
is available (`npm run format` / `format:check`) but is **not** a CI gate. Rust
style is enforced by `rustfmt` (`max_width = 120`, compact heuristics); run
`cargo fmt` before committing.

Note on the ESLint parser: `@typescript-eslint/parser` needs TypeScript's
JavaScript API, which `typescript@7` (the native compiler) no longer ships, so
the config parses with `@babel/eslint-parser` instead. Nothing here is
type-aware, so that costs us nothing.

## Architecture & boundaries

- **All filesystem / git / process work lives in Rust.** The frontend never
  touches the disk directly; it goes through Tauri commands.
- **The frontend does NO polling and NO orchestration.** It is view logic only.
  Anything periodic, stateful, or cross-workspace (git status, PR/CI monitoring,
  autofix, session state, notifications) lives in the Rust backend, which
  **pushes** state to the UI via Tauri events. Never add a `setInterval` that
  polls a Tauri command — watch/observe in Rust and emit instead.
- **`src/lib/api.ts` is the only place that calls `invoke`.** Every backend
  command gets a typed wrapper here so no raw command-name strings leak into
  components. Add new wrappers there, not inline.
- **`src/lib/events.ts` is the only place that calls `listen`.** It is the event
  analogue of `api.ts`: every backend→frontend event gets a typed wrapper here.
  Components/hooks subscribe through it, never with a raw event-name string.
  The one exception is the chat transcript: its high-frequency deltas travel
  over a per-workspace **Tauri `Channel`** bound by `chatOpen` (ordered, no
  global bus, no client-side workspace filtering) — see below.
- **The backend owns OpenCode — the frontend never talks to it.** The chat
  subsystem (`src-tauri/src/chat/`) drives OpenCode over **ACP** (`opencode acp`,
  stdio JSON-RPC via the `agent-client-protocol` crate; see `src-tauri/src/engine/`),
  normalizes it into a BranchLab domain model, caches it in **SQLite** (`chat.db`,
  independent of the engine so the transcript survives restarts + session
  compaction/clear), tracks a formal **turn** lifecycle, and pushes `ChatEvent`
  deltas to the UI. The frontend renders those deltas via `useChat` — it holds no
  connection to any engine. (This replaces the old frontend `opencode.ts` SSE.)
- **Session-driving logic runs for all enabled workspaces regardless of what's
  on screen.** The supervisor (`supervisor.rs`) subscribes to the chat manager's
  `TurnEvent` broadcast for coarse session state (`workspace:session`/`notify`)
  and runs the PR autofix/superfix loop, sending fix prompts _through the chat
  manager_ (origin=Autofix). No second engine connection.
- **ACP stops at `engine/`.** `engine/acp.rs` (the `opencode acp` driver) and
  `engine/assembler.rs` are the only files that may name an
  `agent-client-protocol` type — `grep -r agent_client_protocol src | grep -v
  ^src/engine/` must stay empty. The chat manager sees BranchLab `EngineEvent`s
  only; the single seam is `EngineEvent::Update`, which carries an opaque
  `engine::assembler::RawUpdate` straight back into the engine-owned
  `TurnAssembler` (the assembler _value_ lives in per-turn state in
  `chat/manager.rs` because it holds the live turn's blocks — the ACP _types_ do
  not). A new session-update kind gets pre-digested in `digest_update`, never
  matched in `chat/`.
- **Backend modules** are single-purpose: `git.rs` (git CLI), `project.rs`
  (registry), `chat/` (the BranchLab chat layer: `model`/`store`/`manager`/
  `events`/`commands` — no ACP types), `engine/` (the engine boundary: `acp.rs`
  drives `opencode acp`, `assembler.rs` folds session updates into the domain
  model), `tasks.rs` (the "My work" board store), `planning.rs` (AI plan/intake
  prompts over that board), `watcher.rs` (filesystem watch → `workspace:git`),
  `supervisor.rs` (turn-state ingest + PR autofix → `workspace:{pr,session,notify}`),
  `setup.rs` (background workspace provisioning: worktree checkout + project
  setup/teardown scripts, progress into the chat's setup card — creation
  commands return instantly with `Workspace.setup = provisioning`),
  `server.rs` (legacy `opencode serve` lifecycle, no longer used by chat),
  `config.rs` (opencode config), `env.rs` (PATH probe), `commands.rs` (IPC surface).
  Put new logic in the matching module.
- **Adding a chat command/event:** chat IPC lives in `chat/commands.rs` (wrapped
  in `api.ts` as `chatOpen`/`chatSend`/…) and chat deltas in `chat/events.rs` as
  variants of the tagged `ChatEvent` enum (mirrored by the `ChatEvent` union in
  `types.ts`). They are delivered over the `tauri::ipc::Channel` that
  `chat_open(workspace_id, on_event)` binds in `ChatSinks` and `chat_close`
  unbinds; the `emit_*` helpers look the sink up by workspace id, so a
  workspace that isn't open on screen receives nothing. `chatOpen` binds the
  channel and returns the snapshot in one round trip, so there is no
  subscribe-then-seed gap; `useChat` still merges the snapshot *under* any
  delta that raced in. `workspace:todos` stays a plain event (consumed outside
  the chat view).
- **Payload bounds + light snapshots:** `ToolBlock::bound_payloads` (chat/model.rs)
  runs on every tool block the assembler derives — it drops
  `rawOutput.metadata.diagnostics` (opencode ships whole-project LSP
  diagnostics per edit, ~18 MB each) and caps `rawOutput`/`input`/`output`.
  The store repairs oversized rows in a background job on launch
  (`ChatManager::repair_store`) and keeps the WAL bounded. Snapshot pages
  (`chat_open`/`chat_history`/`chat_archive`) and the turn-end `entry` re-emit
  ship **light** tool blocks (`light: true`, `summary: {outputLines,
  outputBytes, diff}`, heavy fields null); live `chat:block` deltas stay full.
  The UI renders collapsed rows from `summary` and fetches the full block via
  `chat_block_detail(workspaceId, entrySeq, blockId)` when a step is expanded.
  Bench fixtures exported from a real `chat.db` live in the gitignored
  `public/bench-fixtures/` and load with `?fixture=<name>` (add `&full=1` to
  bypass lightening); `?stress=N&blocks=M` simulates N turns with M tool blocks.
- **Engine session continuity:** `chat.db` records the ACP session id per
  conversation; on (re)spawn the engine sends `session/resume` for it unless the
  reason is "cleared" (fresh context) or the resume fails (fallback to
  `session/new`). The target is the session that ran the last user/assistant
  entry (`pick_resume` in `chat/store.rs`), not the newest row: older builds
  opened an empty session per launch. `resume_target` in `chat/manager.rs`
  applies the clear rule. The `unstable_*`
  ACP features enabled in `Cargo.toml` (tool-call names, compaction updates)
  are client-side hooks only — opencode ≤1.18.29 doesn't send them yet.
- **Provider usage limits** live in `usage.rs`: it reads the credentials the
  user already has (Claude Code's keychain item, opencode's `auth.json`), calls
  each provider's usage endpoint (Claude and Codex ones are undocumented),
  polls every 5 min + after turn end with a 60 s floor and a 10 min 429
  cooldown, and pushes `usage:limits`. It never refreshes OAuth tokens (refresh
  tokens rotate — a second refresher logs the user out of Claude Code); on 401
  it reports "Sign in again in Claude Code". Frontend: `useUsage` provider,
  `UsageTab` in Settings, `UsagePill` in the composer (provider = prefix of the
  active model id, see `lib/usage.ts`).
- **Subagent peek/steer:** opencode's `task` tool runs a child session that ACP
  filters out until the client `session/load`s it on the same connection. The
  engine passes `--port` to `opencode acp`, and on a `Think` tool call asks
  that process's `GET /session/<main>/children` for the newest child, loads it,
  and routes its updates as `EngineEvent::ChildUpdate`. The manager folds them
  into a per-child `TurnAssembler` and mirrors the blocks into the parent
  `ToolBlock.subagent` (persisted with the entry, re-emitted like any block).
  `chat_subagent_send`/`chat_subagent_cancel` prompt/cancel the child over the
  same connection — never `session/close` a live child (it aborts the task).
- **Workspace switching** keeps the last 3 `SessionView`s mounted inside React
  `<Activity>` (`App.tsx`, `MAX_MOUNTED_SESSIONS`), so returning is instant and
  keeps scroll/expanded state; hidden trees pause their effects, so `useChat`
  re-opens (and re-seeds) on reveal.

## Adding a Tauri command (the common task)

A backend capability reaches the UI through five touch points. Follow the
existing `read_file` / `workspace_files` commands as the template:

1. **Logic** in the relevant module (e.g. `git.rs`) — a plain function with a
   `Serialize` return type if it's structured.
2. **Command** in `src-tauri/src/commands.rs` — a thin `#[tauri::command]`
   wrapper that resolves the workspace/registry and calls the logic.
3. **Register** it in the `tauri::generate_handler![...]` list in
   `src-tauri/src/lib.rs`.
4. **Type** the return shape in `src/lib/types.ts` (mirror the Rust struct;
   field names are snake_case as serialized by serde).
5. **Wrapper** in `src/lib/api.ts` — a typed `invoke<T>(...)` function. Tauri
   converts camelCase JS args to snake_case Rust params automatically.

## Adding a backend→frontend event (pushing state)

Prefer this over any polling. State the backend computes/observes reaches the UI
as a Tauri event:

1. **Emit** in `watcher.rs` or `supervisor.rs`: `app.emit("workspace:foo", payload)`
   (needs `use tauri::Emitter;`). Emit **only on change** — compare against the
   last emitted payload to avoid flooding.
2. **Payload struct** in Rust: `#[derive(Serialize, Clone, PartialEq)]` with
   `#[serde(rename_all = "camelCase")]` so the TS side gets camelCase fields.
3. **Type** the payload in `src/lib/types.ts` (mirror the struct, camelCase).
4. **Wrapper** in `src/lib/events.ts` — an `onWorkspaceFoo(cb)` that calls
   `listen` and returns the unsubscribe function. Add a matching no-op/canned
   emitter to `src/lib/events.mock.ts` (and, if useful, drive it from
   `api.mock.ts`) so `dev:browser` still renders.
5. **Subscribe** in a hook/provider; call `resync()` once after attaching
   listeners if you need the current snapshot (events aren't buffered).

## Changelog (required for every bugfix/feature)

Every user-visible bugfix or feature MUST add an entry to `CHANGELOG.md` in the
same change/PR. The file follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/):

- Add entries under the `## [Unreleased]` section at the top, in the matching
  category: `Added` (new features), `Changed` (changes to existing behavior),
  `Fixed` (bugfixes), `Removed`, `Deprecated`, or `Security`. Create the
  category heading if it doesn't exist yet; keep the order above.
- Write for users, not developers: describe the visible behavior ("Fix chat
  scroll jumping when a turn completes"), not the implementation ("refactor
  useChat effect deps"). One `-` bullet per change, imperative mood.
- Pure refactors, CI, docs, or test-only changes don't need an entry.
- **The `[Unreleased]` section describes each change as the user will FIRST
  experience it.** When later work in the same cycle alters or removes an
  unreleased behavior, rewrite the existing entry — never add "Changed"/
  migration notes for intermediate states no user ever saw (e.g. a feature
  built one way and reworked before release gets one entry describing the
  final form).
- On release, the `[Unreleased]` section becomes that version's release notes:
  it is renamed to `## [x.y.z] - YYYY-MM-DD` and a fresh empty `[Unreleased]`
  section is added above it (see RELEASING.md).

## Conventions

- **TypeScript:** function components with hooks; no class components, no global
  state library. Per-workspace UI state lives in `App.tsx` and is passed down.
  Use the `@/` import alias for `src/`. Use `cn()` (from `lib/utils`) for
  conditional classes.
- **Styling:** Tailwind v4 + shadcn/ui primitives in `components/ui/`. Match the
  existing token-based classes (`text-muted-foreground`, `border-border`,
  `bg-accent`, etc.) so theming works — don't hardcode colors.
- **Tab/panel pattern:** the center area (`WorkspaceView`) and right panel
  (`ChangesPanel`) are tab routers driven by a `CenterTab`/`Tab` union; extend
  the union and the render switch rather than adding parallel components.
- **Rust:** shell out to `git` (no libgit2). Use the `git()` helper for commands
  whose exit status matters, `git_out()` for ones where nonzero is normal
  (e.g. `diff --no-index`). Return `Result<_, String>` for fallible commands.
- **Comments** explain _why_, not _what_. Keep the existing density.

## Testing

- **Frontend:** Vitest, two projects (`vitest.config.ts`); `npm test` runs both.
  - `unit` — `src/**/*.test.ts`, colocated with the module, in plain Node
    (`environment: "node"`) with **no Tauri runtime**. This is where nearly
    everything belongs: pure logic (`lib/diff.ts`, `lib/chatState.ts`,
    `lib/router.ts`, parsers, formatters). Logic worth testing that currently
    lives inside a component or hook gets **extracted to `lib/` first** — the
    hook keeps only the React binding (see `useChat`/`useAppRouter`).
  - `harness` — `src/**/*.test.tsx` in jsdom against the browser dev harness,
    mirroring `vite.config.ts`'s `mode === "browser"` aliasing so components
    run on `api.mock`/`events.mock` and a test can drive a real event timeline
    with `mockEmit`. Deliberately kept to one end-to-end flow
    (`Chat.harness.test.tsx`): the mocks are a debugging aid, not a contract,
    and a broad component suite on their canned timelines becomes a second
    thing to keep in sync.

  Import `describe/it/expect` from `vitest` explicitly (no globals).
- **Rust:** `#[cfg(test)] mod tests` at the bottom of the module, using only
  `std` (no extra test crates). For filesystem tests, create a throwaway dir
  under `std::env::temp_dir()` and clean it up on `Drop` — see `git.rs` tests.

## Gotchas

- **macOS-only externals:** `open_external` in `commands.rs` shells out to
  `open`. Anything touching "open in editor/terminal/Finder" won't work on
  other platforms yet.
- **Path safety:** when reading workspace files, reject paths containing `..`
  (see `git::read_file`). Frontend-supplied paths come from `list_files` and are
  repo-relative, but validate defensively.
- **Registry & worktrees** live under the Tauri app data dir
  (`registry.json`, `worktrees/`), not in the project repo — deleting a project
  in the UI doesn't touch the user's actual repo beyond removing the worktree.
- **Servers are ephemeral:** spawned on demand and reaped after idle timeout;
  never assume a workspace's server is running — start/await health first
  (see `WorkspaceView`).
- **Node version:** Vite 8 / Vitest 5 require Node 22.12+ (Vitest 5 dropped Node 20; Node 18/20 are
  unsupported — the build/test commands will fail on it). If `node -v` shows 18,
  use a newer Node (e.g. Homebrew `node@22`) on your `PATH`.

## OpenCode / ACP notes

- **Config options** are advertised over ACP as **Session Config Options**
  (`session/new` response + `config_option_update`), surfaced as `ConfigOption`s
  and driven by the `ConfigSelect` composer control; change one via
  `chat_set_config(id, value)`. A new session advertises `model` and `mode`;
  once a **variant-capable model** is selected, opencode adds a dynamic
  **`effort`** option (category `thoughtLevel`, values from the model's
  `variants`, e.g. low→max) — this is the composer's thinking-level dropdown.
- **The `set_config_option` RESPONSE is the only place dynamic options appear.**
  opencode does not emit a `config_option_update` for its own response, so the
  engine maps `resp.config_options` and forwards them as
  `EngineEvent::ConfigChanged`; the manager folds them into `conv.config` and
  emits `chat:config`. (Setting `effort` before a variant-capable model is
  selected is rejected as "unknown config option" — the option only exists
  while the current model has variants; switching models resets it to the
  model's default.) The chosen effort is stored in ACP session state and
  applied by opencode to every prompt of that session. The chosen model and
  level are **persisted per workspace** in the registry (`Workspace.model` /
  `Workspace.effort`, written on `chat_set_config`). On session `Ready` the
  manager re-applies the model (priority: pre-restart stash → workspace
  persisted → global default — opencode ACP always boots at its own built-in
  default and ignores the config's top-level `model`), and
  `apply_desired_effort` re-applies the level on every `Ready` and
  `ConfigChanged` — so both survive app restarts, compact/clear (where
  pre-restart stashes win), and model switches (which reset opencode's session
  effort to the model default).
  Reasoning is **never** written into `opencode.json` (the old per-model
  config-file mechanism was removed).
- **AI titles:** opencode does not auto-title (no `SessionInfoUpdate`). The
  `chat_generate_title` command generates one via a **throwaway session on the
  workspace's existing ACP connection** (no extra process; its text is collected
  in the engine, not shown as transcript); the frontend falls back to a
  deterministic first-few-words title if it fails.
- **Slash commands** arrive over ACP as `AvailableCommandsUpdate` (`chat:commands`);
  opencode expands `/cmd args` server-side, so the composer sends raw text
  (display === sent). **Todos**: opencode emits its plan as a `todowrite` **tool
  call** (rendered inline) rather than an ACP `Plan`, so the manager also derives
  the composer's TodoButton list from that tool's `todos` input (keyed on the
  input shape, since ACP reports it as `ToolKind::Other`); the `Plan` path is kept
  as a fallback. Both emit `workspace:todos`. **Permissions** come from
  `session/request_permission` (`chat:permission` → `PermissionView`).
- **Config changes** (model/mode) are applied optimistically in `ChatManager`
  and re-emitted as `chat:config` — opencode does not reliably echo a
  `config_option_update` for `set_config`, so relying on it left the selector
  snapping back. The `model` option uses the searchable `ModelSelector`
  (enabled-set stored in prefs `disabledModels`); other options use `ConfigSelect`.
  Engine restarts and config changes append a **System** entry to the transcript.
- **Backend debug log:** `src-tauri/src/logx.rs` writes a timestamped, tailable
  logfile to `<app_data_dir>/branchlab.log` (truncated per launch, mirrored to
  stderr). Use `crate::logf!("area", "…")` for off-screen paths (ACP updates,
  set_config, MCP/LSP serve, PR poll). The `log_path` command + the tools panel's
  "Open debug log" button expose it to the user.
- **MCP/LSP status** is the one thing ACP doesn't expose. The `workspace_tools` /
  `mcp_connect` / `mcp_disconnect` commands read it from a **supplemental,
  on-demand `opencode serve`** (started by `ServerManager` when the ServerTools
  panel opens, idle-reaped) via the thin `engine/opencode_http.rs` client — the
  sole remaining OpenCode HTTP surface.

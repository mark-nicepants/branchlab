# Changelog

All notable changes to BranchLab are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.6.0] - 2026-09-07

### Added

- Provider usage limits: when a Claude subscription (via Claude Code's login),
  GitHub Copilot or Kimi for Coding is attached, Settings gains a "Usage" tab
  with each provider's rate-limit windows (used %, reset time, extra-usage
  credits), refreshed every few minutes and after each turn, and the composer
  shows a compact "5h 43% · wk 12%" pill for the active model's provider.
- See inside a subagent while it works: a "Subagent" step expands live into
  the child session's own thoughts, tool calls and messages, and you can steer
  it mid-run (type a message into the step) or stop it. The nested transcript
  is kept with the conversation.

### Changed

- Finished "Worked N steps" sections start collapsed when you open a
  conversation (a running turn's live section still opens); expand one to see
  its steps, and expand a step to load its detail.

### Fixed

- Opening a workspace with huge tool outputs no longer hangs: opencode attaches
  whole-project diagnostics (up to ~18 MB per edit) to every edit tool call and
  BranchLab stored them verbatim, so one long turn could weigh 500+ MB. New
  turns are bounded at the engine boundary, and existing databases are repaired
  in the background on first launch (one real database went from 1.1 GB to
  5 MB). Opening a conversation now ships a light snapshot and loads a step's
  output or diff only when you expand it.
- Long agent turns now read in order: when the agent writes a message
  mid-turn, the "Worked N steps" box closes there and later steps open a new
  box below the message, instead of being appended above it.

## [0.5.0] - 2026-09-07

### Added

- BranchLab checks the installed opencode version at startup and shows an
  "Update opencode to version x.y.z" prompt with a one-click "Update now" when
  it is older than the version BranchLab is tested against.
- Switching back to a recently used workspace is instant and keeps its scroll
  position, expanded steps and loaded diffs (the last three stay mounted).
- The window remembers its size and position between launches.
- The in-app updater shows download progress.
- Tool calls show the agent's programmatic tool name and a "Context compacted"
  note appears when the agent reports compaction — once opencode's ACP server
  starts sending them (inert today).

### Changed

- After an app restart or engine restart the agent resumes its previous
  OpenCode session, so it keeps its context instead of starting blank. "Clear
  context" still starts a fresh session.
- Chat updates reach the window over a dedicated ordered channel per workspace
  instead of the global event bus.
- The chat stays responsive on long transcripts: streaming tokens and typing
  in the composer no longer re-render (and re-parse the markdown of) every
  earlier message, and opening a workspace paints immediately and fills the
  transcript in without freezing the window.
- Creating a workspace, quick chat or PR checkout, removing a project,
  discarding a file and toggling an MCP server now acknowledge the click at
  once (spinner / loading toast / optimistic state) instead of waiting for the
  backend.
- Stop, model/effort changes, permission answers, renames, project edits and
  board changes no longer run on the UI thread, so they can't stall the window
  while a reply is streaming.
- Streaming updates are coalesced to ~30 per second and the file watcher does
  less git work per change, cutting CPU use during long agent turns.
- The Changes tab re-reads only the files whose diff actually changed instead
  of every file on each update.
- Faster startup: settings, the My work board and dialogs load on first use,
  and an unused bundled font was removed.

## [0.4.0] - 2026-08-30

### Added

- Agent sessions can see AND write to the board: BranchLab registers a
  built-in MCP server with opencode, so any session can pull live task
  details (`branchlab_list_tasks`, `branchlab_get_task` — description,
  state, subtasks, blockers, the activity feed including your comments),
  post findings to another task's feed (`branchlab_comment_task` — the
  receiving task's future session gets them in its kickoff), and file
  follow-up tasks it discovers (`branchlab_create_task`, marked as
  agent-filed). Writes go through the running app, never a second writer.
- Every finished agent turn drops a one-line AI summary of what was done
  into the task's activity feed — review the board without opening each
  session.
- Task sessions know their place: a subtask's kickoff prompt carries the
  parent's goal and the sibling map (so the agent scopes its work instead of
  rediscovering the whole batch), and task worktrees get real branch names
  (`task/6-research-the-codebase`) instead of random codenames.
- Dragging a parent task to "In progress" delegates the whole batch: its
  not-yet-started subtasks queue up behind it and dispatch in dependency
  order under the parallel-session cap.
- Tasks can have subtasks: open a task and add them one by one, paste a
  simple list to split it — or hand the AI anything messy ("Split with AI"):
  a client email, meeting notes, or Excel rows, pasted or dropped in as a
  text file, become subtasks with estimates and ordering. A "Suggest plan" button asks the AI
  to order them — which subtask is blocked by which, shown as "after #N"
  chips — and estimate their size. A parent card shows a full-width subtask
  bar with one status-colored segment per child (done, in review, active,
  todo) plus a done count; clicking the bar drills into a board of just the
  children (Esc goes back), and when the last child lands in Done, a toast
  offers moving the parent there too.
- Every task can carry a size estimate and explicit "Blocked by" / "Blocks"
  relationships, edited right in the task dialog — and importing a GitHub
  issue brings along its Estimate from any GitHub Projects board it sits on.
  Estimates are unit-aware: story points by default, or hours or t-shirt
  sizes (XS–XL), set globally in Settings → General with a per-project
  override in the project's settings; AI estimate suggestions and every
  estimate display follow the configured unit.
- Task cards got a GitHub-Projects-style redesign: a state glyph
  (todo / queued / working / review / done), the project + task number
  reference line, and compact chips for live status, the PR with its CI
  checks, the diff size, and blocked-by dependencies.
- Tasks can carry file attachments: pick files with the task view's Attach
  button or drop them anywhere on the description area (25MB per file).
  Chips under the description open a file with its default app and remove on
  hover ×; attached files are visible to the task's agent sessions and over
  MCP, and attach/remove events land in the activity feed.
- Opening a task now shows a full task view instead of a form: a main column
  with the markdown description (click the title or hover-pencil to edit —
  changes save as you go), the subtasks list with a mini progress bar (click
  a subtask to open it), and a Linear-style activity feed — every event
  reads as an actor-prefixed sentence ("You created the task", "Agent
  finished a turn — moved to Needs review") with comment bubbles from you
  and the agent in between. The composer at the bottom takes plain comments
  or slash commands: /start [instructions] boots the task's session, /send
  <message> prompts it, /stop aborts its turn, /done marks the task done.
- The task view has a Linear-style properties rail: status/column, project,
  estimate (points/hours edit inline in place; t-shirt sizes pick from a
  list), and blocked-by/blocks as rows with command-menu pickers, a parent
  row on subtasks that jumps to the parent task, plus a session section with
  the live status chip, "Open session" (or "Start session"), and the
  uncommitted diff size.
- Task keyboard shortcuts: inside a task, S/P/E/B/⇧B open the property
  pickers (with focus landing in the picker so the arrow keys work
  immediately), A focuses the add-subtask input, O opens (or starts) the
  session, / focuses the comment composer, and Enter/⌘↵ sends a comment. On
  the board, F opens the project filter. Press ? anywhere on the board or in
  a task for the full shortcut map.
- "My work" is now a task board with a built-in agent workflow. Four fixed
  columns — Todo, In progress, Needs review, Done — where dragging a card
  into "In progress" delegates it: the agent picks it up automatically (two
  at a time; a "queued" chip shows while it waits), and when it finishes a
  turn the card lands in "Needs review" with a "Ready for review" toast.
  Reviewing in the session (inline diff comments, or any message) sends the
  card back to In progress; a merged PR lands it in Done. Tasks without a
  project run as quick chats.
- Task cards carry their session: a live status chip (queued / working /
  needs you / in review / …) that jumps straight into the conversation, and
  the agent receives the full task context (title, description, project)
  with a TASK badge on the first message.
- Every task has a number (#1, #2, …) shown on its card and dialog — the
  agent is told to reference it, and a task chip in the session header jumps
  back to the exact card on the board.
- Moving a card to Done with a live session offers to clean up its
  workspace — and after cleanup the card keeps the conversation: a "history"
  chip in the card's corner (and a History row in the task view's session
  section) opens the full read-only transcript for future reference.
- Tasks are quick to capture: a Linear-style create dialog (N, or "Add task"
  on a column) with a borderless title + description, a chip per property —
  status, project, estimate, blocked-by, and import-from-GitHub-issue (with
  search, sorted by last update, estimate carried over) — each with its own
  key (S/P/E/B/I), ⌘↵ to create, and a "Create more" switch for rapid entry.
  Per-column quick-add and the board's project filter round it out.
- Deleting a workspace that has a linked task asks whether to mark the task
  done instead of deciding for you.
- When a workspace's pull request is merged, a notice appears in its chat
  with a "Delete workspace" button — teardown runs, the session closes, and
  uncommitted changes still get the usual warning first.
- Settings → General has a "Check now" button for updates, with the time of
  the last check shown next to it. Manual checks always report their result —
  including "You're on the latest version".
- Finished turns show what they cost: the per-turn token usage the engine
  reports (input, output, reasoning, cache) now reaches the transcript
  footer that was built for it.

### Fixed

- Quitting BranchLab now shuts down the agent engines and any running setup
  scripts it started, instead of leaving them alive in the background.
- Streamed text and reasoning segments no longer overwrite each other in a
  live turn: every block now reaches the transcript under its own id, so a
  turn with several thinking/text passages shows all of them while streaming
  (reloading already showed them correctly).
- Stopping a turn, switching the model or a session setting, and answering a
  permission request now show an error toast when the backend can't do it,
  instead of silently doing nothing.
- The `+`/`−` line counts on an edit step no longer skip lines that start with
  `---` or `+++` (YAML separators, markdown rules, front matter).
- A crash or power loss mid-write can no longer wipe your projects or task
  board: the registry and board files are written atomically, and a corrupt
  file is set aside as `.bad` (and reported in the log) instead of being
  silently replaced with an empty one.
- Restarting a workspace's tool server no longer freezes the whole window
  for up to 20 seconds when the server is slow to come up; heavier git and
  chat operations also moved off the UI thread.
- Autofix could silently wedge for a workspace if its fix prompt lost a
  race with a user prompt — it now logs and retries on the next check.
- Restarting the engine (or clearing the session) mid-turn no longer leaves
  a phantom spinning turn in the transcript, and a prompt sent while the
  engine is down now fails visibly instead of queuing forever.
- A rendering error in one chat message (or one screen) no longer takes down
  the whole window — it's contained to that message with everything else
  still usable.
- Switching to a workspace mid-turn now shows its current todo list right
  away instead of waiting for the next update, and a todo/turn update can
  no longer slip through unrecorded while a chat view is (re)mounting.
- Discarding a file's changes now reports failure instead of silently
  pretending the file was reverted; removing a project does the same.
- The "Ready for review" toast no longer stacks duplicates, and stays
  quiet when you're already looking at that session.
- Streamed agent thoughts and prose no longer garble mid-turn (doubled
  words, a later thought overwriting an earlier one, thoughts missing from
  a finished turn until the session was reopened): every streaming update
  now carries the full authoritative block, and a finished turn re-syncs
  the whole transcript entry.

## [0.3.0] - 2026-08-13

### Added

- AI-generated setup scripts: adding a project now opens its settings on the
  Scripts tab, where "Generate with AI" reads the repo's manifests and README
  and proposes setup/teardown scripts — filled into the form for review, never
  saved without you.
- Per-project setup and teardown scripts (Project settings → Scripts): the
  setup script runs once in every fresh workspace before the first prompt,
  with live progress shown as a step card in the chat (and a "Retry setup"
  button on failure); the teardown script runs before a workspace is deleted.
- New workspaces open instantly — provisioning continues in the background,
  with a spinner in the sidebar while a workspace is setting up or being
  deleted, and a warning icon when setup failed.

### Fixed

- Deleting a workspace whose worktree directory was removed or broken outside
  the app (git's "is not a working tree" error) now succeeds instead of
  failing — including via "Delete anyway".
- The delete-workspace error toast shows a short message instead of raw git
  output, and "Delete anyway" reports its own failures cleanly.

### Changed

- The app window now appears ~340ms after launch with the full UI (sidebar,
  home, review inbox) instead of ~5s of nothing. The login-shell PATH probe is
  cached between launches, the window is revealed on the first rendered frame
  rather than a stuck animation-frame wait, the environment check no longer
  blocks the shell, and startup git work moved off the UI thread.

### Removed

- The "Default model" field in project settings — it was never applied to new
  sessions. Model choice is remembered per workspace and via the global
  default, as before.

## [0.2.0] - 2026-07-05

### Added

- Quick chats: context-free conversations with the agent — no project, no
  worktree, no git. Each quick chat gets an app-managed scratch directory
  with its own OpenCode server, full tool access, and an AI-generated title
  from the first message. They persist across restarts (chat history
  included) until deleted; deleting one also removes its scratch directory.
  Start one from the sidebar's Quick chats group.

- Redesigned Home composer: the destination now lives inside the message box
  — a project · branch chip pair, plus an always-visible "Quick chat" toggle
  (⌘K flips it) that fades the project out and routes the prompt to a fresh
  quick chat. The prompt typed on Home is delivered to the agent as the
  session's first message.

- AI branch naming: a new session's codename branch (e.g. `bubbly-cheetah`)
  is renamed to a conventional name proposed by the model from your first
  message (e.g. `feature/dark-mode-toggle`) — skipped for PR checkouts,
  branches already pushed to origin, and name collisions.

- Live branch tracking: when the agent renames or switches the branch inside
  a workspace, the sidebar and session header update within a second, the
  registry stays in sync, and merge/push/PR operate on the real branch.

- Redesigned AI chat transcript: every agent step collapses to one line with
  a fixed grammar (status · icon · verb · object · outcome) and expands in
  place to a custom view per kind — terminal output for commands, diffs for
  edits, results for searches, markdown for thoughts and subagents — with
  per-step and per-turn durations. The work section is open by default and
  carries a summary header (commands run, +added −removed, duration).
- Permission requests now appear inline under the tool call that asked,
  as a highlighted card, instead of floating at the bottom of the chat.

- Update availability now shows everywhere it matters: a badge on the
  settings gear, and an update banner with an "Update & restart" button at
  the top of Settings → General.
- The "Automatically check for updates" toggle is now functional — switch it
  off to stop the app from polling the release feed.

### Changed

- Quick chat rows in the sidebar now use the same design and menus as
  workspace rows, including right-click actions and "Open in
  terminal/Finder/IDE" (quick chats live in a real directory on disk).

- Uniform message design: user messages sit right, agent turns left (both
  capped at 80% width), system notices are centered pills, and structured
  cards (review feedback, the agent's work section) share one base component
  with matching header/body/footer bands.
- Thoughts render as markdown, and todo-list updates no longer appear in the
  transcript (they live in the strip above the composer).

- The update toast is now compact: a one-line notice instead of the full
  release notes (read them anytime in Settings → General or the changelog).

- New macOS app icon (rounded-square glyph artwork) across the bundle, dock,
  in-app favicon, and the website.

### Fixed

- The init prompt entered when creating a workspace (New Workspace modal, and
  now the Home composer) was stored but never sent to the agent; it is now
  delivered as the first message once the chat is ready, exactly once — an
  undelivered prompt survives for the next open instead of being lost.
- Auto-sent first messages could leave the transcript blank until the session
  was reopened (the send raced the chat event listeners still attaching);
  programmatic sends now wait for the listeners.

### Security

- Patched `quinn-proto` (QUIC, via the HTTP client stack) to 0.11.16 for
  RUSTSEC-2026-0185 — remote memory exhaustion through unbounded out-of-order
  stream reassembly.

## [0.1.1] - 2026-07-04

### Added

- Anonymous usage telemetry (self-hosted Umami): screen views and coarse
  feature counts (session created, PR created, autofix runs) — never code,
  paths, prompts, or anything identifying. Opt out anytime in
  Settings → General → "Share anonymous usage data".
- Centralized in-app routing: every screen change flows through one router,
  which also powers the telemetry pageviews.

### Fixed

- Review comments could be sent to the agent twice; batched review feedback
  now sends exactly once.

## [0.1.0] - 2026-07-04

### Added

- Auto-update support: the app checks the release endpoint on launch (and every
  4 hours) and shows a toast with release notes and a one-click
  "Update & restart" action.
- DMG bundle target for macOS distribution, plus a release script
  (`scripts/release.sh`) that builds a signed universal DMG + updater artifacts
  and generates `latest.json`.

### Changed

- New app icon and logo glyph across the macOS bundle, the in-app sidebar, and
  the favicon.

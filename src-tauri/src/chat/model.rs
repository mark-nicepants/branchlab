//! The normalized chat domain model.
//!
//! These types are BranchLab's own shapes — deliberately decoupled from both the
//! OpenCode HTTP API and the raw ACP wire protocol. They are the single schema
//! shared by the SQLite store, the delta events, and the frontend (`types.ts`
//! mirrors them, camelCase). Engine-specific data is mapped into this model in
//! `crate::engine::assembler`; nothing downstream sees ACP or OpenCode shapes.

use serde::{Deserialize, Serialize};

/// Monotonic per-store ordering key (the `entries` rowid). Doubles as the
/// pagination cursor: entries render ascending by `seq`, history pages backward.
pub type Seq = i64;

/// A BranchLab conversation — one per workspace today, but able to span many
/// engine sessions over its life (compact/clear/reload each start a new one
/// while the timeline continues unbroken).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    /// Stable ULID (never the engine's session id).
    pub id: String,
    pub workspace_id: String,
    pub created_at: i64,
    /// The engine (ACP) session id currently driving new turns, if any.
    pub active_engine_session: Option<String>,
}

/// Why a new engine session was opened under a conversation. The timeline keeps
/// all prior entries regardless — the reason is metadata for the UI divider.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SessionReason {
    /// The conversation's first session.
    Started,
    /// Context was compacted; a fresh engine session continues the thread.
    Compacted,
    /// The user cleared context; a fresh engine session, history retained.
    Cleared,
    /// Reconnected after a restart / engine reap.
    Reloaded,
}

/// Who caused a turn. The supervisor keys its autofix hand-off on this so a
/// background fix turn is never confused with the user chatting.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TurnOrigin {
    User,
    Slash,
    Lifecycle,
    Init,
    Autofix,
    /// A board-task dispatch (queued card picked up, or Start on a card).
    Task,
}

/// The turn lifecycle. `Queued -> Streaming -> (AwaitingPermission <-> Streaming)
/// -> terminal`. Terminal states trigger structural collapse.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TurnStatus {
    /// Prompt dispatched; no engine update seen yet.
    Queued,
    /// Actively producing content / running tools.
    Streaming,
    /// Blocked on a permission (ACP `session/request_permission`).
    AwaitingPermission,
    /// Finished normally (`stopReason` end_turn / max_tokens / etc.).
    Completed,
    /// Aborted by the user or `stopReason` cancelled.
    Cancelled,
    /// Transport/session error, or interrupted by a restart.
    Failed,
}

/// A pasted/attached file on a user message.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub mime: String,
    /// Data URL or file URL, as sent to the engine.
    pub url: String,
    pub filename: Option<String>,
}

/// A tool call's runtime status, mapped from ACP tool-call statuses.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ToolStatus {
    Pending,
    Running,
    Completed,
    Failed,
}

/// A file edit rendered by the diff viewer. Carries the raw old/new text —
/// the frontend synthesizes the unified diff.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DiffBlock {
    pub path: String,
    pub old_text: Option<String>,
    pub new_text: String,
}

/// A file location a tool touched (ACP `ToolCallLocation`) — powers
/// click-through and "L88–140"-style range hints in the step rows.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ToolLocation {
    pub path: String,
    pub line: Option<u32>,
}

/// A tool-call block within an assistant turn.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ToolBlock {
    pub block_id: String,
    /// ACP toolCallId — the stable upsert key across ToolCall/ToolCallUpdate.
    pub call_id: String,
    /// Normalized tool name (e.g. "edit", "bash", "read").
    pub name: String,
    pub title: Option<String>,
    pub status: ToolStatus,
    pub input: serde_json::Value,
    pub output: Option<String>,
    pub diff: Option<DiffBlock>,
    /// File locations reported by the tool (ACP `locations`).
    #[serde(default)]
    pub locations: Vec<ToolLocation>,
    /// The tool's structured result (ACP `raw_output`), e.g. exit codes.
    #[serde(default)]
    pub raw_output: Option<serde_json::Value>,
    /// Local receipt timestamps (ACP tool calls carry none): first seen /
    /// first terminal status. Drives the per-step duration in the UI.
    #[serde(default)]
    pub started_at: Option<i64>,
    #[serde(default)]
    pub ended_at: Option<i64>,
    /// Live peek into the child session a `task` (subagent) tool spawned: its
    /// transcript rides INSIDE the parent tool block, so it persists with the
    /// entry and re-emits over the ordinary `chat:block` path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<SubagentView>,
    /// Size facts about the heavy fields, filled in by [`ToolBlock::lighten`]
    /// so a light block can still render its "+12 −3" / "40 lines" hints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<ToolSummary>,
    /// True when `output`/`raw_output`/`diff` were stripped for the snapshot;
    /// the frontend fetches them via `chat_block_detail` on expand.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub light: bool,
}

/// What a lightened tool block remembers about the payload it dropped.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ToolSummary {
    /// Non-blank lines of `output`.
    pub output_lines: u32,
    pub output_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<DiffSummary>,
}

/// Line counts of a dropped `DiffBlock`, matching the frontend's `diffStats`
/// (`t.split("\n").length`, 0 for empty text).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiffSummary {
    pub path: String,
    pub add: u32,
    pub del: u32,
}

/// `raw_output` above this is replaced by a `{truncated, bytes}` stub.
const RAW_OUTPUT_MAX: usize = 64 * 1024;
/// `output` above this keeps its head plus a truncation marker.
const OUTPUT_MAX: usize = 256 * 1024;
/// `input` above this is replaced by a `{truncated, bytes}` stub.
const INPUT_MAX: usize = 16 * 1024;

impl ToolBlock {
    /// Cap the payloads an engine can attach to a tool call. opencode attaches
    /// whole-project LSP diagnostics to every edit's `raw_output` (~18 MB each
    /// on a real repo), which BranchLab never renders — one turn reached 544 MB
    /// on disk and was rewritten every streaming flush. Applied when the block
    /// is built (`engine/assembler.rs`) and by the store's one-off repair of
    /// existing rows. Returns whether anything changed.
    pub fn bound_payloads(&mut self) -> bool {
        let mut changed = false;
        if let Some(raw) = self.raw_output.as_mut() {
            changed |= strip_diagnostics(raw);
            changed |= shrink_json(raw, RAW_OUTPUT_MAX);
        }
        if let Some(out) = self.output.as_mut() {
            if out.len() > OUTPUT_MAX {
                let cut = floor_char_boundary(out, OUTPUT_MAX);
                let more = out.len() - cut;
                out.truncate(cut);
                out.push_str(&format!("\n… [truncated {more} more bytes]"));
                changed = true;
            }
        }
        changed |= shrink_json(&mut self.input, INPUT_MAX);
        if let Some(sub) = self.subagent.as_mut() {
            for b in &mut sub.blocks {
                if let Block::Tool(t) = b {
                    changed |= t.bound_payloads();
                }
            }
        }
        changed
    }

    /// Strip the heavy fields for the snapshot path (`chat_open`, history
    /// pages, the turn-end re-emit), leaving a `summary` of what was dropped.
    /// The full block stays in SQLite / the live turn for `chat_block_detail`.
    /// Nested subagent tool blocks lighten too; their text/user/reasoning
    /// blocks are small and stay.
    pub fn lighten(&mut self) {
        if self.light {
            return;
        }
        let output = self.output.as_deref().unwrap_or("");
        self.summary = Some(ToolSummary {
            output_lines: output.lines().filter(|l| !l.trim().is_empty()).count() as u32,
            output_bytes: output.len() as u64,
            diff: self.diff.as_ref().map(|d| DiffSummary {
                path: d.path.clone(),
                add: diff_lines(&d.new_text),
                del: diff_lines(d.old_text.as_deref().unwrap_or("")),
            }),
        });
        self.output = None;
        self.raw_output = None;
        self.diff = None;
        self.light = true;
        if let Some(sub) = self.subagent.as_mut() {
            lighten_blocks(&mut sub.blocks);
        }
    }
}

/// Apply [`ToolBlock::bound_payloads`] to every tool block in a turn; true if
/// any changed.
pub fn bound_blocks(blocks: &mut [Block]) -> bool {
    let mut changed = false;
    for b in blocks {
        if let Block::Tool(t) = b {
            changed |= t.bound_payloads();
        }
    }
    changed
}

/// The tool block with `block_id`, searching nested subagent transcripts too.
pub fn find_tool<'a>(blocks: &'a [Block], block_id: &str) -> Option<&'a ToolBlock> {
    blocks.iter().find_map(|b| match b {
        Block::Tool(t) if t.block_id == block_id => Some(&**t),
        Block::Tool(t) => t.subagent.as_ref().and_then(|s| find_tool(&s.blocks, block_id)),
        _ => None,
    })
}

/// Lighten every tool block in a turn (see [`ToolBlock::lighten`]).
pub fn lighten_blocks(blocks: &mut [Block]) {
    for b in blocks {
        if let Block::Tool(t) = b {
            t.lighten();
        }
    }
}

/// Lighten every assistant entry in a snapshot page.
pub fn lighten_entries(entries: &mut [Entry]) {
    for e in entries {
        if let Entry::Assistant(a) = e {
            lighten_blocks(&mut a.blocks);
        }
    }
}

/// `diffStats` semantics from `src/lib/toolDisplay.ts`: JS `split("\n").length`,
/// i.e. newline count + 1, and 0 for the empty string.
fn diff_lines(t: &str) -> u32 {
    if t.is_empty() {
        0
    } else {
        t.bytes().filter(|&b| b == b'\n').count() as u32 + 1
    }
}

/// Drop `metadata.diagnostics` from a tool's raw output — opencode's
/// whole-project LSP dump, never rendered. Also applied engine-side on
/// arrival (`engine/assembler.rs`) so the live turn never holds it in RAM.
pub fn strip_diagnostics(raw: &mut serde_json::Value) -> bool {
    raw.get_mut("metadata").and_then(|m| m.as_object_mut()).is_some_and(|m| m.remove("diagnostics").is_some())
}

/// Serialized size of a JSON value.
fn json_len(v: &serde_json::Value) -> usize {
    serde_json::to_vec(v).map(|b| b.len()).unwrap_or(0)
}

/// Replace a JSON value that serializes above `max` with `{truncated: true,
/// bytes: n}`. For an object only the big fields (> 1 KB) are stubbed, so the
/// small ones the UI labels steps with (`filePath`, `command`, `exitCode`)
/// survive a 20 KB `write` or a fat `raw_output`. Returns whether it changed.
fn shrink_json(v: &mut serde_json::Value, max: usize) -> bool {
    let stub = |n: usize| serde_json::json!({ "truncated": true, "bytes": n });
    if json_len(v) <= max {
        return false;
    }
    match v.as_object_mut() {
        Some(obj) => {
            for field in obj.values_mut() {
                let n = json_len(field);
                if n > 1024 {
                    *field = stub(n);
                }
            }
        }
        None => *v = stub(json_len(v)),
    }
    true
}

/// Largest char boundary `<= i` (std's `floor_char_boundary` is unstable).
fn floor_char_boundary(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Lifecycle of a subagent (child session) as seen from its parent tool call.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SubagentStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

/// The nested transcript of a subagent, rendered under its parent tool block.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SubagentView {
    /// The child's engine (ACP) session id — the steer/cancel target.
    pub session_id: String,
    pub status: SubagentStatus,
    pub blocks: Vec<Block>,
}

/// One rendered unit inside an assistant turn. `type` discriminates on the wire.
///
/// `rename_all_fields` because enum-level `rename_all` only renames the variant
/// TAGS: without it the struct-variant fields went out as `block_id`, silently
/// breaking the TS `blockId` contract (the frontend's upsert key) — caught by
/// the contract fixtures. The aliases keep pre-fix chat.db rows loadable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Block {
    Text {
        #[serde(alias = "block_id")]
        block_id: String,
        text: String,
    },
    Reasoning {
        #[serde(alias = "block_id")]
        block_id: String,
        text: String,
    },
    // Boxed: ToolBlock is much larger than the other variants (clippy
    // large_enum_variant). Box<T> serializes transparently, so the wire/JSON
    // shape the frontend sees is unchanged.
    Tool(Box<ToolBlock>),
    /// A user message — only inside `SubagentView::blocks` (the task prompt
    /// replayed from the child's history, and steers sent to it).
    User {
        block_id: String,
        text: String,
    },
    File {
        #[serde(alias = "block_id")]
        block_id: String,
        name: Option<String>,
        mime: Option<String>,
        url: String,
    },
}

/// Deterministic, zero-token "what the AI did" summary for a finished turn.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CollapseSummary {
    /// True once the turn is terminal — the UI collapses the work under `headline`.
    pub collapsed: bool,
    /// Count of reasoning + tool blocks (the "steps").
    pub step_count: u32,
    /// Distinct files touched by edit/write tools.
    pub files_edited: Vec<String>,
    /// Count of bash/command tool calls.
    pub commands_run: u32,
    /// One-line headline, e.g. "Edited 3 files · ran 5 commands".
    pub headline: String,
}

/// Severity of a system entry (lifecycle notice, init notice, error).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SystemKind {
    Info,
    Success,
    Error,
}

/// A user message. `display` is what the UI shows; `sent` is what actually went
/// to the engine — the two differ for slash expansion, lifecycle prompts, the
/// init prompt, and skill injection.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UserEntry {
    pub seq: Seq,
    pub entry_id: String,
    pub display: String,
    pub sent: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    pub model: Option<String>,
    pub variant: Option<String>,
    pub agent: Option<String>,
    pub origin: TurnOrigin,
    pub created_at: i64,
}

/// Per-turn token usage, reported by the engine at end of turn (ACP's
/// unstable `PromptResponse.usage`). Mirrors the frontend `UsageInfo` shape;
/// `None` fields are engines/models that don't report that counter.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsageInfo {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub reasoning: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
}

/// An assistant turn — the collapsible unit of AI work.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AssistantEntry {
    pub seq: Seq,
    pub entry_id: String,
    pub status: TurnStatus,
    pub origin: TurnOrigin,
    pub blocks: Vec<Block>,
    pub summary: CollapseSummary,
    /// Token usage for this turn, set when the engine reports it at turn end.
    /// `serde(default)` keeps entries persisted before the field loadable.
    #[serde(default)]
    pub usage: Option<UsageInfo>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
}

/// A local, UI-only notice (lifecycle progress/result, init notice). Never sent
/// to or received from the model. Replaces the old frontend `SystemMessage`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SystemEntry {
    pub seq: Seq,
    pub entry_id: String,
    pub kind: SystemKind,
    pub text: String,
    pub created_at: i64,
    /// Workspace-setup progress steps (empty for plain notices). The card
    /// updates live via `chat:entry` re-emits at the same seq and persists
    /// with the entry, so it survives restarts.
    #[serde(default)]
    pub steps: Vec<SetupStep>,
    /// Optional action button on the notice (e.g. "Delete workspace" when the
    /// attached PR merged). The frontend maps it to the matching command.
    #[serde(default)]
    pub action: Option<SystemAction>,
}

/// Actions a system notice can offer.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SystemAction {
    DeleteWorkspace,
}

/// One step of the workspace-setup pipeline as shown in the chat card.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SetupStep {
    pub label: String,
    pub status: ToolStatus,
    /// Bounded tail of script output (the full stream also goes to the debug log).
    #[serde(default)]
    pub log: Vec<String>,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
}

/// A selectable choice within a config option (a model, a reasoning level, …).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConfigChoice {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
    /// Optional group label (ACP grouped selects), for section headers.
    pub group: Option<String>,
}

/// A session config option flattened for the UI — drives the model / reasoning /
/// mode selectors from one mechanism (ACP Session Config Options). `category`
/// tells the frontend which selector it belongs to ("model", "thoughtLevel",
/// "mode", …).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConfigOption {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub current_value: String,
    pub choices: Vec<ConfigChoice>,
}

/// One item in a conversation's timeline. `type` discriminates on the wire so
/// the frontend can switch on `entry.type`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Entry {
    User(UserEntry),
    Assistant(AssistantEntry),
    System(SystemEntry),
}

impl Entry {
    pub fn seq(&self) -> Seq {
        match self {
            Entry::User(e) => e.seq,
            Entry::Assistant(e) => e.seq,
            Entry::System(e) => e.seq,
        }
    }

    pub fn set_seq(&mut self, seq: Seq) {
        match self {
            Entry::User(e) => e.seq = seq,
            Entry::Assistant(e) => e.seq = seq,
            Entry::System(e) => e.seq = seq,
        }
    }

    pub fn entry_id(&self) -> &str {
        match self {
            Entry::User(e) => &e.entry_id,
            Entry::Assistant(e) => &e.entry_id,
            Entry::System(e) => &e.entry_id,
        }
    }
}

/// Extract the file path a tool edit/write acted on, for the collapse summary.
/// Prefers the diff's path, then common input field names.
fn tool_file_path(t: &ToolBlock) -> Option<String> {
    if let Some(d) = &t.diff {
        return Some(d.path.clone());
    }
    for key in ["file", "path", "filePath", "file_path"] {
        if let Some(v) = t.input.get(key).and_then(|v| v.as_str()) {
            return Some(v.to_string());
        }
    }
    None
}

/// Whether a tool name denotes a file edit for collapse accounting.
fn is_edit_tool(name: &str) -> bool {
    matches!(name, "edit" | "write" | "patch" | "multiedit")
}

/// Whether a tool name denotes a shell command for collapse accounting.
fn is_command_tool(name: &str) -> bool {
    matches!(name, "bash" | "shell" | "run" | "execute")
}

/// Build the human headline from the collapse counts.
fn build_headline(files: usize, commands: u32, steps: u32) -> String {
    let mut parts: Vec<String> = Vec::new();
    if files > 0 {
        parts.push(format!("Edited {} file{}", files, if files == 1 { "" } else { "s" }));
    }
    if commands > 0 {
        parts.push(format!("ran {} command{}", commands, if commands == 1 { "" } else { "s" }));
    }
    if parts.is_empty() {
        // No file/command work — describe by step count instead.
        return match steps {
            0 => "Responded".to_string(),
            1 => "Worked 1 step".to_string(),
            n => format!("Worked {n} steps"),
        };
    }
    // Capitalize the first part only; join the rest lowercase with a middle dot.
    parts.join(" · ")
}

/// Compute the structural-collapse summary from a turn's blocks. Deterministic
/// and free — this is "summarize when the AI is done" without an LLM.
pub fn compute_collapse(blocks: &[Block], collapsed: bool) -> CollapseSummary {
    let mut step_count = 0u32;
    let mut files_edited: Vec<String> = Vec::new();
    let mut commands_run = 0u32;
    for b in blocks {
        match b {
            Block::Reasoning { .. } => step_count += 1,
            Block::Tool(t) => {
                // Todo-list updates are surfaced by the composer's TodoButton
                // and filtered from the transcript — don't count them as steps.
                if t.input.get("todos").is_some() {
                    continue;
                }
                step_count += 1;
                if is_edit_tool(&t.name) {
                    if let Some(p) = tool_file_path(t) {
                        if !files_edited.contains(&p) {
                            files_edited.push(p);
                        }
                    }
                } else if is_command_tool(&t.name) {
                    commands_run += 1;
                }
            }
            _ => {}
        }
    }
    let headline = build_headline(files_edited.len(), commands_run, step_count);
    CollapseSummary { collapsed, step_count, files_edited, commands_run, headline }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool(name: &str, input: serde_json::Value, diff: Option<DiffBlock>) -> Block {
        Block::Tool(Box::new(ToolBlock {
            block_id: format!("b-{name}"),
            call_id: format!("c-{name}"),
            name: name.to_string(),
            title: None,
            status: ToolStatus::Completed,
            input,
            output: None,
            diff,
            locations: vec![],
            raw_output: None,
            started_at: None,
            ended_at: None,
            subagent: None,
            summary: None,
            light: false,
        }))
    }

    #[test]
    fn collapse_counts_files_commands_and_steps() {
        let blocks = vec![
            Block::Reasoning { block_id: "r1".into(), text: "thinking".into() },
            tool("read", json!({ "file": "a.rs" }), None),
            tool("edit", json!({ "file": "a.rs" }), None),
            tool("edit", json!({ "file": "b.rs" }), None),
            // duplicate file must not double-count
            tool("write", json!({ "path": "b.rs" }), None),
            tool("bash", json!({ "command": "cargo test" }), None),
            // todo-list updates live in the composer, not the transcript — not a step
            tool("todowrite", json!({ "todos": [{ "content": "x" }] }), None),
            Block::Text { block_id: "t1".into(), text: "done".into() },
        ];
        let s = compute_collapse(&blocks, true);
        assert!(s.collapsed);
        // reasoning + 5 tools = 6 steps (the todo update doesn't count)
        assert_eq!(s.step_count, 6);
        assert_eq!(s.files_edited, vec!["a.rs".to_string(), "b.rs".to_string()]);
        assert_eq!(s.commands_run, 1);
        assert_eq!(s.headline, "Edited 2 files · ran 1 command");
    }

    #[test]
    fn collapse_prefers_diff_path() {
        let diff = DiffBlock { path: "from/diff.rs".into(), old_text: None, new_text: "x".into() };
        let blocks = vec![tool("edit", json!({ "file": "from/input.rs" }), Some(diff))];
        let s = compute_collapse(&blocks, true);
        assert_eq!(s.files_edited, vec!["from/diff.rs".to_string()]);
    }

    #[test]
    fn collapse_headline_without_files_uses_steps() {
        let blocks = vec![
            Block::Reasoning { block_id: "r1".into(), text: "a".into() },
            Block::Reasoning { block_id: "r2".into(), text: "b".into() },
        ];
        let s = compute_collapse(&blocks, true);
        assert_eq!(s.headline, "Worked 2 steps");
        assert!(s.files_edited.is_empty());
        assert_eq!(s.commands_run, 0);
    }

    #[test]
    fn entry_tag_serializes_as_type() {
        let e = Entry::System(SystemEntry {
            seq: 1,
            entry_id: "e1".into(),
            kind: SystemKind::Success,
            text: "Committed changes.".into(),
            created_at: 0,
            steps: Vec::new(),
            action: None,
        });
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["type"], "system");
        assert_eq!(v["kind"], "success");
        assert_eq!(v["text"], "Committed changes.");
    }

    #[test]
    fn assistant_usage_serializes_camel_case_and_defaults_when_absent() {
        let e = Entry::Assistant(AssistantEntry {
            seq: 1,
            entry_id: "a1".into(),
            status: TurnStatus::Completed,
            origin: TurnOrigin::User,
            blocks: vec![],
            summary: CollapseSummary::default(),
            usage: Some(UsageInfo {
                input: Some(1200),
                output: Some(340),
                reasoning: Some(80),
                cache_read: Some(9000),
                cache_write: None,
            }),
            started_at: 0,
            ended_at: Some(1),
        });
        let v = serde_json::to_value(&e).unwrap();
        // Exactly the TS `UsageInfo` shape (types.ts): camelCase keys, null for
        // unreported counters.
        assert_eq!(v["usage"]["input"], 1200);
        assert_eq!(v["usage"]["output"], 340);
        assert_eq!(v["usage"]["reasoning"], 80);
        assert_eq!(v["usage"]["cacheRead"], 9000);
        assert_eq!(v["usage"]["cacheWrite"], serde_json::Value::Null);
        let back: Entry = serde_json::from_value(v).unwrap();
        assert_eq!(back, e);

        // Entries persisted before the field existed still load (usage: None).
        let legacy = serde_json::json!({
            "type": "assistant", "seq": 2, "entryId": "a2", "status": "completed", "origin": "user",
            "blocks": [], "summary": CollapseSummary::default(), "startedAt": 0, "endedAt": null
        });
        match serde_json::from_value::<Entry>(legacy).unwrap() {
            Entry::Assistant(a) => assert_eq!(a.usage, None),
            _ => panic!("expected assistant"),
        }
    }

    #[test]
    fn block_struct_variant_fields_are_camel_case_with_legacy_alias() {
        let b = Block::Text { block_id: "b1".into(), text: "hi".into() };
        let v = serde_json::to_value(&b).unwrap();
        assert_eq!(v["blockId"], "b1", "TS upserts by blockId — see applyBlock in useChat");
        assert!(v.get("block_id").is_none());
        // Rows persisted before the rename_all_fields fix still load.
        let legacy = serde_json::json!({ "type": "text", "block_id": "b1", "text": "hi" });
        assert_eq!(serde_json::from_value::<Block>(legacy).unwrap(), b);
    }

    #[test]
    fn block_tool_tag_and_roundtrip() {
        let b = tool("edit", json!({ "file": "a.rs" }), None);
        let v = serde_json::to_value(&b).unwrap();
        assert_eq!(v["type"], "tool");
        assert_eq!(v["name"], "edit");
        assert_eq!(v["status"], "completed");
        let back: Block = serde_json::from_value(v).unwrap();
        assert_eq!(back, b);
    }

    fn tool_with_payloads(output: Option<String>, raw: Option<serde_json::Value>) -> ToolBlock {
        let Block::Tool(mut t) = tool("edit", json!({ "filePath": "a.rs" }), None) else { unreachable!() };
        t.output = output;
        t.raw_output = raw;
        *t
    }

    #[test]
    fn bound_payloads_strips_diagnostics_and_summarizes_oversized_raw_output() {
        // opencode's per-edit LSP dump: drop it, keep the rest of the metadata.
        let mut t = tool_with_payloads(
            None,
            Some(json!({ "exitCode": 0, "metadata": { "diagnostics": { "a.rs": vec!["x"; 10] }, "kept": 1 } })),
        );
        assert!(t.bound_payloads());
        assert_eq!(t.raw_output, Some(json!({ "exitCode": 0, "metadata": { "kept": 1 } })));
        // Still huge after that → the big field becomes a size stub, the
        // exit code stays.
        let big = "x".repeat(RAW_OUTPUT_MAX);
        let mut t = tool_with_payloads(None, Some(json!({ "exitCode": 1, "blob": big })));
        assert!(t.bound_payloads());
        let raw = t.raw_output.unwrap();
        assert_eq!(raw["exitCode"], 1);
        assert_eq!(raw["blob"]["truncated"], true);
        assert!(raw["blob"]["bytes"].as_u64().unwrap() > RAW_OUTPUT_MAX as u64);
        // A non-object payload is stubbed whole.
        let mut t = tool_with_payloads(None, Some(json!("y".repeat(RAW_OUTPUT_MAX + 1))));
        assert!(t.bound_payloads());
        assert_eq!(t.raw_output.unwrap()["truncated"], true);
    }

    #[test]
    fn bound_payloads_caps_output_and_input_and_recurses_into_subagents() {
        let mut t = tool_with_payloads(Some("y".repeat(OUTPUT_MAX + 10)), None);
        t.input = json!({ "filePath": "big.txt", "content": "z".repeat(INPUT_MAX) });
        let mut child = tool_with_payloads(Some("c".repeat(OUTPUT_MAX + 1)), None);
        child.block_id = "child".into();
        t.subagent = Some(SubagentView {
            session_id: "ses".into(),
            status: SubagentStatus::Completed,
            blocks: vec![Block::Tool(Box::new(child))],
        });
        assert!(t.bound_payloads());
        let out = t.output.unwrap();
        assert!(out.starts_with(&"y".repeat(OUTPUT_MAX)));
        assert!(out.ends_with("… [truncated 10 more bytes]"));
        assert_eq!(t.input["filePath"], "big.txt", "the step label survives a whole-file write");
        assert_eq!(t.input["content"]["truncated"], true);
        let Block::Tool(c) = &t.subagent.unwrap().blocks[0] else { unreachable!() };
        assert!(c.output.as_deref().unwrap().contains("[truncated 1 more bytes]"));
    }

    #[test]
    fn bound_payloads_leaves_small_blocks_untouched() {
        let mut t = tool_with_payloads(Some("ok".into()), Some(json!({ "exitCode": 0, "metadata": { "n": 1 } })));
        let before = t.clone();
        assert!(!t.bound_payloads());
        assert_eq!(t, before);
    }

    #[test]
    fn lighten_summarizes_then_drops_heavy_fields_and_is_omitted_when_full() {
        let full = tool("bash", json!({ "command": "ls" }), None);
        let v = serde_json::to_value(&full).unwrap();
        assert!(v.get("light").is_none() && v.get("summary").is_none(), "full blocks carry neither key");

        let mut t = tool_with_payloads(Some("a\n\n  \nb\nc".into()), Some(json!({ "exitCode": 0 })));
        t.diff = Some(DiffBlock { path: "a.rs".into(), old_text: Some("x\ny".into()), new_text: "1\n2\n3".into() });
        t.lighten();
        assert!(t.light);
        assert!(t.output.is_none() && t.raw_output.is_none() && t.diff.is_none());
        assert_eq!(t.input, json!({ "filePath": "a.rs" }), "input survives");
        let v = serde_json::to_value(&t).unwrap();
        // The exact wire shape the frontend reads.
        assert_eq!(v["light"], true);
        assert_eq!(
            v["summary"],
            json!({ "outputLines": 3, "outputBytes": 9, "diff": { "path": "a.rs", "add": 3, "del": 2 } })
        );
        // Idempotent: a second pass must not overwrite the summary with zeros.
        t.lighten();
        assert_eq!(t.summary.as_ref().unwrap().output_lines, 3);
        // No output/diff → zeros, no diff key.
        let mut bare = tool_with_payloads(None, None);
        bare.lighten();
        assert_eq!(serde_json::to_value(&bare).unwrap()["summary"], json!({ "outputLines": 0, "outputBytes": 0 }));
    }

    #[test]
    fn diff_lines_match_frontend_diff_stats() {
        assert_eq!(diff_lines(""), 0);
        assert_eq!(diff_lines("a"), 1);
        assert_eq!(diff_lines("a\n"), 2, "trailing newline counts like JS split");
        assert_eq!(diff_lines("a\nb\nc"), 3);
    }

    #[test]
    fn subagent_is_omitted_when_absent_and_nested_when_present() {
        let plain = tool("bash", json!({}), None);
        assert!(serde_json::to_value(&plain).unwrap().get("subagent").is_none(), "no key for non-subagent tools");
        let Block::Tool(mut t) = plain else { unreachable!() };
        t.subagent = Some(SubagentView {
            session_id: "ses_child".into(),
            status: SubagentStatus::Running,
            blocks: vec![Block::User { block_id: "u1".into(), text: "list files".into() }],
        });
        let b = Block::Tool(t);
        let v = serde_json::to_value(&b).unwrap();
        assert_eq!(v["subagent"]["sessionId"], "ses_child");
        assert_eq!(v["subagent"]["status"], "running");
        assert_eq!(v["subagent"]["blocks"][0]["type"], "user");
        assert_eq!(v["subagent"]["blocks"][0]["blockId"], "u1");
        assert_eq!(serde_json::from_value::<Block>(v).unwrap(), b);
    }
}

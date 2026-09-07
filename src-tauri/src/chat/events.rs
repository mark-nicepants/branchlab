//! Backend → frontend chat deltas.
//!
//! Every payload is camelCase and mirrored in `src/lib/types.ts`. The `chat:*`
//! deltas travel over a per-workspace `tauri::ipc::Channel` bound by `chat_open`
//! (ordered, no global event bus, no JS-side workspace filtering) as one tagged
//! `ChatEvent`; a workspace with no open chat view has no sink and its deltas
//! are dropped — the transcript is re-read from SQLite on the next open.
//! `workspace:todos` stays a global Tauri event: `useTodos` consumes it outside
//! the chat view. `workspace:session` / `workspace:notify` are NOT here — the
//! supervisor owns those, sourced from the manager's `TurnEvent` broadcast.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use tauri::ipc::{Channel, IpcResponse};
use tauri::{AppHandle, Emitter, Manager};

use crate::chat::model::{Block, CollapseSummary, ConfigOption, Entry, TurnStatus, UsageInfo};
use crate::util::LockExt;

/// One `chat:*` delta as delivered over the channel — a discriminated union
/// on `type`, mirrored as `ChatEvent` in `src/lib/types.ts`.
#[derive(Serialize, Clone)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum ChatEvent<'a> {
    Entry(EntryEvent<'a>),
    Block(BlockEvent<'a>),
    Turn(TurnEventPayload<'a>),
    Permission(PermissionEvent<'a>),
    Config(ConfigEvent<'a>),
    Reset(ResetEvent<'a>),
    Context(ContextEvent<'a>),
    Commands(CommandsEvent<'a>),
}

/// The open chat views' delta sinks, keyed by workspace (Tauri-managed state).
/// Untyped `Channel` because `ChatEvent` borrows the manager's model — the
/// payload is serialized once here, at the send.
#[derive(Default)]
pub struct ChatSinks(Mutex<HashMap<String, Channel>>);

impl ChatSinks {
    pub fn bind(&self, workspace_id: &str, channel: Channel) {
        self.0.lock_safe().insert(workspace_id.to_string(), channel);
    }

    /// Unbind only if `channel` is still the bound one: a remount's
    /// `chat_open` may already have replaced it (StrictMode runs
    /// mount → cleanup → mount in one tick).
    pub fn unbind(&self, workspace_id: &str, channel: &Channel) {
        let mut map = self.0.lock_safe();
        if map.get(workspace_id).is_some_and(|c| c.id() == channel.id()) {
            map.remove(workspace_id);
        }
    }
}

fn send(app: &AppHandle, workspace_id: &str, event: ChatEvent<'_>) {
    let Some(sinks) = app.try_state::<ChatSinks>() else { return };
    // Clone the (Arc-backed) channel out so the lock isn't held across the send.
    let Some(channel) = sinks.0.lock_safe().get(workspace_id).cloned() else { return };
    if let Ok(body) = event.body() {
        let _ = channel.send(body);
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EntryEvent<'a> {
    pub(crate) workspace_id: &'a str,
    pub(crate) entry: &'a Entry,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BlockEvent<'a> {
    pub(crate) workspace_id: &'a str,
    pub(crate) entry_seq: i64,
    pub(crate) block: &'a Block,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TurnEventPayload<'a> {
    pub(crate) workspace_id: &'a str,
    pub(crate) entry_seq: i64,
    pub(crate) status: TurnStatus,
    pub(crate) summary: &'a CollapseSummary,
    /// Per-turn token usage, set on terminal status when the engine reported
    /// it — drives the live usage footer without a snapshot reload.
    pub(crate) usage: Option<&'a UsageInfo>,
    /// Set when the turn reached a terminal status — drives the live duration
    /// footer without waiting for a snapshot reload.
    pub(crate) ended_at: Option<i64>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PermChoiceDto {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PermissionEvent<'a> {
    pub(crate) workspace_id: &'a str,
    pub(crate) entry_seq: i64,
    pub(crate) request_id: &'a str,
    pub(crate) tool_call_id: &'a str,
    pub(crate) title: Option<&'a str>,
    pub(crate) options: &'a [PermChoiceDto],
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConfigEvent<'a> {
    pub(crate) workspace_id: &'a str,
    pub(crate) options: &'a [ConfigOption],
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResetEvent<'a> {
    pub(crate) workspace_id: &'a str,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ContextEvent<'a> {
    pub(crate) workspace_id: &'a str,
    pub(crate) used: u64,
    pub(crate) max: u64,
}

/// One slash command advertised by the agent (ACP `AvailableCommandsUpdate`).
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CommandInfo {
    pub name: String,
    pub description: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CommandsEvent<'a> {
    pub(crate) workspace_id: &'a str,
    pub(crate) commands: &'a [CommandInfo],
}

/// One todo item (from the `todowrite` tool / ACP `Plan`), mirroring the
/// frontend `Todo` exactly — the UI never read `priority`, so it isn't sent.
#[derive(Serialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Todo {
    pub content: String,
    pub status: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TodosEvent<'a> {
    pub(crate) workspace_id: &'a str,
    pub(crate) todos: &'a [Todo],
}

pub fn emit_entry(app: &AppHandle, workspace_id: &str, entry: &Entry) {
    send(app, workspace_id, ChatEvent::Entry(EntryEvent { workspace_id, entry }));
}

pub fn emit_block(app: &AppHandle, workspace_id: &str, entry_seq: i64, block: &Block) {
    send(app, workspace_id, ChatEvent::Block(BlockEvent { workspace_id, entry_seq, block }));
}

pub fn emit_turn(
    app: &AppHandle,
    workspace_id: &str,
    entry_seq: i64,
    status: TurnStatus,
    summary: &CollapseSummary,
    usage: Option<&UsageInfo>,
    ended_at: Option<i64>,
) {
    send(
        app,
        workspace_id,
        ChatEvent::Turn(TurnEventPayload { workspace_id, entry_seq, status, summary, usage, ended_at }),
    );
}

#[allow(clippy::too_many_arguments)]
pub fn emit_permission(
    app: &AppHandle,
    workspace_id: &str,
    entry_seq: i64,
    request_id: &str,
    tool_call_id: &str,
    title: Option<&str>,
    options: &[PermChoiceDto],
) {
    send(
        app,
        workspace_id,
        ChatEvent::Permission(PermissionEvent { workspace_id, entry_seq, request_id, tool_call_id, title, options }),
    );
}

pub fn emit_config(app: &AppHandle, workspace_id: &str, options: &[ConfigOption]) {
    send(app, workspace_id, ChatEvent::Config(ConfigEvent { workspace_id, options }));
}

pub fn emit_reset(app: &AppHandle, workspace_id: &str) {
    send(app, workspace_id, ChatEvent::Reset(ResetEvent { workspace_id }));
}

pub fn emit_context(app: &AppHandle, workspace_id: &str, used: u64, max: u64) {
    send(app, workspace_id, ChatEvent::Context(ContextEvent { workspace_id, used, max }));
}

pub fn emit_commands(app: &AppHandle, workspace_id: &str, commands: &[CommandInfo]) {
    send(app, workspace_id, ChatEvent::Commands(CommandsEvent { workspace_id, commands }));
}

pub fn emit_todos(app: &AppHandle, workspace_id: &str, todos: &[Todo]) {
    let _ = app.emit("workspace:todos", TodosEvent { workspace_id, todos });
}

//! Tauri command surface for the chat subsystem (the IPC the frontend calls).
//! Thin wrappers over `ChatManager`; wrapped again in `src/lib/api.ts`.

use std::path::PathBuf;

use tauri::ipc::Channel;
use tauri::State;

use crate::chat::events::ChatSinks;
use crate::chat::manager::{ChatManager, ChatSnapshot};
use crate::chat::model::{Attachment, SessionReason, TurnOrigin};
use crate::project::Registry;

/// Default page size for the initial snapshot / history pages.
const PAGE: i64 = 50;

fn workspace_cwd(registry: &Registry, workspace_id: &str) -> Result<PathBuf, String> {
    registry.workspace_path(workspace_id).map(PathBuf::from).ok_or_else(|| "unknown workspace".to_string())
}

/// Bind `on_event` as the workspace's `chat:*` delta sink (a `ChatEvent`
/// channel), then ensure the conversation + engine exist and return the
/// initial snapshot (newest page of entries + advertised config options).
/// Binding first means a delta raced during the open still reaches the view —
/// the snapshot merges under it. Async: it does SQLite reads and possibly an
/// engine spawn — neither belongs on the main thread, which would stall first
/// paint on a fresh open.
#[tauri::command]
pub async fn chat_open(
    workspace_id: String,
    on_event: Channel,
    registry: State<'_, Registry>,
    chat: State<'_, ChatManager>,
    sinks: State<'_, ChatSinks>,
) -> Result<ChatSnapshot, String> {
    let cwd = workspace_cwd(&registry, &workspace_id)?;
    sinks.bind(&workspace_id, on_event);
    chat.open(&workspace_id, &cwd, PAGE)
}

/// Drop the workspace's delta sink (the chat view unmounted). `on_event` is
/// the channel `chat_open` bound — a newer binding is left alone. Sync: a map
/// op, no SQLite or subprocess work.
#[tauri::command]
pub fn chat_close(workspace_id: String, on_event: Channel, sinks: State<'_, ChatSinks>) {
    sinks.unbind(&workspace_id, &on_event);
}

/// Last todo list pushed for the workspace, so a re-mounted todo strip can
/// seed itself after subscribing (`workspace:todos` events aren't buffered).
/// In-memory cache only — empty after an app restart. Sync: a map read, no
/// SQLite or subprocess work.
#[tauri::command]
pub fn chat_todos(workspace_id: String, chat: State<'_, ChatManager>) -> Vec<crate::chat::events::Todo> {
    chat.todos(&workspace_id)
}

/// Read-only transcript snapshot for a workspace that may no longer exist
/// (the chat.db conversation survives workspace deletion). No engine spawn,
/// no registry lookup — powers the task card's archived-chat view. Async:
/// SQLite reads via spawn_blocking, off the main thread.
#[tauri::command]
pub async fn chat_archive(workspace_id: String, chat: State<'_, ChatManager>) -> Result<ChatSnapshot, String> {
    let chat = chat.inner().clone();
    tauri::async_runtime::spawn_blocking(move || chat.snapshot(&workspace_id, None, PAGE))
        .await
        .map_err(|e| e.to_string())?
}

/// Fetch a page of older history before `before_seq`. Async: SQLite reads via
/// spawn_blocking, off the main thread.
#[tauri::command]
pub async fn chat_history(
    workspace_id: String,
    before_seq: i64,
    chat: State<'_, ChatManager>,
) -> Result<ChatSnapshot, String> {
    let chat = chat.inner().clone();
    tauri::async_runtime::spawn_blocking(move || chat.snapshot(&workspace_id, Some(before_seq), PAGE))
        .await
        .map_err(|e| e.to_string())?
}

/// The full tool block behind a `light: true` snapshot block (output, diff,
/// raw_output). Live turn first, then SQLite. Async: SQLite read via
/// spawn_blocking, off the main thread.
#[tauri::command]
pub async fn chat_block_detail(
    workspace_id: String,
    entry_seq: i64,
    block_id: String,
    chat: State<'_, ChatManager>,
) -> Result<crate::chat::model::ToolBlock, String> {
    let chat = chat.inner().clone();
    tauri::async_runtime::spawn_blocking(move || chat.block_detail(&workspace_id, entry_seq, &block_id))
        .await
        .map_err(|e| e.to_string())?
}

/// Send a user message. `display` is shown in the UI; `sent` is what the AI
/// receives (they differ for slash/lifecycle/init/skill injection). Async:
/// send() writes to SQLite (and may spawn an engine) — spawn_blocking keeps
/// that off the main thread.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn chat_send(
    workspace_id: String,
    display: String,
    sent: String,
    attachments: Option<Vec<Attachment>>,
    origin: Option<TurnOrigin>,
    model: Option<String>,
    variant: Option<String>,
    agent: Option<String>,
    registry: State<'_, Registry>,
    chat: State<'_, ChatManager>,
) -> Result<(), String> {
    let cwd = workspace_cwd(&registry, &workspace_id)?;
    let chat = chat.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        chat.send(
            &workspace_id,
            &cwd,
            display,
            sent,
            attachments.unwrap_or_default(),
            origin.unwrap_or(TurnOrigin::User),
            model,
            variant,
            agent,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Generate an AI title + conventional branch name for a workspace from the
/// first message (one prompt on a throwaway session over the same ACP
/// connection). Returns None on failure.
#[tauri::command]
pub async fn chat_generate_title(
    workspace_id: String,
    text: String,
    registry: State<'_, Registry>,
    chat: State<'_, ChatManager>,
) -> Result<Option<crate::engine::GeneratedTitle>, String> {
    let cwd = workspace_cwd(&registry, &workspace_id)?;
    Ok(chat.generate_title(&workspace_id, &cwd, text).await)
}

/// Abort the in-flight turn. Errors (no conversation) propagate to the UI —
/// a swallowed failure here looks like a stop button that does nothing.
/// Async + spawn_blocking like `chat_send`: these four contend on the `convs`
/// mutex the streaming loop holds, so a sync command would park the main
/// thread (where Tauri runs sync commands) behind a SQLite flush.
#[tauri::command]
pub async fn chat_abort(workspace_id: String, chat: State<'_, ChatManager>) -> Result<(), String> {
    let chat = chat.inner().clone();
    tauri::async_runtime::spawn_blocking(move || chat.abort(&workspace_id)).await.map_err(|e| e.to_string())?
}

/// Change a session config option (model / thinking level / mode) by id + value.
#[tauri::command]
pub async fn chat_set_config(
    workspace_id: String,
    id: String,
    value: String,
    chat: State<'_, ChatManager>,
) -> Result<(), String> {
    let chat = chat.inner().clone();
    tauri::async_runtime::spawn_blocking(move || chat.set_config(&workspace_id, id, value))
        .await
        .map_err(|e| e.to_string())?
}

/// Answer a pending permission request. `option_id` = None cancels/rejects.
#[tauri::command]
pub async fn chat_answer_permission(
    workspace_id: String,
    request_id: String,
    option_id: Option<String>,
    chat: State<'_, ChatManager>,
) -> Result<(), String> {
    let chat = chat.inner().clone();
    tauri::async_runtime::spawn_blocking(move || chat.answer_permission(&workspace_id, &request_id, option_id))
        .await
        .map_err(|e| e.to_string())?
}

/// Start a fresh engine session (compact / clear) keeping all prior entries.
#[tauri::command]
pub async fn chat_new_session(
    workspace_id: String,
    reason: Option<String>,
    registry: State<'_, Registry>,
    chat: State<'_, ChatManager>,
) -> Result<(), String> {
    let cwd = workspace_cwd(&registry, &workspace_id)?;
    let reason = match reason.as_deref() {
        Some("compacted") => SessionReason::Compacted,
        _ => SessionReason::Cleared,
    };
    let chat = chat.inner().clone();
    tauri::async_runtime::spawn_blocking(move || chat.new_session(&workspace_id, &cwd, reason))
        .await
        .map_err(|e| e.to_string())?
}

/// Steer a running subagent (a `task` tool's child session) with a user
/// message. `session_id` is `ToolBlock.subagent.sessionId`.
#[tauri::command]
pub async fn chat_subagent_send(
    workspace_id: String,
    session_id: String,
    text: String,
    chat: State<'_, ChatManager>,
) -> Result<(), String> {
    let chat = chat.inner().clone();
    tauri::async_runtime::spawn_blocking(move || chat.subagent_send(&workspace_id, &session_id, text))
        .await
        .map_err(|e| e.to_string())?
}

/// Cancel a running subagent; its parent `task` call then ends as cancelled.
#[tauri::command]
pub async fn chat_subagent_cancel(
    workspace_id: String,
    session_id: String,
    chat: State<'_, ChatManager>,
) -> Result<(), String> {
    let chat = chat.inner().clone();
    tauri::async_runtime::spawn_blocking(move || chat.subagent_cancel(&workspace_id, &session_id))
        .await
        .map_err(|e| e.to_string())?
}

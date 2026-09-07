//! The OpenCode ACP engine: drives `opencode acp` over stdio JSON-RPC.
//!
//! This file owns the protocol itself: it spawns one subprocess per
//! conversation, forwards streaming `session/update` notifications and
//! permission requests to the manager as [`EngineEvent`]s, and runs a command
//! loop that sends prompts / config changes / cancels. Prompt turns are spawned
//! as their own task so a cancel or config change can be sent while a turn is
//! in flight (JSON-RPC allows concurrent in-flight requests).
//!
//! `agent-client-protocol` types appear only here and in the sibling
//! [`super::assembler`] (see `engine/mod.rs` for the boundary rule):
//! [`digest_update`] pre-digests every update kind the manager acts on into a
//! BranchLab [`EngineEvent`], so only the opaque block-producing updates cross
//! into `chat/`, straight back into the assembler.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use agent_client_protocol::schema::v1::{
    CancelNotification, ClientCapabilities, ClientSessionCapabilities, CompactionCapabilities, CompactionStatus,
    ContentBlock, ImageContent, InitializeRequest, LoadSessionRequest, NewSessionRequest, PermissionOptionKind,
    PlanEntryStatus, PromptRequest, RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
    ResumeSessionRequest, SelectedPermissionOutcome, SessionConfigId, SessionConfigValueId, SessionId,
    SessionNotification, SessionUpdate, SetSessionConfigOptionRequest, StopReason, TextContent, ToolKind, Usage,
};
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::{Agent, ConnectionTo};
use tokio::sync::{mpsc, oneshot};

use crate::engine::assembler::map_config_options;
use crate::engine::{
    EngineCommand, EngineEvent, EngineHandle, PermChoice, PermissionReq, PlanItem, PromptInput, SlashCommand, StopKind,
};
use crate::util::{now_ms, LockExt};

/// Child (subagent) sessions on one connection, shared between the notification
/// callback (routing) and the discovery tasks (registration).
#[derive(Default)]
struct Children {
    /// child session id -> parent tool call id. Never pruned: a child event that
    /// trails its tool call's terminal update must not leak into the main turn.
    by_session: HashMap<String, String>,
    /// Think-kind (`task`) tool call ids — the parents of child sessions.
    think: HashSet<String>,
    /// Think calls whose child discovery already started (one poll per call).
    discovering: HashSet<String>,
}

/// Start an `opencode acp` engine for a workspace. Returns immediately; the
/// connection is established on the async runtime and reports readiness via an
/// `EngineEvent::Ready` on `event_tx`. Events are tagged with `workspace_id`.
///
/// `resume` is a previously recorded ACP session id to continue (`session/resume`,
/// no history replay — the transcript is already in SQLite); on any failure the
/// engine falls back to `session/new`. `Ready` carries whichever id is live.
pub fn spawn_engine(
    workspace_id: String,
    cwd: PathBuf,
    resume: Option<String>,
    event_tx: mpsc::UnboundedSender<(String, EngineEvent)>,
) -> EngineHandle {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<EngineCommand>();
    let ws = workspace_id.clone();
    let task = tauri::async_runtime::spawn(async move {
        if let Err(e) = run_connection(ws.clone(), cwd, resume, event_tx.clone(), cmd_rx).await {
            let _ = event_tx.send((ws.clone(), EngineEvent::Error(e)));
        }
        let _ = event_tx.send((ws, EngineEvent::Closed));
    });
    EngineHandle::new(cmd_tx, task)
}

async fn run_connection(
    ws: String,
    cwd: PathBuf,
    resume: Option<String>,
    event_tx: mpsc::UnboundedSender<(String, EngineEvent)>,
    cmd_rx: mpsc::UnboundedReceiver<EngineCommand>,
) -> Result<(), String> {
    // `opencode acp` runs an in-process HTTP server alongside the stdio
    // protocol; pin it to a free loopback port so child (subagent) sessions can
    // be discovered via GET /session/<id>/children — ACP itself never names the
    // child a `task` tool spawned until the call is over.
    let port = free_port()?;
    let agent = agent_client_protocol::AcpAgent::from_args([
        "opencode".to_string(),
        "acp".to_string(),
        "--cwd".to_string(),
        cwd.to_string_lossy().into_owned(),
        "--hostname".to_string(),
        "127.0.0.1".to_string(),
        "--port".to_string(),
        port.to_string(),
    ])
    .map_err(|e| format!("build acp agent: {e}"))?;

    // Buffers for throwaway "title" sessions opened on this same connection:
    // their session/update text is collected here (not forwarded to the manager
    // as transcript). Shared between the notification callback and the loop.
    let title_bufs: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let children: Arc<Mutex<Children>> = Arc::default();
    // The main session id, once opened — child discovery only fires for its
    // tool calls (never for title sessions or other children).
    let main_sid: Arc<Mutex<Option<String>>> = Arc::default();

    let notif_tx = event_tx.clone();
    let notif_ws = ws.clone();
    let notif_bufs = Arc::clone(&title_bufs);
    let notif_children = Arc::clone(&children);
    let notif_main = Arc::clone(&main_sid);
    let notif_cwd = cwd.clone();
    let perm_tx = event_tx.clone();
    let perm_ws = ws.clone();
    let loop_tx = event_tx.clone();
    let loop_ws = ws.clone();

    agent_client_protocol::Client
        .builder()
        .on_receive_notification(
            move |n: SessionNotification, cx: ConnectionTo<Agent>| {
                let tx = notif_tx.clone();
                let ws = notif_ws.clone();
                let bufs = Arc::clone(&notif_bufs);
                let children = Arc::clone(&notif_children);
                let main_sid = Arc::clone(&notif_main);
                let cwd = notif_cwd.clone();
                async move {
                    // If this update belongs to a title session, collect its text
                    // instead of forwarding it as transcript.
                    let sid = n.session_id.0.to_string();
                    {
                        let mut guard = bufs.lock_safe();
                        if let Some(buf) = guard.get_mut(&sid) {
                            if let SessionUpdate::AgentMessageChunk(c) = &n.update {
                                if let ContentBlock::Text(t) = &c.content {
                                    buf.push_str(&t.text);
                                }
                            }
                            return Ok(());
                        }
                    }
                    // A tracked child's update rides to the manager tagged with
                    // its session id, never as main-turn transcript.
                    if children.lock_safe().by_session.contains_key(&sid) {
                        let _ = tx.send((ws, EngineEvent::ChildUpdate { session_id: sid, update: Box::new(n.update) }));
                        return Ok(());
                    }
                    // Log non-chunk updates (chunks are per-token and too noisy)
                    // so we can see exactly what opencode emits — plans, tool
                    // calls, config/mode updates — while reproducing an issue.
                    if let Some(label) = describe_update(&n.update) {
                        crate::logf!("acp", "update ws={ws} {label}");
                    }
                    // A `task` (Think) tool call on the main session spawns a
                    // child session: find it and attach (off the dispatch loop —
                    // this callback blocks further message processing).
                    let is_main = main_sid.lock_safe().as_deref() == Some(sid.as_str());
                    let think = think_call(&n.update, &mut children.lock_safe()).filter(|_| is_main);
                    if let Some(call_id) = think {
                        crate::logf!("acp", "subagent tool call ws={ws} call={call_id} — discovering child session");
                        tauri::async_runtime::spawn(discover_child(
                            cx.clone(),
                            port,
                            cwd,
                            sid,
                            call_id,
                            children,
                            tx.clone(),
                            ws.clone(),
                        ));
                    }
                    let _ = tx.send((ws, digest_update(n.update)));
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            move |req: RequestPermissionRequest,
                  responder: agent_client_protocol::Responder<RequestPermissionResponse>,
                  _conn| {
                let tx = perm_tx.clone();
                let ws = perm_ws.clone();
                async move {
                    let (reply_tx, reply_rx) = oneshot::channel::<Option<String>>();
                    let pr = to_permission_req(&req);
                    crate::logf!(
                        "acp",
                        "permission ws={ws} tool={} title={:?} options=[{}]",
                        pr.tool_call_id,
                        pr.title,
                        pr.options.iter().map(|o| o.name.clone()).collect::<Vec<_>>().join(", ")
                    );
                    let _ = tx.send((ws, EngineEvent::Permission { req: pr, reply: reply_tx }));
                    // Await the user's answer routed back by the manager; a dropped
                    // sender (e.g. abort) resolves to a cancel.
                    let outcome = reply_rx.await.ok().flatten();
                    let resp = match outcome {
                        Some(id) => RequestPermissionResponse::new(RequestPermissionOutcome::Selected(
                            SelectedPermissionOutcome::new(id),
                        )),
                        None => RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled),
                    };
                    responder.respond(resp)
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(agent, move |conn: ConnectionTo<Agent>| async move {
            run_loop(conn, cwd, resume, loop_tx, loop_ws, cmd_rx, title_bufs, main_sid).await
        })
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_loop(
    conn: ConnectionTo<Agent>,
    cwd: PathBuf,
    resume: Option<String>,
    event_tx: mpsc::UnboundedSender<(String, EngineEvent)>,
    ws: String,
    mut cmd_rx: mpsc::UnboundedReceiver<EngineCommand>,
    title_bufs: Arc<Mutex<HashMap<String, String>>>,
    main_sid: Arc<Mutex<Option<String>>>,
) -> Result<(), agent_client_protocol::Error> {
    // Advertise the (unstable) compaction capability so an agent that supports
    // it sends CompactionUpdate instead of silently compacting. opencode 1.18
    // doesn't yet; harmless to ask.
    let caps =
        ClientCapabilities::new().session(ClientSessionCapabilities::new().compaction(CompactionCapabilities::new()));
    conn.send_request(InitializeRequest::new(ProtocolVersion::V1).client_capabilities(caps)).block_task().await?;
    // Continue the recorded session when we have one — same model/mode/context
    // server-side, no replay (SQLite already holds the transcript). Any error
    // (opencode restarted with a fresh store, unknown id) → session/new.
    let mut resumed = None;
    if let Some(id) = resume {
        match conn.send_request(ResumeSessionRequest::new(id.clone(), cwd.clone())).block_task().await {
            Ok(r) => {
                crate::logf!("acp", "resumed ws={ws} session={id}");
                resumed = Some((SessionId::new(id), r.config_options));
            }
            Err(e) => crate::logf!("acp", "resume FAILED ws={ws} session={id}: {e} — falling back to session/new"),
        }
    }
    let (session_id, config_options) = match resumed {
        Some(r) => r,
        None => {
            let ns = conn.send_request(NewSessionRequest::new(cwd.clone())).block_task().await?;
            (ns.session_id, ns.config_options)
        }
    };
    *main_sid.lock_safe() = Some(session_id.0.to_string());
    let config = config_options.as_deref().map(map_config_options).unwrap_or_default();
    crate::logf!(
        "acp",
        "ready ws={ws} session={} config_options=[{}]",
        session_id.0,
        config.iter().map(|c| format!("{}={}", c.id, c.current_value)).collect::<Vec<_>>().join(", ")
    );
    let _ = event_tx.send((ws.clone(), EngineEvent::Ready { session_id: session_id.0.to_string(), config }));

    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            EngineCommand::GenerateTitle { text, reply } => {
                let conn2 = conn.clone();
                let cwd2 = cwd.clone();
                let bufs = Arc::clone(&title_bufs);
                tauri::async_runtime::spawn(async move {
                    let _ = reply.send(generate_title(&conn2, cwd2, &bufs, &text).await);
                });
            }
            EngineCommand::GenerateSetup { context, reply } => {
                let conn2 = conn.clone();
                let cwd2 = cwd.clone();
                let bufs = Arc::clone(&title_bufs);
                tauri::async_runtime::spawn(async move {
                    let raw = throwaway_prompt(&conn2, cwd2, &bufs, &setup_scripts_prompt(&context)).await;
                    let _ = reply.send(raw.as_deref().and_then(parse_generated_setup));
                });
            }
            EngineCommand::OneShot { prompt, reply } => {
                let conn2 = conn.clone();
                let cwd2 = cwd.clone();
                let bufs = Arc::clone(&title_bufs);
                tauri::async_runtime::spawn(async move {
                    let _ = reply.send(throwaway_prompt(&conn2, cwd2, &bufs, &prompt).await);
                });
            }
            EngineCommand::Prompt { inputs } => {
                let content: Vec<ContentBlock> = inputs.into_iter().map(to_content_block).collect();
                let conn2 = conn.clone();
                let tx2 = event_tx.clone();
                let ws2 = ws.clone();
                let sid = session_id.clone();
                tauri::async_runtime::spawn(async move {
                    // The prompt RESPONSE carries the per-turn token usage
                    // (ACP's unstable `PromptResponse.usage` — opencode fills
                    // it from the final assistant message), so it rides
                    // TurnEnded into the assistant entry's usage footer.
                    let (stop, usage) = match conn2.send_request(PromptRequest::new(sid, content)).block_task().await {
                        Ok(r) => (map_stop(r.stop_reason), r.usage.as_ref().map(map_usage)),
                        Err(e) => (StopKind::Error(e.to_string()), None),
                    };
                    crate::logf!("acp", "turn ended ws={ws2} stop={stop:?} usage={}", usage.is_some());
                    let _ = tx2.send((ws2, EngineEvent::TurnEnded { stop, usage }));
                });
            }
            EngineCommand::SetConfig { id, value } => {
                // The manager already applied this optimistically to the UI. The
                // response carries the authoritative refreshed option set — and
                // it is the ONLY place dynamic options appear (opencode adds an
                // `effort` thought-level option when a variant-capable model is
                // selected, without emitting a config_option_update), so we
                // forward it to the manager.
                match conn
                    .send_request(SetSessionConfigOptionRequest::new(
                        session_id.clone(),
                        SessionConfigId::new(id.clone()),
                        SessionConfigValueId::new(value.clone()),
                    ))
                    .block_task()
                    .await
                {
                    Ok(resp) => {
                        let config = map_config_options(&resp.config_options);
                        crate::logf!(
                            "acp",
                            "set_config ok ws={ws} id={id} value={value} -> options=[{}]",
                            config
                                .iter()
                                .map(|o| format!("{}={}", o.id, o.current_value))
                                .collect::<Vec<_>>()
                                .join(", ")
                        );
                        let _ = event_tx.send((ws.clone(), EngineEvent::ConfigChanged(config)));
                    }
                    Err(e) => crate::logf!("acp", "set_config ERR ws={ws} id={id} value={value}: {e}"),
                }
            }
            EngineCommand::Cancel => {
                let _ = conn.send_notification(CancelNotification::new(session_id.clone()));
            }
            EngineCommand::PromptChild { session_id, text } => {
                // Like Prompt: the request blocks until the child idles, so it
                // must not sit on the command loop. Its stream arrives as
                // ChildUpdates; the response is only worth a log line.
                let conn2 = conn.clone();
                let ws2 = ws.clone();
                tauri::async_runtime::spawn(async move {
                    let req = PromptRequest::new(
                        SessionId::new(session_id.clone()),
                        vec![ContentBlock::Text(TextContent::new(text))],
                    );
                    let outcome = match conn2.send_request(req).block_task().await {
                        Ok(r) => format!("{:?}", r.stop_reason),
                        Err(e) => format!("ERR {e}"),
                    };
                    crate::logf!("acp", "subagent steer ended ws={ws2} session={session_id} {outcome}");
                });
            }
            EngineCommand::CancelChild { session_id } => {
                crate::logf!("acp", "subagent cancel ws={ws} session={session_id}");
                let _ = conn.send_notification(CancelNotification::new(SessionId::new(session_id)));
            }
            EngineCommand::Shutdown => break,
        }
    }
    Ok(())
}

/// Generate a title + branch name via a throwaway session on the same ACP
/// connection. The session's streamed text is captured in `title_bufs` by the
/// notification callback (keyed by the new session id) rather than surfacing
/// as transcript.
/// One prompt → collected reply text on a throwaway session (new session on
/// the SAME connection: no extra process, no main-transcript pollution).
async fn throwaway_prompt(
    conn: &ConnectionTo<Agent>,
    cwd: PathBuf,
    title_bufs: &Arc<Mutex<HashMap<String, String>>>,
    prompt: &str,
) -> Option<String> {
    let ns = conn.send_request(NewSessionRequest::new(cwd)).block_task().await.ok()?;
    let sid = ns.session_id.0.to_string();
    title_bufs.lock_safe().insert(sid.clone(), String::new());
    let _ = conn
        .send_request(PromptRequest::new(ns.session_id, vec![ContentBlock::Text(TextContent::new(prompt.to_string()))]))
        .block_task()
        .await;
    let raw = title_bufs.lock_safe().remove(&sid).unwrap_or_default();
    (!raw.trim().is_empty()).then_some(raw)
}

async fn generate_title(
    conn: &ConnectionTo<Agent>,
    cwd: PathBuf,
    title_bufs: &Arc<Mutex<HashMap<String, String>>>,
    text: &str,
) -> Option<crate::engine::GeneratedTitle> {
    let prompt = format!(
        "For a coding session that starts with the message below, reply with EXACTLY two lines and \
         nothing else.\n\
         Line 1: a concise 3-6 word session title (Title Case, no surrounding quotes, no trailing \
         punctuation).\n\
         Line 2: a git branch name for the task — kebab-case with a conventional type prefix \
         (feature/, bugfix/, chore/, tech/, docs/), max 40 characters.\n\n{text}"
    );
    let raw = throwaway_prompt(conn, cwd, title_bufs, &prompt).await?;
    let mut lines = raw.lines().map(|l| l.trim().trim_matches('"').trim()).filter(|l| !l.is_empty());
    let title: String = lines.next().unwrap_or("").chars().take(60).collect();
    if title.is_empty() {
        return None;
    }
    let branch = lines.next().map(crate::project::sanitize_branch).filter(|b| !b.is_empty());
    Some(crate::engine::GeneratedTitle { title, branch })
}

/// The setup-script proposal prompt: strict JSON-only contract so the reply
/// can be parsed and filled into the Scripts form for user review.
fn setup_scripts_prompt(context: &str) -> String {
    format!(
        "You are configuring BranchLab, a tool that creates a fresh git worktree per coding session. \
         Propose shell scripts that make a fresh worktree of THIS repository ready for development.\n\n\
         Rules:\n\
         - Scripts run as `sh -lc` with the worktree as cwd. Available env vars: $BL_WORKTREE_PATH \
         (the worktree), $BL_PROJECT_ROOT (the original repo checkout — copy or symlink untracked \
         files like .env or secrets from there), $BL_WORKSPACE_ID (a stable unique key, useful for \
         per-worktree database names or cache prefixes).\n\
         - setup_script: dependency install + anything needed before the code runs (env files, \
         codegen, migrations). Keep it minimal — only what the repo demonstrably needs.\n\
         - teardown_script: ONLY if setup creates external resources to clean up (databases, \
         containers); otherwise null.\n\
         - notes: one short sentence explaining your choice.\n\n\
         Reply with ONLY a JSON object, no markdown fences, no prose:\n\
         {{\"setup_script\": \"...\", \"teardown_script\": null, \"notes\": \"...\"}}\n\n\
         Repository context:\n\n{context}"
    )
}

/// Tolerant parse: take the first `{{` .. last `}}` span (models love fences).
fn parse_generated_setup(raw: &str) -> Option<crate::engine::GeneratedSetup> {
    let parsed: crate::engine::GeneratedSetup = crate::util::json_blob(raw)?;
    let clean = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    let setup = clean(parsed.setup_script);
    let teardown = clean(parsed.teardown_script);
    if setup.is_none() && teardown.is_none() {
        return None;
    }
    Some(crate::engine::GeneratedSetup { setup_script: setup, teardown_script: teardown, notes: clean(parsed.notes) })
}

/// A loopback port nothing is listening on right now (bind :0, read, release).
/// The usual tiny race is irrelevant: `opencode acp` binds it milliseconds later.
fn free_port() -> Result<u16, String> {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|e| format!("pick port for opencode acp: {e}"))
}

/// If `u` is (an update to) a Think-kind tool call — opencode's `task` tool,
/// the one that spawns a subagent — return its call id the FIRST time it is
/// seen. Later updates of the same call return `None`.
fn think_call(u: &SessionUpdate, children: &mut Children) -> Option<String> {
    let id = match u {
        SessionUpdate::ToolCall(tc) if tc.kind == ToolKind::Think => tc.tool_call_id.0.to_string(),
        SessionUpdate::ToolCallUpdate(up) => {
            let id = up.tool_call_id.0.to_string();
            if up.fields.kind != Some(ToolKind::Think) && !children.think.contains(&id) {
                return None;
            }
            id
        }
        _ => return None,
    };
    children.think.insert(id.clone());
    children.discovering.insert(id.clone()).then_some(id)
}

/// Poll the engine's HTTP server for the child session a `task` tool call just
/// created, then `session/load` it on this connection: opencode registers the
/// session, replays its history and keeps forwarding its live updates (all
/// tagged with the child's id — routed as `ChildUpdate` by the callback).
/// The tool call's own ACP updates never name the child until it completes,
/// hence the poll. Never `session/close`s it: that would abort the subagent.
#[allow(clippy::too_many_arguments)]
async fn discover_child(
    conn: ConnectionTo<Agent>,
    port: u16,
    cwd: PathBuf,
    parent: String,
    call_id: String,
    children: Arc<Mutex<Children>>,
    tx: mpsc::UnboundedSender<(String, EngineEvent)>,
    ws: String,
) {
    // The child is created shortly AFTER the tool call is first reported, so
    // an older sibling from an earlier turn must never be mistaken for it.
    let since = now_ms() - 2_000;
    let dir = cwd.to_string_lossy().into_owned();
    let url = format!(
        "http://127.0.0.1:{port}/session/{parent}/children?directory={}",
        crate::engine::opencode_http::urlencode(&dir)
    );
    let mut last_err = String::new();
    // ponytail: fixed 40 x 250 ms poll (10 s); a long streamed tool input
    // delays the child past that only for pathological prompts.
    for _ in 0..40 {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        let list = match fetch_children(&url, &dir).await {
            Ok(v) => v,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        let tracked: HashSet<String> = children.lock_safe().by_session.keys().cloned().collect();
        let Some(child) = pick_new_child(&list, &tracked, since) else { continue };
        // Register BEFORE loading so the replayed history routes as the child's.
        children.lock_safe().by_session.insert(child.clone(), call_id.clone());
        crate::logf!("acp", "subagent child found ws={ws} call={call_id} session={child} — session/load");
        let _ = tx.send((ws.clone(), EngineEvent::ChildStarted { call_id, session_id: child.clone() }));
        if let Err(e) = conn.send_request(LoadSessionRequest::new(child.clone(), cwd)).block_task().await {
            crate::logf!("acp", "subagent session/load FAILED ws={ws} session={child}: {e}");
        }
        return;
    }
    crate::logf!("acp", "subagent child NOT found ws={ws} call={call_id} (last error: {last_err:?})");
}

/// `GET` the children list from `opencode acp`'s in-process server. No auth
/// unless the user runs with `OPENCODE_SERVER_PASSWORD` (then the same basic
/// credentials opencode's own clients send).
async fn fetch_children(url: &str, dir: &str) -> Result<serde_json::Value, String> {
    let client =
        reqwest::Client::builder().timeout(std::time::Duration::from_secs(3)).build().map_err(|e| e.to_string())?;
    let mut req = client.get(url).header("x-opencode-directory", dir);
    if let Some(pw) = std::env::var("OPENCODE_SERVER_PASSWORD").ok().filter(|p| !p.is_empty()) {
        let user = std::env::var("OPENCODE_SERVER_USERNAME").unwrap_or_else(|_| "opencode".into());
        req = req.basic_auth(user, Some(pw));
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    resp.json().await.map_err(|e| e.to_string())
}

/// From a `/session/<id>/children` listing, the newest session that is not yet
/// tracked and was created at or after `since` (ms epoch). `None` when the
/// child hasn't shown up yet.
fn pick_new_child(list: &serde_json::Value, tracked: &HashSet<String>, since: i64) -> Option<String> {
    list.as_array()?
        .iter()
        .filter_map(|s| {
            let id = s.get("id")?.as_str()?;
            let created = s.pointer("/time/created").and_then(|v| v.as_i64()).unwrap_or(i64::MAX);
            (!tracked.contains(id) && created >= since).then(|| (created, id.to_string()))
        })
        .max_by_key(|(created, _)| *created)
        .map(|(_, id)| id)
}

/// Pre-digest a session update into a BranchLab [`EngineEvent`]. Only the
/// block-producing kinds stay in ACP form (the manager hands those straight to
/// the [`crate::engine::assembler::TurnAssembler`]); plan / commands / usage /
/// config updates are mapped here so no ACP shape is matched outside `engine/`.
fn digest_update(u: SessionUpdate) -> EngineEvent {
    match u {
        SessionUpdate::Plan(p) => EngineEvent::Plan(
            p.entries
                .iter()
                .map(|e| PlanItem {
                    content: e.content.clone(),
                    status: match e.status {
                        PlanEntryStatus::Pending => "pending",
                        PlanEntryStatus::InProgress => "in_progress",
                        PlanEntryStatus::Completed => "completed",
                        _ => "pending",
                    }
                    .to_string(),
                })
                .collect(),
        ),
        SessionUpdate::AvailableCommandsUpdate(c) => EngineEvent::Commands(
            c.available_commands
                .iter()
                .map(|a| SlashCommand { name: a.name.clone(), description: a.description.clone() })
                .collect(),
        ),
        SessionUpdate::UsageUpdate(u) => EngineEvent::Context { used: u.used, size: u.size },
        SessionUpdate::ConfigOptionUpdate(c) => EngineEvent::ConfigAdvertised(map_config_options(&c.config_options)),
        // Unstable compaction (not sent by opencode yet): only the terminal
        // states are worth a transcript note; in-progress / summary chunks are
        // dropped (they fall through to the assembler, which ignores them).
        SessionUpdate::CompactionUpdate(c) if matches!(c.status, CompactionStatus::Completed) => {
            EngineEvent::Notice("Context compacted.".into())
        }
        SessionUpdate::CompactionUpdate(c) if matches!(c.status, CompactionStatus::Failed) => {
            EngineEvent::Notice("Context compaction failed.".into())
        }
        other => EngineEvent::Update(Box::new(other)),
    }
}

/// A concise one-line label for a session update, for the debug log. Returns
/// `None` for per-token message/thought/user chunks (too noisy to log each).
fn describe_update(u: &SessionUpdate) -> Option<String> {
    Some(match u {
        SessionUpdate::AgentMessageChunk(_)
        | SessionUpdate::AgentThoughtChunk(_)
        | SessionUpdate::UserMessageChunk(_) => {
            return None;
        }
        SessionUpdate::ToolCall(tc) => {
            format!("ToolCall id={} kind={:?} title={:?}", tc.tool_call_id.0, tc.kind, tc.title)
        }
        SessionUpdate::ToolCallUpdate(u) => {
            format!("ToolCallUpdate id={} status={:?}", u.tool_call_id.0, u.fields.status)
        }
        SessionUpdate::Plan(p) => format!("Plan entries={}", p.entries.len()),
        SessionUpdate::AvailableCommandsUpdate(c) => {
            format!("AvailableCommandsUpdate n={}", c.available_commands.len())
        }
        SessionUpdate::CurrentModeUpdate(_) => "CurrentModeUpdate".to_string(),
        SessionUpdate::ConfigOptionUpdate(c) => format!("ConfigOptionUpdate options={}", c.config_options.len()),
        SessionUpdate::SessionInfoUpdate(s) => format!("SessionInfoUpdate title={:?}", s.title),
        SessionUpdate::UsageUpdate(u) => format!("UsageUpdate used={} size={}", u.used, u.size),
        SessionUpdate::CompactionUpdate(c) => {
            format!("CompactionUpdate id={} status={:?}", c.compaction_id.0, c.status)
        }
        _ => "other".to_string(),
    })
}

fn to_content_block(p: PromptInput) -> ContentBlock {
    match p {
        PromptInput::Text(t) => ContentBlock::Text(TextContent::new(t)),
        PromptInput::Image { mime, data } => ContentBlock::Image(ImageContent::new(data, mime)),
    }
}

/// Map ACP's end-of-turn token usage into our model shape (the TS `UsageInfo`).
fn map_usage(u: &Usage) -> crate::chat::model::UsageInfo {
    crate::chat::model::UsageInfo {
        input: Some(u.input_tokens),
        output: Some(u.output_tokens),
        reasoning: u.thought_tokens,
        cache_read: u.cached_read_tokens,
        cache_write: u.cached_write_tokens,
    }
}

fn map_stop(s: StopReason) -> StopKind {
    match s {
        StopReason::Cancelled => StopKind::Cancelled,
        StopReason::Refusal => StopKind::Refusal,
        // EndTurn, MaxTokens, MaxTurnRequests (and future variants) = a normal finish.
        _ => StopKind::Completed,
    }
}

fn perm_kind(k: PermissionOptionKind) -> String {
    match k {
        PermissionOptionKind::AllowOnce => "allowOnce",
        PermissionOptionKind::AllowAlways => "allowAlways",
        PermissionOptionKind::RejectOnce => "rejectOnce",
        PermissionOptionKind::RejectAlways => "rejectAlways",
        _ => "rejectOnce",
    }
    .to_string()
}

fn to_permission_req(req: &RequestPermissionRequest) -> PermissionReq {
    PermissionReq {
        request_id: ulid::Ulid::generate().to_string(),
        tool_call_id: req.tool_call.tool_call_id.0.to_string(),
        title: req.tool_call.fields.title.clone(),
        options: req
            .options
            .iter()
            .map(|o| PermChoice { option_id: o.option_id.0.to_string(), name: o.name.clone(), kind: perm_kind(o.kind) })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::schema::v1::SessionUpdate;

    #[test]
    fn newest_untracked_child_after_since_is_picked() {
        let list = serde_json::json!([
            { "id": "old", "parentID": "p", "time": { "created": 1_000 } },
            { "id": "tracked", "parentID": "p", "time": { "created": 9_000 } },
            { "id": "a", "parentID": "p", "time": { "created": 5_000 } },
            { "id": "b", "parentID": "p", "time": { "created": 7_000 } },
        ]);
        let tracked: HashSet<String> = ["tracked".to_string()].into_iter().collect();
        assert_eq!(pick_new_child(&list, &tracked, 4_000).as_deref(), Some("b"));
        assert_eq!(pick_new_child(&list, &tracked, 8_000), None, "the only newer one is already tracked");
        assert_eq!(pick_new_child(&list, &HashSet::new(), 0).as_deref(), Some("tracked"));
        assert_eq!(pick_new_child(&serde_json::json!([]), &tracked, 0), None);
        assert_eq!(pick_new_child(&serde_json::json!({ "not": "a list" }), &tracked, 0), None);
        // A session without a timestamp is not excluded by the time filter.
        assert_eq!(pick_new_child(&serde_json::json!([{ "id": "x" }]), &tracked, 4_000).as_deref(), Some("x"));
    }

    #[test]
    fn a_think_call_is_reported_once_and_other_kinds_never() {
        use agent_client_protocol::schema::v1 as acp;
        let mut c = Children::default();
        let task = SessionUpdate::ToolCall(acp::ToolCall::new("t1", "Task").kind(acp::ToolKind::Think));
        assert_eq!(think_call(&task, &mut c).as_deref(), Some("t1"));
        // Every later update of that call is a repeat.
        let upd = SessionUpdate::ToolCallUpdate(acp::ToolCallUpdate::new("t1", acp::ToolCallUpdateFields::default()));
        assert_eq!(think_call(&upd, &mut c), None);
        // A kind-less update of an unknown call is not a subagent...
        let other = SessionUpdate::ToolCallUpdate(acp::ToolCallUpdate::new("t2", acp::ToolCallUpdateFields::default()));
        assert_eq!(think_call(&other, &mut c), None);
        // ...unless it names the kind itself (initiating ToolCall missed).
        let mut fields = acp::ToolCallUpdateFields::default();
        fields.kind = Some(acp::ToolKind::Think);
        let kinded = SessionUpdate::ToolCallUpdate(acp::ToolCallUpdate::new("t2", fields));
        assert_eq!(think_call(&kinded, &mut c).as_deref(), Some("t2"));
        let bash = SessionUpdate::ToolCall(acp::ToolCall::new("b1", "ls").kind(acp::ToolKind::Execute));
        assert_eq!(think_call(&bash, &mut c), None);
    }

    /// Real e2e for the subagent peek: a prompt that makes the agent use its
    /// `task` tool must yield a ChildStarted and at least one ChildUpdate.
    ///   cargo test --lib engine::acp::tests::child_peek_roundtrip -- --ignored --nocapture
    #[test]
    #[ignore = "spawns real `opencode acp`; run with --ignored"]
    fn child_peek_roundtrip() {
        let dir = std::env::temp_dir().join(format!("bl-acp-child-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hello.txt"), "hi").unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel::<(String, EngineEvent)>();
        let handle = spawn_engine("child".to_string(), dir.clone(), None, tx);
        tauri::async_runtime::block_on(async move {
            use tokio::time::{timeout, Duration};
            while let Ok(Some((_ws, ev))) = timeout(Duration::from_secs(40), rx.recv()).await {
                match ev {
                    EngineEvent::Ready { .. } => break,
                    EngineEvent::Error(e) => panic!("engine error before ready: {e}"),
                    _ => {}
                }
            }
            handle.send(EngineCommand::Prompt {
                inputs: vec![PromptInput::Text(
                    "Use the task tool to have a subagent list the files in this directory and report them. \
                     Do not list them yourself."
                        .to_string(),
                )],
            });
            let (mut started, mut updates, mut ended) = (0, 0, false);
            while let Ok(Some((_ws, ev))) = timeout(Duration::from_secs(240), rx.recv()).await {
                match ev {
                    EngineEvent::ChildStarted { call_id, session_id } => {
                        eprintln!("CHILD STARTED call={call_id} session={session_id}");
                        started += 1;
                    }
                    EngineEvent::ChildUpdate { session_id, update } => {
                        if let Some(label) = describe_update(&update) {
                            eprintln!("CHILD UPDATE {session_id} {label}");
                        }
                        updates += 1;
                    }
                    EngineEvent::TurnEnded { stop, .. } => {
                        eprintln!("TURN ENDED: {stop:?}");
                        ended = true;
                        break;
                    }
                    EngineEvent::Error(e) => panic!("engine error during turn: {e}"),
                    EngineEvent::Closed => panic!("engine closed during turn"),
                    _ => {}
                }
            }
            eprintln!("child sessions started={started} child updates={updates}");
            assert!(ended, "turn did not end within 240s");
            assert!(started >= 1, "no ChildStarted — task tool not used or child not discovered");
            assert!(updates >= 1, "no ChildUpdate — session/load did not replay/forward the child");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real end-to-end smoke test against the installed `opencode acp` binary.
    /// Ignored by default (spawns a subprocess, needs opencode auth + network,
    /// costs tokens). Run explicitly:
    ///   cargo test --lib engine::acp::tests::real_roundtrip -- --ignored --nocapture
    #[test]
    #[ignore = "spawns real `opencode acp`; run with --ignored"]
    fn real_roundtrip() {
        let dir = std::env::temp_dir().join(format!("bl-acp-e2e-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel::<(String, EngineEvent)>();
        let handle = spawn_engine("ws-e2e".to_string(), dir.clone(), None, tx);

        tauri::async_runtime::block_on(async move {
            use tokio::time::{timeout, Duration};

            // 1) Handshake: initialize + session/new must yield Ready.
            let mut ready = false;
            let mut config_count = 0usize;
            while let Ok(Some((_ws, ev))) = timeout(Duration::from_secs(40), rx.recv()).await {
                match ev {
                    EngineEvent::Ready { session_id, config } => {
                        eprintln!("READY session={session_id} config_options={}", config.len());
                        config_count = config.len();
                        ready = true;
                        break;
                    }
                    EngineEvent::Error(e) => panic!("engine error before ready: {e}"),
                    EngineEvent::Closed => panic!("engine closed before ready"),
                    _ => {}
                }
            }
            assert!(ready, "did not reach Ready (initialize + session/new) within 40s");
            eprintln!("config options advertised over ACP: {config_count}");

            // 2) One prompt turn. Assert we stream at least one agent text chunk
            //    and reach TurnEnded.
            handle.send(EngineCommand::Prompt {
                inputs: vec![PromptInput::Text(
                    "Reply with exactly the single word: PONG. No tools, no other text.".to_string(),
                )],
            });

            let mut saw_text = false;
            let mut ended = false;
            while let Ok(Some((_ws, ev))) = timeout(Duration::from_secs(120), rx.recv()).await {
                match ev {
                    EngineEvent::Update(u) => {
                        if let SessionUpdate::AgentMessageChunk(c) = *u {
                            if let agent_client_protocol::schema::v1::ContentBlock::Text(t) = c.content {
                                eprintln!("CHUNK: {}", t.text);
                                saw_text = true;
                            }
                        }
                    }
                    EngineEvent::TurnEnded { stop, .. } => {
                        eprintln!("TURN ENDED: {stop:?}");
                        ended = true;
                        break;
                    }
                    EngineEvent::Error(e) => panic!("engine error during turn: {e}"),
                    EngineEvent::Closed => panic!("engine closed during turn"),
                    _ => {}
                }
            }
            assert!(ended, "turn did not end within 120s");
            assert!(saw_text, "no agent text chunk streamed");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real e2e for session continuity: a second engine spawned with the first
    /// one's session id must come back Ready on that SAME id (session/resume).
    ///   cargo test --lib engine::acp::tests::resume_roundtrip -- --ignored --nocapture
    #[test]
    #[ignore = "spawns real `opencode acp`; run with --ignored"]
    fn resume_roundtrip() {
        use tokio::time::{timeout, Duration};
        let dir = std::env::temp_dir().join(format!("bl-acp-resume-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ready = |resume: Option<String>| {
            let (tx, mut rx) = mpsc::unbounded_channel::<(String, EngineEvent)>();
            let handle = spawn_engine("resume".to_string(), dir.clone(), resume, tx);
            let sid = tauri::async_runtime::block_on(async move {
                while let Ok(Some((_ws, ev))) = timeout(Duration::from_secs(40), rx.recv()).await {
                    match ev {
                        EngineEvent::Ready { session_id, .. } => return session_id,
                        EngineEvent::Error(e) => panic!("engine error before ready: {e}"),
                        EngineEvent::Closed => panic!("engine closed before ready"),
                        _ => {}
                    }
                }
                panic!("no Ready within 40s")
            });
            drop(handle);
            sid
        };
        let first = ready(None);
        eprintln!("FIRST session={first}");
        let second = ready(Some(first.clone()));
        eprintln!("RESUMED session={second}");
        assert_eq!(second, first, "resume must keep the session id");
        let bogus = ready(Some("ses_does_not_exist".to_string()));
        eprintln!("FALLBACK session={bogus}");
        assert_ne!(bogus, "ses_does_not_exist", "unknown id must fall back to session/new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real e2e for AI titles: a throwaway session on the same connection yields
    /// a non-empty title. Run:
    ///   cargo test --lib engine::acp::tests::title_roundtrip -- --ignored --nocapture
    #[test]
    #[ignore = "spawns real `opencode acp`; run with --ignored"]
    fn title_roundtrip() {
        let dir = std::env::temp_dir().join(format!("bl-acp-title-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel::<(String, EngineEvent)>();
        let handle = spawn_engine("title".to_string(), dir.clone(), None, tx);
        tauri::async_runtime::block_on(async move {
            use tokio::time::{timeout, Duration};
            while let Ok(Some((_ws, ev))) = timeout(Duration::from_secs(40), rx.recv()).await {
                if matches!(ev, EngineEvent::Ready { .. }) {
                    break;
                }
            }
            let (reply_tx, reply_rx) = oneshot::channel::<Option<crate::engine::GeneratedTitle>>();
            handle.send(EngineCommand::GenerateTitle {
                text: "Add a dark mode toggle to the settings page".to_string(),
                reply: reply_tx,
            });
            let generated =
                timeout(Duration::from_secs(90), reply_rx).await.expect("title timed out").expect("reply dropped");
            eprintln!("GENERATED = {generated:?}");
            let generated = generated.expect("no title generated");
            assert!(!generated.title.trim().is_empty(), "title should be non-empty");
            assert!(generated.title.len() <= 60);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// End-to-end: selecting a variant-capable model surfaces the dynamic
    /// `effort` (thoughtLevel) option via `ConfigChanged`, and setting it
    /// round-trips. This is the engine chain behind the composer's thinking-
    /// level dropdown. Run:
    ///   cargo test --lib effort_config_roundtrip -- --ignored --nocapture
    #[test]
    #[ignore = "spawns real `opencode acp`"]
    fn effort_config_roundtrip() {
        let dir = std::env::temp_dir().join(format!("bl-acp-effort-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel::<(String, EngineEvent)>();
        let handle = spawn_engine("effort".to_string(), dir.clone(), None, tx);
        tauri::async_runtime::block_on(async move {
            use tokio::time::{timeout, Duration};
            // Wait for Ready and pick a variant-capable model (an Opus).
            let mut opus: Option<String> = None;
            while let Ok(Some((_ws, ev))) = timeout(Duration::from_secs(40), rx.recv()).await {
                if let EngineEvent::Ready { config, .. } = ev {
                    // The default model may itself be variant-capable (effort already
                    // present at Ready) — that's fine; selecting an Opus below must
                    // still surface thoughtLevel in the SetConfig response.
                    let model = config.iter().find(|c| c.category.as_deref() == Some("model")).expect("model option");
                    opus = model
                        .choices
                        .iter()
                        .find(|ch| ch.value.contains("opus-4-8") && !ch.value.contains("fast"))
                        .or_else(|| model.choices.iter().find(|ch| ch.value.to_lowercase().contains("opus")))
                        .map(|ch| ch.value.clone());
                    break;
                }
            }
            let Some(target) = opus else {
                eprintln!("SKIP: no variant-capable (opus) model advertised");
                return;
            };

            // Select the model → the ConfigChanged from the response must carry
            // the dynamic effort option.
            handle.send(EngineCommand::SetConfig { id: "model".to_string(), value: target.clone() });
            let mut effort_values: Vec<String> = Vec::new();
            while let Ok(Some((_ws, ev))) = timeout(Duration::from_secs(20), rx.recv()).await {
                if let EngineEvent::ConfigChanged(config) = ev {
                    if let Some(eff) = config.iter().find(|c| c.category.as_deref() == Some("thoughtLevel")) {
                        eprintln!(
                            "effort option: id={} current={} choices={:?}",
                            eff.id,
                            eff.current_value,
                            eff.choices.iter().map(|c| c.value.clone()).collect::<Vec<_>>()
                        );
                        effort_values = eff.choices.iter().map(|c| c.value.clone()).collect();
                        assert_eq!(eff.id, "effort");
                        break;
                    }
                }
            }
            assert!(!effort_values.is_empty(), "no thoughtLevel option after selecting {target}");
            assert!(effort_values.contains(&"high".to_string()));

            // Set effort=high → the next ConfigChanged must echo it as current.
            handle.send(EngineCommand::SetConfig { id: "effort".to_string(), value: "high".to_string() });
            let mut confirmed = false;
            while let Ok(Some((_ws, ev))) = timeout(Duration::from_secs(20), rx.recv()).await {
                if let EngineEvent::ConfigChanged(config) = ev {
                    if let Some(eff) = config.iter().find(|c| c.category.as_deref() == Some("thoughtLevel")) {
                        assert_eq!(eff.current_value, "high");
                        confirmed = true;
                        break;
                    }
                }
            }
            assert!(confirmed, "effort=high was not confirmed by a ConfigChanged");
            eprintln!("OK: effort option appeared and set to high");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Tauri command surface — the IPC boundary the frontend calls.

use std::path::PathBuf;

use tauri::{Manager, State};

use crate::config::{self, ConfigFile};
use crate::engine::opencode_http::{self, ToolsStatus};
use crate::git::{self, FileContent};
use crate::planning::SuggestedPlan;
use crate::project::{AutofixMode, ProjectView, Registry, Workspace};
use crate::server::{ServerInfo, ServerManager};
use crate::supervisor::Supervisor;
use crate::watcher::GitWatcher;

/// Look up a workspace path, returning a uniform "unknown workspace" error.
/// Used by every command that takes a workspace_id and operates on its path.
fn with_workspace_path<T>(
    registry: &Registry,
    workspace_id: &str,
    f: impl FnOnce(&str) -> Result<T, String>,
) -> Result<T, String> {
    let path = registry.workspace_path(workspace_id).ok_or("unknown workspace")?;
    f(&path)
}

/// Registry mutations persist the registry file (pretty JSON + atomic write)
/// and some shell out to git. Sync commands run on the main thread in Tauri 2,
/// so each of these is async + spawn_blocking; `Registry` isn't `Clone`, so
/// the closure reaches it through the `AppHandle`.
#[tauri::command]
pub async fn add_project(path: String, app: tauri::AppHandle) -> Result<ProjectView, String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<Registry>().add_project(&path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn list_projects(registry: State<Registry>) -> Vec<ProjectView> {
    registry.list()
}

#[tauri::command]
pub async fn remove_project(project_id: String, app: tauri::AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<Registry>().remove_project(&project_id))
        .await
        .map_err(|e| e.to_string())
}

/// Async: `git branch` is a subprocess — spawn_blocking keeps it off the main
/// thread (sync commands run there in Tauri 2 and would stall the UI).
#[tauri::command]
pub async fn list_branches(project_id: String, registry: State<'_, Registry>) -> Result<Vec<String>, String> {
    let root = registry.repo_root(&project_id).ok_or("unknown project")?;
    tauri::async_runtime::spawn_blocking(move || git::list_branches(&root)).await.map_err(|e| e.to_string())?
}

/// Create a workspace (worktree on a generated branch codename). `base` is
/// optional — omit to fork from the repo's current branch. Returns instantly:
/// the expensive checkout + setup script run in the background (SetupManager),
/// with progress in the chat's setup card. Async so the cheap git probes
/// (base branch, codenames) stay off the main thread too.
#[tauri::command]
pub async fn create_workspace(
    project_id: String,
    base: Option<String>,
    init_prompt: Option<String>,
    registry: State<'_, Registry>,
    setup: State<'_, crate::setup::SetupManager>,
    supervisor: State<'_, Supervisor>,
    telemetry: State<'_, crate::telemetry::Telemetry>,
) -> Result<Workspace, String> {
    let ws = registry.create_workspace(&project_id, base, init_prompt)?;
    setup.start(&ws.id); // watches git + boots the engine once the worktree exists
    supervisor.reconcile_now();
    telemetry.event("session_created", "/session", Some(serde_json::json!({ "source": "branch" })));
    Ok(ws)
}

/// Create a context-free quick chat: an app-managed scratch directory with its
/// own opencode server, but no git repo or project. Not registered with the
/// git watcher — there is nothing to diff.
#[tauri::command]
pub async fn create_quick_chat(
    init_prompt: Option<String>,
    registry: State<'_, Registry>,
    supervisor: State<'_, Supervisor>,
    telemetry: State<'_, crate::telemetry::Telemetry>,
) -> Result<Workspace, String> {
    let ws = registry.create_quick_chat(init_prompt)?;
    supervisor.reconcile_now();
    telemetry.event("session_created", "/session", Some(serde_json::json!({ "source": "quick_chat" })));
    Ok(ws)
}

/// Propose setup/teardown scripts for a project with AI: BranchLab collects
/// the repo context (manifests, README, file list) and asks the model over a
/// throwaway session on the base workspace's engine. The result fills the
/// Scripts form for user review — nothing is saved here.
#[tauri::command]
pub async fn generate_setup_scripts(
    project_id: String,
    registry: State<'_, Registry>,
    chat: State<'_, crate::chat::manager::ChatManager>,
) -> Result<crate::engine::GeneratedSetup, String> {
    let base = registry.base_workspace(&project_id).ok_or("unknown project")?;
    let root = base.path.clone();
    let context = tauri::async_runtime::spawn_blocking(move || crate::setup::collect_repo_context(&root))
        .await
        .map_err(|e| e.to_string())?;
    chat.generate_setup(&base.id, std::path::Path::new(&base.path), context)
        .await
        .ok_or_else(|| "the model did not return a usable proposal".to_string())
}

/// Re-run a failed workspace setup (the chat card's Retry button). The
/// worktree checkout is idempotent; an already-valid worktree is kept as-is
/// and only the setup script re-runs.
#[tauri::command]
pub fn retry_setup(workspace_id: String, setup: State<crate::setup::SetupManager>) {
    setup.start(&workspace_id);
}

#[tauri::command]
pub async fn update_project(
    project_id: String,
    update: crate::project::ProjectUpdate,
    app: tauri::AppHandle,
) -> Result<ProjectView, String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<Registry>().update_project(&project_id, update))
        .await
        .map_err(|e| e.to_string())?
}

/// Open PRs for a project (yours + review-requested + assigned), for the
/// "create workspace from PR" picker. Routed through the repo's bound account.
#[tauri::command]
pub async fn list_project_prs(
    project_id: String,
    registry: State<'_, Registry>,
    github: State<'_, crate::github::GithubManager>,
) -> Result<Vec<crate::github::model::PrSummary>, String> {
    let root = registry.repo_root(&project_id).ok_or("unknown project")?;
    let override_id = registry.project_account_id(&project_id);
    let (account, owner, repo) = github.resolve_account_off_thread(&root, override_id.as_deref()).await?;
    let client = github.client_for(&account.id)?;
    client.list_open_prs(&owner, &repo).await
}

/// Start a session for a board task (Start button / queue parity): creates
/// the workspace, links the card, and sends the task prompt (origin=task).
#[tauri::command]
pub async fn task_start(task_id: String, supervisor: State<'_, Supervisor>) -> Result<Workspace, String> {
    supervisor.start_task(&task_id, None)
}

/// A comment on a task. Plain text lands in the activity feed; a leading
/// slash makes it a session command: /start [extra instructions] boots the
/// task's session, /send <msg> prompts the linked session, /stop aborts its
/// current turn, /done marks the task done. The comment is recorded either
/// way (kind "command"), after the action succeeds.
#[tauri::command]
pub async fn task_comment(
    task_id: String,
    body: String,
    app: tauri::AppHandle,
    registry: State<'_, Registry>,
    supervisor: State<'_, Supervisor>,
    chat: State<'_, crate::chat::manager::ChatManager>,
    tasks: State<'_, crate::tasks::TaskStore>,
) -> Result<crate::tasks::ActivityEntry, String> {
    let body = body.trim().to_string();
    let entry = if let Some(rest) = body.strip_prefix('/') {
        let (cmd, arg) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let arg = arg.trim();
        let live_workspace = || -> Result<Workspace, String> {
            let task = tasks.snapshot().tasks.into_iter().find(|t| t.id == task_id).ok_or("unknown task")?;
            let ws_id = task.workspace_id.ok_or("no session yet — /start one first")?;
            registry
                .all_workspaces()
                .into_iter()
                .find(|w| w.id == ws_id)
                .ok_or("the session's workspace is gone — /start a fresh one".into())
        };
        match cmd {
            "start" => {
                supervisor.start_task(&task_id, Some(arg))?;
            }
            "send" => {
                if arg.is_empty() {
                    return Err("nothing to send — /send <message>".into());
                }
                let ws = live_workspace()?;
                chat.send(
                    &ws.id,
                    std::path::Path::new(&ws.path),
                    arg.to_string(),
                    arg.to_string(),
                    Vec::new(),
                    crate::chat::model::TurnOrigin::Task,
                    None,
                    None,
                    None,
                )?;
            }
            "stop" => {
                let ws = live_workspace()?;
                chat.abort(&ws.id)?;
            }
            "done" => {
                tasks.mark_done(&task_id)?;
            }
            other => {
                return Err(format!("unknown command /{other} — try /start, /send, /stop or /done"));
            }
        }
        tasks.add_comment(&task_id, "command", "user", &body)?
    } else {
        tasks.add_comment(&task_id, "comment", "user", &body)?
    };
    crate::tasks::emit_changed(&app, &tasks);
    Ok(entry)
}

/// AI plan for a parent task's subtasks: propose blocked-by ordering and
/// size estimates (in the project's estimate unit) over a throwaway session
/// on the project's base engine, and apply them to the board. Returns the
/// model's one-line rationale.
#[tauri::command]
pub async fn task_suggest_plan(
    parent_id: String,
    app: tauri::AppHandle,
    registry: State<'_, Registry>,
    chat: State<'_, crate::chat::manager::ChatManager>,
    tasks: State<'_, crate::tasks::TaskStore>,
) -> Result<SuggestedPlan, String> {
    crate::planning::suggest_plan(&parent_id, &app, &registry, &chat, &tasks).await
}

/// AI intake: split pasted raw content (client email, meeting notes, Excel
/// rows — anything) into subtasks of `parent_id`, with dependencies and
/// estimates, over a throwaway session on the project's base engine.
#[tauri::command]
pub async fn task_intake(
    parent_id: String,
    content: String,
    app: tauri::AppHandle,
    registry: State<'_, Registry>,
    chat: State<'_, crate::chat::manager::ChatManager>,
    tasks: State<'_, crate::tasks::TaskStore>,
) -> Result<SuggestedPlan, String> {
    crate::planning::intake(&parent_id, &content, &app, &registry, &chat, &tasks).await
}

/// Attach a file to a task from raw base64 (HTML5 drop / paste — WKWebview
/// files carry no filesystem path).
#[tauri::command]
pub async fn task_attach_data(
    task_id: String,
    name: String,
    data: String,
    app: tauri::AppHandle,
    tasks: State<'_, crate::tasks::TaskStore>,
) -> Result<crate::tasks::TaskAttachment, String> {
    use base64::Engine as _;
    let bytes =
        base64::engine::general_purpose::STANDARD.decode(data.as_bytes()).map_err(|e| format!("bad file data: {e}"))?;
    let att = tasks.add_attachment(&task_id, &name, &bytes)?;
    crate::tasks::emit_changed(&app, &tasks);
    Ok(att)
}

/// Attach a file to a task by filesystem path (the native file picker).
#[tauri::command]
pub async fn task_attach_path(
    task_id: String,
    path: String,
    app: tauri::AppHandle,
    tasks: State<'_, crate::tasks::TaskStore>,
) -> Result<crate::tasks::TaskAttachment, String> {
    let bytes = std::fs::read(&path).map_err(|e| format!("cannot read the file: {e}"))?;
    let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let att = tasks.add_attachment(&task_id, &name, &bytes)?;
    crate::tasks::emit_changed(&app, &tasks);
    Ok(att)
}

#[tauri::command]
pub fn task_attachment_remove(
    task_id: String,
    attachment_id: String,
    app: tauri::AppHandle,
    tasks: State<crate::tasks::TaskStore>,
) -> Result<(), String> {
    tasks.remove_attachment(&task_id, &attachment_id)?;
    crate::tasks::emit_changed(&app, &tasks);
    Ok(())
}

/// Absolute path of an attachment's bytes (the frontend opens it with the
/// system default app via the opener plugin).
#[tauri::command]
pub fn task_attachment_path(
    task_id: String,
    attachment_id: String,
    tasks: State<crate::tasks::TaskStore>,
) -> Result<String, String> {
    let task = tasks.snapshot().tasks.into_iter().find(|t| t.id == task_id).ok_or("unknown task")?;
    let att = task.attachments.iter().find(|a| a.id == attachment_id).ok_or("unknown attachment")?;
    Ok(tasks.attachment_file(&task_id, att).to_string_lossy().into_owned())
}

/// Open issues for a project's repo (the task board's GitHub import picker).
#[tauri::command]
pub async fn list_project_issues(
    project_id: String,
    registry: State<'_, Registry>,
    github: State<'_, crate::github::GithubManager>,
) -> Result<Vec<crate::github::model::IssueSummary>, String> {
    let root = registry.repo_root(&project_id).ok_or("unknown project")?;
    let override_id = registry.project_account_id(&project_id);
    let (account, owner, repo) = github.resolve_account_off_thread(&root, override_id.as_deref()).await?;
    let client = github.client_for(&account.id)?;
    let mut issues = client.list_open_issues(&owner, &repo).await?;
    let estimates = client.issue_estimates(&owner, &repo).await;
    for i in &mut issues {
        i.estimate = estimates.get(&i.number).copied();
    }
    Ok(issues)
}

/// Check a PR out into a fresh worktree and register it as a workspace.
#[tauri::command]
pub async fn create_workspace_from_pr(
    project_id: String,
    pr_number: i64,
    registry: State<'_, Registry>,
    github: State<'_, crate::github::GithubManager>,
    setup: State<'_, crate::setup::SetupManager>,
    supervisor: State<'_, Supervisor>,
    telemetry: State<'_, crate::telemetry::Telemetry>,
) -> Result<Workspace, String> {
    let root = registry.repo_root(&project_id).ok_or("unknown project")?;
    let override_id = registry.project_account_id(&project_id);
    let (account, owner, repo) = github.resolve_account_off_thread(&root, override_id.as_deref()).await?;
    let client = github.client_for(&account.id)?;
    let detail = client.pr_detail(&owner, &repo, pr_number).await?;

    let title = if detail.title.is_empty() { format!("PR #{pr_number}") } else { detail.title.clone() };
    let meta = crate::project::PrWorkspaceMeta {
        number: pr_number,
        title,
        base_ref: detail.base_ref,
        is_fork: detail.is_fork,
    };
    let ws = registry.create_workspace_from_pr(&project_id, meta)?;
    setup.start(&ws.id); // fetch + checkout happen in the background pipeline
    supervisor.reconcile_now();
    telemetry.event("session_created", "/session", Some(serde_json::json!({ "source": "pr" })));
    Ok(ws)
}

/// Remove a workspace: run the project's teardown script (best-effort,
/// bounded — the worktree must still exist for it), stop its server, then
/// remove the worktree. Async so the teardown wait never blocks the UI; the
/// sidebar shows a spinner while the returned promise is in flight.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn remove_workspace(
    workspace_id: String,
    force: bool,
    app: tauri::AppHandle,
    registry: State<'_, Registry>,
    setup: State<'_, crate::setup::SetupManager>,
    servers: State<'_, ServerManager>,
    watcher: State<'_, GitWatcher>,
    tasks: State<'_, crate::tasks::TaskStore>,
) -> Result<Option<crate::tasks::UnlinkedTask>, String> {
    let setup = setup.inner().clone();
    let ws_id = workspace_id.clone();
    // Blocking script wait (≤30s) off the async pool's core threads.
    let _ = tauri::async_runtime::spawn_blocking(move || setup.run_teardown(&ws_id)).await;
    servers.stop(&workspace_id);
    watcher.unwatch(&workspace_id);
    registry.remove_workspace(&workspace_id, force)?;
    // A linked "My work" card only loses its link here — moving it to Done is
    // the user's call, so return the task and let the UI offer it.
    let unlinked = tasks.on_workspace_removed(&workspace_id);
    if unlinked.is_some() {
        crate::tasks::emit_changed(&app, &tasks);
    }
    Ok(unlinked)
}

#[tauri::command]
pub fn list_workspaces(registry: State<Registry>) -> Vec<Workspace> {
    registry.all_workspaces()
}

#[tauri::command]
pub async fn rename_workspace(workspace_id: String, name: String, app: tauri::AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<Registry>().rename_workspace(&workspace_id, &name))
        .await
        .map_err(|e| e.to_string())
}

/// Rename a fresh worktree's codename branch to the AI-proposed name (a plain
/// title also works — it gets sanitized). Returns the new branch name, or
/// null when skipped (quick chat, PR checkout, branch already pushed, or name
/// collision). Pokes the watcher so the UI picks the rename up immediately.
/// Async: three git spawns + the watcher's recompute (several more).
#[tauri::command]
pub async fn rename_workspace_branch(
    workspace_id: String,
    branch: String,
    app: tauri::AppHandle,
    watcher: State<'_, GitWatcher>,
) -> Result<Option<String>, String> {
    let watcher = watcher.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let renamed = app.state::<Registry>().rename_branch_for_title(&workspace_id, &branch)?;
        if renamed.is_some() {
            watcher.refresh(&workspace_id);
        }
        Ok(renamed)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Clear a delivered init prompt (the chat view calls this after sending it).
#[tauri::command]
pub fn clear_init_prompt(workspace_id: String, registry: State<Registry>) {
    registry.clear_init_prompt(&workspace_id);
}

/// Unified diff for one file in a workspace. Async: `git diff` is a
/// subprocess — spawn_blocking keeps it off the main thread.
#[tauri::command]
pub async fn workspace_file_diff(
    workspace_id: String,
    file: String,
    against: Option<String>,
    registry: State<'_, Registry>,
) -> Result<String, String> {
    let Some(path) = registry.workspace_path(&workspace_id) else {
        return Ok(String::new());
    };
    tauri::async_runtime::spawn_blocking(move || git::file_diff(&path, &file, against.as_deref().unwrap_or("HEAD")))
        .await
        .map_err(|e| e.to_string())
}

/// All files in a workspace (tracked + untracked) for the file-tree browser.
/// Async: `git ls-files` is a subprocess — spawn_blocking keeps it off the
/// main thread.
#[tauri::command]
pub async fn workspace_files(workspace_id: String, registry: State<'_, Registry>) -> Result<Vec<String>, String> {
    let Some(path) = registry.workspace_path(&workspace_id) else {
        return Ok(vec![]);
    };
    tauri::async_runtime::spawn_blocking(move || git::list_files(&path)).await.map_err(|e| e.to_string())
}

/// Read a file's contents from a workspace for the in-app viewer. Async:
/// filesystem reads (possibly large files) stay off the main thread.
#[tauri::command]
pub async fn read_file(
    workspace_id: String,
    file: String,
    registry: State<'_, Registry>,
) -> Result<FileContent, String> {
    let path = registry.workspace_path(&workspace_id).ok_or("unknown workspace")?;
    tauri::async_runtime::spawn_blocking(move || git::read_file(&path, &file)).await.map_err(|e| e.to_string())?
}

/// Discard a file's local changes (restore to HEAD, or delete if untracked).
/// Async: the git call AND the watcher refresh (a synchronous git recompute)
/// run in spawn_blocking, off the main thread.
#[tauri::command]
pub async fn discard_file(
    workspace_id: String,
    file: String,
    registry: State<'_, Registry>,
    watcher: State<'_, GitWatcher>,
) -> Result<(), String> {
    let path = registry.workspace_path(&workspace_id);
    let watcher = watcher.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let result = match &path {
            Some(repo) => git::discard_file(repo, &file),
            None => Err("unknown workspace".into()),
        };
        watcher.refresh(&workspace_id);
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

// ── Workspace lifecycle: commit, merge, push, PR ──

#[derive(Debug, Clone, serde::Serialize)]
pub struct PrResult {
    pub branch: String,
    pub base: String,
    pub url: String,
}

fn resolve_workspace_branch(
    registry: &Registry,
    workspace_id: &str,
) -> Result<(Workspace, String, String, String), String> {
    let (ws, root) = registry.workspace_with_root(workspace_id).ok_or("unknown workspace")?;
    let branch = ws.branch.clone().ok_or("workspace has no branch")?;
    let base = ws.base_branch.clone().unwrap_or_else(|| "main".to_string());
    Ok((ws, root, branch, base))
}

/// Commit all changes in the workspace. Fails if there is nothing staged.
/// Async: `git add` + `git commit` are subprocesses — spawn_blocking keeps
/// them off the main thread.
#[tauri::command]
pub async fn commit_workspace(
    workspace_id: String,
    message: String,
    registry: State<'_, Registry>,
) -> Result<String, String> {
    let path = registry.workspace_path(&workspace_id).ok_or("unknown workspace")?;
    tauri::async_runtime::spawn_blocking(move || git::commit_all(&path, &message)).await.map_err(|e| e.to_string())?
}

/// Push the branch and open a GitHub PR via the API (routed through the repo's
/// bound account). Blocks fork PRs (read-only).
#[tauri::command]
pub async fn create_workspace_pr(
    workspace_id: String,
    title: String,
    body: String,
    registry: State<'_, Registry>,
    github: State<'_, crate::github::GithubManager>,
    supervisor: State<'_, Supervisor>,
    telemetry: State<'_, crate::telemetry::Telemetry>,
) -> Result<PrResult, String> {
    let (ws, root, branch, base) = resolve_workspace_branch(&registry, &workspace_id)?;
    if ws.pr_is_fork {
        return Err("this workspace tracks a fork PR — push access isn't available".into());
    }
    // Push the branch first (credential helper neutralized, matching the old path).
    git::push_branch(&root, "origin", &branch)?;
    let account_id = registry.project_account_id(&ws.project_id);
    let url = github.create_pr_for(&root, &branch, &base, &title, &body, account_id.as_deref()).await?;
    supervisor.poke(&workspace_id);
    telemetry.event("pr_created", "/session", None);
    Ok(PrResult { branch, base, url })
}

/// The GitHub account auto-detected for a project's origin remote (ignoring any
/// override) — used to label the per-project account selector.
/// Async: detection reads the git remote (subprocess) — off the main thread.
#[tauri::command]
pub async fn github_detect_account(
    project_id: String,
    registry: State<'_, Registry>,
    github: State<'_, crate::github::GithubManager>,
) -> Result<Option<crate::github::model::AccountView>, String> {
    let Some(root) = registry.repo_root(&project_id) else { return Ok(None) };
    let github = github.inner().clone();
    tauri::async_runtime::spawn_blocking(move || github.detect_account(&root)).await.map_err(|e| e.to_string())
}

// ── Backend orchestration surface (see supervisor.rs / watcher.rs) ──

/// Tell the backend which workspace is on screen. The active workspace also
/// gets the full `changes` list + todos, and is always driven. Async: the
/// watcher's activation recompute shells out to git — spawn_blocking keeps
/// the workspace switch from stalling the main thread.
#[tauri::command]
pub async fn set_active_workspace(
    workspace_id: Option<String>,
    watcher: State<'_, GitWatcher>,
    supervisor: State<'_, Supervisor>,
) -> Result<(), String> {
    let watcher = watcher.inner().clone();
    let supervisor = supervisor.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        watcher.set_active(workspace_id.clone());
        supervisor.set_active(workspace_id);
    })
    .await
    .map_err(|e| e.to_string())
}

/// Set a workspace's PR autofix mode (off|auto|super); reconciles immediately
/// so enabling it starts (and disabling stops) background driving now.
#[tauri::command]
pub async fn set_autofix_mode(
    workspace_id: String,
    mode: AutofixMode,
    app: tauri::AppHandle,
    supervisor: State<'_, Supervisor>,
) -> Result<(), String> {
    let supervisor = supervisor.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<Registry>().set_autofix_mode(&workspace_id, mode);
        supervisor.note_autofix_mode(&workspace_id, mode);
    })
    .await
    .map_err(|e| e.to_string())
}

/// A complete read of every workspace's sidebar state (diff stat, session
/// activity, PR/CI). The frontend seeds its store from this on mount, then
/// applies `workspace:*` event deltas — no startup ordering races, since
/// nothing depends on events emitted before the webview subscribed.
/// Uncached diff stats spawn `git` per workspace, so the whole read runs in
/// spawn_blocking — on the main thread (or a tokio worker) that would block
/// the UI event loop / the async pool right at first paint.
#[tauri::command]
pub async fn get_sidebar_snapshot(
    app: tauri::AppHandle,
    watcher: State<'_, GitWatcher>,
    supervisor: State<'_, Supervisor>,
) -> Result<Vec<SidebarWorkspace>, String> {
    let watcher = watcher.inner().clone();
    let supervisor = supervisor.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let statuses: std::collections::HashMap<String, crate::supervisor::WorkspaceStatus> =
            supervisor.sidebar_snapshot().into_iter().map(|s| (s.session.workspace_id.clone(), s)).collect();
        app.state::<Registry>()
            .all_workspaces()
            .into_iter()
            .filter_map(|w| {
                let status = statuses.get(&w.id)?;
                Some(SidebarWorkspace {
                    workspace_id: w.id.clone(),
                    diff_stat: watcher.diff_stat_snapshot(&w.id, &w.path),
                    session: status.session.clone(),
                    pr: status.pr.clone(),
                })
            })
            .collect()
    })
    .await
    .map_err(|e| e.to_string())
}

/// One workspace's complete sidebar state (see [`get_sidebar_snapshot`]).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarWorkspace {
    pub workspace_id: String,
    pub diff_stat: crate::git::DiffStat,
    pub session: crate::supervisor::SessionPayload,
    pub pr: crate::supervisor::PrPayload,
}

/// Schedule an immediate PR re-poll for every workspace. Called on window
/// focus — the user is looking, so the safety-net cadence isn't fresh enough.
#[tauri::command]
pub fn refresh_pr_status(supervisor: State<Supervisor>) {
    supervisor.poke_all();
}

/// Force a git recompute + emit for one workspace (used by `refreshChanges`).
/// Async: the recompute shells out to git — spawn_blocking keeps it off the
/// main thread.
#[tauri::command]
pub async fn request_git_refresh(workspace_id: String, watcher: State<'_, GitWatcher>) -> Result<(), String> {
    let watcher = watcher.inner().clone();
    tauri::async_runtime::spawn_blocking(move || watcher.refresh(&workspace_id)).await.map_err(|e| e.to_string())
}

/// Runtime MCP + LSP status for a workspace. ACP doesn't expose these, so we
/// start a short-lived supplemental `opencode serve` (idle-reaped) and read
/// `/mcp` + `/lsp` over HTTP. Called by the ServerTools panel on open.
#[tauri::command]
pub async fn workspace_tools(
    workspace_id: String,
    registry: State<'_, Registry>,
    servers: State<'_, ServerManager>,
) -> Result<ToolsStatus, String> {
    let path = registry.workspace_path(&workspace_id).ok_or("unknown workspace")?;
    let servers = (*servers).clone();
    let id = workspace_id.clone();
    let base = tauri::async_runtime::spawn_blocking(move || servers.start(&id, &path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| {
            crate::logf!("tools", "workspace_tools ws={workspace_id} serve start FAILED: {e}");
            e
        })?
        .base_url;
    crate::logf!("tools", "workspace_tools ws={workspace_id} serve base={base}");

    // MCP servers connect asynchronously after `serve` announces its port, so a
    // fetch immediately after boot can come back empty. Retry once after a short
    // delay before giving up (this is why the panel showed "No MCP servers").
    let mut mcp = opencode_http::mcp_status(&base).await.unwrap_or_default();
    if mcp.is_empty() {
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        mcp = opencode_http::mcp_status(&base).await.unwrap_or_default();
    }
    let lsp = opencode_http::lsp_status(&base).await.unwrap_or_default();
    crate::logf!("tools", "workspace_tools ws={workspace_id} mcp={} lsp={}", mcp.len(), lsp.len());
    Ok(ToolsStatus { mcp, lsp })
}

/// Connect (enable) an MCP server at runtime on the workspace's supplemental serve.
#[tauri::command]
pub async fn mcp_connect(workspace_id: String, name: String, servers: State<'_, ServerManager>) -> Result<(), String> {
    let base = servers.status(&workspace_id).ok_or("server not running")?.base_url;
    opencode_http::mcp_connect(&base, &name).await
}

/// Disconnect (disable) an MCP server at runtime.
#[tauri::command]
pub async fn mcp_disconnect(
    workspace_id: String,
    name: String,
    servers: State<'_, ServerManager>,
) -> Result<(), String> {
    let base = servers.status(&workspace_id).ok_or("server not running")?.base_url;
    opencode_http::mcp_disconnect(&base, &name).await
}

/// Restart a workspace's server (used after editing config to apply it).
/// Async: stop kills/waits a child process and start blocks up to 20s for the
/// listen address — spawn_blocking keeps both off the main thread (the same
/// pattern as `workspace_tools`).
#[tauri::command]
pub async fn restart_server(
    workspace_id: String,
    registry: State<'_, Registry>,
    servers: State<'_, ServerManager>,
) -> Result<ServerInfo, String> {
    let path = registry.workspace_path(&workspace_id).ok_or("unknown workspace")?;
    let servers = (*servers).clone();
    tauri::async_runtime::spawn_blocking(move || {
        servers.stop(&workspace_id);
        servers.start(&workspace_id, &path)
    })
    .await
    .map_err(|e| e.to_string())?
}

// ── Config & internals ──

fn config_dir(scope: &str, workspace_id: Option<String>, registry: &Registry) -> Result<PathBuf, String> {
    match scope {
        "global" => Ok(config::global_dir()),
        "project" => {
            let id = workspace_id.ok_or("workspace id required for project config")?;
            with_workspace_path(registry, &id, |path| Ok(PathBuf::from(path)))
        }
        _ => Err(format!("unknown config scope: {scope}")),
    }
}

/// Read the global or project opencode config file. Async: file IO.
#[tauri::command]
pub async fn read_config(
    scope: String,
    workspace_id: Option<String>,
    registry: State<'_, Registry>,
) -> Result<ConfigFile, String> {
    let dir = config_dir(&scope, workspace_id, &registry)?;
    tauri::async_runtime::spawn_blocking(move || config::read(&dir)).await.map_err(|e| e.to_string())
}

/// Write the global or project opencode config file. Returns the written path.
#[tauri::command]
pub async fn write_config(
    scope: String,
    workspace_id: Option<String>,
    content: String,
    registry: State<'_, Registry>,
) -> Result<String, String> {
    let dir = config_dir(&scope, workspace_id, &registry)?;
    tauri::async_runtime::spawn_blocking(move || config::write(&dir, &content)).await.map_err(|e| e.to_string())?
}

/// The global default model (opencode's top-level `model` config), if set.
/// Applied by opencode to every new session across all workspaces.
#[tauri::command]
pub fn get_default_model() -> Option<String> {
    config::get_default_model(&config::global_dir())
}

/// Set (empty string clears) the global default model in the opencode config.
#[tauri::command]
pub fn set_default_model(model: String) -> Result<(), String> {
    config::set_default_model(&config::global_dir(), Some(model.as_str()).filter(|s| !s.is_empty()))
}

/// Open the webview inspector (we disable the default right-click menu, so this
/// is bound to a keyboard shortcut instead). Available because the tauri
/// `devtools` feature is enabled in Cargo.toml.
#[tauri::command]
pub fn open_devtools(window: tauri::WebviewWindow) {
    window.open_devtools();
}

/// Absolute path of the backend debug logfile (for "Open logs" in the UI and
/// for the user to `tail -f` while reproducing an issue).
#[tauri::command]
pub fn log_path() -> Option<String> {
    crate::logx::path().map(|p| p.to_string_lossy().into_owned())
}

/// Frontend startup marks land on the backend's boot-relative perf timeline
/// (grep `[perf]` in the debug log).
#[tauri::command]
pub fn perf_mark(name: String) {
    crate::logf!("perf", "{name} +{}ms", crate::logx::boot_ms());
}

//! EnvProbe — detect external tools BranchLab depends on (opencode, git).
//!
//! BranchLab drives a user-installed `opencode` binary and uses `git` for
//! worktrees. Neither is bundled in the MVP, so on startup we probe PATH,
//! capture versions, and let the UI render an onboarding screen if something
//! is missing.

use serde::Serialize;
use std::process::Command;

/// The opencode release BranchLab is developed and tested against (bump it in
/// each BranchLab release). The ACP surface we depend on — `session/resume`,
/// config options, per-turn usage — is present since 1.3.16, so older builds
/// still work; the UI prompts to update rather than blocking.
pub const MIN_OPENCODE_VERSION: &str = "1.18.29";

/// State of one external dependency.
#[derive(Debug, Clone, Serialize)]
pub struct ToolStatus {
    /// Whether the tool was found on PATH.
    pub found: bool,
    /// Absolute path to the resolved binary, if found.
    pub path: Option<String>,
    /// Version string as reported by the tool, if obtainable.
    pub version: Option<String>,
    /// Minimum version BranchLab wants (only set for opencode).
    pub required: Option<String>,
    /// `version` is known and older than `required`.
    pub outdated: bool,
}

impl ToolStatus {
    fn missing() -> Self {
        Self { found: false, path: None, version: None, required: None, outdated: false }
    }
}

/// Dotted numeric version compare (`1.18.4` < `1.18.29`); a non-numeric
/// component (`1.18.29-beta`) is treated as 0 for that slot.
fn version_lt(a: &str, b: &str) -> bool {
    let parse =
        |v: &str| -> Vec<u64> { v.trim_start_matches('v').split('.').map(|c| c.parse().unwrap_or(0)).collect() };
    parse(a) < parse(b)
}

/// Aggregate environment report returned to the frontend.
#[derive(Debug, Clone, Serialize)]
pub struct EnvReport {
    pub opencode: ToolStatus,
    pub git: ToolStatus,
    /// `gh` CLI — used for GitHub account authentication (data goes over the API).
    pub gh: ToolStatus,
}

/// Resolve a binary on PATH and ask it for its version.
///
/// `version_args` is the argument list that prints a version (e.g. `--version`).
/// `extract` pulls a clean version string out of the raw stdout, since tools
/// differ (git prints `git version 2.50.1`, opencode prints just `1.17.7`).
fn probe_tool(bin: &str, version_args: &[&str], extract: fn(&str) -> Option<String>) -> ToolStatus {
    let resolved = match find_on_path(bin) {
        Some(p) => p,
        None => return ToolStatus::missing(),
    };

    let version =
        Command::new(&resolved).args(version_args).output().ok().filter(|o| o.status.success()).and_then(|o| {
            let text = String::from_utf8_lossy(&o.stdout);
            extract(text.trim())
        });

    ToolStatus {
        found: true,
        path: Some(resolved.to_string_lossy().into_owned()),
        version,
        required: None,
        outdated: false,
    }
}

/// First PATH entry containing `bin` as a file — enough for our own binaries
/// (git/opencode/gh are never PATHEXT-style Windows lookups here).
fn find_on_path(bin: &str) -> Option<std::path::PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(bin)).find(|p| p.is_file())
}

/// opencode prints just the bare version (e.g. `1.17.7`) to stdout.
fn extract_opencode_version(out: &str) -> Option<String> {
    out.lines().next().map(|l| l.trim().to_string()).filter(|s| !s.is_empty())
}

/// git prints `git version 2.50.1 (Apple Git-155)`; keep the numeric token.
fn extract_git_version(out: &str) -> Option<String> {
    out.split_whitespace().nth(2).map(|s| s.to_string())
}

/// Build a full environment report.
pub fn probe() -> EnvReport {
    let mut opencode = probe_tool("opencode", &["--version"], extract_opencode_version);
    opencode.required = Some(MIN_OPENCODE_VERSION.to_string());
    opencode.outdated = opencode.version.as_deref().is_some_and(|v| version_lt(v, MIN_OPENCODE_VERSION));
    EnvReport {
        opencode,
        git: probe_tool("git", &["--version"], extract_git_version),
        gh: probe_tool("gh", &["--version"], crate::github::auth::extract_gh_version),
    }
}

/// Tauri command: report the state of external dependencies. Async so the
/// three version-probe subprocesses never run on the main thread (sync
/// commands block the UI event loop — and the first paint at startup).
#[tauri::command]
pub async fn probe_environment() -> EnvReport {
    probe()
}

/// Tauri command: run `opencode upgrade` (opencode's own self-updater, which
/// knows how it was installed) and return the version it left behind. Off the
/// main thread: the download takes seconds.
#[tauri::command]
pub async fn opencode_upgrade() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let bin = find_on_path("opencode").ok_or("opencode not found on PATH")?;
        let out = Command::new(&bin).arg("upgrade").output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        probe_tool("opencode", &["--version"], extract_opencode_version)
            .version
            .ok_or_else(|| "upgraded, but the new version could not be read".to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare_is_numeric_not_lexical() {
        assert!(version_lt("1.18.4", "1.18.29"));
        assert!(!version_lt("1.18.29", "1.18.29"));
        assert!(!version_lt("1.19.0", "1.18.29"));
        assert!(version_lt("v1.17.7", "1.18.29"));
        assert!(version_lt("1.18", "1.18.29"));
    }
}

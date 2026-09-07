//! GitManager — thin wrappers over the `git` CLI for worktree management.
//!
//! We shell out to `git` (rather than libgit2) because worktree support is
//! simpler and more reliable that way, and git is a hard dependency anyway.
//! Worktrees live in an app-managed directory (outside the repo tree) so they
//! never pollute the repo's status or .gitignore.

use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

/// Summary of uncommitted changes in a working directory, for the fleet view.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct DiffStat {
    pub files: u32,
    pub insertions: u32,
    pub deletions: u32,
}

pub(crate) fn git(repo: &str, args: &[&str]) -> Result<String, String> {
    let out =
        Command::new("git").args(args).current_dir(repo).output().map_err(|e| format!("git failed to run: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Run git and return stdout regardless of exit status (e.g. `diff --no-index`
/// exits 1 when files differ, which is not an error for us).
fn git_out(repo: &str, args: &[&str]) -> String {
    Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Run git, returning stdout even on success but also treating "nothing to commit" as success.
fn git_allow_empty(repo: &str, args: &[&str]) -> Result<String, String> {
    let out =
        Command::new("git").args(args).current_dir(repo).output().map_err(|e| format!("git failed to run: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if !out.status.success() && !stderr.contains("nothing to commit") && !stdout.contains("nothing to commit") {
        return Err(format!("{stdout}\n{stderr}").trim().to_string());
    }
    Ok(if stdout.is_empty() { stderr } else { stdout })
}

/// Check whether a branch exists locally or on any remote.
pub fn has_branch(repo: &str, branch: &str) -> bool {
    let out = git_out(repo, &["branch", "-a", "--list", branch, "--format=%(refname:short)"]);
    out.lines().any(|l| {
        let l = l.trim();
        l == branch || l.strip_prefix("origin/").is_some_and(|b| b == branch)
    })
}

/// Rename a local branch (works from inside a worktree; the ref is repo-wide).
pub fn rename_branch(repo: &str, old: &str, new: &str) -> Result<(), String> {
    git(repo, &["branch", "-m", old, new]).map(|_| ())
}

/// Whether the branch exists on `origin` as far as the local refs know (no
/// network) — true once the branch has been pushed from this clone.
pub fn remote_branch_exists(repo: &str, branch: &str) -> bool {
    git(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/origin/{branch}")]).is_ok()
}

/// Local branches, current branch first.
pub fn list_branches(repo: &str) -> Result<Vec<String>, String> {
    let out = git(repo, &["branch", "--format=%(refname:short)"])?;
    let mut branches: Vec<String> = out.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    if let Ok(current) = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]) {
        let current = current.trim().to_string();
        branches.sort_by_key(|b| (b != &current, b.clone()));
    }
    Ok(branches)
}

/// Create a worktree at `worktree_path` on a new branch `branch` off `base`.
pub fn add_worktree(repo: &str, worktree_path: &str, branch: &str, base: &str) -> Result<(), String> {
    if Path::new(worktree_path).exists() {
        return Err(format!("worktree path already exists: {worktree_path}"));
    }
    git(repo, &["worktree", "add", "-b", branch, worktree_path, base])?;
    Ok(())
}

/// Fetch a PR's head commit into a new local branch. Works for both same-repo
/// and fork PRs: GitHub exposes every PR's head under the base repo's
/// `refs/pull/<n>/head`, so we always fetch from `remote` (typically origin).
pub fn fetch_pr(repo: &str, remote: &str, number: i64, local_branch: &str) -> Result<(), String> {
    let refspec = format!("pull/{number}/head:{local_branch}");
    git(repo, &["fetch", "--force", remote, &refspec])?;
    Ok(())
}

/// Add a worktree checked out to an *existing* local branch (unlike
/// `add_worktree`, which creates a new branch off a base).
pub fn add_worktree_existing(repo: &str, worktree_path: &str, branch: &str) -> Result<(), String> {
    if Path::new(worktree_path).exists() {
        return Err(format!("worktree path already exists: {worktree_path}"));
    }
    git(repo, &["worktree", "add", worktree_path, branch])?;
    Ok(())
}

/// Remove a worktree. `force` is required if it has uncommitted changes.
pub fn remove_worktree(repo: &str, worktree_path: &str, force: bool) -> Result<(), String> {
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(worktree_path);
    git(repo, &args)?;
    Ok(())
}

/// Drop stale worktree registrations (dirs deleted or broken outside git —
/// `worktree remove` refuses those even with `--force`).
pub fn prune_worktrees(repo: &str) {
    let _ = git(repo, &["worktree", "prune"]);
}

/// Uncommitted change summary: changed/untracked file count (porcelain) plus
/// insertions/deletions (tracked via numstat vs HEAD, untracked counted as
/// whole-file lines) — the same totals the Changes view shows, because it is
/// literally folded from that view's list (one git pass, not two).
pub fn diff_stat(path: &str) -> DiffStat {
    stat_of(&changes(path, "HEAD"))
}

/// Fold a `changes` list into its sidebar summary.
pub fn stat_of(changes: &[FileChange]) -> DiffStat {
    changes.iter().fold(DiffStat::default(), |s, c| DiffStat {
        files: s.files + 1,
        insertions: s.insertions + c.insertions,
        deletions: s.deletions + c.deletions,
    })
}

/// Untracked files aren't in `diff --numstat`, so their line count is read
/// from disk. Anything over this is reported as 0 lines rather than read —
/// a stray dump/binary in the tree must not stall every watcher tick.
const MAX_UNTRACKED_COUNT_BYTES: u64 = 1024 * 1024;

fn count_lines(full: &Path) -> u32 {
    match std::fs::metadata(full) {
        Ok(m) if m.len() <= MAX_UNTRACKED_COUNT_BYTES => {
            std::fs::read_to_string(full).map(|s| s.lines().count() as u32).unwrap_or(0)
        }
        _ => 0,
    }
}

/// One changed file in a working tree, relative to a comparison ref.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FileChange {
    pub path: String,
    /// "modified" | "added" | "deleted" | "renamed" | "untracked"
    pub status: String,
    pub insertions: u32,
    pub deletions: u32,
}

/// List changed files in `repo` compared to `against` (e.g. "HEAD" for local
/// working-tree changes, or a base branch). Untracked files are included.
pub fn changes(repo: &str, against: &str) -> Vec<FileChange> {
    use std::collections::HashMap;
    let mut map: HashMap<String, FileChange> = HashMap::new();

    for line in git_out(repo, &["diff", "--numstat", against]).lines() {
        let mut c = line.split('\t');
        let ins = c.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        let del = c.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        if let Some(path) = c.next() {
            map.insert(
                path.to_string(),
                FileChange { path: path.to_string(), status: "modified".into(), insertions: ins, deletions: del },
            );
        }
    }

    for line in git_out(repo, &["diff", "--name-status", against]).lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        let (Some(code), Some(path)) = (parts.first(), parts.last()) else { continue };
        if path.is_empty() {
            continue;
        }
        let status = match code.chars().next().unwrap_or('M') {
            'A' => "added",
            'D' => "deleted",
            'R' => "renamed",
            _ => "modified",
        };
        map.entry(path.to_string())
            .or_insert_with(|| FileChange {
                path: path.to_string(),
                status: status.into(),
                insertions: 0,
                deletions: 0,
            })
            .status = status.into();
    }

    for path in git_out(repo, &["ls-files", "--others", "--exclude-standard"]).lines() {
        if path.is_empty() {
            continue;
        }
        let ins = count_lines(&Path::new(repo).join(path));
        map.insert(
            path.to_string(),
            FileChange { path: path.to_string(), status: "untracked".into(), insertions: ins, deletions: 0 },
        );
    }

    let mut v: Vec<FileChange> = map.into_values().collect();
    v.sort_by(|a, b| a.path.cmp(&b.path));
    v
}

/// Unified diff for a single file vs `against`; falls back to a /dev/null diff
/// for untracked files.
pub fn file_diff(repo: &str, file: &str, against: &str) -> String {
    let out = git_out(repo, &["diff", against, "--", file]);
    if !out.trim().is_empty() {
        return out;
    }
    git_out(repo, &["diff", "--no-index", "--", "/dev/null", file])
}

/// All files in the working tree (tracked + untracked, respecting .gitignore),
/// sorted — for the file-tree browser.
pub fn list_files(repo: &str) -> Vec<String> {
    let mut set = std::collections::BTreeSet::new();
    for args in [&["ls-files"][..], &["ls-files", "--others", "--exclude-standard"][..]] {
        for line in git_out(repo, args).lines() {
            if !line.is_empty() {
                set.insert(line.to_string());
            }
        }
    }
    set.into_iter().collect()
}

/// Contents of a single file, for the in-app viewer.
#[derive(Debug, Clone, Serialize)]
pub struct FileContent {
    pub path: String,
    /// UTF-8 text (lossy). Empty when `binary` is true.
    pub content: String,
    /// File looks binary (a NUL byte in the first 8 KiB) — `content` is empty.
    pub binary: bool,
    /// File exceeded the size cap and `content` holds only the first chunk.
    pub truncated: bool,
    /// File size on disk, in bytes.
    pub size: u64,
}

/// Largest file we'll load into the viewer; bigger files are truncated.
const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;

/// Read a workspace file for the in-app viewer. `file` is a repo-relative path
/// (as produced by `list_files`); paths escaping the repo are rejected.
pub fn read_file(repo: &str, file: &str) -> Result<FileContent, String> {
    if file.split(['/', '\\']).any(|seg| seg == "..") {
        return Err("path escapes the workspace".into());
    }
    let full = Path::new(repo).join(file);
    let size = std::fs::metadata(&full).map_err(|e| e.to_string())?.len();
    // Read only the prefix we're willing to return (+1 byte, so the truncation
    // flag is still exact) — a multi-GB file must never land in memory just to
    // be sliced down to MAX_FILE_BYTES afterwards.
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::fs::File::open(&full)
        .and_then(|f| f.take(MAX_FILE_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;

    // Binary heuristic: a NUL byte in the first 8 KiB (same as git's).
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return Ok(FileContent { path: file.into(), content: String::new(), binary: true, truncated: false, size });
    }

    let truncated = bytes.len() > MAX_FILE_BYTES;
    let slice = &bytes[..bytes.len().min(MAX_FILE_BYTES)];
    Ok(FileContent {
        path: file.into(),
        content: String::from_utf8_lossy(slice).into_owned(),
        binary: false,
        truncated,
        size,
    })
}

/// Discard a file's local changes: restore it to HEAD if tracked, otherwise
/// remove the untracked/new file from disk.
pub fn discard_file(repo: &str, file: &str) -> Result<(), String> {
    let in_head = git(repo, &["cat-file", "-e", &format!("HEAD:{file}")]).is_ok();
    if in_head {
        git(repo, &["restore", "--source=HEAD", "--staged", "--worktree", "--", file])?;
    } else {
        let _ = git(repo, &["rm", "--cached", "--force", "--", file]);
        let _ = std::fs::remove_file(Path::new(repo).join(file));
    }
    Ok(())
}

/// Sanitize a branch name into a single safe path segment (feature/x -> feature-x).
pub fn sanitize_branch(branch: &str) -> String {
    branch.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect()
}

/// Status of a git remote for `push`/`pr` checks.
#[derive(Debug, Clone, Serialize)]
pub struct RemoteInfo {
    pub name: String,
    pub url: String,
}

/// List configured remotes with their URLs.
pub fn list_remotes(repo: &str) -> Result<Vec<RemoteInfo>, String> {
    let out = git(repo, &["remote", "-v"])?;
    let mut seen = std::collections::HashSet::new();
    let mut remotes = Vec::new();
    for line in out.lines() {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else { continue };
        let Some(url) = parts.next() else { continue };
        if !seen.insert(name.to_string()) {
            continue;
        }
        remotes.push(RemoteInfo { name: name.to_string(), url: url.to_string() });
    }
    Ok(remotes)
}

/// Current branch in a repo.
pub fn current_branch(repo: &str) -> Result<String, String> {
    let out = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    let branch = out.trim().to_string();
    if branch.is_empty() {
        return Err("not on a branch".into());
    }
    Ok(branch)
}

/// Resolve a working directory's actual git directory. For a worktree this is
/// `<repo>/.git/worktrees/<name>` (NOT the worktree's own dir), which is where
/// commits/checkouts land — the filesystem watcher must watch this too so the
/// changed-files count clears after an in-worktree commit.
pub fn resolve_git_dir(repo: &str) -> Option<String> {
    let out = git(repo, &["rev-parse", "--absolute-git-dir"]).ok()?;
    let dir = out.trim().to_string();
    (!dir.is_empty()).then_some(dir)
}

/// Stage all changes and commit with the supplied message.
pub fn commit_all(repo: &str, message: &str) -> Result<String, String> {
    git(repo, &["add", "-A"])?;
    let out = git_allow_empty(repo, &["commit", "-m", message])?;
    if out.contains("nothing to commit") {
        return Err("nothing to commit".into());
    }
    Ok(out)
}

/// Push `branch` to `remote`. The remote is assumed to exist (typically `origin`).
pub fn push_branch(repo: &str, remote: &str, branch: &str) -> Result<String, String> {
    let out = git(repo, &["push", "-u", remote, branch])?;
    Ok(out)
}

/// Coarse CI-check bucket the UI colors by. A real enum (not a `String`) so a
/// Rust-side change to the wire spelling is a compile error against the TS
/// union (`PrCheck["bucket"]` in `src/lib/types.ts`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CheckBucket {
    Success,
    Failure,
    Pending,
    Skipped,
}

/// Rollup over a PR's checks — mirrors the TS `PrStatus["rollup"]` / `CiRollup`
/// union ("success" | "failure" | "pending" | "none").
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Rollup {
    Success,
    Failure,
    Pending,
    None,
}

/// One CI check on a pull request, normalized from `gh`'s `statusCheckRollup`
/// (which mixes GitHub Actions `CheckRun`s and legacy `StatusContext`s).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PrCheck {
    pub name: String,
    /// Coarse bucket the UI colors by.
    pub bucket: CheckBucket,
    /// Raw upstream state/conclusion, for display on hover.
    pub state: String,
    /// Link to the check's details (logs), when provided.
    pub url: Option<String>,
    /// Owning workflow name (Actions only), when provided.
    pub workflow: Option<String>,
}

/// A pull request's CI state for one branch. `None` from `pr_status` means no
/// PR exists for the branch (as opposed to a `gh`/auth error, which is `Err`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PrStatus {
    pub number: i64,
    pub url: String,
    /// PR state: "OPEN" | "MERGED" | "CLOSED".
    pub state: String,
    pub head_branch: String,
    /// Head commit SHA — used to dedupe autofix triggers per commit.
    pub head_sha: String,
    pub checks: Vec<PrCheck>,
    /// Rollup over `checks`.
    pub rollup: Rollup,
}

/// Map a raw CheckRun conclusion / StatusContext state to our coarse bucket.
fn check_bucket(raw: &str) -> CheckBucket {
    match raw.to_ascii_uppercase().as_str() {
        "SUCCESS" | "NEUTRAL" => CheckBucket::Success,
        "SKIPPED" => CheckBucket::Skipped,
        "FAILURE" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED" | "STARTUP_FAILURE" | "ERROR" => CheckBucket::Failure,
        // QUEUED / IN_PROGRESS / PENDING / WAITING / REQUESTED / EXPECTED / "" …
        _ => CheckBucket::Pending,
    }
}

/// Fold a `statusCheckRollup` context list into normalized `PrCheck`s + a
/// coarse rollup. Shared by the legacy `gh` path and the GraphQL API path — the
/// context objects have the same shape in both (the GraphQL
/// `StatusCheckRollupContext` union: `CheckRun` | `StatusContext`).
pub fn parse_rollup(contexts: &[serde_json::Value]) -> (Vec<PrCheck>, Rollup) {
    let mut checks = Vec::new();
    for c in contexts {
        // CheckRun (GitHub Actions) vs StatusContext (legacy commit status).
        let is_status_context = c.get("__typename").and_then(|t| t.as_str()) == Some("StatusContext");
        let (name, raw_state, url, workflow) = if is_status_context {
            (
                c.get("context").and_then(|x| x.as_str()).unwrap_or("check").to_string(),
                c.get("state").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                c.get("targetUrl").and_then(|x| x.as_str()).map(str::to_string),
                None,
            )
        } else {
            // For a CheckRun, an unfinished run has an empty conclusion; fall
            // back to its status (QUEUED/IN_PROGRESS) so it buckets as pending.
            let status = c.get("status").and_then(|x| x.as_str()).unwrap_or("");
            let conclusion = c.get("conclusion").and_then(|x| x.as_str()).unwrap_or("");
            let raw = if conclusion.is_empty() { status } else { conclusion };
            (
                c.get("name").and_then(|x| x.as_str()).unwrap_or("check").to_string(),
                raw.to_string(),
                c.get("detailsUrl").and_then(|x| x.as_str()).map(str::to_string),
                c.get("workflowName").and_then(|x| x.as_str()).map(str::to_string),
            )
        };
        checks.push(PrCheck { name, bucket: check_bucket(&raw_state), state: raw_state, url, workflow });
    }

    let rollup = if checks.is_empty() {
        Rollup::None
    } else if checks.iter().any(|c| c.bucket == CheckBucket::Pending) {
        Rollup::Pending
    } else if checks.iter().any(|c| c.bucket == CheckBucket::Failure) {
        Rollup::Failure
    } else {
        Rollup::Success
    };

    (checks, rollup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_branch_replaces_unsafe_chars() {
        assert_eq!(sanitize_branch("feature/x"), "feature-x");
        assert_eq!(sanitize_branch("fix: bug (urgent)"), "fix--bug--urgent-");
        assert_eq!(sanitize_branch("keep-_underscore"), "keep-_underscore");
    }

    /// A throwaway directory under the OS temp dir, removed on drop.
    struct TmpDir(std::path::PathBuf);
    impl TmpDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("branchlab-test-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            TmpDir(dir)
        }
        fn write(&self, name: &str, bytes: &[u8]) {
            std::fs::write(self.0.join(name), bytes).unwrap();
        }
        fn repo(&self) -> &str {
            self.0.to_str().unwrap()
        }
    }
    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn read_file_returns_text_contents() {
        let tmp = TmpDir::new("text");
        tmp.write("hello.txt", b"line one\nline two\n");
        let f = read_file(tmp.repo(), "hello.txt").unwrap();
        assert!(!f.binary);
        assert!(!f.truncated);
        assert_eq!(f.content, "line one\nline two\n");
        assert_eq!(f.size, 18);
    }

    #[test]
    fn read_file_flags_binary() {
        let tmp = TmpDir::new("binary");
        tmp.write("blob.bin", &[0x00, 0x01, 0x02, 0xff]);
        let f = read_file(tmp.repo(), "blob.bin").unwrap();
        assert!(f.binary);
        assert!(f.content.is_empty());
    }

    #[test]
    fn read_file_rejects_path_traversal() {
        let tmp = TmpDir::new("escape");
        assert!(read_file(tmp.repo(), "../secrets").is_err());
    }

    #[test]
    fn count_lines_caps_large_untracked_files() {
        let tmp = TmpDir::new("count");
        tmp.write("small.txt", b"a\nb\nc\n");
        tmp.write("big.txt", &vec![b'\n'; MAX_UNTRACKED_COUNT_BYTES as usize + 1]);
        assert_eq!(count_lines(&tmp.0.join("small.txt")), 3);
        assert_eq!(count_lines(&tmp.0.join("big.txt")), 0, "over the cap: skipped, not read");
        assert_eq!(count_lines(&tmp.0.join("missing.txt")), 0);
    }

    #[test]
    fn stat_of_folds_changes() {
        let fc = |ins, del| FileChange { path: String::new(), status: String::new(), insertions: ins, deletions: del };
        assert_eq!(stat_of(&[]), DiffStat::default());
        assert_eq!(stat_of(&[fc(3, 1), fc(0, 4)]), DiffStat { files: 2, insertions: 3, deletions: 5 });
    }
}

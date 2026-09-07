// Mock Tauri IPC for browser-based visual debugging.
// This module shadows src/lib/api.ts when running under `npm run dev:browser`.
// It never touches disk/git; it just returns realistic data so the UI renders.

import { mockEmit } from "./events.mock";
import {
  STRESS,
  findBlock,
  fixtureEntries,
  lightenEntries,
  stressEntries,
  stressStream,
} from "./stress.mock";
import type {
  Account,
  ActivityEntry,
  Block,
  BoardColumn,
  BoardSnapshot,
  Task,
  TaskAttachment,
  UnlinkedTask,
  IssueSummary,
  ChatAttachment,
  ChatEvent,
  ChatSnapshot,
  ChatTurnEvent,
  ConfigFile,
  ConfigOption,
  DiffStat,
  Entry,
  EnvReport,
  EstimateUnit,
  FileContent,
  GeneratedSetup,
  GeneratedTitle,
  GitHubLoginEvent,
  LoginPhase,
  PipelinePhase,
  PrResult,
  PrStatus,
  PrSummary,
  ProjectUpdate,
  ProjectView,
  ReviewInboxItem,
  ServerInfo,
  SessionPayload,
  SubagentView,
  SidebarWorkspace,
  SuggestedPlan,
  Todo,
  ToolBlock,
  Workspace,
  UsagePayload,
  UsageProvider,
} from "./types";

/** A mock Workspace with the boring required fields defaulted — literals only
 *  spell out what a scenario actually varies (the backend always sends the
 *  full shape, so the type has no optional escape hatches). */
function ws(
  w: Pick<Workspace, "id" | "project_id" | "kind" | "path"> &
    Partial<Workspace>,
): Workspace {
  return {
    branch: null,
    name: null,
    base_branch: null,
    init_prompt: null,
    autofix_mode: "off",
    model: null,
    effort: null,
    pr_number: null,
    pr_is_fork: false,
    pr: null,
    setup: "ready",
    ...w,
  };
}

let projects: ProjectView[] = [
  {
    id: "p1",
    name: "branchlab",
    root_path: "/Users/me/code/branchlab",
    default_branch: "main",
    account_id: null,
    prompts: {
      init_workspace: "Set up the workspace.",
      commit: "Commit changes.",
      merge: "Merge branch.",
      push: "Push branch.",
      create_pr: "Create PR.",
    },
    run: {
      setup_script: "npm install",
      teardown_script: null,
    },
    estimate_unit: null,
    workspaces: [
      ws({
        id: "p1-base",
        project_id: "p1",
        kind: "Base",
        path: "/Users/me/code/branchlab",
        branch: "main",
      }),
      ws({
        id: "p1-ws1",
        project_id: "p1",
        kind: "Worktree",
        path: "/Users/me/Library/Application Support/branchlab/worktrees/branchlab-bubbly-cheetah",
        branch: "bubbly-cheetah",
        name: "Continuing from previous prompt and making it way too long to fit",
        base_branch: "main",
      }),
      ws({
        id: "p1-ws2",
        project_id: "p1",
        kind: "Worktree",
        path: "/Users/me/Library/Application Support/branchlab/worktrees/branchlab-nimble-otter",
        branch: "nimble-otter",
        name: "Fix project settings popup modal regression",
        base_branch: "main",
      }),
      ws({
        id: "p1-ws3",
        project_id: "p1",
        kind: "Worktree",
        path: "/Users/me/Library/Application Support/branchlab/worktrees/branchlab-messages-v2",
        branch: "feat/messages-v2",
        name: "Create a new conversation",
        base_branch: "main",
        // Setup demo: this workspace is still provisioning (see chatOpen).
        setup: "provisioning",
      }),
      ws({
        id: "p1-ws4",
        project_id: "p1",
        kind: "Worktree",
        path: "/Users/me/Library/Application Support/branchlab/worktrees/branchlab-graphql-cache",
        branch: "spike/graphql-cache",
        name: "Abandoned spike",
        base_branch: "main",
      }),
    ],
  },
  {
    id: "p2",
    name: "super-long-project-name-that-should-definitely-be-truncated-in-the-sidebar",
    root_path: "/Users/me/code/super-long-project-name",
    default_branch: "main",
    account_id: null,
    prompts: {
      init_workspace: null,
      commit: null,
      merge: null,
      push: null,
      create_pr: null,
    },
    run: { setup_script: null, teardown_script: null },
    // Per-project override demo: t4 belongs here, so its estimate input
    // becomes the t-shirt size select while the board default stays points.
    estimate_unit: "tshirt",
    workspaces: [
      ws({
        id: "p2-base",
        project_id: "p2",
        kind: "Base",
        path: "/Users/me/code/super-long-project-name",
        branch: "main",
        name: "This base workspace name is also extremely long and should truncate cleanly without pushing buttons away",
      }),
    ],
  },
];

export function probeEnvironment(): Promise<EnvReport> {
  return Promise.resolve({
    opencode: {
      found: true,
      path: "/usr/local/bin/opencode",
      version: "1.17.4",
      required: "1.18.29",
      // `?outdated` shows the update prompt in the browser harness.
      outdated: new URLSearchParams(location.search).has("outdated"),
    },
    git: { found: true, path: "/usr/bin/git", version: "2.45.0", required: null, outdated: false },
    gh: { found: true, path: "/usr/local/bin/gh", version: "2.86.0", required: null, outdated: false },
  });
}

export function opencodeUpgrade(): Promise<string> {
  return new Promise((r) => setTimeout(() => r("1.18.29"), 1500));
}

export function addProject(path: string): Promise<ProjectView> {
  const p: ProjectView = {
    id: `p${Date.now()}`,
    name: path.split("/").pop() ?? path,
    root_path: path,
    default_branch: "main",
    account_id: null,
    prompts: {
      init_workspace: null,
      commit: null,
      merge: null,
      push: null,
      create_pr: null,
    },
    run: { setup_script: null, teardown_script: null },
    estimate_unit: null,
    workspaces: [
      ws({
        id: `p${Date.now()}-base`,
        project_id: `p${Date.now()}`,
        kind: "Base",
        path,
        branch: "main",
      }),
    ],
  };
  projects = [...projects, p];
  return Promise.resolve(p);
}

export function listProjects(): Promise<ProjectView[]> {
  return Promise.resolve(projects);
}

export function removeProject(projectId: string): Promise<void> {
  projects = projects.filter((p) => p.id !== projectId);
  return Promise.resolve();
}

// ── GitHub accounts + review inbox (browser harness) ──

const MOCK_AVATAR = "https://avatars.githubusercontent.com/u/583231?v=4";

let mockAccounts: Account[] = [
  {
    id: "github.com/alex-morgan",
    host: "github.com",
    login: "alex-morgan",
    name: "Alex Morgan",
    avatarUrl: MOCK_AVATAR,
    active: true,
    status: null,
  },
];

const mockReviewInbox: ReviewInboxItem[] = [
  {
    id: "acme/web#128",
    accountId: "github.com/alex-morgan",
    repo: "acme/web",
    number: 128,
    title: "Add rate limiting to the public API",
    url: "https://github.com/acme/web/pull/128",
    author: "alice",
    authorAvatar: "https://avatars.githubusercontent.com/u/1?v=4",
    reason: "review_requested",
    headRef: "feat/rate-limit",
    rollup: "pending",
    isDraft: false,
    updatedAt: "2026-07-03T09:12:00Z",
    projectId: "p1",
  },
  {
    id: "acme/web#131",
    accountId: "github.com/alex-morgan",
    repo: "acme/web",
    number: 131,
    title: "Fix flaky auth integration test",
    url: "https://github.com/acme/web/pull/131",
    author: "bob",
    authorAvatar: null,
    reason: "assigned",
    headRef: "fix/flaky-auth",
    rollup: "failure",
    isDraft: false,
    updatedAt: "2026-07-02T16:40:00Z",
    projectId: null,
  },
  {
    id: "sdbgroep/portal#57",
    accountId: "github.com/alex-morgan",
    repo: "sdbgroep/portal",
    number: 57,
    title: "Migrate settings screen to new design system",
    url: "https://github.acme.com/sdbgroep/portal/pull/57",
    author: "carol",
    authorAvatar: null,
    reason: "review_requested",
    headRef: "design/settings",
    rollup: "success",
    isDraft: true,
    updatedAt: "2026-07-01T11:05:00Z",
    projectId: null,
  },
];

export function listAccounts(): Promise<Account[]> {
  return Promise.resolve(mockAccounts);
}

export function removeAccount(accountId: string): Promise<void> {
  mockAccounts = mockAccounts.filter((a) => a.id !== accountId);
  mockEmit("github:accounts", { accounts: mockAccounts });
  return Promise.resolve();
}

export function resyncGitHub(): Promise<void> {
  mockEmit("github:accounts", { accounts: mockAccounts });
  mockEmit("github:review_inbox", {
    items: mockReviewInbox,
    refreshedAt: Date.now(),
    error: null,
  });
  return Promise.resolve();
}

export function reviewInbox(): Promise<ReviewInboxItem[]> {
  return Promise.resolve(mockReviewInbox);
}

export function githubDetectAccount(
  _projectId: string,
): Promise<Account | null> {
  return Promise.resolve(mockAccounts[0] ?? null);
}

export function createWorkspaceFromPr(
  projectId: string,
  prNumber: number,
): Promise<Workspace> {
  const project = projects.find((p) => p.id === projectId);
  const branch = `pr-${prNumber}`;
  const workspace = ws({
    id: `${projectId}-${branch}`,
    project_id: projectId,
    kind: "Worktree",
    path: `/mock/${branch}`,
    branch,
    name: `PR #${prNumber}`,
    base_branch: project?.default_branch ?? "main",
    pr_number: prNumber,
  });
  if (project) project.workspaces.push(workspace);
  return Promise.resolve(workspace);
}

export function listProjectPrs(_projectId: string): Promise<PrSummary[]> {
  return Promise.resolve([
    {
      number: 140,
      title: "Add dark-mode toggle to settings",
      url: "https://github.com/acme/web/pull/140",
      author: "octocat",
      authorAvatar: "https://avatars.githubusercontent.com/u/583231?v=4",
      repo: "acme/web",
      headRef: "feat/dark-mode",
      baseRef: "main",
      isFork: false,
      isDraft: false,
      updatedAt: "2026-07-03T08:00:00Z",
      bucket: "mine",
    },
    {
      number: 128,
      title: "Add rate limiting to the public API",
      url: "https://github.com/acme/web/pull/128",
      author: "alice",
      authorAvatar: null,
      repo: "acme/web",
      headRef: "feat/rate-limit",
      baseRef: "main",
      isFork: false,
      isDraft: false,
      updatedAt: "2026-07-03T09:12:00Z",
      bucket: "review_requested",
    },
    {
      number: 131,
      title: "Fix flaky auth integration test",
      url: "https://github.com/acme/web/pull/131",
      author: "bob",
      authorAvatar: null,
      repo: "acme/web",
      headRef: "fix/flaky-auth",
      baseRef: "main",
      isFork: true,
      isDraft: false,
      updatedAt: "2026-07-02T16:40:00Z",
      bucket: "assigned",
    },
  ]);
}

export function refreshReviewInbox(): Promise<void> {
  mockEmit("github:review_inbox", {
    items: mockReviewInbox,
    refreshedAt: Date.now(),
    error: null,
  });
  return Promise.resolve();
}

let loginSeq = 0;

export function beginAccountLogin(host?: string): Promise<string> {
  loginSeq += 1;
  const loginId = `login-${loginSeq}`;
  const h = host ?? "github.com";
  const newAccount: Account = {
    id: `${h}/new-user`,
    host: h,
    login: "new-user",
    name: "Newly Added User",
    avatarUrl: "https://avatars.githubusercontent.com/u/9919?v=4",
    active: true,
    status: null,
  };
  // Script the backend-driven device flow so the dialog renders every step.
  const step = (
    ms: number,
    phase: LoginPhase,
    extra: Partial<GitHubLoginEvent> = {},
  ) =>
    setTimeout(() => {
      mockEmit("github:login", {
        loginId,
        phase,
        code: null,
        url: null,
        account: null,
        error: null,
        ...extra,
      });
    }, ms);
  step(200, "starting");
  step(600, "awaitingCode", {
    code: "WXYZ-1234",
    url: `https://${h}/login/device`,
  });
  step(2200, "polling");
  step(3600, "success", { account: newAccount });
  setTimeout(() => {
    if (!mockAccounts.some((a) => a.id === newAccount.id)) {
      mockAccounts = [...mockAccounts, newAccount];
    }
    mockEmit("github:accounts", { accounts: mockAccounts });
  }, 3600);
  return Promise.resolve(loginId);
}

export function cancelAccountLogin(_loginId: string): Promise<void> {
  return Promise.resolve();
}

export function addAccountWithToken(
  token: string,
  host?: string,
): Promise<Account> {
  const h = host ?? "github.com";
  const acct: Account = {
    id: `${h}/token-user`,
    host: h,
    login: "token-user",
    name: "Token User",
    avatarUrl: null,
    active: true,
    status: null,
  };
  void token;
  if (!mockAccounts.some((a) => a.id === acct.id)) {
    mockAccounts = [...mockAccounts, acct];
  }
  mockEmit("github:accounts", { accounts: mockAccounts });
  return Promise.resolve(acct);
}

export function listBranches(): Promise<string[]> {
  return Promise.resolve(["main", "develop", "feature/xyz"]);
}

export function createWorkspace(
  projectId: string,
  base?: string,
  initPrompt?: string,
): Promise<Workspace> {
  const project = projects.find((p) => p.id === projectId);
  const branch = `feature-${Date.now()}`;
  const workspace = ws({
    id: `${projectId}-${branch}`,
    project_id: projectId,
    kind: "Worktree",
    path: `/mock/${branch}`,
    branch,
    base_branch: base ?? project?.default_branch ?? "main",
    init_prompt: initPrompt ?? null,
  });
  if (project) {
    project.workspaces.push(workspace);
  }
  return Promise.resolve(workspace);
}

let quickChatSeq = 0;
let quickChats: Workspace[] = [];

export function createQuickChat(initPrompt?: string): Promise<Workspace> {
  quickChatSeq += 1;
  const id = `quick-${quickChatSeq}`;
  const workspace = ws({
    id,
    project_id: "__quick__",
    kind: "QuickChat",
    path: `/mock/quick-chats/${id}`,
    init_prompt: initPrompt ?? null,
  });
  quickChats.push(workspace);
  return Promise.resolve(workspace);
}

export function updateProject(
  projectId: string,
  update: ProjectUpdate,
): Promise<ProjectView> {
  const p = projects.find((x) => x.id === projectId);
  if (!p) return Promise.reject(new Error("unknown project"));
  if (update.name) p.name = update.name;
  if (update.default_branch) p.default_branch = update.default_branch;
  if (update.prompts) p.prompts = update.prompts;
  if (update.run) p.run = update.run;
  // Nested-option semantics: omitted = unchanged, null = back to global.
  if (update.estimate_unit !== undefined) p.estimate_unit = update.estimate_unit;
  return Promise.resolve(p);
}

export function retrySetup(workspaceId: string): Promise<void> {
  // eslint-disable-next-line no-console
  console.log("retry setup", workspaceId);
  return Promise.resolve();
}

export function generateSetupScripts(
  projectId: string,
): Promise<GeneratedSetup> {
  // eslint-disable-next-line no-console
  console.log("generate setup scripts", projectId);
  // Simulate the model round-trip so the button's loading state is visible.
  return new Promise((resolve) =>
    setTimeout(
      () =>
        resolve({
          setup_script:
            "npm install\nln -sf $BL_PROJECT_ROOT/.env .env 2>/dev/null || true",
          teardown_script: null,
          notes:
            "Node project with a package-lock; .env is untracked so it is linked from the project root.",
        }),
      1500,
    ),
  );
}

export function chatArchive(workspaceId: string): Promise<ChatSnapshot> {
  // Reuse the standard mock transcript so the archive dialog renders rich.
  return mockSnapshot(workspaceId);
}

export function taskStart(taskId: string): Promise<Workspace> {
  // Link to a canned workspace and let the board react like the backend would.
  const ws = projects[0].workspaces[1];
  const active = boardCols.find((c) => c.role === "active");
  boardTasks = boardTasks.map((t) =>
    t.id === taskId
      ? { ...t, workspaceId: ws.id, columnId: active?.id ?? t.columnId }
      : t,
  );
  emitBoard();
  return Promise.resolve(ws);
}

export function taskMarkDone(taskId: string): Promise<void> {
  const done = boardCols.find((c) => c.role === "done");
  if (done)
    boardTasks = boardTasks.map((t) =>
      t.id === taskId ? { ...t, columnId: done.id } : t,
    );
  emitBoard();
  return Promise.resolve();
}

export function listProjectIssues(
  projectId: string,
): Promise<IssueSummary[]> {
  console.log("list issues", projectId);
  return new Promise((resolve) =>
    setTimeout(
      () =>
        resolve([
          { number: 61, title: "Add CSV export", body: "Requested by three customers.", url: "https://github.com/acme/repo/issues/61", author: "octocat", updatedAt: "2026-08-27T09:00:00Z", estimate: 3 },
          { number: 42, title: "Dark mode flickers on launch", body: "Steps to reproduce:\n\n- open the app at night\n- **flicker**", url: "https://github.com/acme/repo/issues/42", author: "octocat", updatedAt: "2026-08-20T12:00:00Z", estimate: null },
          { number: 57, title: "Migrate settings screen to new design system", body: null, url: "https://github.com/acme/repo/issues/57", author: "hubot", updatedAt: "2026-08-11T08:30:00Z", estimate: null },
        ]),
      600,
    ),
  );
}

export function removeWorkspace(
  workspaceId: string,
  force: boolean,
): Promise<UnlinkedTask | null> {
  // Mirror the backend's safe-delete refusal (uncommitted changes → stable
  // "uncommitted_changes:" code) so the force-delete toast flow is exercisable
  // in the browser harness: any workspace with a non-empty diff stat refuses.
  const dirty = diffStats[workspaceId]?.files ?? 0;
  if (!force && dirty > 0) {
    return Promise.reject(
      `uncommitted_changes: the worktree has modified or untracked files`,
    );
  }
  for (const p of projects) {
    p.workspaces = p.workspaces.filter((w) => w.id !== workspaceId);
  }
  quickChats = quickChats.filter((w) => w.id !== workspaceId);
  // Mirror the backend: unlink a linked board card and offer "mark done"
  // unless it already sits in the done column.
  const done = boardCols.find((c) => c.role === "done");
  const linked = boardTasks.find((t) => t.workspaceId === workspaceId);
  if (linked) {
    boardTasks = boardTasks.map((t) =>
      t.id === linked.id ? { ...t, workspaceId: null } : t,
    );
    emitBoard();
    if (linked.columnId !== done?.id)
      return Promise.resolve({ taskId: linked.id, title: linked.title });
  }
  return Promise.resolve(null);
}

export function listWorkspaces(): Promise<Workspace[]> {
  return Promise.resolve([
    ...projects.flatMap((p) => p.workspaces),
    ...quickChats,
  ]);
}

export function renameWorkspace(
  workspaceId: string,
  name: string,
): Promise<void> {
  for (const w of [...projects.flatMap((p) => p.workspaces), ...quickChats]) {
    if (w.id === workspaceId) w.name = name;
  }
  return Promise.resolve();
}

export function renameWorkspaceBranch(
  workspaceId: string,
  branch: string,
): Promise<string | null> {
  // Mirror the backend sanitizer: slug each /-segment, keep the prefix.
  const sanitized = branch
    .split("/")
    .map((seg) =>
      seg
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, "-")
        .replace(/^-+|-+$/g, ""),
    )
    .filter(Boolean)
    .join("/")
    .slice(0, 60);
  for (const w of projects.flatMap((p) => p.workspaces)) {
    if (
      w.id === workspaceId &&
      w.kind === "Worktree" &&
      !w.pr_number &&
      sanitized
    ) {
      w.branch = sanitized;
      return Promise.resolve(sanitized);
    }
  }
  return Promise.resolve(null);
}

export function clearInitPrompt(workspaceId: string): Promise<void> {
  for (const w of [...projects.flatMap((p) => p.workspaces), ...quickChats]) {
    if (w.id === workspaceId) w.init_prompt = null;
  }
  return Promise.resolve();
}

const diffStats: Record<string, DiffStat> = {
  "p1-ws1": { files: 3, insertions: 42, deletions: 7 },
  "p1-ws2": { files: 2, insertions: 21, deletions: 4 },
  "p1-ws4": { files: 1, insertions: 3, deletions: 1 },
  "p2-base": { files: 12, insertions: 120, deletions: 45 },
};

// Realistic unified diffs so the changes panel renders hunks, line numbers,
// and the inline review-comment flow in the browser harness.
const MOCK_DIFFS: Record<string, string> = {
  "src/App.tsx": `diff --git a/src/App.tsx b/src/App.tsx
--- a/src/App.tsx
+++ b/src/App.tsx
@@ -42,11 +42,17 @@ export function App() {
   const [settingsOpen, setSettingsOpen] = useState(false);

   useEffect(() => {
-    const onKey = (e: KeyboardEvent) => e.key === "k" && openPalette();
+    const onKey = (e: KeyboardEvent) => {
+      if (e.key === "Escape" && settingsOpen) {
+        setSettingsOpen(false);
+        return;
+      }
+      if (e.key === "k" && e.metaKey) openPalette();
+    };
     window.addEventListener("keydown", onKey);
     return () => window.removeEventListener("keydown", onKey);
-  }, []);
+  }, [settingsOpen]);

   return (
     <SettingsDialog open={settingsOpen} onOpenChange={setSettingsOpen} />
`,
  "src/components/Sidebar.tsx": `diff --git a/src/components/Sidebar.tsx b/src/components/Sidebar.tsx
--- a/src/components/Sidebar.tsx
+++ b/src/components/Sidebar.tsx
@@ -18,9 +18,14 @@ export function Sidebar({ sessions }: SidebarProps) {
   const grouped = groupByProject(sessions);

+  // Sessions waiting on the user sort above everything else.
+  const ordered = grouped.sort(
+    (a, b) => Number(b.needsAttention) - Number(a.needsAttention),
+  );
+
   return (
     <nav aria-label="Sessions">
-      {grouped.map((group) => (
+      {ordered.map((group) => (
         <SessionGroup key={group.id} group={group} />
       ))}
     </nav>
`,
};

export function workspaceFileDiff(
  _workspaceId: string,
  path: string,
): Promise<string> {
  return Promise.resolve(MOCK_DIFFS[path] ?? MOCK_DIFFS["src/App.tsx"]);
}

export function discardFile(): Promise<void> {
  return Promise.resolve();
}

export function workspaceFiles(): Promise<string[]> {
  return Promise.resolve(["src/App.tsx", "src/components/Sidebar.tsx"]);
}

export function readFile(): Promise<FileContent> {
  return Promise.resolve({
    path: "mock",
    content: "mock content",
    binary: false,
    truncated: false,
    size: 12,
  });
}

export function commitWorkspace(): Promise<string> {
  return Promise.resolve("abc1234");
}

export function createWorkspacePr(): Promise<PrResult> {
  return Promise.resolve({
    branch: "feature",
    base: "main",
    url: "https://github.com/test/pr/1",
  });
}

// ── Backend orchestration mocks: drive the event bus so the browser harness
//    renders git badges, changes, and the PR bar without a Rust backend. ──

// ── Chat mocks: a scripted streaming turn so the browser harness renders the
//    transcript, streaming, collapse, and config selectors without a backend. ──

const MOCK_CONFIG: ConfigOption[] = [
  {
    id: "mode",
    name: "Mode",
    description: null,
    category: "mode",
    currentValue: "build",
    choices: [
      { value: "build", name: "build", description: null, group: null },
      { value: "plan", name: "plan", description: null, group: null },
    ],
  },
  {
    id: "model",
    name: "Model",
    description: null,
    category: "model",
    currentValue: "anthropic/claude-opus-4-8",
    choices: [
      {
        value: "anthropic/claude-opus-4-8",
        name: "Anthropic/Claude Opus 4.8",
        description: null,
        group: null,
      },
      {
        value: "anthropic/claude-sonnet-5",
        name: "Anthropic/Claude Sonnet 5",
        description: null,
        group: null,
      },
      {
        value: "opencode/big-pickle",
        name: "OpenCode Zen/Big Pickle",
        description: null,
        group: null,
      },
    ],
  },
  // opencode advertises a dynamic `effort` option (category thoughtLevel) once
  // a variant-capable model is selected; the composer renders it generically.
  {
    id: "effort",
    name: "Effort",
    description: "Available effort levels for this model",
    category: "thoughtLevel",
    currentValue: "medium",
    choices: [
      { value: "low", name: "Low", description: null, group: null },
      { value: "medium", name: "Medium", description: null, group: null },
      { value: "high", name: "High", description: null, group: null },
      { value: "xhigh", name: "Xhigh", description: null, group: null },
      { value: "max", name: "Max", description: null, group: null },
    ],
  },
];

let mockSeq = 100;
const nextSeq = () => ++mockSeq;

// Setup-progress demo entry for the "provisioning" workspace (p1-ws3).
const SETUP_ENTRY: Entry = {
  type: "system",
  seq: 1,
  entryId: "sys-setup",
  kind: "info",
  text: "Setting up workspace",
  steps: [
    {
      label: "Create worktree",
      status: "completed",
      log: [],
      startedAt: Date.now() - 9000,
      endedAt: Date.now() - 8200,
    },
    {
      label: "Run setup script",
      status: "running",
      log: [
        "$ npm install",
        "added 421 packages in 6s",
        "$ ln -sf $BL_PROJECT_ROOT/.env .env",
      ],
      startedAt: Date.now() - 8200,
      endedAt: null,
    },
  ],
  createdAt: Date.now() - 9000,
};

/** The per-workspace delta sinks `chatOpen` bound (the mock's stand-in for
 *  the backend's `ChatSinks`). */
const chatSinks = new Map<string, (e: ChatEvent) => void>();

/** Push a `chat:*` delta to the open chat view for `workspaceId`, exactly as
 *  the Rust chat layer would over its channel (no sink → dropped, as there). */
export function mockChatEmit(workspaceId: string, event: ChatEvent): void {
  chatSinks.get(workspaceId)?.(event);
}

export function chatOpen(
  workspaceId: string,
  onEvent: (e: ChatEvent) => void,
): Promise<ChatSnapshot> {
  chatSinks.set(workspaceId, onEvent);
  // Seed config so the selectors render immediately.
  setTimeout(
    () =>
      mockChatEmit(workspaceId, {
        type: "config",
        workspaceId,
        options: MOCK_CONFIG,
      }),
    30,
  );
  return mockSnapshot(workspaceId);
}

/** Bench data (`?fixture=` / `?stress=`) with full blocks — what the backend
 *  holds; the snapshot ships a lightened copy unless `&full=1`, and
 *  `chatBlockDetail` serves from here. */
function benchEntries(): Promise<Entry[]> {
  if (STRESS.fixture) return fixtureEntries(STRESS.fixture);
  return Promise.resolve(
    STRESS.entries ? stressEntries(STRESS.entries, STRESS.blocks) : [],
  );
}

/** The canned transcript snapshot (shared by `chatOpen` and `chatArchive`). */
async function mockSnapshot(workspaceId: string): Promise<ChatSnapshot> {
  const provisioning = workspaceId === "p1-ws3";
  const full = await benchEntries();
  return {
    entries: provisioning
      ? [SETUP_ENTRY]
      : STRESS.full
        ? full
        : lightenEntries(full),
    hasMore: false,
    config: MOCK_CONFIG,
    commands: [
      { name: "caveman", description: "Ultra-compressed communication" },
      { name: "compress", description: "Compress memory files" },
    ],
  };
}

export async function chatBlockDetail(
  _workspaceId: string,
  entrySeq: number,
  blockId: string,
): Promise<ToolBlock> {
  const b = findBlock(await benchEntries(), entrySeq, blockId);
  if (!b) throw new Error(`no block ${blockId} in entry ${entrySeq}`);
  return b;
}

export function chatClose(workspaceId: string): Promise<void> {
  chatSinks.delete(workspaceId);
  return Promise.resolve();
}

export function chatTodos(): Promise<Todo[]> {
  return Promise.resolve([]);
}

export function chatHistory(): Promise<ChatSnapshot> {
  return Promise.resolve({
    entries: [],
    hasMore: false,
    config: [],
    commands: [],
  });
}

export function chatSend(args: {
  workspaceId: string;
  display: string;
  sent: string;
  attachments?: ChatAttachment[];
}): Promise<void> {
  const ws = args.workspaceId;
  const userSeq = nextSeq();
  const turnSeq = nextSeq();
  const now = Date.now();

  mockChatEmit(ws, {
    type: "entry",
    workspaceId: ws,
    entry: {
      type: "user",
      seq: userSeq,
      entryId: `u-${userSeq}`,
      display: args.display,
      sent: args.sent,
      attachments: args.attachments ?? [],
      model: null,
      variant: null,
      agent: null,
      origin: "user",
      createdAt: now,
    },
  });
  mockChatEmit(ws, {
    type: "entry",
    workspaceId: ws,
    entry: {
      type: "assistant",
      seq: turnSeq,
      entryId: `a-${turnSeq}`,
      status: "queued",
      origin: "user",
      blocks: [],
      summary: {
        collapsed: false,
        stepCount: 0,
        filesEdited: [],
        commandsRun: 0,
        headline: "",
      },
      usage: null,
      startedAt: now,
      endedAt: null,
    },
  });

  const block = (block: Block) =>
    mockChatEmit(ws, {
      type: "block",
      workspaceId: ws,
      entrySeq: turnSeq,
      block,
    });
  const turn = (status: ChatTurnEvent["status"], headline: string) =>
    mockChatEmit(ws, {
      type: "turn",
      workspaceId: ws,
      entrySeq: turnSeq,
      status,
      summary: {
        collapsed: true,
        stepCount: 8,
        filesEdited: ["src-tauri/src/config.rs"],
        commandsRun: 3,
        headline,
      },
      usage: null,
      endedAt: status === "completed" ? Date.now() : null,
    });
  const t = (ms: number, fn: () => void) => setTimeout(fn, ms);

  if (STRESS.entries) {
    // Bench mode: a long streamed answer at token cadence, no showcase steps.
    turn("streaming", "");
    stressStream(block, () => turn("completed", "Streamed a long answer"));
    return Promise.resolve();
  }

  // A showcase turn exercising every step kind the renderer supports:
  // streamed thought, read, search, failed command, edit+diff, fetch,
  // subagent, a (filtered) todo update, and a permission-gated command.
  t(100, () => turn("streaming", ""));
  t(150, () =>
    block({
      type: "reasoning",
      blockId: "r1",
      text: "The failure is in config parsing — the test expects a trailing…",
    }),
  );
  t(450, () =>
    block({
      type: "reasoning",
      blockId: "r1",
      text: "The failure is in config parsing — the test expects a trailing newline to be preserved.\n\nTwo options: normalize in `read_config` or fix the fixture. **Normalizing is safer** because three call sites depend on the current behavior.",
    }),
  );
  t(650, () =>
    block({
      type: "tool",
      blockId: "t-read",
      callId: "c-read",
      name: "read",
      title: "Read config.rs",
      status: "completed",
      input: { filePath: "src-tauri/src/config.rs", offset: 88, limit: 52 },
      output: null,
      diff: null,
      locations: [{ path: "src-tauri/src/config.rs", line: 88 }],
      startedAt: now + 400,
      endedAt: now + 640,
    }),
  );
  t(900, () =>
    block({
      type: "tool",
      blockId: "t-grep",
      callId: "c-grep",
      name: "grep",
      title: "Search read_config(",
      status: "completed",
      input: { pattern: "read_config\\(" },
      output:
        "src-tauri/src/commands.rs:527\nsrc-tauri/src/chat/manager.rs:214\nsrc-tauri/src/config.rs:96",
      diff: null,
    }),
  );
  t(1200, () =>
    block({
      type: "tool",
      blockId: "t-test",
      callId: "c-test",
      name: "bash",
      title: "cargo test config::",
      status: "failed",
      input: { command: "cargo test config::" },
      output:
        'running 3 tests\ntest config::parses_defaults ... ok\ntest config::merges_project ... ok\ntest config::preserves_trailing_newline ... FAILED\n\nassertion `left == right` failed\n  left:  "model = \\"x\\""\n  right: "model = \\"x\\"\\n"',
      diff: null,
      rawOutput: { exitCode: 101 },
      startedAt: now + 900,
      endedAt: now + 5100,
    }),
  );
  t(1550, () =>
    block({
      type: "tool",
      blockId: "t-edit",
      callId: "c-edit",
      name: "edit",
      title: "Edit config.rs",
      status: "completed",
      input: { filePath: "src-tauri/src/config.rs" },
      output: null,
      diff: {
        path: "src-tauri/src/config.rs",
        oldText:
          "pub fn read(dir: &Path) -> ConfigFile {\n    let content = fs::read_to_string(&path).unwrap_or_default();\n    ConfigFile { path, content }\n}\n",
        newText:
          "pub fn read(dir: &Path) -> ConfigFile {\n    let mut content = fs::read_to_string(&path).unwrap_or_default();\n    if !content.is_empty() && !content.ends_with('\\n') {\n        content.push('\\n');\n    }\n    ConfigFile { path, content }\n}\n",
      },
    }),
  );
  // A mid-turn message: the work section closes here and later steps open a
  // new one below it (transcript order — see lib/turnSegments).
  t(1700, () =>
    block({
      type: "text",
      blockId: "m0",
      text: "The fix is in. Before pushing, I'll double-check the TOML crate's newline handling so the normalization matches upstream.",
    }),
  );
  t(1850, () =>
    block({
      type: "tool",
      blockId: "t-fetch",
      callId: "c-fetch",
      name: "fetch",
      title: "docs.rs",
      status: "completed",
      input: { url: "https://docs.rs/toml/latest/toml/" },
      output: "toml — A serde-compatible TOML decoder and encoder for Rust…",
      diff: null,
    }),
  );
  // Subagent: the child transcript streams inside the parent tool block, which
  // is re-sent whole each time (the real backend does the same). Kept as
  // module state so steer/stop can keep appending to it.
  const subBlocks: Block[] = [];
  const task = (status: SubagentView["status"], output: string | null) =>
    block({
      type: "tool",
      blockId: "t-task",
      callId: "c-task",
      name: "task",
      title: "Verify call sites",
      status: status === "running" ? "running" : "completed",
      input: {
        description: "Verify the fix doesn't break other config call sites",
      },
      output,
      diff: null,
      subagent: { sessionId: "sub-1", status, blocks: [...subBlocks] },
    });
  // Stop clears these timers, so no per-step "cancelled?" guard is needed.
  const subStep = (ms: number, b: Block) =>
    t(ms, () => {
      subBlocks.push(b);
      task("running", null);
    });
  const timers: ReturnType<typeof setTimeout>[] = [];
  subagent = { subBlocks, task, timers };
  timers.push(
    subStep(2150, {
      type: "user",
      blockId: "s-u0",
      text: "Verify the fix doesn't break other config call sites: check every caller of `read_config` and report whether any depends on a missing trailing newline.",
    }),
    subStep(2500, {
      type: "reasoning",
      blockId: "s-r1",
      text: "Three call sites from the grep. I'll read each and check how `content` is consumed.",
    }),
    subStep(2850, {
      type: "tool",
      blockId: "s-t-read",
      callId: "s-c-read",
      name: "read",
      title: "Read commands.rs",
      status: "completed",
      input: { filePath: "src-tauri/src/commands.rs", offset: 520, limit: 20 },
      output: null,
      diff: null,
      locations: [{ path: "src-tauri/src/commands.rs", line: 527 }],
    }),
    subStep(3250, {
      type: "tool",
      blockId: "s-t-grep",
      callId: "s-c-grep",
      name: "grep",
      title: "Search trim_end",
      status: "completed",
      input: { pattern: "content\\.(trim_end|ends_with)" },
      output: "src-tauri/src/chat/manager.rs:219",
      diff: null,
    }),
    subStep(3650, {
      type: "text",
      blockId: "s-m1",
      text: "Checked all three call sites of `read_config`. The normalization is **additive** — no caller depends on a missing trailing newline. Safe.",
    }),
    t(4600, () => {
      subagent = null;
      task(
        "completed",
        "Checked all three call sites of `read_config`. The normalization is **additive** — no caller depends on a missing trailing newline. Safe.",
      );
    }),
  );
  // Todo update — must NOT appear in the transcript (rendered by the strip).
  t(4700, () =>
    block({
      type: "tool",
      blockId: "t-todo",
      callId: "c-todo",
      name: "todowrite",
      title: "Update todos",
      status: "completed",
      input: {
        todos: [
          { content: "Reproduce the failing test", status: "completed" },
          { content: "Fix newline normalization", status: "completed" },
          { content: "Push and confirm CI", status: "in_progress" },
        ],
      },
      output: null,
      diff: null,
    }),
  );
  // Permission-gated push: block stays running until answered.
  t(4900, () => {
    block({
      type: "tool",
      blockId: "t-push",
      callId: "c-push",
      name: "bash",
      title: "git push",
      status: "running",
      input: { command: "git push origin feature/fix-config-parser" },
      output: null,
      diff: null,
    });
    turn("awaitingPermission", "");
    mockChatEmit(ws, {
      type: "permission",
      workspaceId: ws,
      entrySeq: turnSeq,
      requestId: `perm-${turnSeq}`,
      toolCallId: "c-push",
      title: "Allow git push to origin?",
      options: [
        { optionId: "allow", name: "Allow once", kind: "allowOnce" },
        { optionId: "always", name: "Always allow", kind: "allowAlways" },
        { optionId: "reject", name: "Reject", kind: "rejectOnce" },
      ],
    });
    pendingPermission = {
      finish(allowed: boolean) {
        block({
          type: "tool",
          blockId: "t-push",
          callId: "c-push",
          name: "bash",
          title: "git push",
          status: allowed ? "completed" : "failed",
          input: { command: "git push origin feature/fix-config-parser" },
          output: allowed
            ? "To github.com:mark/branchlab.git\n   ee67431..584e8fd  feature/fix-config-parser -> feature/fix-config-parser"
            : "permission denied by user",
          diff: null,
        });
        block({
          type: "text",
          blockId: "m1",
          text: allowed
            ? "Fixed. The config parser was dropping the trailing newline that `preserves_trailing_newline` expects — `read()` now normalizes it, and all three call sites are unaffected. Pushed; CI is re-running."
            : "Fixed locally, but the push was rejected — the branch is ready whenever you want to push it yourself.",
        });
        mockChatEmit(ws, {
          type: "context",
          workspaceId: ws,
          used: 12400,
          max: 200000,
        });
        turn("completed", "Fixed the failing config test");
      },
    };
  });
  return Promise.resolve();
}

/** Continuation for the showcase turn's permission gate. */
let pendingPermission: { finish: (allowed: boolean) => void } | null = null;

/** The showcase turn's running subagent; null once it finishes or is stopped.
 *  Stop clears `timers` so the scripted steps never land. */
let subagent: {
  subBlocks: Block[];
  task: (status: SubagentView["status"], output: string | null) => void;
  timers: ReturnType<typeof setTimeout>[];
} | null = null;

export function chatSubagentSend(
  _workspaceId: string,
  _sessionId: string,
  text: string,
): Promise<void> {
  const s = subagent;
  if (!s) return Promise.resolve();
  const n = s.subBlocks.length;
  s.subBlocks.push({ type: "user", blockId: `s-steer-${n}`, text });
  s.task("running", null);
  setTimeout(() => {
    if (subagent !== s) return;
    s.subBlocks.push({
      type: "text",
      blockId: `s-reply-${n}`,
      text: `Noted — ${text.trim().replace(/\.$/, "")}. Adjusting the check.`,
    });
    s.task("running", null);
  }, 500);
  return Promise.resolve();
}

export function chatSubagentCancel(): Promise<void> {
  const s = subagent;
  if (!s) return Promise.resolve();
  s.timers.forEach(clearTimeout);
  subagent = null;
  s.task("cancelled", null);
  return Promise.resolve();
}

export function chatGenerateTitle(
  _workspaceId: string,
  text: string,
): Promise<GeneratedTitle | null> {
  const title = text.split(/\s+/).slice(0, 5).join(" ");
  if (!title) return Promise.resolve(null);
  const slug = title
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 32);
  return Promise.resolve({
    title,
    branch: slug ? `feature/${slug}` : null,
  });
}
export function chatAbort(): Promise<void> {
  return Promise.resolve();
}
export function chatSetConfig(): Promise<void> {
  return Promise.resolve();
}
export function chatAnswerPermission(
  _workspaceId: string,
  _requestId: string,
  optionId: string | null,
): Promise<void> {
  // Resolve the showcase turn's permission gate.
  const pending = pendingPermission;
  pendingPermission = null;
  pending?.finish(optionId !== null && optionId !== "reject");
  return Promise.resolve();
}

export function chatNewSession(): Promise<void> {
  return Promise.resolve();
}

export function workspaceTools(): Promise<{
  mcp: { name: string; status: string; error?: string }[];
  lsp: { id: string; status?: string }[];
}> {
  return Promise.resolve({
    mcp: [
      { name: "playwright", status: "connected" },
      { name: "figma", status: "failed", error: "auth required" },
    ],
    lsp: [{ id: "typescript", status: "running" }],
  });
}
export function mcpConnect(): Promise<void> {
  return Promise.resolve();
}
export function mcpDisconnect(): Promise<void> {
  return Promise.resolve();
}

export function setAutofixMode(): Promise<void> {
  return Promise.resolve();
}

export function requestGitRefresh(): Promise<void> {
  return Promise.resolve();
}

export function setActiveWorkspace(workspaceId: string | null): Promise<void> {
  if (!workspaceId) return Promise.resolve();
  // Quick chats have no git state — the real watcher never emits for them.
  if (quickChats.some((w) => w.id === workspaceId)) return Promise.resolve();
  // The active workspace also gets the full changes list…
  mockEmit("workspace:git", {
    workspaceId,
    diffStat: diffStats[workspaceId] ?? {
      files: 2,
      insertions: 30,
      deletions: 7,
    },
    changes: [
      { path: "src/App.tsx", status: "modified", insertions: 10, deletions: 2 },
      {
        path: "src/components/Sidebar.tsx",
        status: "modified",
        insertions: 20,
        deletions: 5,
      },
    ],
  });
  // …and, for a worktree, its PR pipeline (so the bar renders on open).
  const active = projects
    .flatMap((p) => p.workspaces)
    .find((w) => w.id === workspaceId);
  if (active?.kind === "Worktree") {
    mockEmit("workspace:pr", {
      workspaceId,
      status: mockFailingPr(),
      phase: "failing",
      attempts: 0,
      mode: active.autofix_mode,
      error: null,
    });
  }
  return Promise.resolve();
}

export function getSidebarSnapshot(): Promise<SidebarWorkspace[]> {
  // One of each sidebar state, so the two-row list can be reviewed in the
  // browser harness: working+PR-pending, awaiting-input+failing PR,
  // merged PR (idle), closed PR + failed turn, finished-unseen (base).
  const session: Record<string, Partial<SessionPayload>> = {
    "p1-ws1": { activity: "working" },
    "p1-ws2": { awaitingInput: true, needsAttention: true },
    "p1-ws4": { error: "engine closed" },
    "p2-base": { needsAttention: true },
  };
  const pr: Record<string, { status: PrStatus; phase: PipelinePhase }> = {
    "p1-ws1": { status: mockPr(712, "OPEN", "pending"), phase: "running" },
    "p1-ws2": { status: mockFailingPr(), phase: "failing" },
    "p1-ws3": { status: mockPr(666, "MERGED", "none"), phase: "idle" },
    "p1-ws4": { status: mockPr(91, "CLOSED", "none"), phase: "idle" },
  };
  const out: SidebarWorkspace[] = [];
  for (const p of projects) {
    for (const w of p.workspaces) {
      const st = session[w.id] ?? {};
      out.push({
        workspaceId: w.id,
        diffStat: diffStats[w.id] ?? { files: 0, insertions: 0, deletions: 0 },
        session: {
          workspaceId: w.id,
          activity: st.activity ?? "idle",
          awaitingInput: st.awaitingInput ?? false,
          needsAttention: st.needsAttention ?? false,
          error: st.error ?? null,
        },
        pr: {
          workspaceId: w.id,
          status: pr[w.id]?.status ?? null,
          phase: pr[w.id]?.phase ?? "idle",
          attempts: 0,
          mode: "off",
          error: null,
        },
      });
    }
  }
  return Promise.resolve(out);
}

export function refreshPrStatus(): Promise<void> {
  return Promise.resolve();
}

/** The failing PR (with checks) used by the pipeline bar demo. */
function mockFailingPr(): PrStatus {
  return {
    number: 42,
    url: "https://github.com/test/repo/pull/42",
    state: "OPEN",
    head_branch: "feature",
    head_sha: "abc1234",
    rollup: "failure",
    checks: [
      {
        name: "lint",
        bucket: "success",
        state: "SUCCESS",
        url: null,
        workflow: "CI",
      },
      {
        name: "test",
        bucket: "failure",
        state: "FAILURE",
        url: null,
        workflow: "CI",
      },
      {
        name: "build",
        bucket: "pending",
        state: "IN_PROGRESS",
        url: null,
        workflow: "CI",
      },
    ],
  };
}

/** A minimal PrStatus for the sidebar mock states. */
function mockPr(
  number: number,
  state: string,
  rollup: PrStatus["rollup"],
): PrStatus {
  return {
    number,
    url: `https://github.com/test/repo/pull/${number}`,
    state,
    head_branch: "feature",
    head_sha: `sha-${number}`,
    rollup,
    checks:
      rollup === "pending"
        ? [
            {
              name: "build",
              bucket: "pending",
              state: "IN_PROGRESS",
              url: null,
              workflow: "CI",
            },
          ]
        : [],
  };
}

export function readConfig(): Promise<ConfigFile> {
  return Promise.resolve({
    path: "/mock/opencode.json",
    content: "{}",
    exists: true,
  });
}

export function writeConfig(): Promise<string> {
  return Promise.resolve("/mock/opencode.json");
}

let mockDefaultModel: string | null = "anthropic/claude-sonnet-4";

export function getDefaultModel(): Promise<string | null> {
  return Promise.resolve(mockDefaultModel);
}

export function setDefaultModel(model: string): Promise<void> {
  mockDefaultModel = model || null;
  return Promise.resolve();
}

export function restartServer(workspaceId: string): Promise<ServerInfo> {
  return Promise.resolve({
    workspace_id: workspaceId,
    base_url: "http://127.0.0.1:9999",
    port: 9999,
  });
}

export function openDevtools(): Promise<void> {
  // eslint-disable-next-line no-console
  console.log("open devtools");
  return Promise.resolve();
}

export function logPath(): Promise<string | null> {
  return Promise.resolve("/tmp/branchlab.log");
}

export function perfMark(name: string): Promise<void> {
  console.log("perf mark", name);
  return Promise.resolve();
}

// ── Telemetry mocks: never send anything from the browser harness ──

export function telemetryPageview(url: string): Promise<void> {
  // eslint-disable-next-line no-console
  console.log("telemetry pageview", url);
  return Promise.resolve();
}

let mockTelemetryEnabled = true;

export function telemetryGetEnabled(): Promise<boolean> {
  return Promise.resolve(mockTelemetryEnabled);
}

export function telemetrySetEnabled(enabled: boolean): Promise<void> {
  mockTelemetryEnabled = enabled;
  return Promise.resolve();
}

// ── "My work" task board mock: a fully interactive in-memory board ──

let boardCols: BoardColumn[] = [
  { id: "c1", name: "Todo", role: "none", position: 1024, updatedAt: 0, deletedAt: null },
  { id: "c2", name: "In progress", role: "active", position: 2048, updatedAt: 0, deletedAt: null },
  { id: "cr", name: "Needs review", role: "review", position: 3000, updatedAt: 0, deletedAt: null },
  { id: "c3", name: "Done", role: "done", position: 3072, updatedAt: 0, deletedAt: null },
];
let mockTaskNumber = 9;
let boardTasks: Task[] = [
  { id: "t1", number: 1, title: "Add dark-mode toggle to settings", description: null, projectId: "p1", columnId: "c1", position: 1024, workspaceId: null, parentId: null, dependsOn: [], estimate: null, attachments: [], createdAt: 0, updatedAt: 0, deletedAt: null },
  // Demo attachment: exercises the edit dialog's chip list in the harness.
  { id: "t2", number: 2, title: "Investigate flaky CI on main", description: "Started after the runner image bump.", projectId: "p1", columnId: "c1", position: 2048, workspaceId: null, parentId: null, dependsOn: [], estimate: null, attachments: [{ id: "att-seed", name: "ci-failure-log.txt", size: 48_213, createdAt: 0 }], createdAt: 0, updatedAt: 0, deletedAt: null },
  { id: "t3", number: 3, title: "Write onboarding docs", description: null, projectId: null, columnId: "c1", position: 3072, workspaceId: null, parentId: null, dependsOn: [], estimate: null, attachments: [], createdAt: 0, updatedAt: 0, deletedAt: null },
  { id: "t4", number: 4, title: "Refactor the review inbox polling", description: null, projectId: "p2", columnId: "c2", position: 1024, workspaceId: "p1-ws1", parentId: null, dependsOn: [], estimate: null, attachments: [], createdAt: 0, updatedAt: 0, deletedAt: null },
  // workspaceId points at a cleaned-up workspace → the archived "history" state.
  { id: "t5", number: 5, title: "Ship v0.3.0", description: null, projectId: "p1", columnId: "c3", position: 1024, workspaceId: "ws-archived", parentId: null, dependsOn: [], estimate: null, attachments: [], createdAt: 0, updatedAt: 0, deletedAt: null },
  // Subtasks demo: one parent with a done, a working (linked), and a blocked child.
  { id: "t6", number: 6, title: "Client feedback batch", description: "Round 2 of the pilot feedback.", projectId: "p1", columnId: "c2", position: 2048, workspaceId: null, parentId: null, dependsOn: [], estimate: null, attachments: [], createdAt: 0, updatedAt: 0, deletedAt: null },
  { id: "t7", number: 7, title: "Fix header contrast on dark mode", description: null, projectId: "p1", columnId: "c3", position: 2048, workspaceId: null, parentId: "t6", dependsOn: [], estimate: null, attachments: [], createdAt: 0, updatedAt: 0, deletedAt: null },
  { id: "t8", number: 8, title: "Update the empty states", description: null, projectId: "p1", columnId: "c2", position: 3072, workspaceId: "p1-ws2", parentId: "t6", dependsOn: [], estimate: 2, attachments: [], createdAt: 0, updatedAt: 0, deletedAt: null },
  { id: "t9", number: 9, title: "Polish the onboarding copy", description: null, projectId: "p1", columnId: "c1", position: 4096, workspaceId: null, parentId: "t6", dependsOn: ["t8"], estimate: null, attachments: [], createdAt: 0, updatedAt: 0, deletedAt: null },
];

let boardEstimateUnit: EstimateUnit = "points";

function boardSnap(): BoardSnapshot {
  return {
    columns: [...boardCols].sort((a, b) => a.position - b.position),
    tasks: [...boardTasks].sort((a, b) => a.position - b.position),
    estimateUnit: boardEstimateUnit,
  };
}

function emitBoard(): void {
  mockEmit("tasks:changed", boardSnap());
}

export function boardSnapshot(): Promise<BoardSnapshot> {
  return Promise.resolve(boardSnap());
}

export function boardSetEstimateUnit(unit: EstimateUnit): Promise<void> {
  boardEstimateUnit = unit;
  emitBoard();
  return Promise.resolve();
}

export function taskCreate(
  title: string,
  opts?: {
    description?: string;
    projectId?: string;
    columnId?: string;
    parentId?: string;
  },
): Promise<Task> {
  // Mirror the backend: subtasks inherit the parent's project; nesting refused.
  const parent = opts?.parentId
    ? boardTasks.find((t) => t.id === opts.parentId)
    : undefined;
  if (opts?.parentId && !parent)
    return Promise.reject(new Error("unknown parent task"));
  if (parent?.parentId)
    return Promise.reject(new Error("subtasks cannot be nested"));
  const columnId = opts?.columnId ?? boardSnap().columns[0].id;
  const max = Math.max(
    0,
    ...boardTasks.filter((t) => t.columnId === columnId).map((t) => t.position),
  );
  const task: Task = {
    id: `t${Date.now()}-${mockTaskNumber + 1}`,
    number: ++mockTaskNumber,
    title,
    description: opts?.description ?? null,
    projectId: parent ? parent.projectId : (opts?.projectId ?? null),
    columnId,
    position: max + 1024,
    workspaceId: null,
    parentId: parent?.id ?? null,
    dependsOn: [],
    estimate: null,
    attachments: [],
    createdAt: Date.now(),
    updatedAt: Date.now(),
    deletedAt: null,
  };
  boardTasks = [...boardTasks, task];
  emitBoard();
  return Promise.resolve(task);
}

/** Mirror the backend "AI" plan: chain the parent's children sequentially in
 *  creation (number) order and set escalating hour estimates, after a short
 *  delay so the button's loading state is visible. */
export function taskSuggestPlan(parentId: string): Promise<SuggestedPlan> {
  const kids = boardTasks
    .filter((t) => t.parentId === parentId)
    .sort((a, b) => a.number - b.number);
  return new Promise((resolve) =>
    setTimeout(() => {
      boardTasks = boardTasks.map((t) => {
        const i = kids.findIndex((k) => k.id === t.id);
        if (i < 0) return t;
        return {
          ...t,
          dependsOn: i > 0 ? [kids[i - 1].id] : [],
          estimate: i + 1,
        };
      });
      emitBoard();
      resolve({ updated: kids.length, notes: "Chained by number (mock)" });
    }, 600),
  );
}

export function taskUpdate(
  taskId: string,
  patch: {
    title?: string;
    description?: string;
    projectId?: string;
    estimate?: number;
    dependsOn?: string[];
  },
): Promise<void> {
  boardTasks = boardTasks.map((t) =>
    t.id === taskId
      ? {
          ...t,
          title: patch.title?.trim() || t.title,
          description:
            patch.description !== undefined
              ? patch.description.trim() || null
              : t.description,
          projectId:
            patch.projectId !== undefined
              ? patch.projectId || null
              : t.projectId,
          // Negative = the unset sentinel (JSON has no "clear this field").
          estimate:
            patch.estimate !== undefined
              ? patch.estimate >= 0
                ? patch.estimate
                : null
              : t.estimate,
          // Whole-list replace; drop self/unknown ids like the backend.
          dependsOn:
            patch.dependsOn !== undefined
              ? patch.dependsOn.filter(
                  (id) => id !== taskId && boardTasks.some((o) => o.id === id),
                )
              : t.dependsOn,
        }
      : t,
  );
  emitBoard();
  return Promise.resolve();
}

export function taskIntake(
  parentId: string,
  content: string,
): Promise<SuggestedPlan> {
  const parent = boardTasks.find((t) => t.id === parentId);
  if (!parent) return Promise.reject("unknown task");
  const lines = content
    .split("\n")
    .map((l) => l.replace(/^\s*(?:[-*]|\d+[.)])\s+/, "").trim())
    .filter(Boolean);
  if (!lines.length)
    return Promise.reject("nothing to split — paste some content first");
  return new Promise((resolve) =>
    setTimeout(() => {
      const columnId = boardSnap().columns[0].id;
      let pos = Math.max(
        0,
        ...boardTasks
          .filter((t) => t.columnId === columnId)
          .map((t) => t.position),
      );
      for (const title of lines) {
        pos += 1024;
        boardTasks = [
          ...boardTasks,
          {
            id: `t${Date.now()}-${mockTaskNumber + 1}`,
            number: ++mockTaskNumber,
            title,
            description: null,
            projectId: parent.projectId,
            columnId,
            position: pos,
            workspaceId: null,
            parentId,
            dependsOn: [],
            estimate: 1,
            attachments: [],
            createdAt: Date.now(),
            updatedAt: Date.now(),
            deletedAt: null,
          },
        ];
      }
      emitBoard();
      resolve({ updated: lines.length, notes: "Split by line (mock)" });
    }, 700),
  );
}

export function taskDelete(taskId: string): Promise<void> {
  boardTasks = boardTasks.filter((t) => t.id !== taskId);
  emitBoard();
  return Promise.resolve();
}

export function taskMove(
  taskId: string,
  columnId: string,
  position: number,
): Promise<void> {
  boardTasks = boardTasks.map((t) =>
    t.id === taskId ? { ...t, columnId, position } : t,
  );
  emitBoard();
  return Promise.resolve();
}

// ── Task activity feed mock: seeded per demo task, appended by taskComment ──

let mockActivitySeq = 0;
const activityId = () => `act-${++mockActivitySeq}`;
const HOUR = 3_600_000;
const activityNow = Date.now();

/** Seed feeds: t6 shows the full lifecycle, t4 a fresh session. */
let mockActivity: ActivityEntry[] = [
  { id: activityId(), taskId: "t6", kind: "created", body: "", actor: "user", createdAt: activityNow - 6 * 24 * HOUR },
  { id: activityId(), taskId: "t6", kind: "plan", body: "planned 3 subtasks", actor: "ai", createdAt: activityNow - 6 * 24 * HOUR + 60_000 },
  { id: activityId(), taskId: "t6", kind: "session", body: "", actor: "agent", createdAt: activityNow - 2 * HOUR },
  { id: activityId(), taskId: "t6", kind: "review", body: "", actor: "agent", createdAt: activityNow - 1 * HOUR },
  { id: activityId(), taskId: "t6", kind: "comment", body: "Rounding fix looks right — also check the leave-request edge case before we open the PR.", actor: "user", createdAt: activityNow - 30 * 60_000 },
  { id: activityId(), taskId: "t4", kind: "created", body: "", actor: "user", createdAt: activityNow - 3 * 24 * HOUR },
  { id: activityId(), taskId: "t4", kind: "session", body: "", actor: "agent", createdAt: activityNow - 5 * HOUR },
  {
    id: activityId(),
    taskId: "t8",
    kind: "turn",
    body: "Reworked the empty states across the four board screens",
    actor: "agent",
    createdAt: activityNow - 3600_000,
  },
  {
    id: activityId(),
    taskId: "t9",
    kind: "comment",
    body: "Research from #8: the empty-state copy lives in src/i18n/en.json under boards.*",
    actor: "agent",
    createdAt: activityNow - 3500_000,
  },
];

export function taskActivity(taskId: string): Promise<ActivityEntry[]> {
  return Promise.resolve(
    mockActivity
      .filter((a) => a.taskId === taskId)
      .sort((a, b) => a.createdAt - b.createdAt),
  );
}

export function taskComment(
  taskId: string,
  body: string,
): Promise<ActivityEntry> {
  const trimmed = body.trim();
  const push = (
    kind: string,
    text: string,
    actor: ActivityEntry["actor"],
  ): ActivityEntry => {
    const entry: ActivityEntry = {
      id: activityId(),
      taskId,
      kind,
      body: text,
      actor,
      createdAt: Date.now(),
    };
    mockActivity = [...mockActivity, entry];
    return entry;
  };
  let entry: ActivityEntry;
  if (trimmed.startsWith("/")) {
    const cmd = trimmed.slice(1).split(/\s+/, 1)[0];
    switch (cmd) {
      case "done": {
        const done = boardCols.find((c) => c.role === "done");
        if (done)
          boardTasks = boardTasks.map((t) =>
            t.id === taskId ? { ...t, columnId: done.id } : t,
          );
        entry = push("command", trimmed, "user");
        break;
      }
      case "start":
        // No real session in the harness: record the command + a fake event.
        entry = push("command", trimmed, "user");
        push("session", "", "agent");
        break;
      case "send":
      case "stop":
        entry = push("command", trimmed, "user");
        break;
      default:
        // Reject like the backend: a plain user-facing string.
        return Promise.reject(
          `unknown command /${cmd} — try /start, /send, /stop or /done`,
        );
    }
  } else {
    entry = push("comment", trimmed, "user");
  }
  emitBoard();
  return Promise.resolve(entry);
}

// ── Task attachment mocks: in-memory metadata, no bytes stored ──

let mockAttachmentSeq = 0;

/** Push the attachment + the "attached" feed event the backend records. */
function mockAttach(taskId: string, att: TaskAttachment): Promise<TaskAttachment> {
  if (!boardTasks.some((t) => t.id === taskId))
    return Promise.reject("unknown task");
  boardTasks = boardTasks.map((t) =>
    t.id === taskId ? { ...t, attachments: [...t.attachments, att] } : t,
  );
  mockActivity = [
    ...mockActivity,
    { id: activityId(), taskId, kind: "attached", body: att.name, actor: "user", createdAt: Date.now() },
  ];
  emitBoard();
  return Promise.resolve(att);
}

export function taskAttachData(
  taskId: string,
  name: string,
  data: string,
): Promise<TaskAttachment> {
  // Mirror the backend cap (base64 is ~4/3 of the byte size).
  const size = Math.floor((data.length * 3) / 4);
  if (size > 25_000_000)
    return Promise.reject("attachments are capped at 25MB");
  return mockAttach(taskId, {
    id: `att-${++mockAttachmentSeq}`,
    name,
    size,
    createdAt: Date.now(),
  });
}

export function taskAttachPath(
  taskId: string,
  path: string,
): Promise<TaskAttachment> {
  return mockAttach(taskId, {
    id: `att-${++mockAttachmentSeq}`,
    name: path.split("/").pop() || "file",
    size: 12_345,
    createdAt: Date.now(),
  });
}

export function taskAttachmentRemove(
  taskId: string,
  attachmentId: string,
): Promise<void> {
  const att = boardTasks
    .find((t) => t.id === taskId)
    ?.attachments.find((a) => a.id === attachmentId);
  if (!att) return Promise.reject("unknown attachment");
  boardTasks = boardTasks.map((t) =>
    t.id === taskId
      ? { ...t, attachments: t.attachments.filter((a) => a.id !== attachmentId) }
      : t,
  );
  mockActivity = [
    ...mockActivity,
    { id: activityId(), taskId, kind: "detached", body: att.name, actor: "user", createdAt: Date.now() },
  ];
  emitBoard();
  return Promise.resolve();
}

export function taskAttachmentPath(): Promise<string> {
  return Promise.resolve("/mock/path");
}


// ── Provider usage limits ──
// `?usage=none` on the harness URL → no attached providers (hides both the
// Settings tab and the composer pill).

const MIN = 60_000;
let mockUsage: UsageProvider[] = new URLSearchParams(location.search).get("usage") === "none"
  ? []
  : [
      {
        id: "anthropic",
        name: "Claude",
        plan: "Max 5x",
        fetchedAt: Date.now() - 3 * MIN,
        error: null,
        windows: [
          { id: "five_hour", label: "5-hour", usedPct: 43, resetsAt: Date.now() + 134 * MIN, detail: null },
          { id: "seven_day", label: "Weekly", usedPct: 12, resetsAt: Date.now() + 4 * 24 * 60 * MIN, detail: null },
          { id: "extra", label: "Extra usage", usedPct: 16, resetsAt: null, detail: "€3.20 of €20.00" },
        ],
      },
      {
        id: "kimi-for-coding",
        name: "Kimi",
        plan: "Moderato",
        fetchedAt: Date.now() - 47 * MIN,
        // Stale snapshot: the card must show the error AND the last numbers.
        error: "HTTP 429 from usage endpoint",
        windows: [
          { id: "quota", label: "Quota", usedPct: 61, resetsAt: Date.now() + 9 * 60 * MIN, detail: null },
          { id: "five_min", label: "5-minute", usedPct: 8, resetsAt: Date.now() + 3 * MIN, detail: null },
        ],
      },
    ];

export function usageSnapshot(): Promise<UsagePayload> {
  return Promise.resolve({ providers: mockUsage });
}

export function usageRefresh(): Promise<UsagePayload> {
  return new Promise((resolve) =>
    setTimeout(() => {
      mockUsage = mockUsage.map((p) => ({
        ...p,
        fetchedAt: Date.now(),
        error: null,
        windows: p.windows.map((w) => ({
          ...w,
          usedPct: Math.min(100, w.usedPct + 1 + Math.floor(Math.random() * 3)),
        })),
      }));
      mockEmit("usage:limits", { providers: mockUsage });
      resolve({ providers: mockUsage });
    }, 800),
  );
}

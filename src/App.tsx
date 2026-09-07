import { cn } from "@/lib/utils";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";
import { Loader2, PanelLeft, Search } from "lucide-react";
import {
  Activity,
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useEffectEvent,
  useMemo,
  useState,
} from "react";
import { toast } from "sonner";
import { HomeScreen } from "./components/home/HomeScreen";
import { SessionView } from "./components/session/SessionView";
import { SessionsSidebar } from "./components/shell/SessionsSidebar";
import { useAppRouter } from "./hooks/useAppRouter";
import { Button } from "./components/ui/button";
import { EmptyState } from "./components/ui/empty-state";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { deleteWorkspaceWithConfirm } from "./lib/deleteWorkspace";
import { onWorkspaceNotify } from "./lib/events";
import { offerMarkTaskDone } from "./lib/taskDone";
import { useDesktopBehaviors } from "./hooks/useDesktopBehaviors";
import { GitHubProvider } from "./hooks/useGitHub";
import { UsageProvider } from "./hooks/useUsage";
import { useProjects } from "./hooks/useProjects";
import { useShortcuts } from "./hooks/useShortcuts";
import { WorkspaceDataProvider } from "./hooks/useWorkspaceData";
import {
  addProject,
  createQuickChat,
  createWorkspace,
  createWorkspaceFromPr,
  openDevtools,
  perfMark,
  probeEnvironment,
  removeWorkspace,
  renameWorkspace,
  taskStart,
} from "./lib/api";
import { promptOpencodeUpdate } from "./lib/opencodeUpdate";
import {
  type EnvReport,
  type NotifyPayload,
  type ProjectView,
  type Task,
  type Workspace,
} from "./lib/types";

/** Session trees kept mounted (hidden via `<Activity>`) after navigating
 *  away, so switching back restores scroll, expanded steps and loaded diffs
 *  instantly. Capped: hidden trees still process their state updates (at low
 *  priority) and hold their DOM, so every extra one is idle CPU + memory. */
const MAX_MOUNTED_SESSIONS = 3;

// Screens and dialogs that sit behind a click load on demand so the startup
// chunk carries only the shell and the chat hot path. Named exports need the
// `{ default }` shim; type-only imports of these modules elsewhere are erased
// and don't pull them back into the main chunk.
const CreateFromPrModal = lazy(() =>
  import("./components/CreateFromPrModal").then((m) => ({
    default: m.CreateFromPrModal,
  })),
);
const NewWorkspaceModal = lazy(() =>
  import("./components/NewWorkspaceModal").then((m) => ({
    default: m.NewWorkspaceModal,
  })),
);
const Onboarding = lazy(() =>
  import("./components/Onboarding").then((m) => ({ default: m.Onboarding })),
);
const ProjectSettingsDialog = lazy(() =>
  import("./components/ProjectSettingsDialog").then((m) => ({
    default: m.ProjectSettingsDialog,
  })),
);
const SettingsScreen = lazy(() =>
  import("./components/settings/SettingsScreen").then((m) => ({
    default: m.SettingsScreen,
  })),
);
const MyWorkScreen = lazy(() =>
  import("./components/mywork/MyWorkScreen").then((m) => ({
    default: m.MyWorkScreen,
  })),
);

type Phase =
  | { kind: "loading" }
  | { kind: "ready"; env: EnvReport }
  | { kind: "blocked"; env: EnvReport };

const phaseOf = (env: EnvReport): Phase => ({
  kind: env.opencode.found ? "ready" : "blocked",
  env,
});

/** Full-screen fallback for a crashed main view. The first "Reload" resets
 *  the boundary in place; if the screen crashes again, the state itself is
 *  poisoned, so the next click reloads the whole app. */
let screenErrorRetried = false;
function ScreenErrorFallback({ reset }: { reset: () => void }) {
  return (
    <EmptyState className="h-full">
      <p>Something went wrong rendering this screen.</p>
      <Button
        variant="outline"
        size="sm"
        className="mt-3"
        onClick={() => {
          if (screenErrorRetried) window.location.reload();
          screenErrorRetried = true;
          reset();
        }}
      >
        Reload
      </Button>
    </EmptyState>
  );
}

function App() {
  const [phase, setPhase] = useState<Phase>({ kind: "loading" });
  const [rechecking, setRechecking] = useState(false);
  const {
    workspaceById,
    projectById,
    refresh: refreshProjects,
    addWorkspace,
    applyProject,
  } = useProjects();
  // All screen changes flow through the router (also feeds telemetry).
  const router = useAppRouter();
  const { view, selectedId, settingsTab } = router;
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);

  const [branchModalProject, setBranchModalProject] =
    useState<ProjectView | null>(null);
  const [prModalProject, setPrModalProject] = useState<ProjectView | null>(
    null,
  );
  const [settingsProject, setSettingsProject] = useState<ProjectView | null>(
    null,
  );
  // Tab the settings dialog opens on ("scripts" right after adding a project).
  const [settingsInitialTab, setSettingsInitialTab] = useState<
    "general" | "scripts"
  >("general");
  // Card to focus when My work opens via a session's task chip.
  const [focusTaskId, setFocusTaskId] = useState<string | null>(null);

  useDesktopBehaviors();

  const check = useCallback(async () => {
    setRechecking(true);
    try {
      const env = await probeEnvironment();
      setPhase(phaseOf(env));
      // Re-probe (not `check` itself — a self-referencing callback defeats the
      // compiler's memoization) so the prompt disappears once upgraded.
      promptOpencodeUpdate(
        env,
        () => void probeEnvironment().then((next) => setPhase(phaseOf(next))),
      );
    } finally {
      setRechecking(false);
    }
  }, []);

  const pickProject = useCallback(async () => {
    const dir = await open({
      directory: true,
      multiple: false,
      title: "Select a git repository",
    });
    if (typeof dir !== "string") return;
    try {
      const view = await addProject(dir);
      await refreshProjects();
      // First-run discovery: land the user in the new project's settings on
      // the Scripts tab, where "Generate with AI" can propose setup scripts.
      setSettingsProject(view);
      setSettingsInitialTab("scripts");
    } catch (e) {
      toast.error("Could not add project", { description: String(e) });
    }
  }, [refreshProjects]);

  useEffect(() => {
    void check();
  }, [check]);

  // Reveal the pre-created hidden window on the first committed frame — the
  // backend's delayed show() is only a safety net for a crashed frontend.
  useEffect(() => {
    try {
      // Throws synchronously in the browser dev harness (no Tauri window).
      void getCurrentWindow()
        .show()
        .catch(() => {});
    } catch {
      /* dev:browser */
    }
    void perfMark("first frame shown").catch(() => {});
  }, []);

  useEffect(() => {
    if (phase.kind !== "blocked") void refreshProjects();
  }, [phase.kind, refreshProjects]);

  // The puppeteer's tap on the shoulder: a linked task finished a turn and
  // its card moved to the review column. Suppressed while that session is
  // already on screen; the stable toast id makes re-delivery replace instead
  // of stack. An effect event reads the latest view/router without making
  // them deps (a `router` dep would churn the subscription every render — its
  // object identity isn't stable — and overlapping subscriptions double the
  // toast).
  const notifyTaskReview = useEffectEvent((p: NotifyPayload) => {
    if (view === "session" && selectedId === p.workspaceId) return;
    toast(`Ready for review: ${p.taskTitle ?? "task"}`, {
      id: `task-review-${p.workspaceId}`,
      action: {
        label: "Open session",
        onClick: () => router.openSession(p.workspaceId),
      },
    });
  });
  useEffect(() => {
    const unlisten = onWorkspaceNotify((p) => {
      if (p.kind === "task_review") notifyTaskReview(p);
    });
    return () => void unlisten.then((f) => f());
  }, []);

  const selected = selectedId ? (workspaceById.get(selectedId) ?? null) : null;

  // LRU of recently visited session ids, most recent first (see
  // MAX_MOUNTED_SESSIONS). Updated during render — the documented pattern for
  // state derived from props — so the current session is always in the list
  // by the time it commits. Deleted workspaces drop out at render time.
  const [recentIds, setRecentIds] = useState<string[]>([]);
  if (view === "session" && selected && recentIds[0] !== selected.id) {
    setRecentIds(
      [selected.id, ...recentIds.filter((id) => id !== selected.id)].slice(
        0,
        MAX_MOUNTED_SESSIONS,
      ),
    );
  }
  const mountedSessions = recentIds.flatMap((id) => {
    const w = workspaceById.get(id);
    return w ? [w] : [];
  });

  // The backend supervisor keeps the active (and all autofix-enabled) servers
  // warm now — no frontend heartbeat needed.

  const openSession = useCallback(
    (w: Workspace) => router.openSession(w.id),
    [router],
  );

  const onRenamed = useCallback(
    async (workspaceId: string, name: string) => {
      await renameWorkspace(workspaceId, name);
      await refreshProjects();
    },
    [refreshProjects],
  );

  /** Instant open: creation returns the Workspace before provisioning
   *  finishes, so insert it into local state, navigate immediately, and let
   *  the registry refresh catch up in the background. */
  const openNewWorkspace = useCallback(
    (ws: Workspace) => {
      addWorkspace(ws);
      openSession(ws);
      void refreshProjects();
    },
    [addWorkspace, openSession, refreshProjects],
  );

  /** Every creation path awaits a registry write + git spawn (PRs add a
   *  GitHub round trip) before there is a workspace to navigate to, so the
   *  click is acknowledged synchronously with a loading toast; success
   *  replaces it with the navigation itself, failure with the error. */
  const createAndOpen = useCallback(
    async (pending: string, failed: string, make: () => Promise<Workspace>) => {
      const id = toast.loading(pending);
      try {
        openNewWorkspace(await make());
        toast.dismiss(id);
      } catch (e) {
        toast.error(failed, { id, description: String(e) });
      }
    },
    [openNewWorkspace],
  );

  const createSession = useCallback(
    (projectId: string, base: string | undefined, prompt: string) =>
      createAndOpen("Creating session…", "Could not create session", () =>
        createWorkspace(projectId, base, prompt || undefined),
      ),
    [createAndOpen],
  );

  const quickCreate = useCallback(
    (project: ProjectView) =>
      createAndOpen("Creating session…", "Could not create session", () =>
        createWorkspace(project.id),
      ),
    [createAndOpen],
  );

  const checkoutPr = useCallback(
    (projectId: string, prNumber: number) =>
      createAndOpen("Checking out PR…", "Could not check out PR", () =>
        createWorkspaceFromPr(projectId, prNumber),
      ),
    [createAndOpen],
  );

  const newQuickChat = useCallback(
    (prompt?: string) =>
      createAndOpen("Starting quick chat…", "Could not start quick chat", () =>
        createQuickChat(prompt),
      ),
    [createAndOpen],
  );

  /** "Start session" on a board card: spawn a workspace (or quick chat when
   *  the task has no project) with the full task as the prompt, then link it
   *  back so the card auto-tracks the session's lifecycle. The prompt carries
   *  a structured context block so the agent can see every task property. */
  const startTaskSession = useCallback(
    (task: Task) =>
      // Backend path for all tasks: builds the prompt, creates a worktree
      // workspace (or a quick chat when the task has no project), names it
      // "#N <title>", links the card, and holds delivery until ready.
      createAndOpen("Starting session…", "Could not start session", () =>
        taskStart(task.id),
      ),
    [createAndOpen],
  );

  const removeQuickChat = useCallback(
    async (id: string) => {
      try {
        // Force: the scratch dir is app-managed and has no git state to lose.
        const unlinked = await removeWorkspace(id, true);
        router.closeSession(id);
        await refreshProjects();
        offerMarkTaskDone(unlinked);
      } catch (e) {
        toast.error("Could not delete quick chat", { description: String(e) });
      }
    },
    [router, refreshProjects],
  );

  // Delete from inside the chat (the "PR merged" notice). Mirrors the
  // sidebar's delete flow, plus closing the session view being deleted.
  const deleteWorkspaceFromChat = useCallback(
    (id: string) =>
      deleteWorkspaceWithConfirm(id, (unlinked) => {
        router.closeSession(id);
        void refreshProjects();
        toast.success("Workspace deleted");
        offerMarkTaskDone(unlinked);
      }),
    [router, refreshProjects],
  );

  useShortcuts({
    toggleLeft: () => setSidebarCollapsed((c) => !c),
    toggleRight: () => {},
    openSettings: () => router.openSettings("general"),
    goHome: () => router.navigate("home"),
    goTasks: () => router.navigate("my-work"),
    openInspector: () => void openDevtools(),
    newProject: () => void pickProject(),
  });

  // Settings mounts on first open rather than at launch so its chunk isn't
  // fetched until needed, and stays mounted afterwards so the dialog's close
  // animation survives (a bare `settingsTab !== null &&` would cut it).
  const [settingsMounted, setSettingsMounted] = useState(false);
  if (settingsTab !== null && !settingsMounted) setSettingsMounted(true);

  // While the env probe is in flight ("loading") the full shell renders
  // optimistically — projects come from the registry, no engine needed. The
  // blocked screen appears only if the probe actually finds opencode missing.
  if (phase.kind === "blocked") {
    return (
      <Suspense fallback={null}>
        <Onboarding env={phase.env} onRecheck={check} rechecking={rechecking} />
      </Suspense>
    );
  }

  return (
    <GitHubProvider>
    <UsageProvider>
      <WorkspaceDataProvider
        activeWorkspaceId={view === "session" ? selectedId : null}
      >
        <div className="relative flex h-screen bg-background text-foreground">
          <div
            className={cn(
              "shrink-0 overflow-hidden transition-[width,opacity] duration-500 ease-out",
              sidebarCollapsed ? "w-0 opacity-0" : "w-[264px] opacity-100",
            )}
          >
            <SessionsSidebar
              view={view}
              onNavigate={router.navigate}
              canGoBack={router.canGoBack}
              canGoForward={router.canGoForward}
              onBack={router.back}
              onForward={router.forward}
              onToggleCollapse={() => setSidebarCollapsed((c) => !c)}
              onOpenSettings={() => router.openSettings("general")}
              onOpenAccounts={() => router.openSettings("accounts")}
              selectedWorkspaceId={view === "session" ? selectedId : null}
              onSelectWorkspace={openSession}
              onRenamed={onRenamed}
              onQuickCreate={(p) => void quickCreate(p)}
              onNewFromBranch={setBranchModalProject}
              onNewFromPr={setPrModalProject}
              onNewQuickChat={() => void newQuickChat()}
              onRemoveQuickChat={removeQuickChat}
              onAddProject={() => void pickProject()}
              onOpenProjectSettings={setSettingsProject}
            />
          </div>

          <button
            onClick={() => setSidebarCollapsed(false)}
            title="Show sidebar ⌘B"
            className={cn(
              "absolute left-[80px] top-2 z-20 flex size-7 items-center justify-center rounded-md text-muted-foreground transition-all duration-200 ease-out hover:bg-accent hover:text-foreground",
              sidebarCollapsed
                ? "scale-100 opacity-100 delay-200"
                : "pointer-events-none scale-75 opacity-0",
            )}
          >
            <PanelLeft className="size-4" />
          </button>

          <main className="min-w-0 flex-1 overflow-hidden">
            <ErrorBoundary
              fallback={(_e, reset) => <ScreenErrorFallback reset={reset} />}
            >
              <Suspense
                fallback={
                  <div className="flex h-full items-center justify-center">
                    <Loader2 className="size-4 animate-spin text-muted-foreground" />
                  </div>
                }
              >
                {/* Recently visited sessions stay mounted but hidden, so
                    switching back is instant and stateful. Effects (chat
                    subscriptions, file loads) are torn down while hidden and
                    re-run on reveal — the same "reseed on show" discipline as
                    a fresh mount. */}
                {mountedSessions.map((w) => (
                  <Activity
                    key={w.id}
                    mode={
                      view === "session" && w.id === selectedId
                        ? "visible"
                        : "hidden"
                    }
                  >
                    <SessionView
                      workspace={w}
                      project={projectById.get(w.project_id) ?? null}
                      onRenamed={onRenamed}
                      sidebarCollapsed={sidebarCollapsed}
                      onManageModels={() => router.openSettings("models")}
                      onDeleteWorkspace={(id) =>
                        void deleteWorkspaceFromChat(id)
                      }
                      onOpenTask={(taskId) => {
                        setFocusTaskId(taskId);
                        router.navigate("my-work");
                      }}
                    />
                  </Activity>
                ))}
                {view === "session" && selected ? null : view === "search" ? (
                  <SearchScreen onSelect={openSession} />
                ) : view === "my-work" ? (
                  <MyWorkScreen
                    onOpenSession={(id) => router.openSession(id)}
                    onStartTask={(task) => void startTaskSession(task)}
                    onCleanupWorkspace={(id) =>
                      void deleteWorkspaceFromChat(id)
                    }
                    focusTaskId={focusTaskId}
                    onFocusTaskHandled={() => setFocusTaskId(null)}
                  />
                ) : (
                  <HomeScreen
                    onCreateSession={(pid, base, prompt) =>
                      void createSession(pid, base, prompt)
                    }
                    onQuickChat={(prompt) => void newQuickChat(prompt)}
                    onAddProject={() => void pickProject()}
                    onCheckoutPr={(pid, prNumber) =>
                      void checkoutPr(pid, prNumber)
                    }
                    onOpenAccounts={() => router.openSettings("accounts")}
                  />
                )}
              </Suspense>
            </ErrorBoundary>
          </main>

          <Suspense fallback={null}>
            {settingsMounted && (
              <SettingsScreen
                open={settingsTab !== null}
                onOpenChange={(o) =>
                  o ? router.openSettings() : router.closeSettings()
                }
                initialTab={settingsTab ?? "general"}
                onTabChange={router.settingsTabChanged}
                onAddProject={() => void pickProject()}
                onOpenProjectSettings={(p) => {
                  router.closeSettings();
                  setSettingsInitialTab("general");
                  setSettingsProject(p);
                }}
              />
            )}

            {branchModalProject && (
              <NewWorkspaceModal
                project={branchModalProject}
                onClose={() => setBranchModalProject(null)}
                onCreated={openNewWorkspace}
              />
            )}

            {prModalProject && (
              <CreateFromPrModal
                project={prModalProject}
                onClose={() => setPrModalProject(null)}
                onCreated={openNewWorkspace}
              />
            )}

            {settingsProject && (
              <ProjectSettingsDialog
                project={settingsProject}
                initialTab={settingsInitialTab}
                open
                onOpenChange={(o) => !o && setSettingsProject(null)}
                onUpdated={(updated) => {
                  applyProject(updated);
                  setSettingsProject((cur) =>
                    cur?.id === updated.id
                      ? { ...updated, workspaces: cur.workspaces }
                      : cur,
                  );
                }}
                workspaceId={
                  selected?.id ?? settingsProject.workspaces[0]?.id ?? ""
                }
              />
            )}
          </Suspense>
        </div>
      </WorkspaceDataProvider>
    </UsageProvider>
    </GitHubProvider>
  );
}

function SearchScreen({ onSelect }: { onSelect: (w: Workspace) => void }) {
  const { projects, quickChats } = useProjects();
  const [q, setQ] = useState("");
  const all = useMemo(
    () => [
      ...quickChats.map((w) => ({ w, project: "Quick chats" })),
      ...projects.flatMap((p) =>
        p.workspaces.map((w) => ({ w, project: p.name })),
      ),
    ],
    [projects, quickChats],
  );
  const term = q.trim().toLowerCase();
  const results = term
    ? all.filter(
        ({ w, project }) =>
          (w.name ?? w.branch ?? "").toLowerCase().includes(term) ||
          project.toLowerCase().includes(term),
      )
    : all;

  return (
    <div className="mx-auto flex h-full max-w-2xl flex-col px-6 pt-[8vh]">
      <div className="flex items-center gap-2 rounded-xl border border-border bg-card px-3.5 py-2.5 transition-colors duration-150 focus-within:border-ring">
        <Search className="size-4 text-muted-foreground" />
        <input
          autoFocus
          value={q}
          onChange={(e) => setQ(e.target.value)}
          placeholder="Search sessions and projects…"
          className="flex-1 select-text bg-transparent text-sm outline-none placeholder:text-muted-foreground"
        />
      </div>
      <div className="mt-4 min-h-0 flex-1 overflow-y-auto">
        {results.length === 0 ? (
          <EmptyState
            className="py-16"
            icon={<Search className="size-6 text-muted-foreground/60" />}
          >
            No matching sessions.
          </EmptyState>
        ) : (
          <div className="flex flex-col divide-y divide-border rounded-lg border border-border">
            {results.map(({ w, project }) => (
              <button
                key={w.id}
                onClick={() => onSelect(w)}
                className="flex items-center gap-3 px-3 py-2.5 text-left text-sm hover:bg-accent"
              >
                <span className="min-w-0 flex-1 truncate">
                  {w.name ?? w.branch ?? "session"}
                </span>
                <span className="shrink-0 text-xs text-muted-foreground">
                  {project}
                </span>
              </button>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

export default App;

import { ChevronUp, GitBranch } from "lucide-react";
import {
  useCallback,
  useDeferredValue,
  useEffect,
  useEffectEvent,
  useMemo,
  useRef,
  useState,
} from "react";
import type { ChatStore } from "../hooks/useChat";
import { useClipboardImages } from "../hooks/useClipboardImages";
import { useTodos } from "../hooks/useTodos";
import { useWorkspaceData } from "../hooks/useWorkspaceData";
import {
  chatGenerateTitle,
  clearInitPrompt,
  renameWorkspace,
  renameWorkspaceBranch,
} from "../lib/api";
import { filterCommands, isSlashTyping } from "../lib/slash";
import { providerOfModel } from "../lib/usage";
import type { ChatPermissionEvent, Workspace } from "../lib/types";
import { ActiveTodoStrip } from "./ActiveTodoStrip";
import { ErrorBoundary } from "./ErrorBoundary";
import {
  AssistantTurnView,
  MessageShell,
  PermissionCard,
  SystemMessageView,
  UserMessageView,
} from "./ChatMessage";
import { Composer } from "./Composer";
import { Kbd } from "./ui/kbd";
import { ConfigSelect } from "./ConfigSelect";
import { ModelSelector } from "./ModelSelector";
import { usePreferences } from "./PreferencesProvider";
import { SlashCommandPalette } from "./SlashCommandPalette";
import { UsagePill } from "./UsagePill";

/** Lifecycle actions exposed to the parent by the composer (commit/merge/push/pr). */
export type WorkspaceAction = { prompt: string; display: string };

interface Props {
  workspace: Workspace;
  /** The workspace's chat store — owned by SessionView so siblings (e.g. the
   *  changes panel's review flow) can send messages and read turn state. */
  chat: ChatStore;
  onRenamed: (workspaceId: string, name: string) => void;
  /** A workspace lifecycle action to run; fired then onActionConsumed is called. */
  pendingAction: WorkspaceAction | null;
  onActionConsumed: () => void;
  /** Open Settings → Models (from the model picker's "Manage models"). */
  onManageModels: () => void;
  /** Delete this workspace (from the "PR merged" system notice). */
  onDeleteWorkspace?: (workspaceId: string) => void;
}

/** Derive a deterministic workspace title from the first user prompt. */
function deriveTitle(text: string): string {
  const words = text.trim().split(/\s+/).slice(0, 6).join(" ");
  return words.length > 48 ? `${words.slice(0, 48)}…` : words;
}

/**
 * The chat view for one workspace: a thin projection over the Rust chat layer
 * (`useChat`). All transcript state, streaming, turn tracking, and persistence
 * live in the backend; this renders entries + a composer and issues commands.
 */
export function Chat({
  workspace,
  chat,
  onRenamed,
  pendingAction,
  onActionConsumed,
  onManageModels,
  onDeleteWorkspace,
}: Props) {
  const { prefs, setWorkspacePref } = usePreferences();
  const { todos } = useTodos(workspace.id);
  // Live checked-out branch (the agent may rename it mid-session).
  const liveBranch =
    useWorkspaceData().branchByWorkspace[workspace.id] ?? workspace.branch;
  const {
    attachments,
    handlePaste,
    addFiles,
    remove: removeAttachment,
    clear: clearAttachments,
  } = useClipboardImages();

  const [input, setInput] = useState(
    prefs.workspace[workspace.id]?.inputText ?? "",
  );
  const [slashIndex, setSlashIndex] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  // Stick-to-bottom: follow the stream only while the user IS at the bottom.
  // Scrolling up detaches (reading history isn't yanked back down); scrolling
  // back to the bottom re-attaches. Sending a message always re-attaches.
  const atBottom = useRef(true);
  const nameRequested = useRef(false);

  // The transcript renders from a deferred copy: the click/keystroke that
  // triggered the change paints first (sidebar highlight, cleared composer,
  // "Loading…"), then React fills in the entries as a time-sliced transition
  // instead of one long blocking mount. Everything that gates behavior (init
  // prompt, busy) keeps reading the live `chat.entries`.
  const entries = useDeferredValue(chat.entries);

  const trackScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    atBottom.current = el.scrollTop + el.clientHeight >= el.scrollHeight - 48;
  }, []);

  // Auto-scroll to the newest content — only while attached to the bottom.
  // Deferred to the next frame (cancelling any pending one) so a burst of
  // per-token `chat:block` events costs one layout read per frame, not one
  // per event.
  useEffect(() => {
    if (!atBottom.current) return;
    const id = requestAnimationFrame(() =>
      scrollRef.current?.scrollTo({ top: scrollRef.current.scrollHeight }),
    );
    return () => cancelAnimationFrame(id);
  }, [entries]);

  // A freshly opened workspace always starts attached at the bottom.
  useEffect(() => {
    atBottom.current = true;
  }, [workspace.id]);

  // Run a lifecycle action: show `display`, send `prompt`. The effect only
  // re-fires on a new action or when the turn ends; `send`/`onActionConsumed`
  // are read at call time via the effect event, not tracked as deps.
  const runAction = useEffectEvent((action: WorkspaceAction) => {
    void chat.send({
      display: action.display,
      sent: action.prompt,
      origin: "lifecycle",
    });
    onActionConsumed();
  });
  useEffect(() => {
    if (!pendingAction || chat.busy) return;
    runAction(pendingAction);
  }, [pendingAction, chat.busy]);

  // First interaction → title the workspace: ask the engine for an AI title
  // (throwaway session on the same connection), falling back to a deterministic
  // one if that fails or is empty.
  const requestTitle = useCallback(
    (text: string) => {
      if (
        workspace.name ||
        !text ||
        text.startsWith("/") ||
        nameRequested.current
      )
        return;
      nameRequested.current = true;
      void chatGenerateTitle(workspace.id, text)
        .then((r) =>
          r?.title.trim()
            ? { title: r.title.trim(), branch: r.branch }
            : { title: deriveTitle(text), branch: null },
        )
        .catch(() => ({ title: deriveTitle(text), branch: null }))
        .then(({ title, branch }) => {
          if (!title) return;
          // Also rename the codename branch to the AI-proposed conventional
          // name, falling back to the sanitized title (backend skips PR
          // checkouts, pushed branches, and collisions — and a failure here
          // must not block the name). onRenamed then refreshes, so name and
          // branch land in one update.
          return renameWorkspace(workspace.id, title)
            .then(() =>
              renameWorkspaceBranch(workspace.id, branch ?? title).catch(
                () => null,
              ),
            )
            .then(() => onRenamed(workspace.id, title));
        });
    },
    [workspace.id, workspace.name, onRenamed],
  );

  // Deliver the workspace's pending init prompt (Home composer / New
  // Workspace modal) once the chat is ready and still empty. The registry
  // entry is cleared only after a successful send, so a prompt that fails to
  // deliver survives for the next open; the empty-transcript guard keeps a
  // stale prop from ever sending it twice.
  const initPromptHandled = useRef(false);
  const deliverInitPrompt = useEffectEvent(() => {
    if (initPromptHandled.current) return;
    initPromptHandled.current = true;
    const text = workspace.init_prompt?.trim();
    if (!text || chat.entries.length > 0) return;
    requestTitle(text);
    atBottom.current = true;
    void chat
      .send({ display: text, sent: text, origin: "user" })
      .then(() => clearInitPrompt(workspace.id));
  });
  useEffect(() => {
    // `ready` gates on the delta listeners being attached — sending before
    // that loses the entry events and the transcript stays blank until the
    // next reload (listen() registration is async).
    if (chat.loading || !chat.ready || chat.busy) return;
    deliverInitPrompt();
  }, [chat.loading, chat.ready, chat.busy]);

  const saveDraft = useCallback(
    (text: string) => setWorkspacePref(workspace.id, { inputText: text }),
    [workspace.id, setWorkspacePref],
  );

  // Slash palette: OpenCode expands `/cmd args` server-side over ACP, so we send
  // the raw text (display === sent) — no client-side template expansion.
  const showPalette = isSlashTyping(input);
  const slashMatches = showPalette
    ? filterCommands(chat.commands, input.slice(1))
    : [];
  useEffect(() => setSlashIndex(0), [showPalette, slashMatches.length]);

  // Reasoning effort ("thinking level") needs no special handling here:
  // opencode advertises it over ACP as a dynamic `effort` config option
  // (category thoughtLevel) once a variant-capable model is selected, so the
  // generic config map below renders it like mode — see chat.config.map.

  async function send() {
    const text = input.trim();
    if ((!text && attachments.length === 0) || chat.busy) return;
    const origin = text.startsWith("/") ? "slash" : "user";
    // Sending re-attaches the transcript to the bottom.
    atBottom.current = true;

    requestTitle(text);

    const sentAttachments = attachments.map((a) => ({
      mime: a.mime,
      url: a.url,
      filename: a.filename,
    }));
    setInput("");
    clearAttachments();
    saveDraft("");
    setError(null);
    try {
      await chat.send({
        display: text,
        sent: text,
        attachments: sentAttachments,
        origin,
      });
    } catch (e) {
      setError(String(e));
    }
  }

  function pickCommand(name: string) {
    setInput(`/${name} `);
  }

  // Pending permissions grouped by entry, computed once per change rather than
  // a fresh `filter` array per entry per render — the memoized turn views
  // need a stable prop (or `undefined`) to skip re-rendering.
  const permsBySeq = useMemo(() => {
    const m = new Map<number, ChatPermissionEvent[]>();
    for (const p of chat.permissions)
      m.set(p.entrySeq, [...(m.get(p.entrySeq) ?? []), p]);
    return m;
  }, [chat.permissions]);

  // The active model's provider drives the composer's usage pill; the pill
  // reads the usage snapshot itself so only this string crosses the boundary.
  const activeProvider = providerOfModel(
    chat.config.find((o) => o.category === "model")?.currentValue,
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div
        ref={scrollRef}
        onScroll={trackScroll}
        className="flex-1 overflow-y-auto"
      >
        <div className="mx-auto flex max-w-4xl flex-col gap-0 p-5">
          {chat.hasMore && (
            <button
              onClick={chat.loadMore}
              className="mx-auto mb-2 flex items-center gap-1 text-xs text-muted-foreground hover:text-foreground"
            >
              <ChevronUp className="size-3.5" /> Load earlier messages
            </button>
          )}
          {workspace.base_branch && liveBranch && (
            <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
              <GitBranch className="size-3.5" />
              <span>
                Branched{" "}
                <span className="font-mono text-foreground">{liveBranch}</span>{" "}
                from{" "}
                <span className="font-mono text-foreground">
                  {workspace.base_branch}
                </span>
              </span>
            </div>
          )}
          {entries.length === 0 &&
            (chat.loading ? (
              // Workspace switch: acknowledge immediately rather than leaving
              // the transcript blank until `chat_open` resolves.
              <p className="animate-pulse py-10 text-center text-sm text-muted-foreground">
                Loading…
              </p>
            ) : (
              <p className="py-10 text-center text-sm text-muted-foreground">
                Send a prompt to begin.
              </p>
            ))}
          {entries.map((entry) => (
            // Entries render arbitrary model output (markdown, tool payloads);
            // a boundary per entry keeps one poisoned entry from taking down
            // the whole transcript.
            <ErrorBoundary
              key={entry.entryId}
              fallback={
                <p className="py-2 text-xs italic text-muted-foreground">
                  This message failed to render.
                </p>
              }
            >
              {entry.type === "user" ? (
                <UserMessageView entry={entry} />
              ) : entry.type === "assistant" ? (
                <MessageShell role="assistant">
                  <AssistantTurnView
                    entry={entry}
                    workspaceId={workspace.id}
                    permissions={permsBySeq.get(entry.seq)}
                    onAnswerPermission={chat.answerPermission}
                  />
                </MessageShell>
              ) : (
                <SystemMessageView
                  onDeleteWorkspace={onDeleteWorkspace}
                  entry={entry}
                  workspaceId={workspace.id}
                />
              )}
            </ErrorBoundary>
          ))}
          {/* Permissions whose entry isn't in the transcript (shouldn't happen,
              but the turn must never be silently blocked) render detached. */}
          {chat.permissions
            .filter((p) => !entries.some((e) => e.seq === p.entrySeq))
            .map((p) => (
              <div key={p.requestId} className="flex w-full justify-start">
                <div className="w-full max-w-[85%]">
                  <PermissionCard
                    permission={p}
                    onAnswer={chat.answerPermission}
                  />
                </div>
              </div>
            ))}
          {error && <p className="text-xs text-destructive">{error}</p>}
        </div>
      </div>

      <div className="p-3">
        {showPalette && (
          <div className="mx-auto mb-2 max-w-4xl">
            <SlashCommandPalette
              commands={slashMatches}
              selectedIndex={slashIndex}
              onHover={setSlashIndex}
              onPick={(c) => pickCommand(c.name)}
            />
          </div>
        )}
        <ActiveTodoStrip todos={todos} busy={chat.busy} />
        <Composer
          value={input}
          onChange={setInput}
          onBlur={() => saveDraft(input)}
          onPaste={handlePaste}
          placeholder="Ask the agent…"
          hint={
            <>
              <Kbd>Enter</Kbd> to send · <Kbd>Shift</Kbd> <Kbd>Enter</Kbd> new
              line · <Kbd>/</Kbd> commands · paste images to attach
            </>
          }
          controls={chat.config.map((o) =>
            o.category === "model" ? (
              <ModelSelector
                key={o.id}
                option={o}
                onChange={(v) => chat.setConfig(o.id, v)}
                onManageModels={onManageModels}
              />
            ) : (
              <ConfigSelect
                key={o.id}
                option={o}
                onChange={(v) => chat.setConfig(o.id, v)}
              />
            ),
          )}
          attachments={attachments}
          onRemoveAttachment={removeAttachment}
          onAttachFiles={addFiles}
          busy={chat.busy}
          canSend={!!input.trim() || attachments.length > 0}
          onSend={() => void send()}
          onStop={chat.abort}
          context={chat.context}
          trailing={<UsagePill providerId={activeProvider} />}
          onKeyDown={(e) => {
            // The slash palette captures Enter/Tab first.
            if (showPalette && slashMatches.length > 0) {
              if (e.key === "ArrowDown") {
                e.preventDefault();
                setSlashIndex((i) => (i + 1) % slashMatches.length);
                return;
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setSlashIndex(
                  (i) => (i - 1 + slashMatches.length) % slashMatches.length,
                );
                return;
              } else if (e.key === "Enter" || e.key === "Tab") {
                e.preventDefault();
                pickCommand(slashMatches[slashIndex].name);
                return;
              } else if (e.key === "Escape") {
                e.preventDefault();
                setInput("");
                return;
              }
            }
            // Enter sends; Shift+Enter (native) and ⌘/Ctrl+Enter (the
            // composer's handler) insert a newline.
            if (e.key === "Enter" && !e.shiftKey && !e.metaKey && !e.ctrlKey) {
              e.preventDefault();
              void send();
            }
          }}
        />
      </div>
    </div>
  );
}

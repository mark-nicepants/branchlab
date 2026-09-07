// The chat store hook — a thin view over the Rust chat layer.
//
// `chatOpen` binds a per-workspace delta channel and returns the snapshot in
// one round trip; the deltas are applied into a normalized per-seq map. All
// transcript state lives in the Rust backend + SQLite; this is just the
// rendered projection, so switching workspaces reloads instantly from cache
// and survives restarts.

import { useCallback, useEffect, useMemo, useState } from "react";
import { toast } from "sonner";
import {
  chatAbort,
  chatAnswerPermission,
  chatClose,
  chatHistory,
  chatNewSession,
  chatOpen,
  chatSend,
  chatSetConfig,
} from "../lib/api";
import {
  applyChatEvent,
  chatBusy,
  chatEntries,
  EMPTY_CHAT_STATE,
  type ChatStateEvent,
} from "../lib/chatState";
import type {
  ChatAttachment,
  ChatCommand,
  ChatEvent,
  ChatPermissionEvent,
  ConfigOption,
  ContextInfo,
  Entry,
  TurnOrigin,
} from "../lib/types";

export interface ChatStore {
  entries: Entry[];
  config: ConfigOption[];
  context: ContextInfo | null;
  commands: ChatCommand[];
  permissions: ChatPermissionEvent[];
  hasMore: boolean;
  loading: boolean;
  /** True once `chatOpen` resolved: the delta channel is bound and the
   *  snapshot applied. A programmatic send before this could land on a
   *  workspace with no sink yet — gate auto-sends on it. */
  ready: boolean;
  /** True while the newest assistant turn is still running. */
  busy: boolean;
  send: (args: {
    display: string;
    sent: string;
    attachments?: ChatAttachment[];
    origin?: TurnOrigin;
    model?: string;
    variant?: string;
    agent?: string;
  }) => Promise<void>;
  abort: () => void;
  setConfig: (id: string, value: string) => void;
  answerPermission: (requestId: string, optionId: string | null) => void;
  newSession: (reason: "compacted" | "cleared") => void;
  loadMore: () => void;
}

export function useChat(workspaceId: string): ChatStore {
  const [state, setState] = useState(EMPTY_CHAT_STATE);
  const [config, setConfig] = useState<ConfigOption[]>([]);
  const [context, setContext] = useState<ContextInfo | null>(null);
  const [commands, setCommands] = useState<ChatCommand[]>([]);
  const [permissions, setPermissions] = useState<ChatPermissionEvent[]>([]);
  const [hasMore, setHasMore] = useState(false);
  const [oldestSeq, setOldestSeq] = useState<number | null>(null);
  const [loading, setLoading] = useState(true);
  const [ready, setReady] = useState(false);

  // `chatOpen` binds the delta channel and returns the snapshot in one round
  // trip (the backend binds before it reads), so nothing can land in a gap.
  // Same "pull once, push forever" discipline as useWorkspaceData.
  useEffect(() => {
    setState(EMPTY_CHAT_STATE);
    setContext(null);
    setPermissions([]);
    setReady(false);
    setLoading(true);
    let disposed = false;

    const apply = (e: ChatStateEvent) => setState((s) => applyChatEvent(s, e));

    // Merge the snapshot under whatever deltas raced in while it loaded: the
    // snapshot fills the gaps, but an already-received event is newer and wins
    // (later events heal any remaining staleness — see applyChatEvent).
    const seed = async () => {
      setLoading(true);
      try {
        const snap = await chatOpen(workspaceId, onEvent);
        if (disposed) return;
        apply({ kind: "seed", entries: snap.entries });
        setConfig(snap.config);
        setCommands(snap.commands ?? []);
        setHasMore(snap.hasMore);
        setOldestSeq(snap.entries[0]?.seq ?? null);
        setReady(true);
      } catch {
        /* backend not ready / no conversation yet */
      } finally {
        if (!disposed) setLoading(false);
      }
    };

    const onEvent = (e: ChatEvent) => {
      if (disposed) return;
      switch (e.type) {
        case "entry":
          apply({ kind: "entry", entry: e.entry });
          break;
        case "block":
          apply({ kind: "block", entrySeq: e.entrySeq, block: e.block });
          break;
        case "turn": {
          const { type: _t, workspaceId: _w, ...turn } = e;
          apply({ kind: "turn", ...turn });
          break;
        }
        case "config":
          setConfig(e.options);
          break;
        case "context":
          setContext({ used: e.used, max: e.max });
          break;
        case "commands":
          setCommands(e.commands);
          break;
        case "permission":
          setPermissions((prev) =>
            prev.some((x) => x.requestId === e.requestId) ? prev : [...prev, e],
          );
          break;
        case "reset":
          // Conversation replaced (compacted/cleared): drop local state so the
          // reseed doesn't merge stale entries back in.
          apply({ kind: "reset" });
          setPermissions([]);
          void seed();
          break;
      }
    };

    void seed();
    return () => {
      disposed = true;
      void chatClose(workspaceId);
    };
  }, [workspaceId]);

  const entries = useMemo(() => chatEntries(state), [state]);
  const busy = useMemo(() => chatBusy(entries), [entries]);

  const send: ChatStore["send"] = useCallback(
    (args) => chatSend({ workspaceId, ...args }),
    [workspaceId],
  );
  // These commands now report failures instead of swallowing them — surface
  // each as a toast (an unanswered click otherwise just looks broken).
  const abort = useCallback(
    () =>
      void chatAbort(workspaceId).catch((e) =>
        toast.error("Could not stop the turn", { description: String(e) }),
      ),
    [workspaceId],
  );
  const setConfigValue = useCallback(
    (id: string, value: string) =>
      void chatSetConfig(workspaceId, id, value).catch((e) =>
        toast.error("Could not change the setting", {
          description: String(e),
        }),
      ),
    [workspaceId],
  );
  const answerPermission = useCallback(
    (requestId: string, optionId: string | null) => {
      setPermissions((prev) => prev.filter((p) => p.requestId !== requestId));
      void chatAnswerPermission(workspaceId, requestId, optionId).catch((e) =>
        toast.error("Could not answer the permission request", {
          description: String(e),
        }),
      );
    },
    [workspaceId],
  );
  const newSession = useCallback(
    (reason: "compacted" | "cleared") =>
      void chatNewSession(workspaceId, reason),
    [workspaceId],
  );
  const loadMore = useCallback(() => {
    if (oldestSeq == null) return;
    void chatHistory(workspaceId, oldestSeq).then((snap) => {
      if (snap.entries.length === 0) {
        setHasMore(false);
        return;
      }
      setState((s) =>
        applyChatEvent(s, { kind: "history", entries: snap.entries }),
      );
      setOldestSeq(snap.entries[0]?.seq ?? oldestSeq);
      setHasMore(snap.hasMore);
    });
  }, [workspaceId, oldestSeq]);

  return {
    entries,
    config,
    context,
    commands,
    permissions,
    hasMore,
    loading,
    ready,
    busy,
    send,
    abort,
    setConfig: setConfigValue,
    answerPermission,
    newSession,
    loadMore,
  };
}

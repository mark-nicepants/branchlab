// Provider usage limits (Claude subscription / GitHub Copilot / Kimi), pushed
// from the backend as `usage:limits`. Same shape as useGitHub: listen first,
// seed once via request/response (events aren't buffered), then apply pushes.
// Mounted once in App so Settings and every session tree share one snapshot.

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import { toast } from "sonner";
import { usageRefresh, usageSnapshot } from "../lib/api";
import { listenAll, onUsageLimits } from "../lib/events";
import type { UsageProvider as ProviderUsage } from "../lib/types";

interface UsageValue {
  /** Attached providers only; empty hides every usage surface. */
  providers: ProviderUsage[];
  /** Force a backend re-fetch (all providers). Failures surface as a toast. */
  refresh: () => Promise<void>;
  refreshing: boolean;
}

const Ctx = createContext<UsageValue>({
  providers: [],
  refresh: async () => {},
  refreshing: false,
});

export function UsageProvider({ children }: { children: React.ReactNode }) {
  const [providers, setProviders] = useState<ProviderUsage[]>([]);
  const [refreshing, setRefreshing] = useState(false);

  useEffect(() => {
    const subs = listenAll(onUsageLimits((p) => setProviders(p.providers)));
    // Passive seed: on failure the list stays empty until the next push.
    void usageSnapshot()
      .then((p) => {
        if (!subs.disposed) setProviders(p.providers);
      })
      .catch(() => {});
    return subs.dispose;
  }, []);

  const refresh = useCallback(async () => {
    setRefreshing(true);
    try {
      const p = await usageRefresh();
      setProviders(p.providers);
    } catch (e) {
      toast.error(`Couldn't refresh usage: ${String(e)}`);
    } finally {
      setRefreshing(false);
    }
  }, []);

  const value = useMemo<UsageValue>(
    () => ({ providers, refresh, refreshing }),
    [providers, refresh, refreshing],
  );

  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useUsage(): UsageValue {
  return useContext(Ctx);
}

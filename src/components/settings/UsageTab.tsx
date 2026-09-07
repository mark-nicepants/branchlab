import { Button } from "@/components/ui/button";
import { EmptyState } from "@/components/ui/empty-state";
import { cn } from "@/lib/utils";
import { Gauge, Loader2, RefreshCw, TriangleAlert } from "lucide-react";
import { useUsage } from "../../hooks/useUsage";
import type { UsageProvider } from "../../lib/types";
import { formatResetsIn, formatUpdatedAgo, usageTone } from "../../lib/usage";

const TONE_TEXT = {
  primary: "text-foreground",
  warning: "text-warning",
  destructive: "text-destructive",
} as const;
const TONE_BAR = {
  primary: "bg-primary",
  warning: "bg-warning",
  destructive: "bg-destructive",
} as const;

export function UsageTab() {
  const { providers, refresh, refreshing } = useUsage();
  if (providers.length === 0)
    return (
      <EmptyState
        className="py-12"
        icon={<Gauge className="size-6 text-muted-foreground/60" />}
      >
        No subscription providers attached in opencode.
      </EmptyState>
    );
  return (
    <div className="flex flex-col gap-4">
      <p className="text-sm text-muted-foreground">
        Rate-limit windows for the coding subscriptions attached in opencode.
      </p>
      {providers.map((p) => (
        <ProviderCard
          key={p.id}
          provider={p}
          refreshing={refreshing}
          onRefresh={() => void refresh()}
        />
      ))}
    </div>
  );
}

function ProviderCard({
  provider: p,
  refreshing,
  onRefresh,
}: {
  provider: UsageProvider;
  refreshing: boolean;
  onRefresh: () => void;
}) {
  return (
    <div className="rounded-lg border border-border px-4 py-3">
      <div className="flex items-center gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2 text-sm font-medium">
            {p.name}
            {p.plan && (
              <span className="rounded bg-secondary px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground">
                {p.plan}
              </span>
            )}
          </div>
          <div className="text-xs text-muted-foreground">
            {formatUpdatedAgo(p.fetchedAt)}
          </div>
        </div>
        <Button
          variant="ghost"
          size="icon-sm"
          className="text-muted-foreground"
          title="Refresh usage"
          onClick={onRefresh}
          disabled={refreshing}
        >
          {refreshing ? (
            <Loader2 className="size-3.5 animate-spin" />
          ) : (
            <RefreshCw className="size-3.5" />
          )}
        </Button>
      </div>
      {p.error && (
        <div className="mt-2 flex items-center gap-1.5 text-xs text-muted-foreground">
          <TriangleAlert className="size-3.5 shrink-0 text-warning" />
          <span className="truncate">Last refresh failed: {p.error}</span>
        </div>
      )}
      <div className="mt-3 flex flex-col gap-2.5">
        {p.windows.map((w) => {
          const tone = usageTone(w.usedPct);
          const resets = formatResetsIn(w.resetsAt);
          return (
            <div key={w.id}>
              <div className="flex items-baseline justify-between gap-3 text-xs">
                <span className="min-w-0 truncate">
                  {w.label}
                  {w.detail && (
                    <span className="ml-2 text-muted-foreground">
                      {w.detail}
                    </span>
                  )}
                </span>
                <span className="shrink-0 font-mono tabular-nums text-muted-foreground">
                  <span className={TONE_TEXT[tone]}>{w.usedPct}%</span>
                  {resets && ` · ${resets}`}
                </span>
              </div>
              <div className="mt-1 h-1 overflow-hidden rounded-full bg-border">
                <div
                  className={cn("h-full rounded-full", TONE_BAR[tone])}
                  style={{ width: `${Math.min(100, Math.max(0, w.usedPct))}%` }}
                />
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

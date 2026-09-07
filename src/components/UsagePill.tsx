import { Gauge } from "lucide-react";
import { useUsage } from "../hooks/useUsage";
import {
  formatResetsIn,
  shortWindowLabel,
  usageTone,
} from "../lib/usage";
import { cn } from "@/lib/utils";
import { Tooltip, TooltipContent, TooltipTrigger } from "./ui/tooltip";

const TONE_TEXT = {
  primary: "text-muted-foreground",
  warning: "text-warning",
  destructive: "text-destructive",
} as const;

/**
 * Compact usage indicator for the composer rail: the active model's provider
 * only, its first two windows ("5h 43% · wk 12%"), colored by the worst
 * window. Renders nothing when the provider isn't attached or unsupported.
 */
export function UsagePill({ providerId }: { providerId: string | null }) {
  const { providers } = useUsage();
  const p = providerId ? providers.find((x) => x.id === providerId) : undefined;
  if (!p || p.windows.length === 0) return null;
  const tone = usageTone(Math.max(...p.windows.map((w) => w.usedPct)));

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span
          className={cn(
            "flex cursor-default items-center gap-1 rounded-md px-1.5 py-1 font-mono text-[11px] tabular-nums hover:bg-accent",
            TONE_TEXT[tone],
          )}
        >
          <Gauge className="size-3.5" />
          {p.windows
            .slice(0, 2)
            .map((w) => `${shortWindowLabel(w.label)} ${w.usedPct}%`)
            .join(" · ")}
        </span>
      </TooltipTrigger>
      <TooltipContent side="top" className="flex-col items-stretch gap-1">
        <div className="font-medium">
          {p.name}
          {p.plan && <span className="opacity-70"> · {p.plan}</span>}
        </div>
        {p.windows.map((w) => {
          const resets = formatResetsIn(w.resetsAt);
          return (
            <div key={w.id} className="flex justify-between gap-3 tabular-nums">
              <span>{w.label}</span>
              <span>
                {w.usedPct}%
                {resets && <span className="opacity-70"> · {resets}</span>}
              </span>
            </div>
          );
        })}
      </TooltipContent>
    </Tooltip>
  );
}

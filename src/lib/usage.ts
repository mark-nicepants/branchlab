// Pure helpers for provider usage limits (`usage:limits`): model → provider
// mapping and the small time formatters shared by the Settings tab and the
// composer pill. Kept out of the components so they're unit-testable.

/** opencode model ids are `<provider>/<model>`; the provider is the prefix.
 *  (The Claude subscription via the opencode-with-claude plugin still reports
 *  as `anthropic`.) Returns null when the id has no provider segment. */
export function providerOfModel(
  modelId: string | null | undefined,
): string | null {
  if (!modelId) return null;
  const slash = modelId.indexOf("/");
  return slash > 0 ? modelId.slice(0, slash) : null;
}

/** Severity bucket for a used-percentage. */
export function usageTone(pct: number): "primary" | "warning" | "destructive" {
  return pct >= 95 ? "destructive" : pct >= 80 ? "warning" : "primary";
}

/** "resets in 2h 14m" for windows under two days, else the reset date. */
export function formatResetsIn(
  resetsAt: number | null,
  now: number = Date.now(),
): string | null {
  if (resetsAt === null) return null;
  const ms = resetsAt - now;
  if (ms <= 0) return "resets now";
  if (ms >= 48 * 3_600_000) {
    const date = new Date(resetsAt).toLocaleDateString([], {
      month: "short",
      day: "numeric",
    });
    return `resets ${date}`;
  }
  const mins = Math.max(1, Math.round(ms / 60_000));
  const h = Math.floor(mins / 60);
  const m = mins % 60;
  return h === 0 ? `resets in ${m}m` : `resets in ${h}h ${m}m`;
}

/** "updated 3m ago" — `fetchedAt` 0 means the backend never fetched. */
export function formatUpdatedAgo(
  fetchedAt: number,
  now: number = Date.now(),
): string {
  if (!fetchedAt) return "never updated";
  const mins = Math.floor((now - fetchedAt) / 60_000);
  if (mins < 1) return "updated just now";
  if (mins < 60) return `updated ${mins}m ago`;
  const h = Math.floor(mins / 60);
  return h < 48 ? `updated ${h}h ago` : `updated ${Math.floor(h / 24)}d ago`;
}

/** Compact window label for the composer pill: "5-hour" → "5h", "Weekly" → "wk". */
export function shortWindowLabel(label: string): string {
  const l = label.toLowerCase().replace(/[()]/g, "");
  const span = /^(\d+)-(hour|minute|day)s?\s*(.*)$/.exec(l);
  if (span) return `${span[1]}${span[2][0]}${span[3] ? ` ${span[3]}` : ""}`;
  return l
    .replace("weekly", "wk")
    .replace("premium requests", "premium")
    .replace("extra usage", "extra");
}

import { describe, expect, it } from "vitest";
import {
  formatResetsIn,
  formatUpdatedAgo,
  providerOfModel,
  shortWindowLabel,
  usageTone,
} from "./usage";

const NOW = Date.UTC(2026, 8, 7, 12, 0, 0);
const MIN = 60_000;
const HOUR = 60 * MIN;

describe("providerOfModel", () => {
  it("takes the segment before the first slash", () => {
    expect(providerOfModel("anthropic/claude-opus-4-8")).toBe("anthropic");
    expect(providerOfModel("kimi-for-coding/k3")).toBe("kimi-for-coding");
    expect(providerOfModel("github-copilot/gpt-5")).toBe("github-copilot");
    expect(providerOfModel("openai/gpt-5/2026-01")).toBe("openai");
  });
  it("returns null without a provider segment", () => {
    expect(providerOfModel("gpt-5")).toBeNull();
    expect(providerOfModel("/x")).toBeNull();
    expect(providerOfModel("")).toBeNull();
    expect(providerOfModel(null)).toBeNull();
    expect(providerOfModel(undefined)).toBeNull();
  });
});

describe("usageTone", () => {
  it("buckets at 80 and 95", () => {
    expect(usageTone(0)).toBe("primary");
    expect(usageTone(79)).toBe("primary");
    expect(usageTone(80)).toBe("warning");
    expect(usageTone(94)).toBe("warning");
    expect(usageTone(95)).toBe("destructive");
    expect(usageTone(100)).toBe("destructive");
  });
});

describe("formatResetsIn", () => {
  it("is null for windows that never reset", () => {
    expect(formatResetsIn(null, NOW)).toBeNull();
  });
  it("formats hours and minutes under two days", () => {
    expect(formatResetsIn(NOW + 2 * HOUR + 14 * MIN, NOW)).toBe(
      "resets in 2h 14m",
    );
    expect(formatResetsIn(NOW + 14 * MIN, NOW)).toBe("resets in 14m");
    expect(formatResetsIn(NOW + 20_000, NOW)).toBe("resets in 1m");
    expect(formatResetsIn(NOW + 47 * HOUR, NOW)).toBe("resets in 47h 0m");
  });
  it("uses the date for multi-day windows", () => {
    const s = formatResetsIn(NOW + 4 * 24 * HOUR, NOW)!;
    expect(s.startsWith("resets ")).toBe(true);
    expect(s).not.toContain("resets in");
    expect(s).toMatch(/11/); // Sep 11
  });
  it("handles the past", () => {
    expect(formatResetsIn(NOW - 1, NOW)).toBe("resets now");
  });
});

describe("formatUpdatedAgo", () => {
  it("covers never / just now / minutes / hours / days", () => {
    expect(formatUpdatedAgo(0, NOW)).toBe("never updated");
    expect(formatUpdatedAgo(NOW - 30_000, NOW)).toBe("updated just now");
    expect(formatUpdatedAgo(NOW - 3 * MIN, NOW)).toBe("updated 3m ago");
    expect(formatUpdatedAgo(NOW - 5 * HOUR, NOW)).toBe("updated 5h ago");
    expect(formatUpdatedAgo(NOW - 3 * 24 * HOUR, NOW)).toBe("updated 3d ago");
  });
});

describe("shortWindowLabel", () => {
  it("compacts the known window labels", () => {
    expect(shortWindowLabel("5-hour")).toBe("5h");
    expect(shortWindowLabel("5-minute")).toBe("5m");
    expect(shortWindowLabel("Weekly")).toBe("wk");
    expect(shortWindowLabel("Weekly (Opus)")).toBe("wk opus");
    expect(shortWindowLabel("Premium requests")).toBe("premium");
    expect(shortWindowLabel("Extra usage")).toBe("extra");
    expect(shortWindowLabel("Quota")).toBe("quota");
  });
});

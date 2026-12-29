import { describe, expect, it } from "vitest";
import { resolveTridentState } from "./trident-status";

describe("resolveTridentState", () => {
  it("gives kernel errors and degraded links priority over mode", () => {
    expect(resolveTridentState("error: core exited", "healthy", "global")).toBe("error");
    expect(resolveTridentState("degraded: no healthy nodes", "degraded", "rule")).toBe("error");
    expect(resolveTridentState("running", "degraded", "direct")).toBe("error");
  });

  it("maps all three running modes", () => {
    expect(resolveTridentState("running", "healthy", "rule")).toBe("rule");
    expect(resolveTridentState("running", "healthy", "global")).toBe("global");
    expect(resolveTridentState("running", "healthy", "direct")).toBe("direct");
  });

  it("uses target mode while starting, stopping or recovering", () => {
    expect(resolveTridentState("starting", "unknown", "direct")).toBe("direct");
    expect(resolveTridentState("stopping", "unknown", "direct")).toBe("direct");
    expect(resolveTridentState("recovering: retry (attempt 1)", "unknown", "global")).toBe("global");
  });

  it("shows neutral grey only after the core is confirmed stopped", () => {
    expect(resolveTridentState("stopped", "degraded", "global")).toBe("stopped");
  });
});

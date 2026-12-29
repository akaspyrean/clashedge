import { describe, expect, it } from "vitest";
import { resolveTridentState } from "./trident-status";

describe("resolveTridentState", () => {
  it("gives kernel errors and degraded links priority over mode", () => {
    expect(resolveTridentState("error: core exited", "healthy", "global")).toBe("error");
    expect(resolveTridentState("degraded: no healthy nodes", "degraded", "rule")).toBe("error");
    expect(resolveTridentState("running", "degraded", "direct")).toBe("error");
  });

  it("maps all three running modes", () => {
    const takeover = {
      systemProxyRequired: true,
      systemProxyActive: true,
      tunRequired: false,
      tunActive: false,
    };
    expect(resolveTridentState("running", "healthy", "rule", takeover)).toBe("rule");
    expect(resolveTridentState("running", "healthy", "global", takeover)).toBe("global");
    expect(resolveTridentState("running", "healthy", "direct", takeover)).toBe("direct");
  });

  it("shows grey without active takeover and red when required takeover fails", () => {
    const disabled = {
      systemProxyRequired: false,
      systemProxyActive: false,
      tunRequired: false,
      tunActive: false,
    };
    const failed = { ...disabled, systemProxyRequired: true };
    expect(resolveTridentState("running", "healthy", "global", disabled)).toBe("stopped");
    expect(resolveTridentState("running", "healthy", "global", failed)).toBe("error");
  });

  it("reports takeover left behind after the core stops", () => {
    const residual = {
      systemProxyRequired: false,
      systemProxyActive: true,
      tunRequired: false,
      tunActive: false,
    };
    expect(resolveTridentState("stopped", "unknown", "rule", residual)).toBe("error");
  });

  it("shows grey until takeover starts, keeps mode while stopping, and red during recovery", () => {
    expect(resolveTridentState("starting", "unknown", "direct")).toBe("stopped");
    expect(
      resolveTridentState("stopping", "unknown", "direct", {
        systemProxyRequired: false,
        systemProxyActive: true,
        tunRequired: false,
        tunActive: false,
      }),
    ).toBe("direct");
    expect(resolveTridentState("recovering: retry (attempt 1)", "unknown", "global")).toBe("error");
  });

  it("shows neutral grey only after the core is confirmed stopped", () => {
    expect(resolveTridentState("stopped", "degraded", "global")).toBe("stopped");
  });
});

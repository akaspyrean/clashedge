import { describe, expect, it } from "vitest";
import { resolveLogoStatus } from "./logo-status";

describe("resolveLogoStatus", () => {
  it("gives kernel errors priority over degraded links and proxy mode", () => {
    expect(resolveLogoStatus("error: core exited", "degraded", "global")).toBe("error");
  });

  it("uses degraded state before a running proxy mode", () => {
    expect(resolveLogoStatus("running", "degraded", "direct")).toBe("degraded");
  });

  it("keeps stale degraded health from overriding stopped or transitional lifecycle states", () => {
    expect(resolveLogoStatus("stopped", "degraded", "global")).toBe("stopped");
    expect(resolveLogoStatus("starting", "degraded", "direct")).toBe("direct");
    expect(resolveLogoStatus("recovering: retry", "degraded", "global")).toBe("global");
  });

  it("maps all running modes and uses target mode while starting or recovering", () => {
    expect(resolveLogoStatus("running", "healthy", "rule")).toBe("rule");
    expect(resolveLogoStatus("running", "healthy", "global")).toBe("global");
    expect(resolveLogoStatus("starting", "unknown", "direct")).toBe("direct");
    expect(resolveLogoStatus("recovering: restart (attempt 1)", "unknown", "direct")).toBe("direct");
  });

  it("keeps stopped and stopping static", () => {
    expect(resolveLogoStatus("stopped", "unknown", "global")).toBe("stopped");
    expect(resolveLogoStatus("stopping", "unknown", "rule")).toBe("stopped");
  });
});

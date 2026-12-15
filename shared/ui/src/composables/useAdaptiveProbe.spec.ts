import { afterEach, describe, expect, it, vi } from "vitest";
import { defineComponent, h, nextTick, ref } from "vue";
import { mountApp } from "@/test/harness";
import { useAdaptiveProbe } from "./useAdaptiveProbe";

function mountProbe(options: {
  node: () => string | null;
  enabled: () => boolean;
  intervalSec?: (node: string) => number;
  ageMs?: (node: string) => number;
  probe: (node: string) => Promise<void>;
}) {
  mountApp(
    defineComponent({
      setup() {
        useAdaptiveProbe({
          ...options,
          intervalSec: options.intervalSec ?? (() => 30),
          ageMs: options.ageMs ?? (() => Infinity),
          setTimer: (fn, ms) => setTimeout(fn, ms),
          clearTimer: (handle) => clearTimeout(handle),
        });
        return () => h("div");
      },
    }),
  );
}

describe("useAdaptiveProbe", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("probes when due and then waits the full recommended interval", async () => {
    vi.useFakeTimers();
    const probe = vi.fn(async () => {});
    mountProbe({ node: () => "A", enabled: () => true, probe });

    await vi.advanceTimersByTimeAsync(0);
    expect(probe).toHaveBeenCalledTimes(1);
    expect(probe).toHaveBeenCalledWith("A");

    await vi.advanceTimersByTimeAsync(29_999);
    expect(probe).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(probe).toHaveBeenCalledTimes(2);
  });

  it("does not spin when a probe fails without updating the sample age", async () => {
    vi.useFakeTimers();
    const probe = vi.fn(async () => {});
    // age stays Infinity: recomputing "due" after the probe would fire at 0ms.
    mountProbe({ node: () => "A", enabled: () => true, ageMs: () => Infinity, probe });

    await vi.advanceTimersByTimeAsync(0);
    expect(probe).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(probe).toHaveBeenCalledTimes(1);
  });

  it("cancels the pending probe when disabled and follows a node change", async () => {
    vi.useFakeTimers();
    const probe = vi.fn(async () => {});
    const node = ref<string | null>("A");
    const enabled = ref(true);
    mountProbe({ node: () => node.value, enabled: () => enabled.value, probe });

    enabled.value = false;
    await nextTick();
    await vi.advanceTimersByTimeAsync(0);
    expect(probe).not.toHaveBeenCalled();

    enabled.value = true;
    node.value = "B";
    await nextTick();
    await vi.advanceTimersByTimeAsync(0);
    expect(probe).toHaveBeenCalledTimes(1);
    expect(probe).toHaveBeenCalledWith("B");
  });
});

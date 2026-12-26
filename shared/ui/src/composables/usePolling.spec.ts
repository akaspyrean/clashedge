import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defineComponent, h } from "vue";
import { mountApp } from "@/test/harness";
import { usePolling } from "./usePolling";

describe("usePolling visibility", () => {
  let hidden = false;

  beforeEach(() => {
    hidden = false;
    vi.useFakeTimers();
    Object.defineProperty(document, "hidden", {
      configurable: true,
      get: () => hidden,
    });
  });

  afterEach(() => {
    vi.useRealTimers();
    Object.defineProperty(document, "hidden", {
      configurable: true,
      value: false,
    });
  });

  it("stops scheduled polling while hidden and resumes immediately when visible", async () => {
    const task = vi.fn(async () => {});
    const wrapper = mountApp(
      defineComponent({
        setup() {
          usePolling(task, () => 1_000, {
            maxBackoff: 1_000,
            backoffMultiplier: 1,
          });
          return () => h("div");
        },
      }),
    );

    try {
      await vi.advanceTimersByTimeAsync(0);
      expect(task).toHaveBeenCalledTimes(1);

      hidden = true;
      document.dispatchEvent(new Event("visibilitychange"));
      await vi.advanceTimersByTimeAsync(30_000);
      expect(task).toHaveBeenCalledTimes(1);

      hidden = false;
      document.dispatchEvent(new Event("visibilitychange"));
      await vi.advanceTimersByTimeAsync(0);
      expect(task).toHaveBeenCalledTimes(2);
      await vi.advanceTimersByTimeAsync(999);
      expect(task).toHaveBeenCalledTimes(2);
      await vi.advanceTimersByTimeAsync(1);
      expect(task).toHaveBeenCalledTimes(3);
    } finally {
      wrapper.unmount();
    }
  });
});

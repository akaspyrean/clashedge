
import { onUnmounted, watch } from "vue";

export interface AdaptiveProbeOptions {
  node: () => string | null | undefined;
  enabled: () => boolean;
  intervalSec: (node: string) => number;
  ageMs: (node: string) => number;
  probe: (node: string) => Promise<void>;
  setTimer?: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  clearTimer?: (handle: ReturnType<typeof setTimeout>) => void;
}

export function useAdaptiveProbe(options: AdaptiveProbeOptions) {
  const setTimer = options.setTimer ?? setTimeout;
  const clearTimer = options.clearTimer ?? clearTimeout;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let running = false;

  function cancel() {
    if (timer !== null) {
      clearTimer(timer);
      timer = null;
    }
  }

  function intervalMs(node: string): number {
    // 30s 下限：异常节点的快速探测也不能变成高频请求。
    return Math.max(30, options.intervalSec(node)) * 1000;
  }

  function schedule(waitMs?: number) {
    cancel();
    if (!options.enabled()) return;
    const node = options.node();
    if (!node) return;
    const wait = waitMs ?? Math.max(0, intervalMs(node) - options.ageMs(node));
    timer = setTimer(() => {
      timer = null;
      void tick();
    }, wait);
  }

  async function tick() {
    const node = options.node();
    if (!options.enabled() || !node) {
      schedule();
      return;
    }
    if (!running) {
      running = true;
      try {
        await options.probe(node);
      } finally {
        running = false;
      }
    }
    schedule(intervalMs(node));
  }

  watch(() => [options.node(), options.enabled()] as const, () => schedule(), {
    immediate: true,
  });
  onUnmounted(cancel);

  return { schedule, cancel };
}

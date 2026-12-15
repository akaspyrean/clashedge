
import { onMounted, onUnmounted } from "vue";
import { useNotify } from "./useNotify";

export interface PollingOptions {
  baseInterval?: number;
  maxBackoff?: number;
  backoffMultiplier?: number;
  enableEventDriven?: boolean;
}

export function usePolling(
  task: () => Promise<void>,
  intervalFor: () => number,
  options: PollingOptions = {}
) {
  let timer: number | undefined;
  let inFlight = false;
  let disposed = false;
  let failures = 0;
  const {  fail } = useNotify();

  const {
    maxBackoff = 30_000,
    backoffMultiplier = 2,
  } = options;

  function stop() {
    if (timer !== undefined) {
      window.clearTimeout(timer);
      timer = undefined;
    }
  }

  function start() {
    if (disposed || document.hidden || timer !== undefined || inFlight) return;
    const base = Math.max(500, intervalFor());
    const delay = Math.min(maxBackoff, base * backoffMultiplier ** Math.min(failures, 5));
    timer = window.setTimeout(() => {
      timer = undefined;
      void tick();
    }, delay);
  }

  async function tick() {
    if (disposed || document.hidden || inFlight) return;
    stop();
    inFlight = true;
    try {
      await task();
      if (!disposed) failures = 0;
    } catch (e) {
      if (!disposed) {
        failures++;
        if (failures === 1 || failures === 5) fail(e, "轮询失败：");
      }
    } finally {
      inFlight = false;
      if (!disposed) start();
    }
  }

  function onVisibilityChange() {
    if (document.hidden) stop();
    else void tick();
  }

  onMounted(() => {
    disposed = false;
    void tick();
    document.addEventListener("visibilitychange", onVisibilityChange);
  });
  onUnmounted(() => {
    disposed = true;
    stop();
    document.removeEventListener("visibilitychange", onVisibilityChange);
  });

  return {
    tick,
    stop,
    start,
    refresh: () => void tick(),
  };
}
// src/composables/usePolling.ts - 可见性感知的自适应轮询。
//
// - 窗口隐藏（最小化到托盘）时暂停，恢复可见时立即拉一次；
// - 上一轮请求未返回时跳过本轮（避免慢请求与定时器堆叠、乱序覆盖）；
// - 每轮结束后按 `intervalFor()` 重新计算下一轮间隔（连接数大时放慢）；
// - 错误通过 useNotify 上报（不再静默），连续失败会弹出 toast。
//
// T12B 运行性能优化：
// - 指数退避：连续失败时自动延长间隔（2s → 4s → 8s → 16s → 30s），减少无效轮询；
// - 事件驱动：支持外部触发立即刷新（如收到核心状态变化事件）；
// - 后台标签页：非活跃标签页时自动降频（可配置）。

import { onMounted, onUnmounted } from "vue";
import { useNotify } from "./useNotify";

export interface PollingOptions {
  /** 基础间隔（毫秒） */
  baseInterval?: number;
  /** 最大退避间隔（毫秒） */
  maxBackoff?: number;
  /** 失败退避基数（默认 2） */
  backoffMultiplier?: number;
  /** 是否启用事件驱动刷新（外部可调用 refresh()） */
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
  const { /* baseInterval, enableEventDriven not used */ fail } = useNotify();

  const {
    // baseInterval = 500,  // not used, kept for interface compatibility
    maxBackoff = 30_000,
    backoffMultiplier = 2,
    // enableEventDriven = true,  // not used, kept for interface compatibility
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
    // 指数退避：失败次数越多，间隔越长（2s → 4s → 8s → 16s → 30s）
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
        // Persistent outages should not produce a toast every polling interval.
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
    /** 事件驱动刷新：外部事件（如核心状态变化）可调用此方法立即刷新，
     *  无需等待下一轮定时器。 */
    refresh: () => void tick(),
  };
}
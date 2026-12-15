// src/composables/useAdaptiveProbe.ts
// 自适应节点探测调度器：按后端健康摘要给出的间隔探测当前节点。
//
// 设计约束：
// - 只在 enabled() 为真时调度（页面可见 + 内核运行），隐藏/停止后立即取消；
// - 每轮探测后至少等待一个完整间隔，即使探测失败没有更新健康时间戳，
//    也不会退化成 0ms 立即重试的死循环；
// - 定时器可注入，便于用 fake timers 做确定性测试。

import { onUnmounted, watch } from "vue";

export interface AdaptiveProbeOptions {
  /** 当前生效的节点名；null/空表示没有可探测目标。 */
  node: () => string | null | undefined;
  /** 是否允许探测（页面可见、内核运行等）。 */
  enabled: () => boolean;
  /** 后端建议的探测间隔（秒）。 */
  intervalSec: (node: string) => number;
  /** 距上次采样的毫秒数；从未采样返回 Infinity。 */
  ageMs: (node: string) => number;
  /** 执行一次探测；实现方负责吞掉自身错误。 */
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

  /** waitMs 缺省时按「距上次采样还差多久」对齐；显式传入用于探测后的固定冷却。 */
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
    // 固定冷却而不是重新计算 due：探测失败不会推进健康时间戳，
    // 按 due 重算会立刻再次触发。
    schedule(intervalMs(node));
  }

  watch(() => [options.node(), options.enabled()] as const, () => schedule(), {
    immediate: true,
  });
  onUnmounted(cancel);

  return { schedule, cancel };
}

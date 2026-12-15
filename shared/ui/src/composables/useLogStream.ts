// src/composables/useLogStream.ts - 日志页的数据层：事件监听、环形缓冲、自动跟随、可见性暂停。
//
// 后端 core::logs 连接控制器 SSE，逐行转发 `log-line` 事件。本 composable 必须在组件 setup
// 内调用：挂载时启动流、卸载时停止，保证不残留后台连接。

import { computed, markRaw, onMounted, onUnmounted, ref, watch } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { logsApi } from "@/api/logs";
import { maskUrlsInText } from "@/utils/format";

export interface LogEntry {
  id: number;
  time: string;
  level: string;
  message: string;
}

export interface LogLinePayload {
  level?: string;
  message?: string;
  batch?: Array<{ level: string; message: string }>;
}

function clock(d = new Date()): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

export const MAX_LOG_LINES = 500;

export function levelClass(level: string): string {
  return level === "error"
    ? "lv-error"
    : level === "warning"
      ? "lv-warning"
      : level === "debug"
        ? "lv-debug"
        : "lv-info";
}

function countableLevel(raw: string): "debug" | "info" | "warning" | "error" {
  return raw === "error" || raw === "warning" || raw === "debug" ? raw : "info";
}

function isAtBottom(el: HTMLElement): boolean {
  return el.scrollTop + el.clientHeight >= el.scrollHeight - 8;
}

export function useLogStream() {
  const entries = ref<LogEntry[]>([]);
  const connected = ref(false);
  const connecting = ref(false);
  const errorMsg = ref("");
  const listEl = ref<HTMLElement | null>(null);
  const follow = ref(true);
  const paused = ref(false);
  const pending: LogEntry[] = [];
  const atBottom = ref(true);

  const counts = ref<Record<string, number>>({ debug: 0, info: 0, warning: 0, error: 0 });

  let idSeq = 0;
  let pausedByHidden = false;
  let unlisteners: UnlistenFn[] = [];
  // 连接代际：每次发起新的 connect() 都递增，旧连接的迟到事件（尤其是 log-error）
  // 不得覆盖新连接的 connected / errorMsg 状态（“旧连接不能覆盖新连接状态”）。
  let connectGeneration = 0;

  const statusKey = computed(() =>
    connected.value ? "logs.connected" : errorMsg.value ? "logs.disconnected" : "logs.waiting",
  );

  function scrollToBottom() {
    const el = listEl.value;
    if (el) el.scrollTop = el.scrollHeight;
  }

  function append(list: LogEntry[]) {
    const arr = entries.value;
    for (const e of list) markRaw(e);
    arr.push(...list);
    if (arr.length > MAX_LOG_LINES) {
      const removed = arr.splice(0, arr.length - MAX_LOG_LINES);
      for (const e of removed) {
        const lvl = countableLevel(e.level);
        counts.value[lvl] = Math.max(0, (counts.value[lvl] ?? 0) - 1);
      }
    }
    for (const e of list) {
      const lvl = countableLevel(e.level);
      counts.value[lvl] = (counts.value[lvl] ?? 0) + 1;
    }
    requestAnimationFrame(() => {
      const el = listEl.value;
      if (el && follow.value && atBottom.value) el.scrollTop = el.scrollHeight;
    });
  }

  function push(level: string, message: string) {
    const entry: LogEntry = { id: idSeq++, time: clock(), level, message: maskUrlsInText(message) };
    if (paused.value) {
      pending.push(entry);
      if (pending.length > MAX_LOG_LINES) pending.splice(0, pending.length - MAX_LOG_LINES);
      return;
    }
    append([entry]);
  }

  function pause() {
    paused.value = true;
  }

  function resume() {
    paused.value = false;
    if (pending.length) append(pending.splice(0, pending.length));
  }

  function onScroll() {
    const el = listEl.value;
    if (el) atBottom.value = isAtBottom(el);
  }

  function jumpToLatest() {
    atBottom.value = true;
    scrollToBottom();
  }

  watch(follow, (v) => {
    if (v) scrollToBottom();
  });

  function clear() {
    entries.value = [];
    pending.length = 0;
    counts.value = { debug: 0, info: 0, warning: 0, error: 0 };
  }

  async function connect() {
    if (connected.value || connecting.value) return;
    connecting.value = true;
    errorMsg.value = "";
    const generation = ++connectGeneration;
    try {
      await logsApi.stop();
      await logsApi.start();
      if (generation !== connectGeneration) return;
    } catch (e) {
      if (generation === connectGeneration) {
        errorMsg.value = String(e);
        connected.value = false;
      }
      connecting.value = false;
      return;
    }
    connecting.value = false;
  }

  function onVisibilityChange() {
    if (document.hidden) {
      if (connected.value || connecting.value) {
        pausedByHidden = true;
        void logsApi.stop().catch(() => {});
        connected.value = false;
        connecting.value = false;
      }
    } else if (pausedByHidden) {
      pausedByHidden = false;
      void connect();
    }
  }

  onMounted(async () => {
    document.addEventListener("visibilitychange", onVisibilityChange);
    unlisteners.push(
      await listen<LogLinePayload>("log-line", (ev) => {
          if (connectGeneration === 0) return;
          connected.value = true;
          errorMsg.value = "";
          if (ev.payload.batch) {
            const entries = ev.payload.batch.map((e) => ({
              id: idSeq++,
              time: clock(),
              level: e.level,
              message: maskUrlsInText(e.message),
            }));
            append(entries);
          } else {
            push(ev.payload.level ?? "info", ev.payload.message ?? "");
          }
        }),
      await listen("log-connected", () => {
        if (connectGeneration === 0) return;
        connected.value = true;
        errorMsg.value = "";
      }),
      await listen<{ error: string }>("log-error", (ev) => {
        if (connectGeneration === 0) return;
        connected.value = false;
        errorMsg.value = ev.payload.error;
      }),
    );
    await connect();
  });

  onUnmounted(() => {
    document.removeEventListener("visibilitychange", onVisibilityChange);
    unlisteners.forEach((u) => u());
    unlisteners = [];
    void logsApi.stop().catch(() => {});
    connected.value = false;
    connecting.value = false;
    errorMsg.value = "";
    pending.length = 0;
  });

  return {
    entries,
    connected,
    connecting,
    errorMsg,
    listEl,
    follow,
    paused,
    atBottom,
    statusKey,
    counts,
    connect,
    clear,
    pause,
    resume,
    onScroll,
    jumpToLatest,
  };
}
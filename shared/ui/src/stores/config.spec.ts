import { beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import { setActivePinia, createPinia } from "pinia";
import { useConfigStore } from "@/stores/config";
import type { ClashConfig } from "@/api/config";

function baseConfig(): ClashConfig {
  return {
    "mixed-port": 7890,
    "allow-lan": false,
    "log-level": "info",
    ipv6: false,
    "geodata-mode": "manual",
    "geo-auto-update": false,
    "auto-update-subscription": true,
    "find-process-mode": "off",
    mode: "rule",
    profile: "DIRECT",
    "system-proxy": false,
    "kill-switch": true,
    "external-controller": "127.0.0.1:9090",
    secret: "********",
    tun: {
      enable: false,
      stack: "gvisor",
      "auto-route": true,
      "auto-detect-interface": true,
      "interface-name": null,
    },
    dns: {
      enable: false,
      listen: "0.0.0.0:1053",
      ipv6: false,
      "enhanced-mode": "fake-ip",
      "fake-ip-range": "198.18.0.1/16",
      "fake-ip-filter": [],
      "default-nameserver": [],
      nameserver: [],
    },
    advanced: {
      "geoip-url": "",
      "geosite-url": "",
      "tcp-concurrent": false,
      "unified-delay": false,
    },
    "auto-check-update": true,
    sniffer: false,
    "per-app": { mode: "off", packages: [] },
    locale: "zh-CN",
    "rule-providers": {},
  };
}

function primeStore(store: ReturnType<typeof useConfigStore>, cfg: ClashConfig) {
  store.config = JSON.parse(JSON.stringify(cfg));
  store.baseline = JSON.parse(JSON.stringify(cfg));
}

describe("config store / diffFromBaseline (深比较)", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    invokeMock.mockReset();
  });

  it("load 后 baseline 与 config 内容相同 → diff 为空", () => {
    const store = useConfigStore();
    primeStore(store, baseConfig());

    const diff = store.diffFromBaseline();
    expect(Object.keys(diff)).toHaveLength(0);
  });

  it("改一个 primitive 字段 → 只该键进 diff（不污染嵌套对象）", () => {
    const store = useConfigStore();
    primeStore(store, baseConfig());

    if (store.config) store.config["mixed-port"] = 7891;

    const diff = store.diffFromBaseline();
    expect(Object.keys(diff)).toEqual(["mixed-port"]);
    expect(diff["mixed-port"]).toBe(7891);
  });

  it("改 tun.enable → 只 tun 进 diff，dns 不进", () => {
    const store = useConfigStore();
    primeStore(store, baseConfig());

    if (store.config && store.config.tun) store.config.tun.enable = true;

    const diff = store.diffFromBaseline();
    expect(Object.keys(diff)).toEqual(["tun"]);
    expect((diff.tun as { enable: boolean }).enable).toBe(true);
  });

  it("未改 tun 内容时 tun 不进 diff（核心回归：浅引用比较会让 tun 恒进 diff）",
    () => {
    const store = useConfigStore();
    primeStore(store, baseConfig());

    if (store.config) store.config["allow-lan"] = true;

    const diff = store.diffFromBaseline();
    // 必须只有 allow-lan，tun/dns 等嵌套对象不能因引用比较被误判为已修改
    expect(Object.keys(diff)).toEqual(["allow-lan"]);
    expect(diff.tun).toBeUndefined();
    expect(diff.dns).toBeUndefined();
  });

  it("把 tun 改回原值后 tun 不进 diff（深比较感知内容相同）", () => {
    const store = useConfigStore();
    primeStore(store, baseConfig());

    if (store.config && store.config.tun) {
      store.config.tun.enable = true;
      store.config.tun.enable = false;
    }

    const diff = store.diffFromBaseline();
    expect(diff.tun).toBeUndefined();
  });

  it("save() 无 diff 时不调 updateFields", async () => {
    const store = useConfigStore();
    primeStore(store, baseConfig());

    invokeMock.mockClear();
    await store.save();
    expect(invokeMock).not.toHaveBeenCalled();
  });
});

describe("config store / degraded mode (P0 损坏配置降级提示)", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    invokeMock.mockReset();
  });

  it("loadDegradedInfo 拉取降级状态与备份路径", async () => {
    const store = useConfigStore();
    invokeMock.mockResolvedValueOnce({
      degraded: true,
      backup_file: "C:\\data\\config.yaml.corrupt-1700000000.bak",
      message: "config.yaml is corrupted",
    });

    const degraded = await store.loadDegradedInfo();

    expect(degraded).toBe(true);
    expect(store.degraded).toBe(true);
    expect(store.degradedBackupFile).toBe(
      "C:\\data\\config.yaml.corrupt-1700000000.bak",
    );
    expect(invokeMock).toHaveBeenCalledWith("get_config_degraded");
  });

  it("非降级时 loadDegradedInfo 清空降级状态", async () => {
    const store = useConfigStore();
    store.degraded = true;
    store.degradedBackupFile = "old";
    invokeMock.mockResolvedValueOnce({
      degraded: false,
      backup_file: null,
      message: "",
    });

    await store.loadDegradedInfo();

    expect(store.degraded).toBe(false);
    expect(store.degradedBackupFile).toBeNull();
  });

  it("降级模式且未确认时 save() 仍调用后端，由后端兜底拦截（acknowledge=false）",
    async () => {
      const store = useConfigStore();
      primeStore(store, baseConfig());
      store.degraded = true;
      if (store.config) store.config["mixed-port"] = 7892;

      invokeMock
        .mockResolvedValueOnce(undefined)
        .mockResolvedValueOnce(baseConfig());

      await store.save();

      const [cmd, args] = invokeMock.mock.calls[0] as [string, Record<string, unknown>];
      expect(cmd).toBe("update_config_fields");
      expect(args.acknowledgeCorruptConfig).toBe(false);
    });

  it("降级模式且已确认时 save() 传递 acknowledge=true", async () => {
    const store = useConfigStore();
    primeStore(store, baseConfig());
    store.degraded = true;
    if (store.config) store.config["mixed-port"] = 7893;

    invokeMock
      .mockResolvedValueOnce(undefined)
      .mockResolvedValueOnce(baseConfig());

    await store.save(true);

    const [cmd, args] = invokeMock.mock.calls[0] as [string, Record<string, unknown>];
    expect(cmd).toBe("update_config_fields");
    expect(args.acknowledgeCorruptConfig).toBe(true);
  });
});


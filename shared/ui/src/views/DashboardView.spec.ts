import { beforeEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import { createPinia, setActivePinia } from "pinia";
import { testI18n } from "@/test/harness";
import DashboardView from "@/views/DashboardView.vue";
import { useConfigStore } from "@/stores/config";
import type { ClashConfig } from "@/api/config";

function baseConfig(extra: Partial<Record<string, unknown>> = {}): ClashConfig {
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
    tun: { enable: false, stack: "gvisor", "auto-route": true, "auto-detect-interface": true, "interface-name": null },
    dns: { enable: false, listen: "0.0.0.0:1053", ipv6: false, "enhanced-mode": "fake-ip", "fake-ip-range": "198.18.0.1/16", "fake-ip-filter": [], "default-nameserver": [], nameserver: [] },
    advanced: { "geoip-url": "", "geosite-url": "", "tcp-concurrent": false, "unified-delay": false },
    "auto-check-update": true,
    sniffer: false,
    "per-app": { mode: "off", packages: [] },
    locale: "zh-CN",
    "rule-providers": {},
    ...extra,
  };
}

function mockBackendSystemProxy(v: boolean) {
  invokeMock.mockImplementation((cmd: string) => {
    if (cmd === "get_config") return Promise.resolve(baseConfig({ "system-proxy": v }));
    if (cmd === "get_status") return Promise.resolve({ running: true, status: "running", version: null });
    if (cmd === "get_proxy_groups") return Promise.resolve([{ name: "GLOBAL", type: "Selector", now: "DIRECT", all: ["DIRECT"] }]);
    if (cmd === "set_system_proxy") return Promise.resolve(null);
    return Promise.resolve(undefined);
  });
}

const mountOptions = {
  global: {
    plugins: [testI18n()],
    mocks: { $t: (k: string) => k },
  },
};

describe("Dashboard system-proxy ↔ 后端状态联动", () => {
  beforeEach(async () => {
    setActivePinia(createPinia());
    invokeMock.mockReset();
    mockBackendSystemProxy(false);
    await useConfigStore().load();
  });

  it("打开页面后开关反映后端真实状态", async () => {
    mockBackendSystemProxy(false);
    const wrapper = mount(DashboardView, mountOptions);
    await flushPromises();
    expect(invokeMock).toHaveBeenCalledWith("get_status");
    const cfg = useConfigStore();
    expect(cfg.systemProxy).toBe(false);
    const input = wrapper.find(".set-row input[type=checkbox]").element as HTMLInputElement;
    expect(input.checked).toBe(false);
  });

  it("模拟托盘第一次开启 → load 后 store 与开关 UI 都切换到开", async () => {
    mockBackendSystemProxy(false);
    const wrapper = mount(DashboardView, mountOptions);
    await flushPromises();
    const cfg = useConfigStore();

    mockBackendSystemProxy(true);
    await cfg.load();
    await flushPromises();
    expect(cfg.systemProxy).toBe(true);
    const input = wrapper.find(".set-row input[type=checkbox]").element as HTMLInputElement;
    expect(input.checked).toBe(true);
  });

  it("模拟托盘第二次关闭 → load 后 store 与开关 UI 都切回关（第二次刷新不失效）", async () => {
    mockBackendSystemProxy(true);
    const wrapper = mount(DashboardView, mountOptions);
    await flushPromises();
    const cfg = useConfigStore();
    await cfg.load();
    expect(cfg.systemProxy).toBe(true);

    mockBackendSystemProxy(false);
    await cfg.load();
    await flushPromises();
    expect(cfg.systemProxy).toBe(false);
    const input = wrapper.find(".set-row input[type=checkbox]").element as HTMLInputElement;
    expect(input.checked).toBe(false);
  });

  it("用户点击开关 → set_system_proxy 调用，且本地 store 立即同步", async () => {
    let systemProxy = false;
    invokeMock.mockImplementation((cmd: string, args?: { enable?: boolean }) => {
      if (cmd === "get_config") return Promise.resolve(baseConfig({ "system-proxy": systemProxy }));
      if (cmd === "get_status") return Promise.resolve({ running: true, status: "running", system_proxy_active: systemProxy });
      if (cmd === "set_system_proxy") {
        systemProxy = Boolean(args?.enable);
        return Promise.resolve(null);
      }
      return Promise.resolve(undefined);
    });
    const wrapper = mount(DashboardView, mountOptions);
    await flushPromises();

    await wrapper.find(".set-row input[type=checkbox]").setValue(true);
    await flushPromises();
    expect(invokeMock).toHaveBeenCalledWith("set_system_proxy", { enable: true });
    const cfg = useConfigStore();
    expect(cfg.systemProxy).toBe(true);
  });
});
describe("Dashboard 状态核心 / 模式 / 快捷切换", () => {
  const groups = [
    { name: "扶梯出行", type: "Selector", now: "人工优选", all: ["人工优选", "自动优选", "DIRECT"] },
    { name: "人工优选", type: "Selector", now: "HK 01", all: ["DIRECT", "HK 01", "JP 01"] },
    { name: "自动优选", type: "URLTest", now: "JP 01", all: ["HK 01", "JP 01"] },
    { name: "GLOBAL", type: "Selector", now: "DIRECT", all: ["DIRECT"] },
  ];

  function mockBackend(opts: { running: boolean; systemProxy?: boolean; systemProxyActive?: boolean; tun?: boolean; tunActive?: boolean; link?: string; status?: string; vpnSupported?: boolean; vpnRunning?: boolean }) {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "get_config") {
        const c = baseConfig({ "system-proxy": opts.systemProxy ?? false });
        c.tun.enable = opts.tun ?? false;
        return Promise.resolve(c);
      }
       if (cmd === "get_status") return Promise.resolve({ running: opts.running, status: opts.status ?? (opts.running ? "running" : "stopped"), version: "v1.19.2", link: opts.link ?? "unknown", vpn_supported: opts.vpnSupported ?? false, vpn_running: opts.vpnRunning ?? false, system_proxy_active: opts.systemProxyActive ?? opts.systemProxy ?? false, tun_active: opts.tunActive ?? opts.tun ?? false });
      if (cmd === "get_proxy_groups") return Promise.resolve(groups);
      return Promise.resolve(undefined);
    });
  }

  async function mountDashboard(opts: Parameters<typeof mockBackend>[0]) {
    setActivePinia(createPinia());
    invokeMock.mockReset();
    mockBackend(opts);
    await useConfigStore().load();
    const { useCoreStore } = await import("@/stores/core");
    await useCoreStore().refresh();
    const w = mount(DashboardView, mountOptions);
    await flushPromises();
    return w;
  }

  it("核心运行且系统代理开启 → 显示「已连接」", async () => {
    const w = await mountDashboard({ running: true, systemProxy: true });
    expect(w.find('[role="status"]').text()).toBe("ui.core.running");
    expect(w.find(".ce-core__button").classes()).toContain("is-running");
  });

  it("核心运行但系统代理与 TUN 都关闭 → 如实说明尚未接管流量", async () => {
    const w = await mountDashboard({ running: true });
    expect(w.find('[role="status"]').text()).toBe("dashboard.status_idle");
    expect(w.find(".ce-core__button").classes()).toContain("is-running");
    expect(w.find('[role="status"]').classes()).toContain("is-idle");
  });

  it("核心与系统代理都开启但链路巡检判定失活 → 显示降级而不是已连接", async () => {
    const w = await mountDashboard({ running: true, systemProxy: true, link: "degraded" });
    const label = w.find('[role="status"]');
    expect(w.find('[role="alert"]').text()).toBe("dashboard.status_link_degraded");
    expect(label.classes()).toContain("is-error");
    expect(w.find(".ce-core__button").attributes("aria-label")).toBe("ui.core.aria_stop");
  });

  it("接管失败显示异常，但首页主按钮仍停止正在运行的核心", async () => {
    const w = await mountDashboard({ running: true, systemProxy: true, systemProxyActive: false });
    expect(w.find('[role="status"]').classes()).toContain("is-error");
    expect(w.find(".ce-core__button").classes()).toContain("is-error");
    expect(w.find(".ce-core__button").attributes("aria-label")).toBe("ui.core.aria_stop");
    await w.find(".ce-core__button").trigger("click");
    await flushPromises();
    expect(invokeMock).toHaveBeenCalledWith("stop_core");
  });

  it("后台自愈重启（running=false, status=starting）→ 仍显示启动中且按钮禁用", async () => {
    const w = await mountDashboard({ running: false, status: "starting" });
    expect(w.find(".ce-core").attributes("data-state")).toBe("starting");
    expect(w.find(".ce-core__button").attributes("disabled")).toBeDefined();
  });

  it("VPN 通道（Android/iOS）：隐藏系统代理与 TUN 开关，VPN 运行即已连接", async () => {
    const w = await mountDashboard({ running: true, vpnSupported: true, vpnRunning: true });
    expect(w.findAll(".set-row input[type=checkbox]")).toHaveLength(0);
    expect(w.find(".vpn-hint").exists()).toBe(true);
    expect(w.find('[role="status"]').text()).toBe("ui.core.running");
  });

  it("核心停止时主按钮启动核心；运行时停止核心", async () => {
    const stopped = await mountDashboard({ running: false });
    await stopped.find(".ce-core__button").trigger("click");
    await flushPromises();
    expect(invokeMock).toHaveBeenCalledWith("start_core");

    const running = await mountDashboard({ running: true, systemProxy: true });
    await running.find(".ce-core__button").trigger("click");
    await flushPromises();
    expect(invokeMock).toHaveBeenCalledWith("stop_core");
  });

  it("核心状态查询失败时不根据陈旧状态启动或停止核心", async () => {
    const w = await mountDashboard({ running: true, systemProxy: true });
    const { useCoreStore } = await import("@/stores/core");
    useCoreStore().statusAvailable = false;
    await flushPromises();

    const button = w.find(".ce-core__button");
    expect(button.attributes("disabled")).toBeDefined();
    expect(button.attributes("aria-label")).toBe("ui.core.aria_status_unavailable");
    expect(w.find('[role="alert"]').text()).toBe("dashboard.status_unavailable");
    const retry = w.findAll("button").find((item) => item.text() === "dashboard.retry_status");
    expect(retry).toBeDefined();
    await button.trigger("click");
    await flushPromises();
    expect(invokeMock).not.toHaveBeenCalledWith("stop_core");
    await retry!.trigger("click");
    await flushPromises();
    expect(useCoreStore().statusAvailable).toBe(true);
  });

  it("代理模式分段控件：展示当前模式并支持快速切换", async () => {
    const w = await mountDashboard({ running: true, systemProxy: true });
    const radios = w.findAll('[role="radio"]');
    expect(radios).toHaveLength(3);
    expect(radios[0].attributes("aria-checked")).toBe("true");
    await radios[1].trigger("click");
    await flushPromises();
    expect(invokeMock).toHaveBeenCalledWith("set_proxy_mode", { mode: "global" });
    expect(w.find(".ce-core__button").classes()).toContain("is-running");
  });

  it("TUN 开关复用同一 set_tun_mode 动作", async () => {
    const w = await mountDashboard({ running: true, systemProxy: true });
    const switches = w.findAll(".set-row input[type=checkbox]");
    expect(switches).toHaveLength(2);
    await switches[1].setValue(true);
    await flushPromises();
    expect(invokeMock).toHaveBeenCalledWith("set_tun_mode", { enable: true });
  });

  it("更新状态合并入核心卡片：无标题，仅两行状态", async () => {
    const w = await mountDashboard({ running: true, systemProxy: true });
    const coreCard = w.find(".core-card");
    expect(coreCard.exists()).toBe(true);
    const autoupdateList = coreCard.find(".autoupdate-list");
    expect(autoupdateList.exists()).toBe(true);
    expect(coreCard.find("h3").exists()).toBe(false);
    expect(autoupdateList.findAll(".autoupdate-row")).toHaveLength(2);
  });
});

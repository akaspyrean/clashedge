import { beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));
const confirmMock = vi.fn();
vi.mock("@/composables/useConfirm", () => ({
  useConfirm: () => confirmMock,
}));

import { flushPromises } from "@vue/test-utils";
import { freshPinia, mountApp } from "@/test/harness";
import ProxyTab from "./ProxyTab.vue";
import type { ClashConfig } from "@/api/config";
import { useConfigStore } from "@/stores/config";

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
    tun: { enable: false, stack: "gvisor", "auto-route": true, "auto-detect-interface": true, "interface-name": null },
    dns: { enable: false, listen: "0.0.0.0:1053", ipv6: false, "enhanced-mode": "fake-ip", "fake-ip-range": "198.18.0.1/16", "fake-ip-filter": [], "default-nameserver": [], nameserver: [] },
    advanced: { "geoip-url": "", "geosite-url": "", "tcp-concurrent": false, "unified-delay": false },
    "auto-check-update": true,
    sniffer: false,
    "per-app": { mode: "off", packages: [] },
    locale: "zh-CN",
    "rule-providers": {},
  } as unknown as ClashConfig;
}

async function mountTab(securityStatus?: unknown) {
  const pinia = freshPinia();
  useConfigStore().config = baseConfig();
  invokeMock.mockResolvedValue(securityStatus ?? {
    killSwitch: {
      desired: true,
      enforced: false,
      state: "unavailable",
      mechanism: "none",
      reason: "platform backend missing",
    },
    dnsLeakPrevention: { desired: true, enforced: false, state: "unavailable", mechanism: "mihomo-dns", reason: "tun off" },
    ipv6Protection: { desired: true, enforced: false, state: "unavailable", mechanism: "mihomo-ipv6-blocked-tun", reason: "tun off" },
  });
  const wrapper = mountApp(ProxyTab, {}, pinia);
  await flushPromises();
  return wrapper;
}

beforeEach(() => {
  invokeMock.mockReset();
  confirmMock.mockReset();
});

describe("ProxyTab: kill switch", () => {
  it("shows the real protection status instead of assuming enforcement", async () => {
    const wrapper = await mountTab();
    const status = wrapper.find(".kill-switch-status");
    expect(status.exists()).toBe(true);
    expect(status.attributes("data-state")).toBe("unavailable");
    expect(status.text()).toContain("general.kill_switch_status_unavailable");
  });

  it("offers an elevated restart when persistent Windows protection needs admin rights", async () => {
    const wrapper = await mountTab({
      killSwitch: {
        desired: true,
        enforced: false,
        state: "unavailable",
        mechanism: "none",
        reason: "Persistent Windows protection is not installed; administrator permission may be required",
      },
    });
    expect(wrapper.find(".kill-switch-status").text()).toContain(
      "general.kill_switch_status_admin_required",
    );
    confirmMock.mockResolvedValue(true);
    const action = wrapper.find(".kill-switch-elevation");
    expect(action.exists()).toBe(true);
    await action.trigger("click");
    expect(confirmMock).toHaveBeenCalledWith("general.kill_switch_elevation_confirm");
    expect(invokeMock).toHaveBeenCalledWith("relaunch_for_protection");
  });

  it("does not offer elevation when the unavailable reason is unrelated", async () => {
    const wrapper = await mountTab();
    expect(wrapper.find(".kill-switch-elevation").exists()).toBe(false);
  });

  it("keeps kill switch enabled when the privacy-risk confirmation is declined", async () => {
    confirmMock.mockResolvedValue(false);
    const wrapper = await mountTab();
    const store = useConfigStore();
    const toggle = wrapper.find('input[aria-label="general.kill_switch"]');
    await toggle.setValue(false);
    expect(confirmMock).toHaveBeenCalledWith("general.kill_switch_disable_confirm", { danger: true });
    expect(store.config?.["kill-switch"]).toBe(true);
  });

  it("disables kill switch only after explicit confirmation", async () => {
    confirmMock.mockResolvedValue(true);
    const wrapper = await mountTab();
    const store = useConfigStore();
    const toggle = wrapper.find('input[aria-label="general.kill_switch"]');
    await toggle.setValue(false);
    expect(store.config?.["kill-switch"]).toBe(false);
  });
});

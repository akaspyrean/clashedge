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

async function mountTab(
  securityStatus?: unknown,
  tunEnabled = false,
  getSecurityStatus?: () => Promise<unknown>,
) {
  const pinia = freshPinia();
  const config = baseConfig();
  config.tun.enable = tunEnabled;
  const store = useConfigStore();
  store.config = config;
  store.baseline = JSON.parse(JSON.stringify(config));
  if (getSecurityStatus) {
    invokeMock.mockImplementation((cmd: string) =>
      cmd === "get_security_status" ? getSecurityStatus() : Promise.resolve(undefined),
    );
  } else {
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
  }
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
    const wrapper = await mountTab(undefined, true);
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
    }, true);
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

  it("requires TUN before showing the Windows administrator elevation action", async () => {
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
      "general.kill_switch_status_tun_required",
    );
    expect(wrapper.find(".kill-switch-elevation").exists()).toBe(false);
  });

  it("clearing LAN IP restrictions stores an empty list so save removes the restriction", async () => {
    const config = baseConfig();
    config["allow-lan"] = true;
    config["lan-allowed-ips"] = ["192.168.1.0/24"];
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "update_config_fields") return Promise.resolve(undefined);
      return Promise.resolve(undefined);
    });
    const pinia = freshPinia();
    const store = useConfigStore();
    store.config = config;
    store.baseline = JSON.parse(JSON.stringify(config));
    const wrapper = mountApp(ProxyTab, {}, pinia);
    await wrapper.find("summary").trigger("click");

    await wrapper.find("#lan-allowed-ips").setValue("");

    expect(store.config?.["lan-allowed-ips"]).toEqual([]);
  });

  it("ignores an older security status response after a newer refresh", async () => {
    const responses: Array<(value: unknown) => void> = [];
    const wrapper = await mountTab(
      undefined,
      false,
      () => new Promise((resolve) => responses.push(resolve)),
    );
    const store = useConfigStore();
    if (!store.baseline) throw new Error("config baseline was not loaded");
    store.baseline.tun.enable = true;
    await flushPromises();
    expect(responses).toHaveLength(2);

    responses[1]({
      killSwitch: { desired: true, enforced: true, state: "enforced", mechanism: "test" },
    });
    await flushPromises();
    responses[0]({
      killSwitch: {
        desired: true,
        enforced: false,
        state: "unavailable",
        mechanism: "none",
        reason: "Persistent Windows protection is not installed; administrator permission may be required",
      },
    });
    await flushPromises();

    expect(wrapper.find(".kill-switch-status").attributes("data-state")).toBe("enforced");
  });

  it("hides stale elevation action while a fresh security status is pending", async () => {
    const responses: Array<(value: unknown) => void> = [];
    const wrapper = await mountTab(undefined, true, () =>
      new Promise((resolve) => responses.push(resolve)),
    );
    const store = useConfigStore();
    responses[0]({
      killSwitch: {
        desired: true,
        enforced: false,
        state: "unavailable",
        mechanism: "none",
        reason:
          "Persistent Windows protection is not installed; administrator permission may be required",
      },
    });
    await flushPromises();
    expect(wrapper.find(".kill-switch-elevation").exists()).toBe(true);

    if (!store.baseline) throw new Error("config baseline was not loaded");
    store.baseline.tun.enable = false;
    await flushPromises();

    expect(wrapper.find(".kill-switch-status").exists()).toBe(false);
    expect(wrapper.find(".kill-switch-elevation").exists()).toBe(false);

    responses[1]({
      killSwitch: {
        desired: true,
        enforced: true,
        state: "enforced",
        mechanism: "windows-wfp-persistent",
      },
    });
    await flushPromises();
    expect(wrapper.find(".kill-switch-status").attributes("data-state")).toBe("enforced");
    expect(wrapper.find(".kill-switch-elevation").exists()).toBe(false);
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

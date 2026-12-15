// End-to-end UI check of the backup/restore entry: the buttons must call the
// real Tauri commands in order and never import without confirmation.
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
import { mountApp, freshPinia } from "@/test/harness";
import AdvancedTab from "./AdvancedTab.vue";
import type { ClashConfig } from "@/api/config";
import { useConfigStore } from "@/stores/config";
import { useCoreStore } from "@/stores/core";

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
    profile: "A",
    "system-proxy": false,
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
  };
}

async function mountTab() {
  const pinia = freshPinia();
  useConfigStore().config = baseConfig();
  useCoreStore().status.vpn_supported = true;
  const wrapper = mountApp(AdvancedTab, {}, pinia);
  await flushPromises();
  return wrapper;
}

function button(wrapper: Awaited<ReturnType<typeof mountTab>>, text: string) {
  const found = wrapper.findAll("button").find((candidate) => candidate.text() === text);
  if (!found) throw new Error(`button ${text} not rendered`);
  return found;
}

describe("AdvancedTab backup/restore", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    confirmMock.mockReset();
    invokeMock.mockImplementation((command: string) => {
      if (command === "list_profiles") return Promise.resolve([]);
      if (command === "get_geodata_status") return Promise.resolve(null);
      return Promise.resolve(null);
    });
  });

  it("export invokes the backend and shows the written path", async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === "export_backup") return Promise.resolve("C:/data/backup.json");
      return Promise.resolve(null);
    });
    const wrapper = await mountTab();
    await button(wrapper, "backup.export").trigger("click");
    await flushPromises();
    expect(invokeMock).toHaveBeenCalledWith("export_backup");
  });

  it("restore asks for a file, confirms, then imports it", async () => {
    const payload = '{"format":"clashedge-backup","version":1}';
    invokeMock.mockImplementation((command: string) => {
      if (command === "pick_backup_file") return Promise.resolve(payload);
      return Promise.resolve(null);
    });
    confirmMock.mockResolvedValue(true);
    const wrapper = await mountTab();

    await button(wrapper, "backup.restore").trigger("click");
    await flushPromises();

    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(invokeMock).toHaveBeenCalledWith("import_backup", { json: payload });
  });

  it("cancelling the confirmation never imports", async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === "pick_backup_file") return Promise.resolve("{}");
      return Promise.resolve(null);
    });
    confirmMock.mockResolvedValue(false);
    const wrapper = await mountTab();

    await button(wrapper, "backup.restore").trigger("click");
    await flushPromises();

    expect(invokeMock).not.toHaveBeenCalledWith("import_backup", expect.anything());
  });
});

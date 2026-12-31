import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invokeMock(...a) }));

import { useConfigStore } from "./config";
import type { ClashConfig } from "@/api/config";

function cfg(over: Record<string, unknown> = {}): ClashConfig {
  return {
    mode: "rule",
    "system-proxy": false,
    locale: "zh-CN",
    "mixed-port": 7890,
    tun: { enable: false, stack: "mixed", "auto-route": true, "auto-detect-interface": true },
    ...over,
  } as unknown as ClashConfig;
}

async function primed() {
  const s = useConfigStore();
  invokeMock.mockResolvedValueOnce(cfg());
  await s.load();
  invokeMock.mockReset();
  return s;
}

beforeEach(() => {
  setActivePinia(createPinia());
  invokeMock.mockReset();
});

describe("config store: immediate-apply actions", () => {
  it("setProxyMode updates memory AND baseline, so save() will not resend it", async () => {
    const s = await primed();
    invokeMock.mockImplementation((cmd: string) =>
      cmd === "get_config" ? Promise.resolve(cfg({ mode: "global" })) : Promise.resolve(undefined),
    );
    await s.setProxyMode("global");
    expect(invokeMock).toHaveBeenCalledWith("set_proxy_mode", { mode: "global" });
    expect(s.config?.mode).toBe("global");
    expect(s.baseline?.mode).toBe("global");
    expect(s.diffFromBaseline()).toEqual({});
  });

  it("setSystemProxy keeps the old value when the backend refuses", async () => {
    const s = await primed();
    invokeMock.mockRejectedValue("denied");
    await expect(s.setSystemProxy(true)).rejects.toBe("denied");
    expect(s.config?.["system-proxy"]).toBe(false);
  });

  it("setSystemProxy refreshes core takeover status after the backend applies it", async () => {
    const s = await primed();
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "get_config") return Promise.resolve(cfg({ "system-proxy": true }));
      if (cmd === "get_status") {
        return Promise.resolve({
          running: true,
          status: "running",
          system_proxy_active: true,
          tun_active: false,
        });
      }
      return Promise.resolve(undefined);
    });

    await s.setSystemProxy(true);

    const { useCoreStore } = await import("./core");
    expect(useCoreStore().status.system_proxy_active).toBe(true);
    expect(s.config?.["system-proxy"]).toBe(true);
  });

  it("setTunMode refreshes core takeover status after the backend applies it", async () => {
    const s = await primed();
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "get_config") {
        const config = cfg();
        config.tun.enable = true;
        return Promise.resolve(config);
      }
      if (cmd === "get_status") {
        return Promise.resolve({
          running: true,
          status: "running",
          system_proxy_active: false,
          tun_active: true,
        });
      }
      return Promise.resolve(undefined);
    });

    await s.setTunMode(true);

    const { useCoreStore } = await import("./core");
    expect(useCoreStore().status.tun_active).toBe(true);
    expect(s.config?.tun.enable).toBe(true);
  });

  it("keeps an applied proxy change successful when config readback fails", async () => {
    const s = await primed();
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "get_config") return Promise.reject(new Error("readback failed"));
      if (cmd === "get_status") return Promise.resolve({ running: true, status: "running" });
      return Promise.resolve(undefined);
    });

    await expect(s.setSystemProxy(true)).resolves.toBeUndefined();
    expect(s.config?.["system-proxy"]).toBe(true);
  });

  it("keeps an applied TUN change successful when config readback fails", async () => {
    const s = await primed();
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "get_config" || cmd === "get_status") {
        return Promise.reject(new Error("readback failed"));
      }
      return Promise.resolve(undefined);
    });

    await expect(s.setTunMode(true)).resolves.toBeUndefined();
    expect(s.config?.tun.enable).toBe(true);
  });

  it("refreshProxyState reloads tray config and live takeover status together", async () => {
    const s = await primed();
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "get_config") return Promise.resolve(cfg({ "system-proxy": true }));
      if (cmd === "get_status") {
        return Promise.resolve({
          running: true,
          status: "running",
          system_proxy_active: true,
          tun_active: false,
        });
      }
      return Promise.resolve(undefined);
    });

    await s.refreshProxyState();

    const { useCoreStore } = await import("./core");
    expect(s.config?.["system-proxy"]).toBe(true);
    expect(useCoreStore().status.system_proxy_active).toBe(true);
  });

  it("preserves unsaved fields while applying tray-owned config changes", async () => {
    const s = await primed();
    if (!s.config) throw new Error("config was not loaded");
    s.config["allow-lan"] = true;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "get_config") return Promise.resolve(cfg({ "system-proxy": true }));
      if (cmd === "get_status") return Promise.resolve({ running: true, status: "running" });
      return Promise.resolve(undefined);
    });

    await s.refreshProxyState();

    expect(s.config?.["system-proxy"]).toBe(true);
    expect(s.config?.["allow-lan"]).toBe(true);
    expect(s.diffFromBaseline()).toEqual({ "allow-lan": true });
  });

  it("merges a tray TUN toggle with an unsaved TUN stack edit", async () => {
    const s = await primed();
    if (!s.config) throw new Error("config was not loaded");
    s.config.tun.stack = "system";
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "get_config") {
        const config = cfg({ "system-proxy": false });
        config.tun.enable = true;
        return Promise.resolve(config);
      }
      if (cmd === "get_status") return Promise.resolve({ running: true, status: "running", tun_active: true });
      return Promise.resolve(undefined);
    });

    await s.refreshProxyState();

    expect(s.config?.tun.enable).toBe(true);
    expect(s.config?.tun.stack).toBe("system");
    expect(s.diffFromBaseline().tun).toMatchObject({ enable: true, stack: "system" });
  });

  it("ignores a stale config response when tray changes arrive out of order", async () => {
    const s = await primed();
    const responses: Array<(value: ClashConfig) => void> = [];
    invokeMock.mockImplementation(
      () => new Promise<ClashConfig>((resolve) => responses.push(resolve)),
    );

    const older = s.load();
    const newer = s.load();
    responses[1](cfg({ "system-proxy": true }));
    await newer;
    responses[0](cfg({ "system-proxy": false }));
    await older;

    expect(s.config?.["system-proxy"]).toBe(true);
  });

  it("ignores a stale core status response when tray changes arrive out of order", async () => {
    await primed();
    const responses: Array<(value: unknown) => void> = [];
    invokeMock.mockImplementation((cmd: string) =>
      cmd === "get_status"
        ? new Promise((resolve) => responses.push(resolve))
        : Promise.resolve(undefined),
    );
    const { useCoreStore } = await import("./core");
    const core = useCoreStore();

    const older = core.refresh();
    const newer = core.refresh();
    responses[1]({
      running: true,
      status: "running",
      system_proxy_active: true,
      tun_active: false,
    });
    await newer;
    responses[0]({
      running: true,
      status: "running",
      system_proxy_active: false,
      tun_active: false,
    });
    await older;

    expect(core.status.system_proxy_active).toBe(true);
  });

  it("keeps the last known core status when the newest status request fails", async () => {
    await primed();
    const { useCoreStore } = await import("./core");
    const core = useCoreStore();
    core.status = {
      running: true,
      status: "running",
      system_proxy_active: true,
    };
    invokeMock.mockRejectedValue(new Error("status unavailable"));

    await core.refresh();

    expect(core.status.running).toBe(true);
    expect(core.status.system_proxy_active).toBe(true);
    expect(core.statusAvailable).toBe(false);
  });

  it("setTunMode reloads the real state from the backend on failure", async () => {
    const s = await primed();
    invokeMock.mockImplementation((cmd: string) =>
      cmd === "set_tun_mode" ? Promise.reject("no admin") : Promise.resolve(cfg()),
    );
    await expect(s.setTunMode(true)).rejects.toBe("no admin");
    expect(invokeMock).toHaveBeenCalledWith("get_config");
    expect(s.config?.tun.enable).toBe(false);
  });

  it("importFromFile returns false when the user cancels", async () => {
    const s = await primed();
    invokeMock.mockResolvedValue(null);
    expect(await s.importFromFile()).toBe(false);
    expect(invokeMock).not.toHaveBeenCalledWith("import_config", expect.anything());
  });

  it("reset discards unsaved draft fields instead of merging them into reset config", async () => {
    const s = await primed();
    if (!s.config) throw new Error("config was not loaded");
    s.config["allow-lan"] = true;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "get_config") return Promise.resolve(cfg({ "allow-lan": false }));
      return Promise.resolve(undefined);
    });

    await s.reset();

    expect(s.config?.["allow-lan"]).toBe(false);
    expect(s.diffFromBaseline()).toEqual({});
  });

  it("reset invalidates old drafts even when its first config readback fails", async () => {
    const s = await primed();
    if (!s.config) throw new Error("config was not loaded");
    s.config["allow-lan"] = true;
    let reads = 0;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "get_config") {
        reads += 1;
        return reads === 1
          ? Promise.reject(new Error("readback failed"))
          : Promise.resolve(cfg({ "allow-lan": false }));
      }
      return Promise.resolve(undefined);
    });

    await s.reset();
    expect(s.config).toBeNull();
    expect(s.loadError).toBe(true);
    await s.load();

    expect(s.config?.["allow-lan"]).toBe(false);
    expect(s.diffFromBaseline()).toEqual({});
  });

  it("import discards unsaved draft fields instead of merging them into imported config", async () => {
    const s = await primed();
    if (!s.config) throw new Error("config was not loaded");
    s.config["allow-lan"] = true;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "pick_import_file") return Promise.resolve("profile: imported");
      if (cmd === "get_config") {
        return Promise.resolve(cfg({ "allow-lan": false, "mixed-port": 8888 }));
      }
      return Promise.resolve(undefined);
    });

    await s.importFromFile();

    expect(s.config?.["allow-lan"]).toBe(false);
    expect(s.config?.["mixed-port"]).toBe(8888);
    expect(s.diffFromBaseline()).toEqual({});
  });

  it("preserves a newer mode edit made while save is in flight", async () => {
    const s = await primed();
    let finishUpdate: (() => void) | undefined;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "update_config_fields") {
        return new Promise<void>((resolve) => {
          finishUpdate = () => resolve();
        });
      }
      if (cmd === "get_config") return Promise.resolve(cfg({ mode: "global" }));
      return Promise.resolve(undefined);
    });

    const saving = s.patch({ mode: "global" });
    if (!s.config) throw new Error("config was not loaded");
    s.config.mode = "direct";
    finishUpdate?.();
    await saving;

    expect(s.baseline?.mode).toBe("global");
    expect(s.config?.mode).toBe("direct");
    expect(s.diffFromBaseline()).toEqual({ mode: "direct" });
  });

  it("preserves a newer nested TUN edit made while save is in flight", async () => {
    const s = await primed();
    const submittedTun = { ...s.config!.tun, stack: "system" };
    let finishUpdate: (() => void) | undefined;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "update_config_fields") {
        return new Promise<void>((resolve) => {
          finishUpdate = () => resolve();
        });
      }
      if (cmd === "get_config") {
        const config = cfg();
        config.tun = { ...submittedTun };
        return Promise.resolve(config);
      }
      return Promise.resolve(undefined);
    });

    const saving = s.patch({ tun: submittedTun });
    if (!s.config) throw new Error("config was not loaded");
    s.config.tun.stack = "gvisor";
    finishUpdate?.();
    await saving;

    expect(s.baseline?.tun.stack).toBe("system");
    expect(s.config?.tun.stack).toBe("gvisor");
    expect(s.diffFromBaseline().tun).toMatchObject({ stack: "gvisor" });
  });

  it("preserves a field reverted to its old baseline during a pending write and refresh", async () => {
    const s = await primed();
    let finishUpdate: (() => void) | undefined;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "update_config_fields") {
        return new Promise<void>((resolve) => {
          finishUpdate = () => resolve();
        });
      }
      if (cmd === "get_config") return Promise.resolve(cfg({ mode: "global" }));
      return Promise.resolve(undefined);
    });

    const saving = s.patch({ mode: "global" });
    if (!s.config) throw new Error("config was not loaded");
    s.config.mode = "rule";
    await s.load();
    expect(s.config.mode).toBe("rule");
    finishUpdate?.();
    await saving;

    expect(s.baseline?.mode).toBe("global");
    expect(s.config?.mode).toBe("rule");
    expect(s.diffFromBaseline()).toEqual({ mode: "rule" });
  });

  it("does not roll back a saved TUN sibling when another child changes during the write", async () => {
    const s = await primed();
    const submittedTun = { ...s.config!.tun, stack: "system" };
    let finishUpdate: (() => void) | undefined;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "update_config_fields") {
        return new Promise<void>((resolve) => {
          finishUpdate = () => resolve();
        });
      }
      if (cmd === "get_config") {
        const config = cfg();
        config.tun = { ...submittedTun };
        return Promise.resolve(config);
      }
      return Promise.resolve(undefined);
    });

    const saving = s.patch({ tun: submittedTun });
    if (!s.config) throw new Error("config was not loaded");
    s.config.tun["strict-route"] = true;
    finishUpdate?.();
    await saving;

    expect(s.config?.tun.stack).toBe("system");
    expect(s.config?.tun["strict-route"]).toBe(true);
    expect(s.baseline?.tun.stack).toBe("system");
    expect(s.diffFromBaseline().tun).toMatchObject({ "strict-route": true });
  });

  it("preserves a revert to the old value across a tray refresh during save", async () => {
    const s = await primed();
    let finishUpdate: (() => void) | undefined;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "update_config_fields") {
        return new Promise<void>((resolve) => {
          finishUpdate = () => resolve();
        });
      }
      if (cmd === "get_config") return Promise.resolve(cfg({ mode: "global" }));
      return Promise.resolve(undefined);
    });

    const saving = s.patch({ mode: "global" });
    if (!s.config) throw new Error("config was not loaded");
    s.config.mode = "rule";
    await s.load();
    expect(s.config.mode).toBe("rule");
    finishUpdate?.();
    await saving;

    expect(s.baseline?.mode).toBe("global");
    expect(s.config?.mode).toBe("rule");
    expect(s.diffFromBaseline()).toEqual({ mode: "rule" });
  });

  it("rolls back a failed write on the current config after a concurrent reload", async () => {
    const s = await primed();
    let failUpdate!: (error: Error) => void;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "update_config_fields") {
        return new Promise<void>((_, reject) => {
          failUpdate = reject;
        });
      }
      if (cmd === "get_config") return Promise.resolve(cfg({ mode: "global" }));
      return Promise.resolve(undefined);
    });

    const saving = s.patch({ mode: "global" });
    if (!s.config) throw new Error("config was not loaded");
    s.config.mode = "direct";
    await s.load();
    failUpdate(new Error("write failed"));
    await expect(saving).rejects.toThrow("write failed");

    expect(s.config?.mode).toBe("direct");
    expect(s.baseline?.mode).toBe("global");
  });

  it("keeps an empty LAN IP list in the submitted patch", async () => {
    const s = await primed();
    invokeMock.mockResolvedValue(undefined);

    await s.patch({ "lan-allowed-ips": [] });

    expect(invokeMock).toHaveBeenCalledWith("update_config_fields", {
      patch: { "lan-allowed-ips": [] },
      acknowledgeCorruptConfig: false,
    });
  });

  it("confirmOverwriteCorrupt leaves degraded mode", async () => {
    const s = await primed();
    s.degraded = true;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "get_config_degraded") return Promise.resolve({ degraded: false, backup_file: null, message: "" });
      if (cmd === "get_config") return Promise.resolve(cfg());
      return Promise.resolve(undefined);
    });
    await s.confirmOverwriteCorrupt();
    expect(invokeMock).toHaveBeenCalledWith("confirm_overwrite_corrupt_config");
    expect(s.degraded).toBe(false);
  });

  it("serializes concurrent writes and restores baseline after both fail", async () => {
    const s = await primed();
    const rejects: Array<(error: Error) => void> = [];
    let updateCalls = 0;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "update_config_fields") {
        updateCalls += 1;
        return new Promise<void>((_, reject) => rejects.push(reject));
      }
      if (cmd === "get_config") return Promise.resolve(cfg());
      return Promise.resolve(undefined);
    });

    const first = s.patch({ mode: "global" });
    expect(updateCalls).toBe(1);
    expect(s.config?.mode).toBe("global");
    const second = s.patch({ mode: "direct" });
    expect(updateCalls).toBe(1);

    rejects[0](new Error("first failed"));
    await expect(first).rejects.toThrow("first failed");
    await vi.waitFor(() => expect(updateCalls).toBe(2));
    expect(s.config?.mode).toBe("direct");

    rejects[1](new Error("second failed"));
    await expect(second).rejects.toThrow("second failed");
    expect(s.config?.mode).toBe("rule");
    expect(s.baseline?.mode).toBe("rule");
    expect(s.diffFromBaseline()).toEqual({});
    expect(s.pendingWrites).toEqual([]);
  });

  it("import waits for an in-flight write and is not polluted by its failure", async () => {
    const s = await primed();
    let rejectUpdate!: (error: Error) => void;
    let imported = false;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "update_config_fields") {
        return new Promise<void>((_, reject) => {
          rejectUpdate = reject;
        });
      }
      if (cmd === "pick_import_file") return Promise.resolve("mode: direct\n");
      if (cmd === "import_config") {
        imported = true;
        return Promise.resolve(undefined);
      }
      if (cmd === "get_config") {
        return Promise.resolve(imported ? cfg({ mode: "direct" }) : cfg());
      }
      return Promise.resolve(undefined);
    });

    const saving = s.patch({ mode: "global" });
    const importing = s.importFromFile();
    await Promise.resolve();
    expect(imported).toBe(false);

    rejectUpdate(new Error("write failed"));
    await expect(saving).rejects.toThrow("write failed");
    await expect(importing).resolves.toBe(true);
    expect(imported).toBe(true);
    expect(s.config?.mode).toBe("direct");
    expect(s.baseline?.mode).toBe("direct");
    expect(s.diffFromBaseline()).toEqual({});
    expect(s.pendingWrites).toEqual([]);
  });

  it("reset waits for an in-flight write before replacing the config", async () => {
    const s = await primed();
    let resolveUpdate!: () => void;
    let reset = false;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "update_config_fields") {
        return new Promise<void>((resolve) => {
          resolveUpdate = resolve;
        });
      }
      if (cmd === "reset_config") {
        reset = true;
        return Promise.resolve(undefined);
      }
      if (cmd === "get_config") {
        return Promise.resolve(reset ? cfg({ mode: "direct" }) : cfg());
      }
      return Promise.resolve(undefined);
    });

    const saving = s.patch({ mode: "global" });
    const resetting = s.reset();
    await Promise.resolve();
    expect(reset).toBe(false);

    resolveUpdate();
    await saving;
    await resetting;
    expect(reset).toBe(true);
    expect(s.config?.mode).toBe("direct");
    expect(s.baseline?.mode).toBe("direct");
    expect(s.pendingWrites).toEqual([]);
  });
});

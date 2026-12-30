import { beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import { setActivePinia, createPinia } from "pinia";
import { useProfilesStore } from "@/stores/profiles";
import type { ProfileInfo } from "@/api/profiles";

function baseProfiles(): ProfileInfo[] {
  return [
    { name: "机场A", path: "机场A.yaml", active: true, url: "https://a.example/sub" },
    { name: "机场B", path: "机场B.yaml", active: false, url: null },
  ];
}

function primeStore(store: ReturnType<typeof useProfilesStore>) {
  store.profiles = JSON.parse(JSON.stringify(baseProfiles()));
}

describe("profiles store state machine", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    invokeMock.mockReset();
  });

  it("list 成功后写入 profiles 并清 loading", async () => {
    const store = useProfilesStore();
    invokeMock.mockResolvedValueOnce(baseProfiles());

    await store.list();

    expect(invokeMock).toHaveBeenCalledWith("list_profiles");
    expect(store.profiles).toHaveLength(2);
    expect(store.loading).toBe(false);
  });

  it("list 失败时兜底为空列表、不抛错、loading 复位", async () => {
    const store = useProfilesStore();
    invokeMock.mockRejectedValueOnce(new Error("boom"));

    await expect(store.list()).resolves.toBeUndefined();
    expect(store.profiles).toEqual([]);
    expect(store.loading).toBe(false);
  });

  it("ignores an older profile list response after a newer activation refresh", async () => {
    const store = useProfilesStore();
    const responses: Array<(value: ProfileInfo[]) => void> = [];
    invokeMock.mockImplementation(
      () => new Promise<ProfileInfo[]>((resolve) => responses.push(resolve)),
    );

    const older = store.list();
    const newer = store.list();
    responses[1]([
      { name: "机场B", path: "机场B.yaml", active: true, url: null },
    ]);
    await newer;
    responses[0](baseProfiles());
    await older;

    expect(store.activeProfile?.name).toBe("机场B");
  });

  it("activeProfile getter 返回激活项", () => {
    const store = useProfilesStore();
    primeStore(store);

    expect(store.activeProfile?.name).toBe("机场A");
  });

  it("create/remove/rename 后都重新 list 刷新", async () => {
    const store = useProfilesStore();
    invokeMock.mockResolvedValue(baseProfiles());

    await store.create("新配置");
    expect(invokeMock).toHaveBeenCalledWith("create_profile", { name: "新配置", content: undefined });

    await store.remove("机场A");
    expect(invokeMock).toHaveBeenCalledWith("delete_profile", { name: "机场A" });

    await store.rename("机场A", "机场C");
    expect(invokeMock).toHaveBeenCalledWith("rename_profile", { oldName: "机场A", newName: "机场C" });

    expect(invokeMock).toHaveBeenCalledTimes(6);
  });

  it("activate 只本地标记 active，不重新拉列表", async () => {
    const store = useProfilesStore();
    primeStore(store);
    invokeMock.mockClear();

    await store.activate("机场B");

    expect(invokeMock).toHaveBeenCalledWith("activate_profile", { name: "机场B" });
    expect(invokeMock).not.toHaveBeenCalledWith("list_profiles");
    expect(store.activeProfile?.name).toBe("机场B");
    const names = store.profiles.filter((p) => p.active).map((p) => p.name);
    expect(names).toEqual(["机场B"]);
  });
});

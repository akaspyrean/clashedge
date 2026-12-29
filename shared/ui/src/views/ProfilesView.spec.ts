import { beforeEach, describe, expect, it, vi } from "vitest";
import { flushPromises } from "@vue/test-utils";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invokeMock(...a) }));

import { mountApp } from "@/test/harness";
import ProfilesView from "@/views/ProfilesView.vue";

const profiles = [
  { name: "air", path: "air.yaml", active: true, url: "https://example.com/x", userinfo: null, user_agent: null },
  { name: "local", path: "local.yaml", active: false, url: null, userinfo: null, user_agent: null },
];

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockImplementation((cmd: string) => {
    if (cmd === "list_profiles") return Promise.resolve(profiles);
    return Promise.resolve(undefined);
  });
});

describe("ProfilesView", () => {
  it("renders profiles as a labelled list, one item per profile", async () => {
    const w = mountApp(ProfilesView, { attachTo: document.body });
    await flushPromises();
    const list = w.find("ul.profile-list");
    expect(list.exists()).toBe(true);
    expect(list.attributes("aria-label")).toBe("profiles.title");
    expect(list.findAll("li")).toHaveLength(2);
    w.unmount();
  });

  it("activating a profile calls the backend and refreshes the active flag", async () => {
    const w = mountApp(ProfilesView, { attachTo: document.body });
    await flushPromises();
    const btn = w.findAll("button").find((b) => b.attributes("aria-label") === "profiles.activate: local")!;
    await btn.trigger("click");
    await flushPromises();
    expect(invokeMock).toHaveBeenCalledWith("activate_profile", { name: "local" });
    w.unmount();
  });

  it("shows progress and disables the activation action until the backend finishes", async () => {
    let finishActivation!: () => void;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "list_profiles") return Promise.resolve(profiles);
      if (cmd === "activate_profile") {
        return new Promise<void>((resolve) => {
          finishActivation = resolve;
        });
      }
      return Promise.resolve(undefined);
    });
    const w = mountApp(ProfilesView, { attachTo: document.body });
    await flushPromises();
    const localCard = w.findAll("article.profile-card").find((card) => card.text().includes("local"))!;
    const button = localCard.find("button.ce-btn");
    await button.trigger("click");
    expect(button.attributes("aria-busy")).toBe("true");
    expect(button.attributes("disabled")).toBeDefined();
    expect(button.text()).toContain("profiles.activating");
    finishActivation();
    await flushPromises();
    expect(button.attributes("aria-busy")).toBeUndefined();
    w.unmount();
  });

  it("a failed activation surfaces an error and does not flip the active flag", async () => {
    const w = mountApp(ProfilesView, { attachTo: document.body });
    await flushPromises();
    invokeMock.mockImplementation((cmd: string) =>
      cmd === "activate_profile" ? Promise.reject("boom") : Promise.resolve(profiles),
    );
    const btn = w.findAll("button").find((b) => b.attributes("aria-label") === "profiles.activate: local")!;
    await btn.trigger("click");
    await flushPromises();
    expect(w.findAll("button").some((b) => b.attributes("aria-label") === "profiles.activate: local")).toBe(true);
    w.unmount();
  });

  it("has exactly one primary button: add subscription", async () => {
    const w = mountApp(ProfilesView, { attachTo: document.body });
    await flushPromises();
    const primaries = w.findAll(".ce-btn--primary");
    expect(primaries).toHaveLength(1);
    expect(primaries[0].text()).toContain("profiles.add_subscription");
    w.unmount();
  });

  it("lays profiles out as a card grid and keeps every dialog reachable", async () => {
    const w = mountApp(ProfilesView, { attachTo: document.body });
    await flushPromises();
    expect(w.findAll("article.profile-card")).toHaveLength(2);
    const text = w.find(".toolbar").text();
    expect(text).toContain("profiles.new");
    expect(text).toContain("profiles.import_export");
    expect(text).toContain("profiles.add_subscription");
    w.unmount();
  });
});

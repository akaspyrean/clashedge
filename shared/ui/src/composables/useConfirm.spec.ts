import { describe, expect, it } from "vitest";
import { mount } from "@vue/test-utils";
import { defineComponent } from "vue";
import { createI18n } from "vue-i18n";
import { confirmState, settleConfirm, useConfirm } from "./useConfirm";

const i18n = createI18n({ legacy: false, locale: "zh-CN", messages: { "zh-CN": {} } });

function confirmFn() {
  let confirm!: ReturnType<typeof useConfirm>;
  mount(
    defineComponent({
      setup() {
        confirm = useConfirm();
        return () => null;
      },
    }),
    { global: { plugins: [i18n] } },
  );
  return confirm;
}

describe("useConfirm", () => {
  it("resolves true when confirmed", async () => {
    const confirm = confirmFn();
    const pending = confirm("delete?", { danger: true });
    expect(confirmState.current?.message).toBe("delete?");
    expect(confirmState.current?.danger).toBe(true);
    settleConfirm(true);
    await expect(pending).resolves.toBe(true);
    expect(confirmState.current).toBeNull();
  });

  it("resolves false when cancelled", async () => {
    const confirm = confirmFn();
    const pending = confirm("keep?");
    settleConfirm(false);
    await expect(pending).resolves.toBe(false);
  });

  it("supersedes a pending request instead of leaking its promise", async () => {
    const confirm = confirmFn();
    const first = confirm("first");
    const second = confirm("second");
    await expect(first).resolves.toBe(false);
    settleConfirm(true);
    await expect(second).resolves.toBe(true);
  });

  it("settling with no pending request is a no-op", () => {
    expect(() => settleConfirm(true)).not.toThrow();
    expect(confirmState.current).toBeNull();
  });
});

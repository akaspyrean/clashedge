
import { createPinia, setActivePinia, type Pinia } from "pinia";
import { createI18n } from "vue-i18n";
import { mount, type ComponentMountingOptions } from "@vue/test-utils";
import type { Component } from "vue";

export function testI18n() {
  return createI18n({ legacy: false, locale: "zh-CN", messages: { "zh-CN": {} }, missingWarn: false, fallbackWarn: false });
}

export function freshPinia(): Pinia {
  const pinia = createPinia();
  setActivePinia(pinia);
  return pinia;
}

export function mountApp(
  component: Component,
  options: ComponentMountingOptions<Component> = {},
  pinia: Pinia = freshPinia(),
) {
  const { global: g, ...rest } = options as { global?: Record<string, unknown> } & Record<string, unknown>;
  return mount(component, {
    ...(rest as object),
    global: {
      ...(g ?? {}),
      plugins: [pinia, testI18n(), ...(((g ?? {}).plugins as unknown[]) ?? [])],
      mocks: { $t: (k: string) => k, ...(((g ?? {}).mocks as object) ?? {}) },
    },
  } as never);
}

export function stubBrowserApis(vi: { stubGlobal: (k: string, v: unknown) => void }) {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addListener: () => {},
    removeListener: () => {},
    addEventListener: () => {},
    removeEventListener: () => {},
    dispatchEvent: () => false,
  }));
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
}
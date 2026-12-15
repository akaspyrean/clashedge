
import { createI18n, type I18n } from "vue-i18n";
import { configApi } from "@/api/config";
import { utilApi } from "@/api/util";

export const DEFAULT_LOCALE = "zh-CN";

export let currentLocale = DEFAULT_LOCALE;

interface MessageTree {
  [key: string]: string | MessageTree;
}

const DANGEROUS_KEYS = new Set(["__proto__", "constructor", "prototype"]);

function unflatten(flat: Record<string, string>): MessageTree {
  const root = Object.create(null) as MessageTree;
  for (const [key, value] of Object.entries(flat)) {
    const parts = key.split(".");
    let node: MessageTree = root;
    let skipped = false;
    for (let i = 0; i < parts.length - 1; i++) {
      const part = parts[i];
      if (DANGEROUS_KEYS.has(part)) {
        skipped = true;
        break;
      }
      if (typeof node[part] !== "object" || node[part] === null) {
        node[part] = Object.create(null) as MessageTree;
      }
      node = node[part] as MessageTree;
    }
    const leaf = parts[parts.length - 1];
    if (!skipped && !DANGEROUS_KEYS.has(leaf)) {
      node[leaf] = value;
    }
  }
  return root;
}

async function resolveLocale(): Promise<string> {
  try {
    const cfg = await configApi.get();
    return cfg?.locale || DEFAULT_LOCALE;
  } catch {
    return DEFAULT_LOCALE;
  }
}

let instance: I18n | null = null;

export function t(key: string): string {
  const g = instance?.global as unknown as { t: (k: string) => string } | undefined;
  return g?.t(key) ?? key;
}

export async function setupI18n(): Promise<I18n> {
  const locale = await resolveLocale();
  currentLocale = locale;
  const flat = await utilApi.i18nMessages(locale).catch(() => ({}));
  const i18n = createI18n({
    legacy: false,
    globalInjection: true,
    locale,
    fallbackLocale: DEFAULT_LOCALE,
    messages: { [locale]: unflatten(flat) },
  });
  instance = i18n;
  return i18n;
}

export async function changeLocale(locale: string): Promise<void> {
  if (!instance) return;
  currentLocale = locale;
  const flat = await utilApi.i18nMessages(locale).catch(() => ({}));
  instance.global.setLocaleMessage(locale, unflatten(flat));
  (instance.global as { locale: { value: string } }).locale.value = locale;
}

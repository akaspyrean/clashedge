import { invoke } from "@tauri-apps/api/core";
import { themeColors } from "@/styles/tokens.generated";
export type Theme = "system" | "light" | "dark";
export type ResolvedTheme = "light" | "dark";
export const THEME_KEY = "cfw-theme";

const prefersDark = window.matchMedia("(prefers-color-scheme: dark)");

let systemListener: (() => void) | null = null;

function resolveTheme(theme: Theme): ResolvedTheme {
  if (theme !== "system") return theme;
  return prefersDark.matches ? "dark" : "light";
}

function applyTheme(theme: Theme): void {
  const el = document.documentElement;
  const resolved = resolveTheme(theme);
  el.setAttribute("data-theme", resolved);
  syncNative(resolved);
}

function syncNative(resolved: ResolvedTheme): void {
  const color = themeColors[resolved].pageBackground;
  let meta = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]');
  if (!meta) {
    meta = document.createElement("meta");
    meta.name = "theme-color";
    document.head.appendChild(meta);
  }
  meta.content = color;
  if ("__TAURI_INTERNALS__" in window) {
    void invoke("set_window_background", { dark: resolved === "dark" }).catch(() => {});
  }
}

export function getTheme(): Theme {
  const v = localStorage.getItem(THEME_KEY);
  return v === "light" || v === "dark" || v === "system" ? v : "system";
}

export function setTheme(theme: Theme): void {
  localStorage.setItem(THEME_KEY, theme);
  if (systemListener) {
    prefersDark.removeEventListener("change", systemListener);
    systemListener = null;
  }
  if (theme === "system") {
    systemListener = () => applyTheme("system");
    prefersDark.addEventListener("change", systemListener);
  }
  applyTheme(theme);
}

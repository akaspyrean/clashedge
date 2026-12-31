import { createApp } from "vue";
import { createPinia } from "pinia";
import { toast } from "@/composables/useToast";
import { listen, type UnlistenFn, type Event } from "@tauri-apps/api/event";
import App from "./App.vue";
import router from "./router";
import { setupI18n, t as tr } from "./i18n";
import { useAppStore } from "@/stores/app";
import { useConfigStore } from "@/stores/config";
import { useCoreStore } from "@/stores/core";
import { useProfilesStore } from "@/stores/profiles";
import { useProxyStore } from "@/stores/proxy";
import "./styles.css";
import { getTheme, setTheme } from "./theme";

setTheme(getTheme());

const lifecycleListeners: UnlistenFn[] = [];
let bootstrapStarted = false;
let disposed = false;

function registerListener(
  event: string,
  handler: (e: Event<unknown>) => void,
): void {
  listen(event, handler)
    .then((unlisten) => {
      if (disposed) unlisten();
      else lifecycleListeners.push(unlisten);
    })
    .catch((e) => console.error(`failed to listen event "${event}"`, e));
}

window.addEventListener("pagehide", () => {
  disposed = true;
  for (const unlisten of lifecycleListeners.splice(0)) {
    try {
      unlisten();
    } catch {
    }
  }
});

async function bootstrap() {
  if (bootstrapStarted) return;
  bootstrapStarted = true;
  const app = createApp(App);
  app.use(createPinia());

  const i18n = await setupI18n();
  app.use(i18n);


  app.use(router);
  app.mount("#app");

  registerListener("core-status-changed", () => {
    void useCoreStore().refresh();
    void useProxyStore().loadGroups();
  });

  registerListener("profile-activated", () => {
    const proxy = useProxyStore();
    proxy.invalidateLatencies();
    void Promise.all([
      useConfigStore().load(),
      useProfilesStore().list(),
      proxy.loadGroups(),
    ]).catch((e) => console.error("failed to refresh state after profile activation", e));
  });

  registerListener("update-available", (e) => {
    const payload = e.payload as { version?: string } | undefined;
    toast.notify({
      title: tr("about.update_notice_title"),
      message: tr("about.update_notice_body").replace("{version}", payload?.version ?? ""),
      type: "info",
      duration: 8000,
    });
  });

  // 保证「界面状态 = 应用状态」（否则托盘改了设置，设置页仍显示旧值）。
  const reloadConfig = () => {
    void useConfigStore()
      .load()
      .catch((e) => console.error("failed to reload config after tray change", e));
  };
  const reloadProxyState = () => {
    void useConfigStore()
      .refreshProxyState()
      .catch((e) => console.error("failed to refresh proxy state after tray change", e));
  };

  registerListener("proxy-mode-changed", reloadConfig);
  registerListener("system-proxy-changed", reloadProxyState);
  registerListener("tun-mode-changed", reloadProxyState);
  registerListener("config-mixin-changed", reloadConfig);

  registerListener("tun-connectivity-degraded", () => {
    toast.notify({
      title: tr("tun.degraded_title"),
      message: tr("tun.degraded_body"),
      type: "warning",
      duration: 15000,
    });
  });

  registerListener("proxy-group-changed", () => {
    void useProxyStore().loadGroups();
  });

  registerListener("system-proxy-pac-paused", (e) => {
    const payload = e.payload as { autoConfigUrl?: string } | undefined;
    toast.notify({
      title: tr("proxy.system_proxy"),
      message: tr("proxy.pac_hint").replace("{url}", payload?.autoConfigUrl ?? "–"),
      type: "info",
      duration: 10000,
    });
  });

  registerListener("autostart-changed", (e) => {
    const payload = e.payload as { enable?: boolean } | undefined;
    if (typeof payload?.enable === "boolean") {
      useAppStore().autostart = payload.enable;
    }
  });
  void useAppStore().loadAutostart();
}

void bootstrap();

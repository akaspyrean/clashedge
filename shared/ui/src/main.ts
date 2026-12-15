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
import { useProxyStore } from "@/stores/proxy";
import "./styles.css";
import { getTheme, setTheme } from "./theme";

setTheme(getTheme());

const lifecycleListeners: UnlistenFn[] = [];
let bootstrapStarted = false;

function registerListener(
  event: string,
  handler: (e: Event<unknown>) => void,
): void {
  listen(event, handler)
    .then((unlisten) => lifecycleListeners.push(unlisten))
    .catch((e) => console.error(`failed to listen event "${event}"`, e));
}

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
    void useProxyStore().loadGroups();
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

  // 托盘右键修改的配置（代理模式/系统代理/TUN/配置混合）须同步回 UI：
  // 后端统一编排层 apply_* 已持久化并 emit 对应事件，这里监听后重载配置，
  // 保证「界面状态 = 应用状态」（否则托盘改了设置，设置页仍显示旧值）。
  const reloadConfig = () => void useConfigStore().load();

  registerListener("proxy-mode-changed", reloadConfig);
  registerListener("system-proxy-changed", reloadConfig);
  registerListener("tun-mode-changed", reloadConfig);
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
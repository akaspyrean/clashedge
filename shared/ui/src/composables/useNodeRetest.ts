import { ref } from "vue";
import { useProxyStore } from "@/stores/proxy";

export function useNodeRetest() {
  const proxyStore = useProxyStore();
  const testing = ref(new Set<string>());

  async function retest(name: string) {
    if (testing.value.has(name)) return;
    testing.value = new Set(testing.value).add(name);
    try {
      await proxyStore.testNode(name);
    } finally {
      const next = new Set(testing.value);
      next.delete(name);
      testing.value = next;
    }
  }

  return { testing, retest };
}

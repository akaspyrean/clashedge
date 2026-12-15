
import { ref, type Ref } from "vue";
import { useNotify } from "./useNotify";

export interface ActionOptions {
  success?: boolean | string;
  errorPrefix?: string;
  silent?: boolean;
  onError?: (e: unknown) => boolean | Promise<boolean>;
}

export function useAction(shared?: Ref<boolean>) {
  const busy = shared ?? ref(false);
  const notify = useNotify();

  async function run<T>(
    fn: () => Promise<T>,
    opts: ActionOptions = {},
  ): Promise<{ ok: true; value: T } | { ok: false }> {
    if (busy.value) return { ok: false };
    busy.value = true;
    try {
      const value = await fn();
      if (opts.success) notify.ok(typeof opts.success === "string" ? opts.success : undefined);
      return { ok: true, value };
    } catch (e) {
      const handled = opts.onError ? await opts.onError(e) : false;
      if (!handled && !opts.silent) notify.fail(e, opts.errorPrefix);
      return { ok: false };
    } finally {
      busy.value = false;
    }
  }

  return { busy, run };
}

import {
  computed,
  onBeforeUnmount,
  ref,
  shallowRef,
  type ComputedRef,
  type Ref,
  type ShallowRef,
} from "vue";
import {
  AbcdecoderError,
  getAbcdecoder,
  invalidSessions,
  toAbcdecoderError,
  type Abcdecoder,
  type CallOptions,
  type Progress,
  type TaskState,
} from "./runtime";

export type TaskMethodName =
  | "getHap"
  | "listEntries"
  | "getAbc"
  | "listModules"
  | "getModule"
  | "getModuleCalls"
  | "listMethods"
  | "getMethod"
  | "search"
  | "getChecksum"
  | "listResources"
  | "getResourceMatrix"
  | "getResource"
  | "getMedia";

type ArgsOf<M> = M extends (
  args: infer A,
  options?: CallOptions,
) => Promise<unknown>
  ? A
  : never;
type ResultOf<M> = M extends (...args: never[]) => Promise<infer R> ? R : never;

export type TaskHandle<K extends TaskMethodName> = {
  data: ShallowRef<ResultOf<Abcdecoder[K]> | undefined>;
  state: Ref<TaskState>;
  error: ShallowRef<AbcdecoderError | undefined>;
  progress: Ref<Progress | undefined>;
  busy: ComputedRef<boolean>;
  execute(
    args: ArgsOf<Abcdecoder[K]>,
  ): Promise<ResultOf<Abcdecoder[K]> | undefined>;
  cancel(): void;
  dispose(): void;
};

/**
 * Reactive task wrapper around one core Abcdecoder method. Tab data owns these
 * handles so requests outlive their view and cancel only with their tab.
 */
export function createTask<K extends TaskMethodName>(
  method: K,
): TaskHandle<K> {
  type R = ResultOf<Abcdecoder[K]>;
  type A = ArgsOf<Abcdecoder[K]>;
  const data = shallowRef<R>();
  const state = ref<TaskState>("idle");
  const error = shallowRef<AbcdecoderError>();
  const progress = ref<Progress>();
  let controller: AbortController | undefined;
  let generation = 0;
  const busy = computed(
    () => state.value === "queued" || state.value === "running",
  );
  function cancel() {
    generation++;
    controller?.abort();
    controller = undefined;
    if (busy.value) state.value = "cancelled";
  }
  async function execute(args: A): Promise<R | undefined> {
    cancel();
    const token = generation;
    controller = new AbortController();
    data.value = undefined;
    error.value = undefined;
    progress.value = undefined;
    state.value = "queued";
    const backend = getAbcdecoder();
    const fn = backend[method] as unknown as (
      args: A,
      options?: CallOptions,
    ) => Promise<R>;
    try {
      const result = await fn.call(backend, args, {
        signal: controller.signal,
        onProgress: (status, value) => {
          if (token === generation) {
            state.value = status;
            progress.value = value;
          }
        },
      });
      if (token === generation) {
        data.value = result;
        state.value = "complete";
      }
      return token === generation ? result : undefined;
    } catch (cause) {
      if (token !== generation) return undefined;
      const err = toAbcdecoderError(cause);
      error.value = err;
      if (
        err.code === "source_changed" &&
        args !== null &&
        typeof args === "object" &&
        "session" in args
      ) {
        invalidSessions[String((args as { session: unknown }).session)] =
          err.message;
      }
      state.value = err.code === "cancelled" ? "cancelled" : "failed";
      return undefined;
    } finally {
      if (token === generation) controller = undefined;
    }
  }
  return { data, state, error, progress, busy, execute, cancel, dispose: cancel };
}

/** Component-scoped variant for state that is not owned by a tab. */
export function useTask<K extends TaskMethodName>(method: K) {
  const task = createTask(method);
  onBeforeUnmount(task.dispose);
  return task;
}

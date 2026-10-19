import {
  computed,
  onBeforeUnmount,
  ref,
  shallowRef,
  type ComputedRef,
  type Ref,
  type ShallowRef,
} from "vue";
import { ApiError, runTask, type Progress, type TaskState } from "./client";
import type { Operations } from "./types";

export type TaskHandle<K extends keyof Operations> = {
  data: ShallowRef<Operations[K]["result"] | undefined>;
  state: Ref<TaskState>;
  error: ShallowRef<ApiError | undefined>;
  progress: Ref<Progress | undefined>;
  busy: ComputedRef<boolean>;
  execute(
    args: Operations[K]["args"],
  ): Promise<Operations[K]["result"] | undefined>;
  cancel(): void;
  dispose(): void;
};

/**
 * Task state without a component lifecycle. Tab data owns these handles so a
 * request outlives the view that started it and is aborted only with its tab.
 */
export function createTask<K extends keyof Operations>(
  operation: K,
): TaskHandle<K> {
  const data = shallowRef<Operations[K]["result"]>();
  const state = ref<TaskState>("idle");
  const error = shallowRef<ApiError>();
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
  async function execute(args: Operations[K]["args"]) {
    cancel();
    const token = generation;
    controller = new AbortController();
    data.value = undefined;
    error.value = undefined;
    progress.value = undefined;
    state.value = "queued";
    try {
      const result = await runTask(
        operation,
        args,
        controller.signal,
        (status, value) => {
          if (token === generation) {
            state.value = status;
            progress.value = value;
          }
        },
      );
      if (token === generation) {
        data.value = result;
        state.value = "complete";
      }
      return token === generation ? result : undefined;
    } catch (cause) {
      if (token !== generation) return;
      error.value =
        cause instanceof ApiError
          ? cause
          : new ApiError(
              "request_failed",
              cause instanceof Error ? cause.message : String(cause),
            );
      state.value = error.value.code === "cancelled" ? "cancelled" : "failed";
    }
  }
  return { data, state, error, progress, busy, execute, cancel, dispose: cancel };
}

/** Component-scoped variant for state that is not owned by a tab. */
export function useTask<K extends keyof Operations>(operation: K) {
  const task = createTask(operation);
  onBeforeUnmount(task.dispose);
  return task;
}

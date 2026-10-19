import { reactive } from "vue";
import type { Operations } from "./types";
export type TaskState =
  | "idle"
  | "queued"
  | "running"
  | "complete"
  | "failed"
  | "cancelled";
export type Progress = { scanned: number; total: number };
export class ApiError extends Error {
  constructor(
    public code: string,
    message: string,
  ) {
    super(message);
  }
}
export const invalidSessions = reactive<Record<string, string>>({});
async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await fetch(`/api${path}`, init);
  const body = await response.json().catch(() => null);
  if (!response.ok)
    throw new ApiError(
      body?.error?.code ?? body?.code ?? "http_error",
      body?.error?.message ?? body?.message ?? `HTTP ${response.status}`,
    );
  return body as T;
}
export async function chooseFile(): Promise<string | null> {
  return (await request<{ path: string | null }>("/dialog", { method: "POST" }))
    .path;
}
export function mediaUrl(session: string, entry: number) {
  return `/api/media/${encodeURIComponent(session)}/${entry}`;
}
export async function runTask<K extends keyof Operations>(
  operation: K,
  args: Operations[K]["args"],
  signal: AbortSignal,
  update: (state: TaskState, progress?: Progress) => void = () => {},
): Promise<Operations[K]["result"]> {
  if (signal.aborted) throw new ApiError("cancelled", "操作已取消");
  const { id } = await request<{ id: string }>("/tasks", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ operation, ...args }),
  });
  let terminal = false;
  let cancellationSent = false;
  const cancel = () => {
    if (terminal || cancellationSent) return;
    cancellationSent = true;
    void request(`/tasks/${encodeURIComponent(id)}`, {
      method: "DELETE",
    }).catch(() => {});
  };
  signal.addEventListener("abort", cancel, { once: true });
  try {
    if (signal.aborted) {
      cancel();
      throw new ApiError("cancelled", "操作已取消");
    }
    update("queued");
    while (true) {
      const task = await request<{
        status: TaskState;
        result?: Operations[K]["result"];
        progress?: Progress;
        error?: { code: string; message: string };
      }>(`/tasks/${encodeURIComponent(id)}`, { signal });
      if (signal.aborted) throw new ApiError("cancelled", "操作已取消");
      terminal = ["complete", "failed", "cancelled"].includes(task.status);
      update(task.status, task.progress);
      if (task.status === "failed")
        throw new ApiError(
          task.error?.code ?? "task_failed",
          task.error?.message ?? "操作失败",
        );
      if (task.status === "cancelled")
        throw new ApiError("cancelled", "操作已取消");
      if (task.status === "complete")
        return task.result as Operations[K]["result"];
      await new Promise<void>((resolve, reject) => {
        const stop = () => {
          clearTimeout(timer);
          signal.removeEventListener("abort", stop);
          reject(new ApiError("cancelled", "操作已取消"));
        };
        const timer = setTimeout(() => {
          signal.removeEventListener("abort", stop);
          resolve();
        }, 250);
        signal.addEventListener("abort", stop, { once: true });
      });
    }
  } catch (error) {
    cancel();
    if (
      error instanceof ApiError &&
      error.code === "source_changed" &&
      "session" in args
    )
      invalidSessions[String(args.session)] = error.message;
    throw error;
  } finally {
    signal.removeEventListener("abort", cancel);
  }
}

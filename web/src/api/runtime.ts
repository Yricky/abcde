import { reactive } from "vue";
import { AbcdecoderError, type Abcdecoder } from "abcdecoder";

export { AbcdecoderError };
export type {
  Abcdecoder,
  CallOptions,
  Progress,
  TaskState,
} from "abcdecoder";

declare global {
  interface Window {
    /** Pure core Abcdecoder instance, installed by bootstrap before App.vue loads. */
    _abcde?: Abcdecoder;
  }
}

/**
 * Install the global core Abcdecoder once. If a host page injected its own
 * `window._abcde` before our bundle loaded, keep and reuse that instance.
 */
export function installAbcdecoder(backend: Abcdecoder): Abcdecoder {
  if (window._abcde) return window._abcde;
  Object.defineProperty(window, "_abcde", {
    value: backend,
    writable: false,
    configurable: false,
  });
  return backend;
}

export function getAbcdecoder(): Abcdecoder {
  const backend = window._abcde;
  if (!backend) {
    throw new Error("window._abcde is not initialized");
  }
  return backend;
}

/** Access the core Abcdecoder instance from components. */
export function useAbcdecoder(): Abcdecoder {
  return getAbcdecoder();
}

/** Normalize errors from custom, cross-realm or built-in providers into AbcdecoderError. */
export function toAbcdecoderError(cause: unknown, fallbackCode = "request_failed"): AbcdecoderError {
  if (cause instanceof AbcdecoderError) return cause;
  if (cause && typeof cause === "object") {
    const record = cause as { code?: unknown; message?: unknown };
    if (typeof record.code === "string" && typeof record.message === "string") {
      return new AbcdecoderError(record.code, record.message);
    }
  }
  return new AbcdecoderError(
    fallbackCode,
    cause instanceof Error ? cause.message : String(cause),
  );
}

export const invalidSessions = reactive<Record<string, string>>({});

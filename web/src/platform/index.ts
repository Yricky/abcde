import type { CallOptions, FileSession } from "abcdecoder";
import { AbcdecoderError, getAbcdecoder } from "../api/runtime";

/**
 * Host page platform capabilities (not part of window._abcde).
 * Responsible for bridging browser File selection and Blob URL presentation
 * onto the pure core Abcdecoder instance.
 */
export interface AbcdecoderPlatform {
  openFile(file: File, options?: CallOptions): Promise<FileSession>;
  mediaUrl(session: string, entry: number): Promise<string>;
  closeSession(session: string): Promise<void>;
  forgetSession(session: string): void;
}

function createPlatform(): AbcdecoderPlatform {
  const mediaUrls = new Map<string, string>();
  const mediaInflight = new Map<string, Promise<string>>();

  function revokeMediaFor(session: string) {
    const prefix = `${session}:`;
    for (const key of Array.from(mediaUrls.keys())) {
      if (key.startsWith(prefix)) {
        URL.revokeObjectURL(mediaUrls.get(key)!);
        mediaUrls.delete(key);
      }
    }
  }

  return {
    async openFile(file: File, options?: CallOptions): Promise<FileSession> {
      if (options?.signal?.aborted) {
        throw new AbcdecoderError("cancelled", "操作已取消");
      }
      options?.onProgress?.("running");
      const buffer = await file.arrayBuffer();
      if (options?.signal?.aborted) {
        throw new AbcdecoderError("cancelled", "操作已取消");
      }
      const backend = getAbcdecoder();
      return backend.openSession(new Uint8Array(buffer), {
        ...options,
        name: file.name,
      });
    },

    async mediaUrl(session: string, entry: number): Promise<string> {
      const key = `${session}:${entry}`;
      const cached = mediaUrls.get(key);
      if (cached) return cached;
      const pending = mediaInflight.get(key);
      if (pending) return pending;
      const load = (async () => {
        // Browser preview always wants a Blob URL, requested via `blobUrl: true`.
        const result = await getAbcdecoder().getMedia({
          session,
          entry,
          blobUrl: true,
        });
        let url: string;
        if (result.encoding === "blob") {
          url = result.url;
        } else {
          const binary = atob(result.base64);
          const bytes = new Uint8Array(binary.length);
          for (let i = 0; i < binary.length; i++) {
            bytes[i] = binary.charCodeAt(i);
          }
          url = URL.createObjectURL(
            new Blob([bytes], { type: result.mime }),
          );
        }
        if (mediaUrls.size >= 512) {
          const oldest = mediaUrls.keys().next().value as string | undefined;
          if (oldest !== undefined) {
            URL.revokeObjectURL(mediaUrls.get(oldest)!);
            mediaUrls.delete(oldest);
          }
        }
        mediaUrls.set(key, url);
        return url;
      })().finally(() => {
        mediaInflight.delete(key);
      });
      mediaInflight.set(key, load);
      return load;
    },

    async closeSession(session: string): Promise<void> {
      try {
        await getAbcdecoder().closeSession(session);
      } finally {
        revokeMediaFor(session);
      }
    },

    forgetSession(session: string) {
      revokeMediaFor(session);
    },
  };
}

export const platform: AbcdecoderPlatform = createPlatform();

export function usePlatform(): AbcdecoderPlatform {
  return platform;
}

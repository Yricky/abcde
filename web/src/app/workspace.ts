import { computed, ref } from "vue";
import type { FileSession } from "../api/types";

export type TabKind = "module" | "method" | "resources" | "package" | "abc";
export type Tab = {
  id: string;
  workspace: string;
  kind: TabKind;
  object?: string;
  label: string;
  entry?: number;
};

export function useWorkspace() {
  const opened = ref<FileSession[]>([]);
  const sessionId = ref("standalone");
  const tabs = ref<Tab[]>([]);
  const activePages = ref<Record<string, string | null>>({ standalone: null });
  const currentHap = computed(() =>
    opened.value.find(
      (file) => file.id === sessionId.value && file.kind === "hap",
    ),
  );
  const visibleTabs = computed(() =>
    tabs.value.filter((tab) => sessionOf(tab.workspace) === sessionId.value),
  );
  const activeId = computed({
    get: () => activePages.value[sessionId.value] ?? null,
    set: (id: string | null) => {
      activePages.value[sessionId.value] = id;
    },
  });
  const active = computed(() =>
    visibleTabs.value.find((tab) => tab.id === activeId.value),
  );
  const current = computed(
    () =>
      currentHap.value ??
      opened.value.find((file) => file.id === active.value?.workspace),
  );
  const home = computed(
    () => sessionId.value === "standalone" && !active.value,
  );
  const theme = ref<"dark" | "light">(
    readPreference("theme") === "light" ? "light" : "dark",
  );
  const fontSize = ref(
    Math.min(18, Math.max(12, Number(readPreference("fontSize")) || 13)),
  );
  function sessionOf(fileId: string) {
    return opened.value.find((file) => file.id === fileId)?.kind === "hap"
      ? fileId
      : "standalone";
  }
  function goHome() {
    sessionId.value = "standalone";
    activeId.value = null;
  }
  function goDefault() {
    if (!currentHap.value) return;
    activeId.value = null;
  }
  function openTab(
    kind: TabKind,
    object = "",
    fileId = current.value?.id,
    entry = active.value?.entry,
    name?: string,
  ): Tab | undefined {
    const file = opened.value.find((item) => item.id === fileId);
    if (!file || (file.kind === "index" && kind !== "resources")) return;
    if (file.kind === "abc" && (kind === "resources" || kind === "package"))
      return;
    sessionId.value = sessionOf(file.id);
    if (kind === "package" && object !== "manifest") {
      goDefault();
      return;
    }
    const label =
      name ??
      (kind === "module"
        ? `${object.split("/").pop()}.mjs`
        : kind === "method"
          ? object
          : kind === "resources"
            ? "resources.index"
            : kind === "package"
              ? "module.json"
              : file.kind === "abc"
                ? file.name
                : "modules.abc");
    const id = JSON.stringify([file.id, entry ?? null, kind, object]);
    let tab = tabs.value.find((item) => item.id === id);
    if (!tab) {
      tabs.value.push({ id, workspace: file.id, entry, kind, object, label });
      // Return the same reactive object used by the document strip. Module
      // metadata can change the provisional .mjs suffix to .ts or .cjs after loading.
      tab = tabs.value[tabs.value.length - 1];
    }
    activeId.value = id;
    return tab;
  }
  function closeTab(id: string) {
    const index = visibleTabs.value.findIndex((tab) => tab.id === id);
    const wasActive = activeId.value === id;
    tabs.value = tabs.value.filter((tab) => tab.id !== id);
    if (wasActive)
      activeId.value =
        visibleTabs.value[Math.min(index, visibleTabs.value.length - 1)]?.id ??
        null;
  }
  function selectWorkspace(id: string) {
    sessionId.value = id;
  }
  function openFile(file: FileSession): Tab | undefined {
    if (!opened.value.some((item) => item.id === file.id))
      opened.value.push(file);
    selectWorkspace(sessionOf(file.id));
    if (file.kind !== "hap")
      return openTab(file.kind === "abc" ? "abc" : "resources", "", file.id);
  }
  function closeWorkspace(id: string) {
    if (sessionId.value === id) selectWorkspace("standalone");
    opened.value = opened.value.filter((item) => item.id !== id);
    tabs.value = tabs.value.filter((tab) => tab.workspace !== id);
    delete activePages.value[id];
  }
  return {
    opened,
    sessionId,
    current,
    currentHap,
    tabs,
    visibleTabs,
    active,
    activeId,
    home,
    theme,
    fontSize,
    openTab,
    closeTab,
    selectWorkspace,
    openFile,
    closeWorkspace,
    goHome,
    goDefault,
  };
}

function readPreference(key: string) {
  try {
    return localStorage.getItem(`abcdecoder.${key}`);
  } catch {
    return null;
  }
}
export function savePreference(key: string, value: string) {
  try {
    localStorage.setItem(`abcdecoder.${key}`, value);
  } catch {
    /* Preferences are optional. */
  }
}

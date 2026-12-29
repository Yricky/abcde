import { shallowReactive } from "vue";
import type { Entry } from "../api/types";
import { createTask, type TaskHandle } from "../api/useTask";
import type { Tab } from "./workspace";

export type AbcSection = "modules" | "info" | "search";
export type ModuleSection = "source" | "structure" | "calls";
export type SourceMode = "full" | "simplified";
export type MethodSection = "asm" | "source" | "debug";
export type PackageMode = "overview" | "signature" | "manifest";

type TabDataBase = {
  tab: Tab;
  dispose(): void;
};

export type AbcTabData = TabDataBase & {
  kind: "abc";
  section: AbcSection;
  info: TaskHandle<"getAbc">;
  checksum: TaskHandle<"getChecksum">;
  modules: TaskHandle<"listModules">;
  search: TaskHandle<"search">;
  moduleFilter: string;
  searchQuery: string;
  searchCommitted: string;
  searchKind: "method" | "string";
  searchCommittedKind: "method" | "string";
};

export type ModuleTabData = TabDataBase & {
  kind: "module";
  section: ModuleSection;
  sourceMode: SourceMode;
  detail: TaskHandle<"getModule">;
  methodFilter: string;
  calls: TaskHandle<"getModuleCalls">;
  callFilter: string;
};

export type MethodTabData = TabDataBase & {
  kind: "method";
  section: MethodSection;
  sourceMode: SourceMode;
  details: Record<MethodSection, TaskHandle<"getMethod">>;
  location?: { pc: number };
};

export type ResourcesTabData = TabDataBase & {
  kind: "resources";
  matrix: TaskHandle<"getResourceMatrix">;
  filter: string;
  type: string;
};

export type PackageTabData = TabDataBase & {
  kind: "package";
  mode: PackageMode;
  info: TaskHandle<"getHap">;
  entries: TaskHandle<"listEntries">;
  filter: string;
  selectedEntry?: Entry;
};

export type TabData =
  | AbcTabData
  | ModuleTabData
  | MethodTabData
  | ResourcesTabData
  | PackageTabData;

function disposeTasks(tasks: { dispose(): void }[]) {
  for (const task of tasks) task.dispose();
}

export function createAbcTabData(tab: Tab): AbcTabData {
  const info = createTask("getAbc");
  const checksum = createTask("getChecksum");
  const modules = createTask("listModules");
  const search = createTask("search");
  return shallowReactive({
    kind: "abc",
    tab,
    section: "modules",
    info,
    checksum,
    modules,
    search,
    moduleFilter: "",
    searchQuery: "",
    searchCommitted: "",
    searchKind: "method",
    searchCommittedKind: "method",
    dispose() {
      disposeTasks([info, checksum, modules, search]);
    },
  });
}

export function createModuleTabData(tab: Tab): ModuleTabData {
  const detail = createTask("getModule");
  const calls = createTask("getModuleCalls");
  return shallowReactive({
    kind: "module",
    tab,
    section: "source",
    sourceMode: "full",
    detail,
    methodFilter: "",
    calls,
    callFilter: "",
    dispose() {
      disposeTasks([detail, calls]);
    },
  });
}

export function createMethodTabData(tab: Tab): MethodTabData {
  const details = {
    asm: createTask("getMethod"),
    source: createTask("getMethod"),
    debug: createTask("getMethod"),
  };
  return shallowReactive({
    kind: "method",
    tab,
    section: "asm",
    sourceMode: "full",
    details,
    dispose() {
      disposeTasks(Object.values(details));
    },
  });
}

export function createResourcesTabData(tab: Tab): ResourcesTabData {
  const matrix = createTask("getResourceMatrix");
  return shallowReactive({
    kind: "resources",
    tab,
    matrix,
    filter: "",
    type: "",
    dispose() {
      matrix.dispose();
    },
  });
}

/**
 * Also used for the HAP overview that is shown when no document tab is active.
 */
export function createPackageData(tab: Tab): PackageTabData {
  const info = createTask("getHap");
  const entries = createTask("listEntries");
  return shallowReactive({
    kind: "package",
    tab,
    mode: tab.object === "manifest" ? "manifest" : "overview",
    info,
    entries,
    filter: "",
    selectedEntry: undefined as Entry | undefined,
    dispose() {
      disposeTasks([info, entries]);
    },
  });
}

export function createTabData(tab: Tab): TabData {
  switch (tab.kind) {
    case "abc":
      return createAbcTabData(tab);
    case "module":
      return createModuleTabData(tab);
    case "method":
      return createMethodTabData(tab);
    case "resources":
      return createResourcesTabData(tab);
    case "package":
      return createPackageData(tab);
  }
}

export function disposeTabData(data: TabData) {
  data.dispose();
}

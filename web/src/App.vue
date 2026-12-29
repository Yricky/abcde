<script setup lang="ts">
import {
  computed,
  onBeforeUnmount,
  onMounted,
  ref,
  shallowRef,
  watch,
} from "vue";
import Icon from "./components/Icon.vue";
import Modal from "./components/Modal.vue";
import TaskStatus from "./components/TaskStatus.vue";
import ModuleView from "./features/ModuleView.vue";
import MethodView from "./features/MethodView.vue";
import ResourcesView from "./features/ResourcesView.vue";
import PackageView from "./features/PackageView.vue";
import AbcView from "./features/AbcView.vue";
import {
  savePreference,
  useWorkspace,
  type Tab,
  type TabKind,
} from "./app/workspace";
import {
  createPackageData,
  createTabData,
  disposeTabData,
  type AbcTabData,
  type MethodTabData,
  type ModuleTabData,
  type PackageTabData,
  type ResourcesTabData,
  type TabData,
} from "./app/tabData";
import {
  AbcdecoderError,
  invalidSessions,
  toAbcdecoderError,
  type TaskState,
} from "./api/runtime";
import { platform } from "./platform";
const workspace = useWorkspace();
const {
  opened,
  sessionId,
  currentHap,
  current,
  tabs,
  visibleTabs,
  active,
  activeId,
  home,
  theme,
  fontSize,
} = workspace;
const modal = ref<"open" | "settings" | null>(null);
const markUrl = `${import.meta.env.BASE_URL}mark.svg`;
const workspaceMenu = ref(false);
const documentTabs = ref<HTMLElement>();
const closeError = ref("");
const selectedFile = ref<File>();
const openState = ref<TaskState>("idle");
const openError = ref<AbcdecoderError>();
const opening = ref(false);
let openAbort: AbortController | undefined;
const tabData = shallowRef(new Map<string, TabData>());
const hapData = shallowRef(new Map<string, PackageTabData>());

function setTabData(id: string, data: TabData) {
  const next = new Map(tabData.value);
  next.set(id, data);
  tabData.value = next;
}
function ensureTabData(tab?: Tab) {
  if (!tab) return undefined;
  let data = tabData.value.get(tab.id);
  if (!data) {
    data = createTabData(tab);
    setTabData(tab.id, data);
  }
  return data;
}
function forgetTabData(id: string) {
  const data = tabData.value.get(id);
  if (!data) return;
  disposeTabData(data);
  const next = new Map(tabData.value);
  next.delete(id);
  tabData.value = next;
}
function ensureHapData(id: string, name: string) {
  let data = hapData.value.get(id);
  if (!data) {
    data = createPackageData({
      id: `hap:${id}`,
      workspace: id,
      kind: "package",
      label: name,
    });
    const next = new Map(hapData.value);
    next.set(id, data);
    hapData.value = next;
  }
  return data;
}
function forgetHapData(id: string) {
  const data = hapData.value.get(id);
  if (!data) return;
  data.dispose();
  const next = new Map(hapData.value);
  next.delete(id);
  hapData.value = next;
}
watch(
  currentHap,
  (hap) => {
    if (hap) ensureHapData(hap.id, hap.name);
  },
  { immediate: true, flush: "sync" },
);
const changed = computed(() =>
  current.value ? invalidSessions[current.value.id] : undefined,
);
watch(
  theme,
  (value) => {
    document.documentElement.dataset.theme = value;
    savePreference("theme", value);
  },
  { immediate: true },
);
watch(fontSize, (value) => savePreference("fontSize", String(value)));
watch(
  [activeId, home],
  () => {
    documentTabs.value
      ?.querySelector<HTMLElement>(".document-tab.active")
      ?.scrollIntoView({ block: "nearest", inline: "nearest" });
  },
  { flush: "post" },
);
function open(kind: TabKind, id = "", name?: string) {
  ensureTabData(
    workspace.openTab(kind, id, undefined, active.value?.entry, name),
  );
  workspaceMenu.value = false;
}
function openEntry(kind: "abc" | "resources", entry: number, name: string) {
  ensureTabData(
    workspace.openTab(kind, "", currentHap.value?.id, entry, name),
  );
}
function openFrom(tab: Tab, kind: TabKind, id = "", name?: string, pc?: number) {
  const data = ensureTabData(workspace.openTab(kind, id, tab.workspace, tab.entry, name));
  if (data?.kind === "method" && pc != null) {
    data.section = "asm";
    data.location = { pc };
  }
  workspaceMenu.value = false;
}
function openEntryFrom(
  tab: Tab,
  kind: "abc" | "resources",
  entry: number,
  name: string,
) {
  ensureTabData(workspace.openTab(kind, "", tab.workspace, entry, name));
}
function onFilePicked(event: Event) {
  const input = event.target as HTMLInputElement;
  selectedFile.value = input.files?.[0];
}
function cancelOpen() {
  openAbort?.abort();
  openState.value = "cancelled";
}
async function openLocalFile() {
  const file = selectedFile.value;
  if (!file || opening.value) return;
  openAbort?.abort();
  const controller = new AbortController();
  openAbort = controller;
  opening.value = true;
  openState.value = "queued";
  openError.value = undefined;
  try {
    const result = await platform.openFile(file, {
      signal: controller.signal,
      onProgress: (state) => {
        if (controller.signal.aborted) return;
        if (state === "queued" || state === "running") openState.value = state;
      },
    });
    if (controller.signal.aborted) return;
    openState.value = "complete";
    delete invalidSessions[result.id];
    const tab = workspace.openFile(result);
    if (tab) ensureTabData(tab);
    else if (result.kind === "hap") ensureHapData(result.id, result.name);
    modal.value = null;
    selectedFile.value = undefined;
  } catch (error) {
    if (controller.signal.aborted) {
      openState.value = "cancelled";
    } else {
      openState.value = "failed";
      openError.value = toAbcdecoderError(error, "open_failed");
    }
  } finally {
    if (openAbort === controller) opening.value = false;
  }
}
function dismissOpen() {
  cancelOpen();
  selectedFile.value = undefined;
  modal.value = null;
}
async function release(id: string) {
  try {
    await platform.closeSession(id);
  } catch (error) {
    closeError.value = error instanceof Error ? error.message : String(error);
  }
}
function closeWorkspace(id: string) {
  for (const tab of workspace.tabs.value.filter(
    (item) => item.workspace === id,
  ))
    forgetTabData(tab.id);
  forgetHapData(id);
  workspace.closeWorkspace(id);
  void release(id);
  delete invalidSessions[id];
}
function closeTab(id: string) {
  const tab = workspace.tabs.value.find((item) => item.id === id);
  workspace.closeTab(id);
  forgetTabData(id);
  if (
    tab &&
    opened.value.find((file) => file.id === tab.workspace)?.kind !== "hap" &&
    !workspace.tabs.value.some((item) => item.workspace === tab.workspace)
  ) {
    workspace.closeWorkspace(tab.workspace);
    void release(tab.workspace);
  }
}
function reopen() {
  const file = current.value;
  if (file) closeWorkspace(file.id);
  modal.value = "open";
}
function scrollTabs(event: WheelEvent) {
  if (event.deltaX || !event.deltaY || !documentTabs.value) return;
  const row = documentTabs.value;
  if (row.scrollWidth <= row.clientWidth) return;
  event.preventDefault();
  const items = Array.from(row.children) as HTMLElement[];
  const first = items.findIndex(
    (item) => item.offsetLeft + item.offsetWidth > row.scrollLeft + 1,
  );
  const next =
    items[
      Math.max(0, Math.min(items.length - 1, first + Math.sign(event.deltaY)))
    ];
  if (next) row.scrollTo({ left: next.offsetLeft });
}
function keydown(event: KeyboardEvent) {
  const target = event.target as HTMLElement;
  if (event.key === "Escape") workspaceMenu.value = false;
  if (
    modal.value ||
    target.closest("input, textarea, [contenteditable=true], .monaco-editor")
  )
    return;
  if (event.key === "/") {
    event.preventDefault();
    document
      .querySelector<HTMLInputElement>('input[aria-label="筛选模块"]')
      ?.focus();
  }
  if (
    (event.metaKey || event.ctrlKey) &&
    event.shiftKey &&
    event.key.toLowerCase() === "f" &&
    active.value?.kind === "abc"
  ) {
    const data = tabData.value.get(active.value.id);
    if (data?.kind === "abc") {
      event.preventDefault();
      data.section = "search";
    }
  }
}
onMounted(() => window.addEventListener("keydown", keydown));
onBeforeUnmount(() => {
  window.removeEventListener("keydown", keydown);
  openAbort?.abort();
});
</script>
<template>
  <div
    class="application"
    @click="
      (event) => {
        if (!(event.target as HTMLElement).closest('.workspace-control'))
          workspaceMenu = false;
      }
    "
  >
    <div class="workspace-strip">
      <div class="workspace-control">
        <div class="session-capsule">
          <button
            class="home-tab"
            :class="{ active: home }"
            aria-label="首页"
            title="首页"
            @click="workspace.goHome()"
          >
            <Icon name="home" :size="18" />
          </button>
          <div class="session-tab" :class="{ active: currentHap && !active }">
            <button
              class="session-menu-trigger"
              aria-label="切换 HAP 会话"
              title="切换 HAP 会话"
              :aria-expanded="workspaceMenu"
              @click="workspaceMenu = !workspaceMenu"
            >
              <Icon name="down" :size="14" />
            </button>
            <button
              class="session-default"
              :aria-label="
                currentHap ? `返回 ${currentHap.name}` : '未关联 hap 的页面'
              "
              :title="currentHap?.name || '未关联 hap 的页面'"
              @click="workspace.goDefault()"
            >
              <Icon :name="currentHap ? 'box' : 'stub'" :size="16" /><span
                v-if="currentHap"
                >{{ currentHap.name }}</span
              >
            </button>
          </div>
        </div>
        <div v-if="workspaceMenu" class="workspace-menu">
          <button
            class="workspace-option session-choice"
            @click="
              workspace.selectWorkspace('standalone');
              workspaceMenu = false;
            "
          >
            <Icon
              :name="sessionId === 'standalone' ? 'check' : 'stub'"
              :size="16"
            />未关联 hap 的页面
          </button>
          <div
            v-for="file in opened.filter((item) => item.kind === 'hap')"
            :key="file.id"
            class="workspace-option"
          >
            <button
              @click="
                workspace.selectWorkspace(file.id);
                workspaceMenu = false;
              "
            >
              <Icon
                :name="sessionId === file.id ? 'check' : 'box'"
                :size="16"
              />{{ file.name }}
            </button>
            <button
              class="icon-button"
              :aria-label="`关闭文件 ${file.name}`"
              @click.stop="closeWorkspace(file.id)"
            >
              <Icon name="close" :size="14" />
            </button>
          </div>
        </div>
      </div>
      <div
        ref="documentTabs"
        class="document-tabs"
        role="tablist"
        aria-label="打开的页面"
        @wheel="scrollTabs"
      >
        <div
          v-for="tab in visibleTabs"
          :key="tab.id"
          class="document-tab"
          :class="{ active: activeId === tab.id }"
        >
          <button
            class="tab-leading"
            :aria-label="`关闭标签 ${tab.label}`"
            :title="`关闭 ${tab.label}`"
            @click.stop="closeTab(tab.id)"
          >
            <Icon
              class="tab-kind-icon"
              :name="
                tab.kind === 'abc'
                  ? 'list'
                  : tab.kind === 'module'
                    ? 'class'
                    : tab.kind === 'method'
                      ? 'method'
                      : tab.kind === 'resources'
                        ? 'grid'
                        : 'box'
              "
              :size="16"
            /><Icon class="tab-close-icon" name="close" :size="16" />
          </button>
          <button
            role="tab"
            :aria-selected="activeId === tab.id"
            :title="tab.label"
            @click="activeId = tab.id"
          >
            {{ tab.label.length > 35 ? "…" + tab.label.slice(-32) : tab.label }}
          </button>
        </div>
      </div>
    </div>
    <main class="main-workspace">
      <!--
        `tabData` (created below) owns each tab's remote tasks and key view
        state. `v-show` keeps the per-tab DOM and Monaco instance alive while
        another tab is active; closing the tab removes both.
      -->
      <div
        v-for="tab in tabs"
        :key="tab.id"
        v-show="!home && !changed && activeId === tab.id"
        class="tab-pane"
      >
        <ModuleView
          v-if="tab.kind === 'module'"
          :data="tabData.get(tab.id) as ModuleTabData"
          :theme="theme"
          :font-size="fontSize"
          @method="(id, name, pc) => openFrom(tab, 'method', id, name, pc)"
        />
        <MethodView
          v-else-if="tab.kind === 'method'"
          :data="tabData.get(tab.id) as MethodTabData"
          :theme="theme"
          :font-size="fontSize"
        />
        <ResourcesView
          v-else-if="tab.kind === 'resources'"
          :data="tabData.get(tab.id) as ResourcesTabData"
        />
        <PackageView
          v-else-if="tab.kind === 'package'"
          :data="tabData.get(tab.id) as PackageTabData"
          :theme="theme"
          :font-size="fontSize"
          @entry="
            (kind, entry, name) => openEntryFrom(tab, kind, entry, name)
          "
          @manifest="openFrom(tab, 'package', 'manifest')"
        />
        <AbcView
          v-else
          :data="tabData.get(tab.id) as AbcTabData"
          @module="(id, name) => openFrom(tab, 'module', id, `${name}.mjs`)"
          @method="(id, name) => openFrom(tab, 'method', id, name)"
        />
      </div>
      <section v-if="home" class="home-view">
        <div class="welcome-content">
          <h1>ABCDecoder</h1>
          <p>OpenHarmony 逆向工具 by Yricky</p>
          <button
            class="welcome-open"
            aria-label="打开文件"
            @click="modal = 'open'"
          >
            点击此处选择文件<span>HAP · ABC · RESOURCES.INDEX</span>
          </button>
        </div>
        <div class="welcome-footer">
          <button
            class="icon-button"
            aria-label="设置"
            title="设置"
            @click="modal = 'settings'"
          >
            <Icon name="settings" :size="20" /></button
          ><span class="spacer" />
        </div>
      </section>
      <section v-else-if="changed" class="empty-state scenario-state">
        <div class="failure-symbol"><Icon name="refresh" :size="27" /></div>
        <span class="eyebrow">SOURCE_CHANGED</span>
        <h2>文件已经发生变化</h2>
        <p>旧的分析结果已失效。重新打开文件以继续浏览。</p>
        <code>{{ changed }}</code
        ><button class="primary-button" @click="reopen">
          重新打开文件<Icon name="refresh" :size="16" />
        </button>
      </section>
      <PackageView
        v-else-if="!active && currentHap"
        :key="currentHap.id"
        :data="hapData.get(currentHap.id) as PackageTabData"
        :theme="theme"
        :font-size="fontSize"
        @entry="openEntry"
        @manifest="open('package', 'manifest')"
      />
    </main>
    <div v-if="closeError" class="toast" role="alert">
      关闭文件失败：{{ closeError
      }}<button class="text-button" @click="closeError = ''">关闭提示</button>
    </div>
    <Modal v-if="modal === 'open'" title="打开文件" @close="dismissOpen"
      ><p class="modal-description">
        从浏览器选择本地 HAP、ABC 或资源索引文件，解析完全在本机 WebAssembly 中完成。
      </p>
      <form @submit.prevent="openLocalFile">
        <label class="wasm-file-box">
          <Icon name="file" :size="18" /><input
            type="file"
            accept=".hap,.abc,.index"
            aria-label="本地文件"
            :disabled="opening"
            @change="onFilePicked"
        /></label>
        <p v-if="selectedFile" class="muted">已选择：{{ selectedFile.name }}</p>
        <TaskStatus
          :state="openState"
          :error="openError"
          @cancel="cancelOpen"
          @retry="openLocalFile"
        />
        <div class="modal-actions">
          <button
            type="submit"
            class="primary-button"
            :disabled="opening || !selectedFile"
          >
            打开本地文件
          </button>
        </div>
      </form></Modal
    >
    <Modal v-if="modal === 'settings'" title="设置" @close="modal = null"
      ><span class="eyebrow">外观</span>
      <div class="setting-row">
        <div>
          <strong>颜色主题</strong>
          <p>与代码编辑器同步</p>
        </div>
        <div class="segmented">
          <button
            :class="{ selected: theme === 'light' }"
            @click="theme = 'light'"
          >
            <Icon name="sun" :size="15" />浅色</button
          ><button
            :class="{ selected: theme === 'dark' }"
            @click="theme = 'dark'"
          >
            <Icon name="moon" :size="15" />深色
          </button>
        </div>
      </div>
      <div class="setting-row">
        <div>
          <strong>代码字号</strong>
          <p>JetBrains Mono</p>
        </div>
        <label class="font-size-control"
          ><input
            v-model.number="fontSize"
            type="range"
            min="12"
            max="18"
            aria-label="代码字号"
          /><span>{{ fontSize }} px</span></label
        >
      </div>
      <div class="settings-preview" :style="{ fontSize: `${fontSize}px` }">
        <span>export default</span> EntryAbility;
      </div>
      <div class="about-block">
        <img :src="markUrl" alt="" />
        <div>
          <strong>ABCDecoder</strong>
          <p>浏览器本地 WASM 工作台</p>
        </div>
      </div>
      <div class="modal-actions">
        <button class="primary-button" @click="modal = null">完成</button>
      </div></Modal
    >
  </div>
</template>

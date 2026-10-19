<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import Icon from "./components/Icon.vue";
import Modal from "./components/Modal.vue";
import TaskStatus from "./components/TaskStatus.vue";
import ModuleView from "./features/ModuleView.vue";
import MethodView from "./features/MethodView.vue";
import ResourcesView from "./features/ResourcesView.vue";
import PackageView from "./features/PackageView.vue";
import AbcView from "./features/AbcView.vue";
import { savePreference, useWorkspace, type TabKind } from "./app/workspace";
import { chooseFile, invalidSessions, runTask } from "./api/client";
import { useTask } from "./api/useTask";
const workspace = useWorkspace();
const {
  opened,
  sessionId,
  currentHap,
  current,
  visibleTabs,
  active,
  activeId,
  home,
  theme,
  fontSize,
} = workspace;
const modal = ref<"open" | "settings" | null>(null);
const workspaceMenu = ref(false);
const documentTabs = ref<HTMLElement>();
const path = ref("");
const choosing = ref(false);
const dialogError = ref("");
const closeError = ref("");
const openTask = useTask("open");
const { state: openState, error: openError, busy: opening } = openTask;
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
  workspace.openTab(kind, id, undefined, active.value?.entry, name);
  workspaceMenu.value = false;
}
function openEntry(kind: "abc" | "resources", entry: number, name: string) {
  workspace.openTab(kind, "", currentHap.value?.id, entry, name);
}
async function openPath() {
  if (!path.value.trim()) return;
  const result = await openTask.execute({ path: path.value.trim() });
  if (result) {
    workspace.openFile(result);
    modal.value = null;
    path.value = "";
  }
}
async function choose() {
  const token = dialogGeneration;
  choosing.value = true;
  dialogError.value = "";
  try {
    const selected = await chooseFile();
    if (selected && token === dialogGeneration) {
      path.value = selected;
      await openPath();
    }
  } catch (error) {
    if (token === dialogGeneration)
      dialogError.value =
        error instanceof Error ? error.message : String(error);
  } finally {
    choosing.value = false;
  }
}
const cleanup = new AbortController();
let dialogGeneration = 0;
function dismissOpen() {
  dialogGeneration++;
  openTask.cancel();
  modal.value = null;
}
async function release(id: string) {
  try {
    await runTask("close", { session: id }, cleanup.signal);
  } catch (error) {
    closeError.value = error instanceof Error ? error.message : String(error);
  }
}
function closeWorkspace(id: string) {
  workspace.closeWorkspace(id);
  void release(id);
  delete invalidSessions[id];
}
function closeTab(id: string) {
  const tab = workspace.tabs.value.find((item) => item.id === id);
  workspace.closeTab(id);
  if (
    tab &&
    opened.value.find((file) => file.id === tab.workspace)?.kind !== "hap" &&
    !workspace.tabs.value.some((item) => item.workspace === tab.workspace)
  ) {
    workspace.closeWorkspace(tab.workspace);
    void release(tab.workspace);
  }
}
async function reopen() {
  const file = current.value;
  if (!file) return;
  path.value = file.path;
  closeWorkspace(file.id);
  modal.value = "open";
  await openPath();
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
    event.preventDefault();
    active.value.section = "search";
  }
}
onMounted(() => window.addEventListener("keydown", keydown));
onBeforeUnmount(() => {
  window.removeEventListener("keydown", keydown);
  dialogGeneration++;
  cleanup.abort();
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
      <template v-else-if="active">
        <ModuleView
          v-if="active.kind === 'module'"
          :key="active.id"
          v-model:section="active.section"
          :id="active.object!"
          :workspace="active.workspace"
          :entry="active.entry"
          :theme="theme"
          :font-size="fontSize"
          @method="(id, name) => open('method', id, name)"
        />
        <MethodView
          v-else-if="active.kind === 'method'"
          :key="active.id"
          v-model:section="active.section"
          :id="active.object!"
          :workspace="active.workspace"
          :entry="active.entry"
          :theme="theme"
          :font-size="fontSize"
        />
        <ResourcesView
          v-else-if="active.kind === 'resources'"
          :key="active.id"
          :workspace="active.workspace"
          :entry="active.entry"
          :name="active.label"
        />
        <PackageView
          v-else-if="active.kind === 'package'"
          :key="active.id"
          :name="current?.name || ''"
          :section="active.object"
          :workspace="active.workspace"
          :theme="theme"
          :font-size="fontSize"
          @entry="openEntry"
          @manifest="open('package', 'manifest')"
        />
        <AbcView
          v-else
          :key="active.id"
          v-model:section="active.section"
          :workspace="active.workspace"
          :entry="active.entry"
          :name="active.label"
          @module="(id, name) => open('module', id, `${name}.mjs`)"
          @method="(id, name) => open('method', id, name)"
        />
      </template>
      <PackageView
        v-else-if="currentHap"
        :key="currentHap.id"
        :name="currentHap.name"
        :workspace="currentHap.id"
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
        选择本机 HAP、ABC 或资源索引文件，或输入服务所在机器的文件路径。
      </p>
      <form @submit.prevent="openPath">
        <label class="filter-input"
          ><Icon name="file" :size="18" /><input
            v-model="path"
            aria-label="文件路径"
            placeholder="/path/to/file.hap"
            :disabled="opening || choosing"
        /></label>
        <p v-if="dialogError" role="alert">{{ dialogError }}</p>
        <TaskStatus
          :state="openState"
          :error="openError"
          @cancel="openTask.cancel"
          @retry="openPath"
        />
        <div class="modal-actions">
          <button
            type="button"
            class="outline-button"
            :disabled="opening || choosing"
            @click="choose"
          >
            {{ choosing ? "等待文件选择…" : "系统文件选择" }}</button
          ><button
            type="submit"
            class="primary-button"
            :disabled="opening || choosing || !path.trim()"
          >
            打开路径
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
        <img src="/mark.svg" alt="" />
        <div>
          <strong>ABCDecoder</strong>
          <p>本机只读工作台</p>
        </div>
      </div>
      <div class="modal-actions">
        <button class="primary-button" @click="modal = null">完成</button>
      </div></Modal
    >
  </div>
</template>

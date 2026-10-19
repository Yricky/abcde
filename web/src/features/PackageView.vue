<script setup lang="ts">
import { computed, ref, watch } from "vue";
import CodeEditor from "../editor/CodeEditor.vue";
import Icon from "../components/Icon.vue";
import TaskStatus from "../components/TaskStatus.vue";
import VirtualTree from "../components/VirtualTree.vue";
import MediaPreview from "../components/MediaPreview.vue";
import { useTask } from "../api/useTask";
import {
  buildTree,
  flattenTree,
  matchingLeafCount,
  toggleExpanded,
  type TreeRow,
} from "../app/tree";
import type { Entry } from "../api/types";

const props = defineProps<{
  name: string;
  workspace: string;
  theme: "dark" | "light";
  fontSize: number;
  section?: string;
}>();
const emit = defineEmits<{
  entry: [kind: "abc" | "resources", entry: number, name: string];
  manifest: [];
}>();
const mode = ref(props.section === "manifest" ? "manifest" : "overview");
const filter = ref("");
const selected = ref<Entry>();
const expanded = ref<Set<string>>(new Set());
const info = useTask("hap");
const entries = useTask("entries");
const { data, state, error } = info;
const { data: files, state: filesState, error: filesError } = entries;
function load() {
  void info.execute({ session: props.workspace });
}
function loadFiles() {
  // Complete archive index; no page/offset round trips.
  void entries.execute({ session: props.workspace });
}
load();
if (props.section !== "manifest") loadFiles();
watch(
  () => props.workspace,
  () => {
    load();
    if (props.section !== "manifest") loadFiles();
  },
);

function formatSize(size: number) {
  if (size > 1048576) return `${(size / 1048576).toFixed(2)}MiB`;
  if (size > 1024) return `${(size / 1024).toFixed(2)}KiB`;
  return `${size}B`;
}
const images = /\.(png|jpe?g|gif|webp|svg)$/i;
function entryIcon(item: Entry) {
  const name = item.name;
  if (item.is_directory) return "folder";
  if (name === "module.json" || name === "pack.info") return "info";
  if (name.endsWith(".index")) return "indexCluster";
  if (name.endsWith(".so")) return "library";
  if (name.endsWith(".abc")) return "listFiles";
  if (name.endsWith(".json")) return "json";
  if (images.test(name)) return "image";
  return "anyType";
}
function folderIcon(path: string) {
  if (!path.includes("/")) {
    if (path === "ets") return "moduleGroup";
    if (path === "libs") return "libraryFolder";
    if (path === "resources") return "resourcesRoot";
  }
  return "folder";
}
const tree = computed(() =>
  buildTree<Entry>(files.value?.items ?? [], {
    pathOf: (item) => item.name,
    keyOf: (item) => String(item.index),
    iconOf: entryIcon,
    metaOf: (item) => formatSize(item.size),
  }),
);
const rows = computed<TreeRow<Entry>[]>(() =>
  flattenTree(tree.value, expanded.value, filter.value).map((row) =>
    row.kind === "folder" ? { ...row, icon: folderIcon(row.path) } : row,
  ),
);
const shown = computed(() =>
  matchingLeafCount(tree.value, filter.value),
);
const selectedKey = computed(() =>
  selected.value ? `${selected.value.name}#${selected.value.index}` : undefined,
);
function toggle(row: TreeRow) {
  const next = new Set(expanded.value);
  toggleExpanded(next, row.path, row.path.split("/"));
  expanded.value = next;
}
function choose(row: TreeRow) {
  if (row.kind !== "leaf") return;
  select(row.value as Entry);
}
function select(item: Entry) {
  selected.value = item;
  if (item.is_directory) return;
  if (item.name.endsWith(".abc")) emit("entry", "abc", item.index, item.name);
  else if (item.name.endsWith(".index"))
    emit("entry", "resources", item.index, item.name);
  else if (item.name === "module.json" || item.name === "config.json")
    emit("manifest");
}
const isImage = computed(
  () =>
    selected.value && images.test(selected.value.name),
);
</script>
<template>
  <section class="page-layout">
    <nav
      v-if="section !== 'manifest'"
      class="page-rail"
      aria-label="HAP 页面导航"
    >
      <button
        aria-label="包文件"
        title="包文件"
        :class="{ selected: mode === 'overview' }"
        @click="mode = 'overview'"
      >
        <Icon name="tree" :size="20" /></button
      ><button
        aria-label="签名信息"
        title="签名信息"
        :class="{ selected: mode === 'signature' }"
        @click="mode = 'signature'"
      >
        <Icon name="key" :size="20" />
      </button>
    </nav>
    <div class="page-content">
      <TaskStatus
        :state="state"
        :error="error"
        @cancel="info.cancel"
        @retry="load"
      />
      <CodeEditor
        v-if="mode === 'manifest' && data"
        :source="JSON.stringify(data.config, null, 2)"
        filename="module.json"
        :model-key="JSON.stringify([workspace, 'manifest'])"
        language="json-preview"
        :theme="theme"
        :font-size="fontSize"
      />
      <div v-else-if="mode === 'overview'" class="hap-layout">
        <nav class="hap-file-tree file-tree" aria-label="HAP 包文件">
          <label class="filter-input"
            ><Icon name="search" :size="16" /><input
              v-model="filter"
              aria-label="筛选包文件"
              placeholder="筛选包文件…"
            /><span v-if="files"
              >{{ shown }} / {{ files.total }} 个文件</span
            ></label
          >
          <TaskStatus
            :state="filesState"
            :error="filesError"
            @cancel="entries.cancel"
            @retry="loadFiles"
          />
          <VirtualTree
            v-if="files"
            :rows="rows"
            :selected="selectedKey"
            label="HAP 包文件"
            @toggle="toggle"
            @select="choose"
          />
        </nav>
        <aside class="hap-metadata">
          <fieldset v-if="data">
            <legend>Config</legend>
            <pre class="json-block">{{
              JSON.stringify(data.config, null, 2)
            }}</pre>
          </fieldset>
          <fieldset v-if="selected">
            <legend>Entry #{{ selected.index }}</legend>
            <dl class="detail-dl">
              <dt>名称</dt>
              <dd>{{ selected.name }}</dd>
              <dt>大小</dt>
              <dd>{{ selected.size }} bytes</dd>
              <dt>压缩大小</dt>
              <dd>{{ selected.compressed_size }} bytes</dd>
              <dt>Compression</dt>
              <dd>{{ selected.compression }}</dd>
            </dl>
            <MediaPreview
              v-if="isImage"
              :session="workspace"
              :entry="selected.index"
              :name="selected.name"
            />
          </fieldset>
        </aside>
      </div>
      <div v-else-if="data && mode === 'signature'" class="scroll-content">
        <header class="content-heading">
          <div>
            <span class="eyebrow">签名结构</span>
            <h1>Profile 与证书</h1>
            <p>展示解析信息，不代表签名或证书链已验证。</p>
          </div>
          <span class="status-label warning"
            ><Icon name="info" :size="15" />验签未实现</span
          >
        </header>
        <section
          v-for="(value, key) in {
            sign_blocks: data.sign_blocks,
            profile: data.profile,
            certificates: data.certificates,
          }"
          :key="key"
          class="data-section"
        >
          <div class="section-heading">
            <h2>{{ key }}</h2>
          </div>
          <pre class="json-block">{{ JSON.stringify(value, null, 2) }}</pre>
        </section>
      </div>
    </div>
  </section>
</template>

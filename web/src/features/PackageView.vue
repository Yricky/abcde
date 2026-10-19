<script setup lang="ts">
import { computed, ref } from "vue";
import CodeEditor from "../editor/CodeEditor.vue";
import Icon from "../components/Icon.vue";
import TaskStatus from "../components/TaskStatus.vue";
import VirtualTree from "../components/VirtualTree.vue";
import MediaPreview from "../components/MediaPreview.vue";
import {
  buildTree,
  flattenTree,
  matchingLeafCount,
  toggleExpanded,
  type TreeRow,
} from "../app/tree";
import type { PackageTabData } from "../app/tabData";
import type { Entry } from "../api/types";

const props = defineProps<{
  data: PackageTabData;
  theme: "dark" | "light";
  fontSize: number;
}>();
const emit = defineEmits<{
  entry: [kind: "abc" | "resources", entry: number, name: string];
  manifest: [];
}>();
const tab = props.data;
const manifest = tab.tab.object === "manifest";
const expanded = ref<Set<string>>(new Set());
const info = tab.info;
const entries = tab.entries;
const { data, state, error } = info;
const { data: files, state: filesState, error: filesError } = entries;

function load(force = false) {
  if (force || info.state.value === "idle")
    void info.execute({ session: tab.tab.workspace });
}
function loadFiles(force = false) {
  // Complete archive index; no page/offset round trips.
  if (manifest) return;
  if (force || entries.state.value === "idle")
    void entries.execute({ session: tab.tab.workspace });
}
load();
loadFiles();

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
  flattenTree(tree.value, expanded.value, tab.filter).map((row) =>
    row.kind === "folder" ? { ...row, icon: folderIcon(row.path) } : row,
  ),
);
const shown = computed(() =>
  matchingLeafCount(tree.value, tab.filter),
);
const selectedKey = computed(() =>
  tab.selectedEntry
    ? `${tab.selectedEntry.name}#${tab.selectedEntry.index}`
    : undefined,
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
  tab.selectedEntry = item;
  if (item.is_directory) return;
  if (item.name.endsWith(".abc")) emit("entry", "abc", item.index, item.name);
  else if (item.name.endsWith(".index"))
    emit("entry", "resources", item.index, item.name);
  else if (item.name === "module.json" || item.name === "config.json")
    emit("manifest");
}
const isImage = computed(
  () =>
    tab.selectedEntry && images.test(tab.selectedEntry.name),
);
</script>
<template>
  <section class="page-layout">
    <nav v-if="!manifest" class="page-rail" aria-label="HAP 页面导航">
      <button
        aria-label="包文件"
        title="包文件"
        :class="{ selected: tab.mode === 'overview' }"
        @click="tab.mode = 'overview'"
      >
        <Icon name="tree" :size="20" /></button
      ><button
        aria-label="签名信息"
        title="签名信息"
        :class="{ selected: tab.mode === 'signature' }"
        @click="tab.mode = 'signature'"
      >
        <Icon name="key" :size="20" />
      </button>
    </nav>
    <div class="page-content">
      <TaskStatus
        :state="state"
        :error="error"
        @cancel="info.cancel"
        @retry="load(true)"
      />
      <CodeEditor
        v-if="tab.mode === 'manifest' && data"
        :source="JSON.stringify(data.config, null, 2)"
        filename="module.json"
        :model-key="JSON.stringify([tab.tab.workspace, 'manifest'])"
        language="json-preview"
        :theme="theme"
        :font-size="fontSize"
      />
      <div v-else-if="tab.mode === 'overview'" class="hap-layout">
        <nav class="hap-file-tree file-tree" aria-label="HAP 包文件">
          <label class="filter-input"
            ><Icon name="search" :size="16" /><input
              v-model="tab.filter"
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
            @retry="loadFiles(true)"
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
          <fieldset v-if="tab.selectedEntry">
            <legend>Entry #{{ tab.selectedEntry.index }}</legend>
            <dl class="detail-dl">
              <dt>名称</dt>
              <dd>{{ tab.selectedEntry.name }}</dd>
              <dt>大小</dt>
              <dd>{{ tab.selectedEntry.size }} bytes</dd>
              <dt>压缩大小</dt>
              <dd>{{ tab.selectedEntry.compressed_size }} bytes</dd>
              <dt>Compression</dt>
              <dd>{{ tab.selectedEntry.compression }}</dd>
            </dl>
            <MediaPreview
              v-if="isImage"
              :session="tab.tab.workspace"
              :entry="tab.selectedEntry.index"
              :name="tab.selectedEntry.name"
            />
          </fieldset>
        </aside>
      </div>
      <div
        v-else-if="data && tab.mode === 'signature'"
        class="scroll-content"
      >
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

<script setup lang="ts">
import { computed, ref, watch } from "vue";
import CodeEditor from "../editor/CodeEditor.vue";
import Icon from "../components/Icon.vue";
import TaskStatus from "../components/TaskStatus.vue";
import Pagination from "../components/Pagination.vue";
import { useTask } from "../api/useTask";
import MediaPreview from "../components/MediaPreview.vue";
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
const collapsed = ref(new Set<string>());
const info = useTask("hap");
const entries = useTask("entries");
const { data, state, error } = info;
const { data: files, state: filesState, error: filesError, busy } = entries;
function load() {
  void info.execute({ session: props.workspace });
}
function loadFiles(offset = 0) {
  void entries.execute({
    session: props.workspace,
    query: filter.value,
    offset,
    limit: 100,
  });
}
load();
if (props.section !== "manifest") loadFiles();
watch(filter, () => loadFiles());
const folders = computed(() =>
  [
    ...new Set(
      (files.value?.items ?? []).map((item) => {
        const i = item.name.lastIndexOf("/");
        return i < 0 ? "" : item.name.slice(0, i);
      }),
    ),
  ].map((name) => ({
    name,
    items: files.value!.items.filter((item) => {
      const i = item.name.lastIndexOf("/");
      return (i < 0 ? "" : item.name.slice(0, i)) === name;
    }),
  })),
);
function select(item: Entry) {
  selected.value = item;
  if (item.is_directory) return;
  if (item.name.endsWith(".abc")) emit("entry", "abc", item.index, item.name);
  else if (item.name.endsWith(".index"))
    emit("entry", "resources", item.index, item.name);
  else if (item.name === "module.json" || item.name === "config.json")
    emit("manifest");
}
function toggle(name: string) {
  collapsed.value.has(name)
    ? collapsed.value.delete(name)
    : collapsed.value.add(name);
}
const isImage = computed(
  () =>
    selected.value && /\.(png|jpe?g|gif|webp|svg)$/i.test(selected.value.name),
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
              placeholder="筛选包文件…" /></label
          ><TaskStatus
            :state="filesState"
            :error="filesError"
            @cancel="entries.cancel"
            @retry="loadFiles()"
          />
          <div v-for="group in folders" :key="group.name">
            <button
              v-if="group.name"
              class="tree-folder"
              :aria-expanded="!collapsed.has(group.name)"
              @click="toggle(group.name)"
            >
              <Icon
                :name="collapsed.has(group.name) ? 'chevron' : 'down'"
                :size="12"
              /><Icon name="folder" :size="16" />{{ group.name }}</button
            ><template v-if="!collapsed.has(group.name)"
              ><button
                v-for="item in group.items"
                :key="item.index"
                class="tree-file"
                :class="{ 'nested-file': group.name }"
                :title="`${item.name} (#${item.index})`"
                @click="select(item)"
              >
                <Icon
                  :name="
                    item.is_directory
                      ? 'folder'
                      : item.name.endsWith('.abc')
                        ? 'code'
                        : item.name.endsWith('.index')
                          ? 'grid'
                          : 'file'
                  "
                  :size="16"
                /><span>{{ item.name.split("/").pop() || item.name }}</span
                ><small>#{{ item.index }}</small>
              </button></template
            >
          </div>
          <Pagination
            v-if="files"
            v-bind="files"
            :busy="busy"
            @page="loadFiles"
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

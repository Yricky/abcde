<script setup lang="ts">
import { watch } from "vue";
import Icon from "../components/Icon.vue";
import Navigation from "../components/Navigation.vue";
import TaskStatus from "../components/TaskStatus.vue";
import SearchView from "./SearchView.vue";
import { useTask } from "../api/useTask";
const props = defineProps<{
  workspace: string;
  entry?: number;
  name: string;
}>();
const section = defineModel<string>("section", { default: "modules" });
const emit = defineEmits<{
  module: [id: string, name: string];
  method: [id: string, name: string];
}>();
const info = useTask("abc");
const checksum = useTask("checksum");
const { data, state, error } = info;
const { data: checked, state: checksumState, error: checksumError } = checksum;
const scope = () => ({ session: props.workspace, entry: props.entry });
function load() {
  void info.execute(scope());
}
watch(
  section,
  (value) => {
    if (value === "info" && !data.value) load();
  },
  { immediate: true },
);
</script>
<template>
  <section class="page-layout">
    <nav class="page-rail" aria-label="ABC 页面导航">
      <button
        v-for="item in [
          { id: 'modules', label: '模块列表', icon: 'tree' },
          { id: 'info', label: 'ABC 信息', icon: 'info' },
          { id: 'search', label: '搜索方法和字符串', icon: 'search' },
        ]"
        :key="item.id"
        :aria-label="item.label"
        :title="item.label"
        :class="{ selected: section === item.id }"
        @click="section = item.id"
      >
        <Icon :name="item.icon" :size="20" />
      </button>
    </nav>
    <div class="page-content">
      <Navigation
        v-if="section === 'modules'"
        :workspace="workspace"
        :entry="entry"
        @module="(id, name) => emit('module', id, name)"
      />
      <SearchView
        v-else-if="section === 'search'"
        :workspace="workspace"
        :entry="entry"
        :name="name"
        @method="(id, name) => emit('method', id, name)"
      />
      <div v-else class="view-fill">
        <TaskStatus
          :state="state"
          :error="error"
          @cancel="info.cancel"
          @retry="load"
        />
        <div v-if="data" class="scroll-content">
          <header class="content-heading">
            <div>
              <span class="eyebrow">ABC 文件信息</span>
              <h1>{{ name }}</h1>
            </div>
            <button class="outline-button" @click="section = 'search'">
              <Icon name="search" :size="16" />搜索方法
            </button>
          </header>
          <dl class="detail-dl">
            <dt>文件版本</dt>
            <dd class="mono">{{ data.version.join(".") }}</dd>
            <dt>文件大小</dt>
            <dd>{{ data.file_size }} bytes</dd>
            <dt>Record 数量</dt>
            <dd>{{ data.class_count }}</dd>
            <dt>方法数量</dt>
            <dd>{{ data.method_count }}</dd>
            <dt>校验和</dt>
            <dd class="checksum-row">
              <code>{{ data.checksum }}</code
              ><button class="text-button" @click="checksum.execute(scope())">
                检查校验和</button
              ><span v-if="checked" :class="{ warning: !checked.matches }"
                >{{ checked.matches ? "校验和一致" : "校验和不一致" }}（stored
                {{ checked.stored }} / computed {{ checked.computed }}）</span
              >
            </dd>
          </dl>
          <TaskStatus
            :state="checksumState"
            :error="checksumError"
            @cancel="checksum.cancel"
            @retry="checksum.execute(scope())"
          />
          <section class="data-section">
            <div class="section-heading"><h2>Header</h2></div>
            <pre class="json-block">{{
              JSON.stringify(data.header, null, 2)
            }}</pre>
          </section>
        </div>
      </div>
    </div>
  </section>
</template>

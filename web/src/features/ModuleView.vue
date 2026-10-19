<script setup lang="ts">
import { ref, watch } from "vue";
import CodeEditor from "../editor/CodeEditor.vue";
import Icon from "../components/Icon.vue";
import TaskStatus from "../components/TaskStatus.vue";
import Pagination from "../components/Pagination.vue";
import { useTask } from "../api/useTask";
const props = defineProps<{
  id: string;
  workspace: string;
  entry?: number;
  theme: "dark" | "light";
  fontSize: number;
}>();
const emit = defineEmits<{ method: [id: string, name: string] }>();
const mode = defineModel<string>("section", { default: "source" });
const task = useTask("module");
const methodsTask = useTask("methods");
const { data: module, state, error } = task;
const {
  data: methods,
  state: methodsState,
  error: methodsError,
  busy,
} = methodsTask;
const methodFilter = ref("");
const scope = () => ({
  session: props.workspace,
  entry: props.entry,
  record: props.id,
});
function load() {
  void task.execute(scope());
}
function loadMethods(offset = 0) {
  void methodsTask.execute({
    ...scope(),
    query: methodFilter.value,
    offset,
    limit: 100,
  });
}
load();
watch(
  [mode, methodFilter],
  () => {
    if (mode.value === "structure") loadMethods();
  },
  { immediate: true },
);
</script>
<template>
  <section class="module-view view-fill">
    <div class="page-context">
      <span>{{ module?.directory }}</span
      ><Icon name="chevron" :size="12" /><strong>{{
        module?.name ?? id
      }}</strong
      ><span class="spacer" /><span class="label-muted">ABC Record</span>
    </div>
    <div class="view-tabs" role="tablist" aria-label="模块视图">
      <button
        v-for="item in [
          { id: 'source', name: '模块源码', icon: 'code' },
          { id: 'structure', name: '结构信息', icon: 'tree' },
        ]"
        :key="item.id"
        role="tab"
        :aria-selected="mode === item.id"
        :class="{ selected: mode === item.id }"
        @click="mode = item.id"
      >
        <Icon :name="item.icon" :size="16" />{{ item.name }}</button
      ><span class="spacer" /><span
        v-if="module"
        class="status-label"
        :class="{ warning: module.source === null }"
        >{{ module.source === null ? "无法完整恢复" : "恢复完成" }}</span
      >
    </div>
    <TaskStatus
      :state="state"
      :error="error"
      @cancel="task.cancel"
      @retry="load"
    />
    <template v-if="module">
      <details
        v-if="mode === 'source' && module.source !== null && module.diagnostic"
        class="source-diagnostic"
      >
        <summary>恢复诊断</summary>
        <pre class="json-block">{{ module.diagnostic }}</pre>
      </details>
      <div v-if="mode === 'source'" class="source-layout">
        <CodeEditor
          v-if="module.source !== null"
          :source="module.source"
          :filename="`${module.name}.mjs`"
          :model-key="JSON.stringify([workspace, entry, id, 'source'])"
          :theme="theme"
          :font-size="fontSize"
        />
        <div v-else class="failure-pane">
          <div class="failure-symbol"><Icon name="warning" :size="25" /></div>
          <span class="eyebrow">模块恢复未完成</span>
          <h2>没有生成完整源码</h2>
          <pre class="diagnostic">{{
            module.diagnostic ?? "服务未提供恢复诊断"
          }}</pre>
          <button class="primary-button" @click="mode = 'structure'">
            查看结构与方法
          </button>
        </div>
      </div>
      <div v-else class="scroll-content structure-view">
        <header class="content-heading">
          <span class="large-module-glyph">M</span>
          <div>
            <h1>{{ module.name }}</h1>
            <p>{{ module.id }}</p>
          </div>
        </header>
        <section class="data-section">
          <div class="section-heading">
            <h2>模块导入</h2>
            <span class="count">{{ module.imports.length }}</span>
          </div>
          <p
            v-for="(request, index) in module.imports"
            :key="index"
            class="mono"
          >
            {{ request }}
          </p>
        </section>
        <section class="data-section">
          <div class="section-heading">
            <h2>字段</h2>
            <span class="count">{{ module.fields.length }}</span>
          </div>
          <pre class="json-block">{{
            JSON.stringify(module.fields, null, 2)
          }}</pre>
        </section>
        <section class="data-section">
          <div class="section-heading">
            <h2>方法</h2>
            <span class="count">{{ module.method_count }}</span
            ><span class="spacer" /><label class="filter-input inline-filter"
              ><Icon name="search" :size="14" /><input
                v-model="methodFilter"
                placeholder="筛选方法…"
                aria-label="筛选方法"
            /></label>
          </div>
          <TaskStatus
            :state="methodsState"
            :error="methodsError"
            @cancel="methodsTask.cancel"
            @retry="loadMethods()"
          />
          <table v-if="methods" class="data-table">
            <thead>
              <tr>
                <th>方法</th>
                <th>种类</th>
                <th>偏移</th>
                <th>Code</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="method in methods.items" :key="method.id">
                <td>
                  <button
                    class="table-link mono"
                    @click="emit('method', method.id, method.name)"
                  >
                    <span class="method-glyph">ƒ</span>{{ method.name }}
                  </button>
                </td>
                <td>{{ method.kind }}</td>
                <td class="mono muted">{{ method.offset }}</td>
                <td>{{ method.no_code ? "No Code" : "Code" }}</td>
              </tr>
            </tbody>
          </table>
          <Pagination
            v-if="methods"
            v-bind="methods"
            :busy="busy"
            @page="loadMethods"
          />
        </section>
        <section class="data-section">
          <div class="section-heading"><h2>模块导出</h2></div>
          <pre class="json-block">{{
            JSON.stringify(module.exports, null, 2)
          }}</pre>
        </section>
      </div></template
    >
  </section>
</template>

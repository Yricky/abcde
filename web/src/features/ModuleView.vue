<script setup lang="ts">
import { computed } from "vue";
import CodeEditor from "../editor/CodeEditor.vue";
import Icon from "../components/Icon.vue";
import TaskStatus from "../components/TaskStatus.vue";
import type { ModuleSection, ModuleTabData } from "../app/tabData";
const props = defineProps<{
  data: ModuleTabData;
  theme: "dark" | "light";
  fontSize: number;
}>();
const emit = defineEmits<{ method: [id: string, name: string] }>();
const tab = props.data;
const task = tab.detail;
const { data: module, state, error } = task;
const record = tab.tab.object ?? "";
const scope = () => ({
  session: tab.tab.workspace,
  entry: tab.tab.entry,
  record,
});
function load(force = false) {
  // `module` returns the complete record detail (fields, imports and every
  // method), so the structure view filters locally with no paging requests.
  if (force || task.state.value === "idle") void task.execute(scope());
}
load();
const sourceMode = computed(() =>
  tab.sourceMode === "simplified" && module.value?.simplified_source != null
    ? "simplified"
    : "full",
);
const displayedSource = computed(() =>
  sourceMode.value === "simplified"
    ? module.value?.simplified_source
    : module.value?.source,
);
const methods = computed(() => {
  const query = tab.methodFilter.trim().toLowerCase();
  const items = module.value?.methods ?? [];
  return query
    ? items.filter((method) => method.name.toLowerCase().includes(query))
    : items;
});
</script>
<template>
  <section class="module-view view-fill">
    <div class="page-context">
      <span>{{ module?.directory }}</span
      ><Icon name="chevron" :size="12" /><strong>{{
        module?.name ?? record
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
        :aria-selected="tab.section === item.id"
        :class="{ selected: tab.section === item.id }"
        @click="tab.section = item.id as ModuleSection"
      >
        <Icon :name="item.icon" :size="16" />{{ item.name }}</button
      ><span class="spacer" /><span
        v-if="module"
        class="status-label"
        :class="{ warning: module.source === null }"
        >{{ module.source === null ? "无法完整恢复" : module.source_format === "arkts" ? "Ark 源码已恢复" : "恢复完成" }}</span
      >
    </div>
    <TaskStatus
      :state="state"
      :error="error"
      @cancel="task.cancel"
      @retry="load(true)"
    />
    <template v-if="module">
      <label v-if="tab.section === 'source'" class="module-source-mode">
        源码显示
        <select v-model="tab.sourceMode" aria-label="源码显示">
          <option value="full">完整源码</option>
          <option
            value="simplified"
            :disabled="module.simplified_source == null"
          >简化源码</option>
        </select>
      </label>
      <details
        v-if="tab.section === 'source' && module.simplification_diagnostic"
        class="source-diagnostic"
      >
        <summary>简化诊断</summary>
        <pre class="json-block">{{ module.simplification_diagnostic }}</pre>
      </details>
      <details
        v-if="
          tab.section === 'source' &&
          module.source !== null &&
          module.diagnostic
        "
        class="source-diagnostic"
      >
        <summary>恢复诊断</summary>
        <pre class="json-block">{{ module.diagnostic }}</pre>
      </details>
      <div v-if="tab.section === 'source'" class="source-layout">
        <CodeEditor
          v-if="displayedSource != null"
          :key="sourceMode"
          :source="displayedSource"
          :filename="`${module.name}.${module.source_extension ?? 'mjs'}`"
          :model-key="
            JSON.stringify([tab.tab.workspace, tab.tab.entry, record, 'source', sourceMode])
          "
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
          <button class="primary-button" @click="tab.section = 'structure'">
            查看结构与方法
          </button>
        </div>
      </div>
      <div v-else class="scroll-content structure-view">
        <header class="content-heading">
          <span class="large-module-glyph"
            ><Icon name="class" :size="32"
          /></span>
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
            <span v-if="module.request_phases?.[index] === 'lazy'" class="label-muted"> · lazy</span>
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
            <span class="count"
              >{{ methods.length }} / {{ module.method_count }}</span
            ><span class="spacer" /><label class="filter-input inline-filter"
              ><Icon name="search" :size="14" /><input
                v-model="tab.methodFilter"
                placeholder="筛选方法…"
                aria-label="筛选方法"
            /></label>
          </div>
          <table v-if="methods.length" class="data-table">
            <thead>
              <tr>
                <th>方法</th>
                <th>种类</th>
                <th>偏移</th>
                <th>Code</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="method in methods" :key="method.id">
                <td>
                  <button
                    class="table-link mono"
                    @click="emit('method', method.id, method.name)"
                  >
                    <Icon name="method" :size="16" />{{ method.name }}
                  </button>
                </td>
                <td>{{ method.kind }}</td>
                <td class="mono muted">{{ method.offset }}</td>
                <td>{{ method.no_code ? "No Code" : "Code" }}</td>
              </tr>
            </tbody>
          </table>
          <p v-else class="small-empty">没有匹配的方法</p>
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

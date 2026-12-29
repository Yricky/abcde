<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import ImportCallsView from "./ImportCallsView.vue";
import CodeEditor from "../editor/CodeEditor.vue";
import Icon from "../components/Icon.vue";
import TaskStatus from "../components/TaskStatus.vue";
import type { ModuleSection, ModuleTabData } from "../app/tabData";
const props = defineProps<{
  data: ModuleTabData;
  theme: "dark" | "light";
  fontSize: number;
}>();
const emit = defineEmits<{ method: [id: string, name: string, pc?: number] }>();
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
watch(module, (value) => {
  if (value?.source_extension) {
    tab.tab.label = `${value.name}.${value.source_extension}`;
  }
}, { immediate: true });
const sourceStatus = computed(() => {
  if (module.value?.source == null) return "无法完整恢复";
  if (module.value.source_format === "commonjs") return "CommonJS 源码已恢复";
  if (module.value.source_format === "arkts") return "Ark 源码已恢复";
  return "恢复完成";
});
const sourceMode = computed(() =>
  tab.sourceMode === "simplified" && module.value?.simplified_source != null
    ? "simplified"
    : "full",
);
const hasDiagnostic = computed(
  () =>
    module.value != null &&
    (Boolean(module.value.diagnostic) ||
      Boolean(module.value.simplification_diagnostic)),
);
const diagOpen = ref(false);
const diagAnchor = ref<HTMLElement>();
function onDocumentPointerDown(event: PointerEvent) {
  if (!diagOpen.value) return;
  const el = diagAnchor.value;
  if (el && event.target instanceof Node && !el.contains(event.target)) {
    diagOpen.value = false;
  }
}
function onDocumentKeydown(event: KeyboardEvent) {
  if (event.key === "Escape" && diagOpen.value) diagOpen.value = false;
}
onMounted(() => {
  document.addEventListener("pointerdown", onDocumentPointerDown);
  document.addEventListener("keydown", onDocumentKeydown);
});
onBeforeUnmount(() => {
  document.removeEventListener("pointerdown", onDocumentPointerDown);
  document.removeEventListener("keydown", onDocumentKeydown);
});
watch(
  () => tab.section,
  () => {
    diagOpen.value = false;
  },
);
const displayedSource = computed(() =>
  sourceMode.value === "simplified"
    ? module.value?.simplified_source
    : module.value?.source,
);
const byOffset = computed(
  () => new Map((module.value?.methods ?? []).map((method) => [method.offset, method])),
);
function openMethod(offset: number, pc?: number) {
  const method = byOffset.value.get(offset);
  if (method) emit("method", method.id, method.name, pc);
}
const hex = (value: number) => `0x${value.toString(16)}`;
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
          { id: 'calls', name: '导入调用', icon: 'link' },
        ]"
        :key="item.id"
        role="tab"
        :aria-selected="tab.section === item.id"
        :class="{ selected: tab.section === item.id }"
        @click="tab.section = item.id as ModuleSection"
      >
        <Icon :name="item.icon" :size="16" />{{ item.name }}</button
      ><span class="spacer" /><select
        v-if="tab.section === 'source' && module"
        v-model="tab.sourceMode"
        class="source-mode-select"
        aria-label="源码显示"
        title="源码显示"
      >
        <option value="full">完整源码</option>
        <option value="simplified" :disabled="module.simplified_source == null">
          简化源码
        </option></select
      ><span
        v-if="module"
        class="status-label"
        :class="{ warning: module.source === null }"
        >{{ sourceStatus }}</span
      ><div v-if="module && hasDiagnostic" ref="diagAnchor" class="diagnostic-anchor">
        <button
          type="button"
          class="icon-button diagnostic-trigger"
          aria-label="恢复诊断"
          title="查看恢复诊断"
          :aria-expanded="diagOpen"
          @click.stop="diagOpen = !diagOpen"
        >
          <Icon name="warning" :size="15" />
        </button>
        <div
          v-if="diagOpen"
          class="diagnostic-popup"
          role="dialog"
          aria-label="恢复诊断详情"
        >
          <div class="diagnostic-popup-head">
            <strong>诊断详情</strong>
            <button
              type="button"
              class="icon-button"
              aria-label="关闭诊断弹窗"
              @click="diagOpen = false"
            >
              <Icon name="close" :size="14" />
            </button>
          </div>
          <template v-if="module.diagnostic">
            <div class="eyebrow">恢复诊断</div>
            <pre class="json-block">{{ module.diagnostic }}</pre>
          </template>
          <template v-if="module.simplification_diagnostic">
            <div class="eyebrow">简化诊断</div>
            <pre class="json-block">{{ module.simplification_diagnostic }}</pre>
          </template>
        </div>
      </div>
    </div>
    <TaskStatus
      :state="state"
      :error="error"
      @cancel="task.cancel"
      @retry="load(true)"
    />
    <template v-if="module">
      <div v-if="tab.section === 'source'" class="source-layout">
        <CodeEditor
          v-if="displayedSource != null"
          :key="`source:${record}`"
          :source="displayedSource"
          :language="module.source_format === 'arkts' ? 'typescript' : 'javascript'"
          :filename="`${module.name}.${module.source_extension ?? 'mjs'}`"
          :model-key="
            JSON.stringify([tab.tab.workspace, tab.tab.entry, record, 'source'])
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
      <ImportCallsView
        v-else-if="tab.section === 'calls'"
        :tab="tab"
        :methods="byOffset"
        @method="openMethod"
      />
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
        <section
          v-if="module.sendable_classes?.length || module.sendable_diagnostics?.length"
          class="data-section"
        >
          <div class="section-heading">
            <h2>Sendable 类</h2>
            <span class="count">{{ module.sendable_classes?.length ?? 0 }}</span>
          </div>
          <details
            v-for="shared in module.sendable_classes"
            :key="`${shared.owner_method}/${shared.instruction_offset}`"
            class="shared-class"
          >
            <summary>
              <strong class="mono">{{ shared.name || "匿名类" }}</strong>
              <span class="label-muted">
                {{ shared.fields.length }} 个字段 · {{ shared.members.length }} 个方法
              </span>
            </summary>
            <p class="muted">
              定义位置
              <button class="table-link mono" @click="openMethod(shared.owner_method, shared.instruction_offset)">
                {{ hex(shared.owner_method) }}
              </button>
              · PC {{ hex(shared.instruction_offset) }} · 字段表 {{ hex(shared.field_literal_offset) }}
            </p>
            <table class="data-table">
              <thead>
                <tr><th>成员</th><th>种类</th><th>方法偏移 / 类型掩码</th></tr>
              </thead>
              <tbody>
                <tr>
                  <td>
                    <button class="table-link mono" @click="openMethod(shared.constructor)">
                      constructor
                    </button>
                  </td>
                  <td>构造器</td>
                  <td class="mono">{{ hex(shared.constructor) }}</td>
                </tr>
                <tr v-for="(field, index) in shared.fields" :key="`field-${index}`">
                  <td class="mono">{{ field.name }}</td>
                  <td>{{ field.is_static ? "静态字段" : "实例字段" }}</td>
                  <td class="mono">{{ hex(field.type_mask) }}</td>
                </tr>
                <tr v-for="(member, index) in shared.members" :key="`member-${index}`">
                  <td>
                    <button class="table-link mono" @click="openMethod(member.method)">
                      {{ member.key }}
                    </button>
                  </td>
                  <td>{{ member.is_static ? "静态方法" : "实例方法" }} · {{ member.kind }}</td>
                  <td class="mono">{{ hex(member.method) }}</td>
                </tr>
              </tbody>
            </table>
          </details>
          <details v-if="module.sendable_diagnostics?.length">
            <summary>部分方法的共享类结构无法读取</summary>
            <pre class="json-block">{{ module.sendable_diagnostics.join("\n") }}</pre>
          </details>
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

<style scoped>
.source-mode-select {
  align-self: center;
  color: var(--text);
  background: var(--surface);
  border: 1px solid var(--line-soft);
  border-radius: 4px;
  padding: 2px 6px;
  font-size: 12px;
}
.diagnostic-anchor {
  position: relative;
  align-self: center;
  display: flex;
  align-items: center;
}
.diagnostic-trigger {
  width: 24px;
  height: 24px;
  color: var(--warning);
}
.diagnostic-trigger:hover {
  color: var(--warning);
}
.diagnostic-popup {
  position: absolute;
  top: calc(100% + 8px);
  right: 0;
  z-index: 60;
  width: min(420px, 75vw);
  max-height: 55vh;
  overflow: auto;
  padding: 10px 12px;
  background: var(--surface-high);
  border: 1px solid var(--line);
  border-radius: 8px;
  box-shadow: var(--shadow);
  color: var(--text);
}
.diagnostic-popup-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 6px;
  font-size: 12px;
}
.diagnostic-popup .eyebrow {
  margin: 6px 0 4px;
  color: var(--warning);
  font-size: 11px;
}
.diagnostic-popup .json-block {
  margin: 0 0 6px;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.shared-class summary {
  cursor: pointer;
  padding: 8px 0;
  overflow-wrap: anywhere;
}
.shared-class summary strong {
  margin-right: 12px;
}
.shared-class p {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  align-items: center;
}
</style>

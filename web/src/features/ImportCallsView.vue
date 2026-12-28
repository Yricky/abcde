<script setup lang="ts">
import { computed } from "vue";
import type { MethodBrief } from "../api/types";
import type { ModuleTabData } from "../app/tabData";
import Icon from "../components/Icon.vue";
import TaskStatus from "../components/TaskStatus.vue";

const props = defineProps<{ tab: ModuleTabData; methods: Map<number, MethodBrief> }>();
const emit = defineEmits<{ method: [offset: number, pc: number] }>();
const tab = props.tab;
const task = tab.calls;
const { data, state, error } = task;
function load() {
  void task.execute({
    session: tab.tab.workspace,
    entry: tab.tab.entry,
    record: tab.tab.object ?? "",
  });
}
if (state.value === "idle") load();

function selector(name: string | null) {
  if (name == null) return "[…]";
  return /^[$_\p{ID_Start}][$\u200C\u200D_\p{ID_Continue}]*$/u.test(name)
    ? `.${name}`
    : `[${JSON.stringify(name)}]`;
}
const rows = computed(() => {
  const report = data.value;
  if (!report) return [];
  return report.items.map((item) => {
    const binding = report.imports[item.import_index];
    const method = props.methods.get(item.method);
    const path = (binding.imported ?? binding.local) + item.path.map(selector).join("");
    const args = item.argument_count === 0 ? "()" : "(…)";
    const arity = item.argument_count == null ? "动态参数列表" : `${item.argument_count} 个实参`;
    const call = `${item.kind === "Construct" ? "new " : ""}${path}${args}`;
    const phase = binding.phase === "Lazy" ? "lazy" : "eager";
    const pc = `0x${item.pc.toString(16)}`;
    return {
      item, method, call, arity, phase, pc, source: binding.source,
      search: [method?.name, binding.source, call, pc, item.opcode, phase].join(" ").toLowerCase(),
    };
  });
});
const matches = computed(() => {
  const query = tab.callFilter.trim().toLowerCase();
  return query ? rows.value.filter((row) => row.search.includes(query)) : rows.value;
});
</script>

<template>
  <section class="scroll-content calls-view" aria-label="导入调用来源">
    <TaskStatus :state="state" :error="error" @cancel="task.cancel" @retry="load" />
    <template v-if="data">
      <div class="section-heading">
        <h2>导入调用候选</h2>
        <span class="count"
          >{{ matches.length }} / {{ data.total
          }}<template v-if="data.limited">（部分扫描）</template></span
        >
        <span class="spacer" />
        <label class="filter-input inline-filter">
          <Icon name="search" :size="14" />
          <input
            v-model="tab.callFilter"
            placeholder="筛选方法、依赖或属性…"
            aria-label="筛选导入调用"
          />
        </label>
      </div>
      <p class="muted">
        按函数内的赋值和属性读取追溯。一个调用可能有多个来源，动态属性显示为 […]。点击方法可定位到调用指令。
      </p>
      <p v-if="data.limited || data.cyclic || data.truncated || data.unmapped" class="notice-inline" role="status">
        部分来源未能完整追溯
        <span v-if="data.cyclic">循环引用 {{ data.cyclic }}</span>
        <span v-if="data.truncated">路径截断 {{ data.truncated }}</span>
        <span v-if="data.unmapped">无法定位调用 {{ data.unmapped }}</span>
        <span v-if="data.limited">结果达到预算上限，计数仅覆盖已扫描部分</span>
      </p>
      <table v-if="matches.length" class="data-table">
        <thead>
          <tr><th>调用来源</th><th>模块请求</th><th>所在方法 · PC</th></tr>
        </thead>
        <tbody>
          <tr
            v-for="row in matches"
            :key="JSON.stringify([row.item.method, row.item.pc, row.item.import_index, row.item.path])"
          >
            <td>
              <code :title="row.arity">{{ row.call }}</code>
              <span v-if="row.item.alternatives > 1" class="count">多来源</span>
              <span v-if="row.item.cycle || row.item.truncated" class="count">部分路径</span>
            </td>
            <td>
              <span class="count">{{ row.phase }}</span>
              <code>{{ row.source }}</code>
            </td>
            <td>
              <button
                v-if="row.method"
                class="table-link mono"
                :title="`在反汇编中查看 ${row.item.opcode}`"
                @click="emit('method', row.item.method, row.item.pc)"
              >
                <Icon name="method" :size="15" />{{ row.method.name }} · {{ row.pc }}
              </button>
              <span v-else class="mono">{{ row.item.method }} · {{ row.pc }}</span>
            </td>
          </tr>
        </tbody>
      </table>
      <p v-else class="small-empty">
        {{ data.total ? "没有匹配的导入调用" : "未找到能追溯到导入绑定的调用" }}
      </p>
    </template>
    <p v-else-if="state === 'failed'" class="muted">
      追溯依赖完整的模块 IR。仍可在结构信息中查看导入和方法。
    </p>
  </section>
</template>

<style scoped>
.calls-view {
  padding: 10px 12px;
}
.section-heading {
  flex-wrap: wrap;
}
.calls-view p {
  margin: 8px 0 12px;
  line-height: 1.5;
  overflow-wrap: anywhere;
}
.data-table {
  min-width: 530px;
  table-layout: fixed;
}
.data-table th:nth-child(2) {
  width: 41%;
}
.data-table td {
  padding: 7px 4px;
  overflow-wrap: anywhere;
  font-size: 12px;
}
.table-link {
  max-width: 100%;
  white-space: normal;
}
.table-link :deep(svg) {
  flex-shrink: 0;
}
.count {
  margin: 0 4px;
}
</style>

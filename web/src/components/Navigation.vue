<script setup lang="ts">
import { computed, ref } from "vue";
import Icon from "./Icon.vue";
import TaskStatus from "./TaskStatus.vue";
import VirtualTree from "./VirtualTree.vue";
import {
  buildTree,
  flattenTree,
  matchingLeafCount,
  toggleExpanded,
  type TreeRow,
} from "../app/tree";
import type { AbcTabData } from "../app/tabData";
import type { ModuleBrief } from "../api/types";

const props = defineProps<{ data: AbcTabData }>();
const emit = defineEmits<{ module: [id: string, name: string] }>();
const tab = props.data;
const task = tab.modules;
const { data, state, error } = task;
const expanded = ref<Set<string>>(new Set());

function load(force = false) {
  if (force || task.state.value === "idle")
    void task.execute({ session: tab.tab.workspace, entry: tab.tab.entry });
}
load();

const tree = computed(() =>
  buildTree<ModuleBrief>(data.value?.items ?? [], {
    pathOf: (item) => item.id,
    keyOf: (item) => item.id,
  }),
);
const rows = computed(() =>
  flattenTree(tree.value, expanded.value, tab.moduleFilter),
);
const shown = computed(() =>
  matchingLeafCount(tree.value, tab.moduleFilter),
);
function toggle(row: TreeRow) {
  const next = new Set(expanded.value);
  toggleExpanded(next, row.path, row.path.split("/"));
  expanded.value = next;
}
function choose(row: TreeRow) {
  if (row.kind !== "leaf") return;
  const item = row.value as ModuleBrief;
  emit("module", item.id, item.name);
}
</script>
<template>
  <section class="module-browser">
    <label class="filter-input"
      ><Icon name="search" :size="16" /><input
        v-model="tab.moduleFilter"
        placeholder="筛选模块…"
        aria-label="筛选模块"
      /><span v-if="data"
        >{{ shown }} / {{ data.total }} 个模块</span
      ></label
    >
    <TaskStatus
      :state="state"
      :error="error"
      @cancel="task.cancel"
      @retry="load(true)"
    />
    <VirtualTree
      v-if="data"
      :rows="rows"
      label="ABC 模块树"
      @toggle="toggle"
      @select="choose"
    />
    <p v-if="data && !rows.length" class="small-empty">没有匹配的模块</p>
  </section>
</template>

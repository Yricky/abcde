<script setup lang="ts">
import { computed, ref, watch } from "vue";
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
import { useTask } from "../api/useTask";
import type { ModuleBrief } from "../api/types";

const props = defineProps<{ workspace: string; entry?: number }>();
const emit = defineEmits<{ module: [id: string, name: string] }>();
const filter = ref("");
const expanded = ref<Set<string>>(new Set());
const task = useTask("modules");
const { data, state, error } = task;

function load() {
  // Fetch the complete module list once. Filtering and expansion are local,
  // matching the Compose tree and avoiding pagination round trips.
  return task.execute({ session: props.workspace, entry: props.entry });
}
watch([() => props.workspace, () => props.entry], () => void load(), {
  immediate: true,
});

const tree = computed(() =>
  buildTree<ModuleBrief>(data.value?.items ?? [], {
    pathOf: (item) => item.id,
    keyOf: (item) => item.id,
  }),
);
const rows = computed(() =>
  flattenTree(tree.value, expanded.value, filter.value),
);
const shown = computed(() =>
  matchingLeafCount(tree.value, filter.value),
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
        v-model="filter"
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
      @retry="load"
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

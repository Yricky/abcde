<script setup lang="ts">
import { onBeforeUnmount, ref, shallowRef, watch } from "vue";
import Icon from "../components/Icon.vue";
import TaskStatus from "../components/TaskStatus.vue";
import ResourceCanvas from "../resources/ResourceCanvas.vue";
import { useTask } from "../api/useTask";
import type { ResourceMatrix, ResourceMatrixRow } from "../api/types";
const props = defineProps<{
  workspace: string;
  entry?: number;
  name: string;
}>();
const filter = ref("");
const type = ref("");
const metadata = shallowRef<ResourceMatrix>();
const rows = shallowRef(new Map<number, ResourceMatrixRow>());
const revision = ref(0);
const task = useTask("resource_matrix");
const { state, error } = task;
let timer: ReturnType<typeof setTimeout> | undefined;

async function load() {
  // The complete (filtered) matrix is fetched once and rendered through the
  // fixed-height canvas. Scrolling never requests another page.
  const result = await task.execute({
    session: props.workspace,
    entry: props.entry,
    query: filter.value,
    type: type.value || undefined,
  });
  if (!result) return;
  metadata.value = result;
  type.value = result.type;
  rows.value = new Map(result.items.map((row, index) => [index, row]));
  revision.value++;
}
function choose(value: string) {
  if (value === type.value) return;
  type.value = value;
  void load();
}
watch(filter, () => {
  clearTimeout(timer);
  timer = setTimeout(() => void load(), 180);
});
watch(
  [() => props.workspace, () => props.entry],
  () => {
    type.value = "";
    clearTimeout(timer);
    void load();
  },
  { immediate: true },
);
onBeforeUnmount(() => clearTimeout(timer));
</script>
<template>
  <section class="view-fill resource-view" :aria-label="name">
    <label class="filter-input resource-filter"
      ><Icon name="search" :size="16" /><input
        v-model="filter"
        placeholder="搜索"
        aria-label="搜索资源名称或内容"
    /></label>
    <div class="resource-layout">
      <aside class="resource-types" aria-label="资源类型">
        <button
          v-for="item in metadata?.types"
          :key="item"
          :aria-pressed="type === item"
          @click="choose(item)"
        >
          {{ type === item ? "> " : "" }}{{ item.toUpperCase() }}({{
            metadata?.counts[item]
          }})
        </button>
      </aside>
      <ResourceCanvas
        :key="revision"
        :session="workspace"
        :total="metadata?.total ?? 0"
        :groups="metadata?.groups ?? []"
        :rows="rows"
      />
    </div>
    <div class="resource-status">
      <TaskStatus
        :state="state"
        :error="error"
        @cancel="task.cancel"
        @retry="load"
      />
    </div>
  </section>
</template>

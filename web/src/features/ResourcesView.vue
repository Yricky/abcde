<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from "vue";
import Icon from "../components/Icon.vue";
import TaskStatus from "../components/TaskStatus.vue";
import ResourceCanvas from "../resources/ResourceCanvas.vue";
import type { ResourcesTabData } from "../app/tabData";
const props = defineProps<{ data: ResourcesTabData }>();
const tab = props.data;
const task = tab.matrix;
const { data: metadata, state, error } = task;
const revision = ref(0);
const rows = computed(
  () =>
    new Map(
      (metadata.value?.items ?? []).map((row, index) => [index, row] as const),
    ),
);
let timer: ReturnType<typeof setTimeout> | undefined;

async function load(force = false) {
  // The complete (filtered) matrix is fetched once and rendered through the
  // fixed-height canvas. Scrolling never requests another page.
  if (!force && task.state.value !== "idle") return;
  const result = await task.execute({
    session: tab.tab.workspace,
    entry: tab.tab.entry,
    query: tab.filter,
    type: tab.type || undefined,
  });
  if (!result) return;
  tab.type = result.type;
  revision.value++;
}
function choose(value: string) {
  if (value === tab.type) return;
  tab.type = value;
  void load(true);
}
watch(
  () => tab.filter,
  () => {
    clearTimeout(timer);
    timer = setTimeout(() => void load(true), 180);
  },
);
onBeforeUnmount(() => clearTimeout(timer));
void load();
</script>
<template>
  <section class="view-fill resource-view" :aria-label="tab.tab.label">
    <label class="filter-input resource-filter"
      ><Icon name="search" :size="16" /><input
        v-model="tab.filter"
        placeholder="搜索"
        aria-label="搜索资源名称或内容"
    /></label>
    <div class="resource-layout">
      <aside class="resource-types" aria-label="资源类型">
        <button
          v-for="item in metadata?.types"
          :key="item"
          :aria-pressed="tab.type === item"
          @click="choose(item)"
        >
          {{ tab.type === item ? "> " : "" }}{{ item.toUpperCase() }}({{
            metadata?.counts[item]
          }})
        </button>
      </aside>
      <ResourceCanvas
        :key="revision"
        :session="tab.tab.workspace"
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
        @retry="load(true)"
      />
    </div>
  </section>
</template>

<script setup lang="ts">
import { onBeforeUnmount, ref, shallowRef, watch } from "vue";
import Icon from "../components/Icon.vue";
import TaskStatus from "../components/TaskStatus.vue";
import ResourceCanvas from "../resources/ResourceCanvas.vue";
import { useTask } from "../api/useTask";
import type { ResourceMatrixPage, ResourceMatrixRow } from "../api/types";
const props = defineProps<{
  workspace: string;
  entry?: number;
  name: string;
}>();
const filter = ref("");
const type = ref("");
const metadata = shallowRef<ResourceMatrixPage>();
const rows = shallowRef(new Map<number, ResourceMatrixRow>());
const task = useTask("resource_matrix");
const { state, error, busy } = task;
const pages = new Map<number, ResourceMatrixRow[]>();
let start = 0,
  end = 1;
const epoch = ref(0);
let timer: ReturnType<typeof setTimeout>;
let filterTimer: ReturnType<typeof setTimeout>;
let pendingFilter = false;
const size = 100;
function visiblePages() {
  return metadata.value
    ? Array.from(
        {
          length: Math.max(1, Math.ceil(end / size) - Math.floor(start / size)),
        },
        (_, i) => (Math.floor(start / size) + i) * size,
      )
    : [0];
}
async function ensure() {
  if (busy.value || pendingFilter) return;
  const token = epoch.value;
  const offsets = visiblePages();
  for (const offset of offsets) {
    if (pages.has(offset)) continue;
    const result = await task.execute({
      session: props.workspace,
      entry: props.entry,
      query: filter.value,
      type: type.value || undefined,
      offset,
      limit: size,
    });
    if (token !== epoch.value || !result) return;
    metadata.value = result;
    type.value = result.type;
    pages.set(offset, result.items);
    // Bound the browser cache while allowing the visible range to span pages.
    while (pages.size > 6) pages.delete(pages.keys().next().value!);
    rows.value = new Map(
      [...pages].flatMap(([base, items]) =>
        items.map((row, i) => [base + i, row] as const),
      ),
    );
  }
  if (
    token === epoch.value &&
    start < (metadata.value?.total ?? 0) &&
    visiblePages().some((offset) => !pages.has(offset))
  )
    void ensure();
}
function range(first: number, last: number) {
  if (start === first && end === last) return;
  start = first;
  end = last;
  clearTimeout(timer);
  timer = setTimeout(() => void ensure(), 60);
}
function reset() {
  clearTimeout(filterTimer);
  pendingFilter = false;
  epoch.value++;
  task.cancel();
  pages.clear();
  rows.value = new Map();
  metadata.value = undefined;
  start = 0;
  end = 1;
  void ensure();
}
function choose(value: string) {
  if (value !== type.value) {
    type.value = value;
    reset();
  }
}
watch(filter, () => {
  clearTimeout(filterTimer);
  pendingFilter = true;
  epoch.value++;
  task.cancel();
  pages.clear();
  rows.value = new Map();
  metadata.value = undefined;
  start = 0;
  end = 1;
  filterTimer = setTimeout(() => {
    pendingFilter = false;
    void ensure();
  }, 180);
});
onBeforeUnmount(() => {
  clearTimeout(timer);
  clearTimeout(filterTimer);
});
void ensure();
</script>
<template>
  <section class="view-fill resource-view" :aria-label="name">
    <label class="filter-input resource-filter"
      ><Icon name="search" :size="12" /><input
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
        :key="epoch"
        :session="workspace"
        :total="metadata?.total ?? 0"
        :groups="metadata?.groups ?? []"
        :rows="rows"
        @range="range"
      />
    </div>
    <div class="resource-status">
      <TaskStatus
        :state="state"
        :error="error"
        @cancel="task.cancel"
        @retry="ensure"
      />
    </div>
  </section>
</template>

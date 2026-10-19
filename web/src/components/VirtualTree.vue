<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  watch,
} from "vue";
import Icon from "./Icon.vue";
import type { TreeRow } from "../app/tree";

const props = withDefaults(
  defineProps<{
    rows: TreeRow[];
    selected?: string;
    label: string;
    rowHeight?: number;
  }>(),
  { rowHeight: 20, selected: undefined },
);
const emit = defineEmits<{
  toggle: [row: TreeRow];
  select: [row: TreeRow];
}>();

const viewport = ref<HTMLElement>();
const scrollTop = ref(0);
const viewportHeight = ref(0);
const overscan = 12;
let resize: ResizeObserver | undefined;

const start = computed(() =>
  Math.max(
    0,
    Math.floor(scrollTop.value / props.rowHeight) - overscan,
  ),
);
const end = computed(() =>
  Math.min(
    props.rows.length,
    Math.ceil(
      (scrollTop.value + viewportHeight.value) / props.rowHeight,
    ) + overscan,
  ),
);
const visible = computed(() => props.rows.slice(start.value, end.value));
const extent = computed(() => props.rows.length * props.rowHeight);

function onScroll() {
  scrollTop.value = viewport.value?.scrollTop ?? 0;
}
function activate(row: TreeRow) {
  if (row.kind === "folder") emit("toggle", row);
  else emit("select", row);
}
watch(
  () => props.rows,
  () => {
    void nextTick(() => {
      const max = Math.max(0, extent.value - viewportHeight.value);
      if (scrollTop.value > max && viewport.value) {
        viewport.value.scrollTop = max;
        scrollTop.value = max;
      }
    });
  },
);
onMounted(() => {
  viewportHeight.value = viewport.value?.clientHeight ?? 0;
  resize = new ResizeObserver(() => {
    viewportHeight.value = viewport.value?.clientHeight ?? 0;
  });
  if (viewport.value) resize.observe(viewport.value);
});
onBeforeUnmount(() => resize?.disconnect());
</script>
<template>
  <div
    ref="viewport"
    class="virtual-tree"
    role="tree"
    :aria-label="label"
    @scroll.passive="onScroll"
  >
    <div class="virtual-tree-space" :style="{ height: `${extent}px` }">
      <button
        v-for="(row, index) in visible"
        :key="row.key"
        class="tree-row"
        :class="{
          'tree-row-folder': row.kind === 'folder',
          'tree-row-leaf': row.kind === 'leaf',
          selected: selected !== undefined && row.key === selected,
        }"
        :style="{
          top: `${(start + index) * rowHeight}px`,
          height: `${rowHeight}px`,
          paddingLeft: `${4 + row.depth * 12}px`,
        }"
        role="treeitem"
        :aria-level="row.depth + 1"
        :aria-expanded="row.kind === 'folder' ? row.expanded : undefined"
        :data-path="row.path"
        :title="row.path"
        @click="activate(row)"
      >
        <span
          v-if="row.depth"
          class="tree-guides"
          :style="{ width: `${row.depth * 12}px` }"
          aria-hidden="true"
        />
        <Icon
          v-if="row.kind === 'folder'"
          :name="row.expanded ? 'down' : 'chevron'"
          :size="16"
        />
        <span v-else class="tree-chevron-space" aria-hidden="true" />
        <Icon :name="row.icon" :size="16" />
        <span class="tree-label">{{ row.segment }}</span>
        <small v-if="row.meta" class="tree-meta">{{ row.meta }}</small>
      </button>
    </div>
  </div>
</template>

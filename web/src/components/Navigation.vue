<script setup lang="ts">
import { computed, ref, watch } from "vue";
import Icon from "./Icon.vue";
import TaskStatus from "./TaskStatus.vue";
import Pagination from "./Pagination.vue";
import { useTask } from "../api/useTask";
const props = defineProps<{ workspace: string; entry?: number }>();
const emit = defineEmits<{ module: [id: string, name: string] }>();
const filter = ref("");
const collapsed = ref(new Set<string>());
const task = useTask("modules");
const { data, state, error, busy } = task;
function load(offset = 0) {
  return task.execute({
    session: props.workspace,
    entry: props.entry,
    query: filter.value,
    offset,
    limit: 100,
  });
}
watch(filter, () => {
  void load();
});
void load();
const groups = computed(() =>
  [...new Set(data.value?.items.map((item) => item.directory) ?? [])].map(
    (name) => ({
      name,
      items: data.value!.items.filter((item) => item.directory === name),
    }),
  ),
);
function toggle(name: string) {
  collapsed.value.has(name)
    ? collapsed.value.delete(name)
    : collapsed.value.add(name);
}
</script>
<template>
  <section class="module-browser">
    <label class="filter-input"
      ><Icon name="search" :size="18" /><input
        v-model="filter"
        placeholder="筛选模块…"
        aria-label="筛选模块"
      /><span v-if="data">{{ data.total }} 个模块</span></label
    >
    <TaskStatus
      :state="state"
      :error="error"
      @cancel="task.cancel"
      @retry="load()"
    />
    <nav class="file-tree" aria-label="ABC 模块树">
      <div v-for="group in groups" :key="group.name" class="tree-group">
        <button
          class="tree-folder"
          :aria-expanded="!collapsed.has(group.name)"
          @click="toggle(group.name)"
        >
          <Icon
            :name="collapsed.has(group.name) ? 'chevron' : 'down'"
            :size="12"
          /><Icon name="folder" :size="16" /><span>{{
            group.name || "Records"
          }}</span></button
        ><template v-if="!collapsed.has(group.name)"
          ><button
            v-for="item in group.items"
            :key="item.id"
            class="tree-leaf"
            @click="emit('module', item.id, item.name)"
          >
            <span aria-hidden="true" class="module-glyph">M</span
            ><span>{{ item.name }}</span
            ><span class="count">{{ item.method_count }}</span>
          </button></template
        >
      </div>
      <p v-if="data && !groups.length" class="small-empty">没有匹配的模块</p>
    </nav>
    <Pagination v-if="data" v-bind="data" :busy="busy" @page="load" />
  </section>
</template>

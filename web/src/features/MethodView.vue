<script setup lang="ts">
import { watch } from "vue";
import CodeEditor from "../editor/CodeEditor.vue";
import Icon from "../components/Icon.vue";
import TaskStatus from "../components/TaskStatus.vue";
import { useTask } from "../api/useTask";
const props = defineProps<{
  id: string;
  workspace: string;
  entry?: number;
  theme: "dark" | "light";
  fontSize: number;
}>();
const mode = defineModel<string>("section", { default: "asm" });
const task = useTask("method");
const { data, state, error } = task;
function load() {
  void task.execute({
    session: props.workspace,
    entry: props.entry,
    method: props.id,
    view: mode.value as "asm" | "source" | "debug",
  });
}
watch(mode, load, { immediate: true });
</script>
<template>
  <section class="view-fill">
    <div class="page-context">
      <span>{{ data?.method.class_name }}</span
      ><Icon name="chevron" :size="12" /><strong>{{
        data?.method.name ?? id
      }}</strong
      ><span class="spacer" /><code>{{ data?.method.offset }}</code>
    </div>
    <div class="view-tabs" role="tablist" aria-label="方法视图">
      <button
        v-for="item in [
          { id: 'asm', label: '反汇编', icon: 'asm' },
          { id: 'source', label: '方法源码', icon: 'code' },
          { id: 'debug', label: '调试信息', icon: 'list' },
        ]"
        :key="item.id"
        role="tab"
        :aria-selected="mode === item.id"
        :class="{ selected: mode === item.id }"
        @click="mode = item.id"
      >
        <Icon :name="item.icon" :size="16" />{{ item.label }}</button
      ><span class="spacer" /><span class="label-muted">{{
        data?.method.kind
      }}</span>
    </div>
    <TaskStatus
      :state="state"
      :error="error"
      @cancel="task.cancel"
      @retry="load"
    />
    <template v-if="data"
      ><div v-if="data.method.no_code && mode !== 'debug'" class="empty-state">
        <Icon name="link" :size="32" />
        <h2>此方法没有 Code</h2>
        <p>保留方法信息，没有可展示的字节码。</p>
        <code>{{ data.method.name }}</code>
      </div>
      <template v-else
        ><div v-if="data.diagnostic" class="notice-inline" role="alert">
          {{ data.diagnostic }}
        </div>
        <CodeEditor
          v-if="data.text"
          :key="`${id}:${mode}`"
          :source="data.text"
          :language="data.language === 'json' ? 'json-preview' : data.language"
          :filename="`${data.method.name}.${mode === 'asm' ? 'asm' : mode === 'debug' ? 'json' : 'js'}`"
          :model-key="JSON.stringify([workspace, entry, 'method', id, mode])"
          :theme="theme"
          :font-size="fontSize"
        />
        <div v-else class="empty-state">
          <h2>没有可展示的内容</h2>
        </div></template
      ></template
    >
  </section>
</template>

<script setup lang="ts">
import { computed, watch } from "vue";
import CodeEditor from "../editor/CodeEditor.vue";
import Icon from "../components/Icon.vue";
import TaskStatus from "../components/TaskStatus.vue";
import type { MethodSection, MethodTabData } from "../app/tabData";
const props = defineProps<{
  data: MethodTabData;
  theme: "dark" | "light";
  fontSize: number;
}>();
const tab = props.data;
const methodId = tab.tab.object ?? "";
const current = computed(() => tab.details[tab.section]);
const data = computed(() => current.value.data.value);
const state = computed(() => current.value.state.value);
const error = computed(() => current.value.error.value);
function load(force = false) {
  if (force || current.value.state.value === "idle")
    void current.value.execute({
      session: tab.tab.workspace,
      entry: tab.tab.entry,
      method: methodId,
      view: tab.section,
    });
}
function cancel() {
  current.value.cancel();
}
watch(() => tab.section, () => load(), { immediate: true });
</script>
<template>
  <section class="view-fill">
    <div class="page-context">
      <span>{{ data?.method.class_name }}</span
      ><Icon name="chevron" :size="12" /><strong>{{
        data?.method.name ?? methodId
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
        :aria-selected="tab.section === item.id"
        :class="{ selected: tab.section === item.id }"
        @click="tab.section = item.id as MethodSection"
      >
        <Icon :name="item.icon" :size="16" />{{ item.label }}</button
      ><span class="spacer" /><span class="label-muted">{{
        data?.method.kind
      }}</span>
    </div>
    <TaskStatus
      :state="state"
      :error="error"
      @cancel="cancel"
      @retry="load(true)"
    />
    <template v-if="data"
      ><div
        v-if="data.method.no_code && tab.section !== 'debug'"
        class="empty-state"
      >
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
          :key="`${methodId}:${tab.section}`"
          :source="data.text"
          :language="data.language === 'json' ? 'json-preview' : data.language"
          :filename="`${data.method.name}.${tab.section === 'asm' ? 'asm' : tab.section === 'debug' ? 'json' : 'js'}`"
          :model-key="
            JSON.stringify([
              tab.tab.workspace,
              tab.tab.entry,
              'method',
              methodId,
              tab.section,
            ])
          "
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

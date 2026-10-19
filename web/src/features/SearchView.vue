<script setup lang="ts">
import Icon from "../components/Icon.vue";
import TaskStatus from "../components/TaskStatus.vue";
import type { AbcTabData } from "../app/tabData";
const props = defineProps<{ data: AbcTabData }>();
const emit = defineEmits<{ method: [id: string, name: string] }>();
const tab = props.data;
const task = tab.search;
const { data, state, error, progress, busy } = task;
function run() {
  // A single task scans the complete ABC and returns every hit. Progress and
  // cancellation still come from the server task.
  void task.execute({
    session: tab.tab.workspace,
    entry: tab.tab.entry,
    query: tab.searchCommitted,
    kind: tab.searchCommittedKind,
    case_sensitive: false,
  });
}
function search() {
  if (!tab.searchQuery.trim()) return;
  tab.searchCommitted = tab.searchQuery.trim();
  tab.searchCommittedKind = tab.searchKind;
  run();
}
</script>
<template>
  <section class="view-fill">
    <div class="search-page">
      <form class="search-form" @submit.prevent="search">
        <label class="search-query"
          ><Icon name="search" :size="20" /><input
            v-model="tab.searchQuery"
            aria-label="搜索内容"
            placeholder="输入名称或字符串…"
          /><kbd>↵</kbd></label
        ><button
          v-if="!busy"
          class="primary-button"
          :disabled="!tab.searchQuery.trim()"
          type="submit"
        >
          查找</button
        ><button
          v-else
          class="outline-button"
          type="button"
          @click="task.cancel"
        >
          停止
        </button>
      </form>
      <div class="search-options">
        <label
          ><input
            v-model="tab.searchKind"
            type="radio"
            value="method"
            name="search-target"
          />方法名称</label
        ><label
          ><input
            v-model="tab.searchKind"
            type="radio"
            value="string"
            name="search-target"
          />引用字符串</label
        ><span class="spacer" /><span>不区分大小写</span>
      </div>
      <TaskStatus
        :state="state"
        :error="error"
        :progress="progress"
        @cancel="task.cancel"
        @retry="run"
      />
      <div v-if="state === 'idle'" class="search-start">
        <p>搜索后，点击结果即可查看方法。</p>
      </div>
      <template v-if="data">
        <div
          v-if="data.complete === false"
          class="notice-inline warning"
          role="alert"
        >
          <details>
            <summary>
              部分引用无法读取，结果可能不完整（跳过
              {{ data.skipped_references }} 个引用、{{ data.skipped_methods }}
              个方法）
            </summary>
            <p
              v-for="(diagnostic, index) in data.diagnostics"
              :key="index"
              class="mono"
            >
              {{ diagnostic.method.name }} · {{ diagnostic.method.offset
              }}<template v-if="diagnostic.pc !== undefined">
                · PC {{ diagnostic.pc }}</template
              >：{{ diagnostic.message }}
            </p>
          </details>
        </div>
        <div class="results-heading">
          <strong>{{ data.total }} 个结果</strong
          ><span
            >“{{ tab.searchCommitted }}” ·
            {{
              tab.searchCommittedKind === "method" ? "方法名称" : "引用字符串"
            }}</span
          >
        </div>
        <div v-if="!data.items.length" class="empty-state compact">
          <Icon name="search" :size="30" />
          <h3>没有匹配结果</h3>
        </div>
        <button
          v-for="(item, index) in data.items"
          :key="`${item.method.id}:${item.pc}:${index}`"
          class="search-result"
          @click="emit('method', item.method.id, item.method.name)"
        >
          <Icon name="method" :size="16" />
          <div>
            <strong>{{ item.method.name }}</strong
            ><span>{{ item.method.class_name }}</span
            ><code>{{ item.text }}</code>
          </div>
          <code class="muted"
            >{{ item.method.offset
            }}<template v-if="item.pc !== undefined">
              · PC {{ item.pc }}</template
            ></code
          ><Icon name="arrow" :size="16" /></button
        ></template>
    </div>
  </section>
</template>

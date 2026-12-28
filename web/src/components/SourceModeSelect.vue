<script setup lang="ts">
import type { SourceMode } from "../app/tabData";
defineProps<{ available: boolean; diagnostic?: string | null }>();
const model = defineModel<SourceMode>({ required: true });
</script>
<template>
  <label class="module-source-mode">
    源码显示
    <select v-model="model" aria-label="源码显示">
      <option value="full">完整源码</option>
      <option value="simplified" :disabled="!available">简化源码</option>
    </select>
  </label>
  <details v-if="diagnostic" class="source-diagnostic">
    <summary>简化诊断</summary>
    <pre class="json-block">{{ diagnostic }}</pre>
  </details>
</template>

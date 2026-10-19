<script setup lang="ts">
defineProps<{ offset: number; limit: number; total: number; busy?: boolean }>();
defineEmits<{ page: [offset: number] }>();
</script>
<template>
  <div class="table-toolbar pagination">
    <span
      >{{ total ? offset + 1 : 0 }}–{{ Math.min(offset + limit, total) }} /
      {{ total }}</span
    ><span class="spacer" /><button
      class="text-button"
      :disabled="busy || offset === 0"
      @click="$emit('page', Math.max(0, offset - limit))"
    >
      上一页</button
    ><button
      class="text-button"
      :disabled="busy || offset + limit >= total"
      @click="$emit('page', offset + limit)"
    >
      下一页
    </button>
  </div>
</template>

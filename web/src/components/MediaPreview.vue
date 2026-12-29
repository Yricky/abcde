<script setup lang="ts">
import { ref, watch } from "vue";
import { platform } from "../platform";
const props = defineProps<{ session: string; entry: number; name: string }>();
const failed = ref(false);
const src = ref("");
let generation = 0;
watch(
  () => [props.session, props.entry] as const,
  ([session, entry]) => {
    failed.value = false;
    const token = ++generation;
    platform
      .mediaUrl(session, entry)
      .then((url) => {
        if (token === generation) src.value = url;
      })
      .catch(() => {
        if (token === generation) failed.value = true;
      });
  },
  { immediate: true },
);
</script>
<template>
  <p v-if="failed" class="muted" role="status">图片预览无法加载：{{ name }}</p>
  <img
    v-else-if="src"
    :src="src"
    :alt="name"
    @error="failed = true"
  />
</template>

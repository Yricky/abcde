<script setup lang="ts">
import { ref, watch } from "vue";
import { mediaUrl } from "../api/client";
const props = defineProps<{ session: string; entry: number; name: string }>();
const failed = ref(false);
watch(
  () => [props.session, props.entry],
  () => {
    failed.value = false;
  },
);
</script>
<template>
  <p v-if="failed" class="muted" role="status">图片预览无法加载：{{ name }}</p>
  <img
    v-else
    :src="mediaUrl(session, entry)"
    :alt="name"
    @error="failed = true"
  />
</template>

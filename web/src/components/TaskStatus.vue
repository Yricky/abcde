<script setup lang="ts">
import type { AbcdecoderError, Progress, TaskState } from "../api/runtime";
defineProps<{ state: TaskState; error?: AbcdecoderError; progress?: Progress }>();
defineEmits<{ cancel: []; retry: [] }>();
</script>
<template>
  <div
    v-if="state === 'queued' || state === 'running'"
    class="notice-inline"
    role="status"
  >
    <span class="spinner" />{{ state === "queued" ? "等待处理…" : "正在处理…"
    }}<span v-if="progress">{{ progress.scanned }} / {{ progress.total }}</span
    ><button class="text-button" @click="$emit('cancel')">取消</button>
  </div>
  <div v-else-if="state === 'failed'" class="notice-inline" role="alert">
    <span>{{ error?.code }}：{{ error?.message }}</span
    ><button class="text-button" @click="$emit('retry')">重试</button>
  </div>
  <div v-else-if="state === 'cancelled'" class="notice-inline" role="status">
    操作已取消<button class="text-button" @click="$emit('retry')">重试</button>
  </div>
</template>

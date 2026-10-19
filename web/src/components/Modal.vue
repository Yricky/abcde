<script setup lang="ts">
import { onMounted, ref } from "vue";
import Icon from "./Icon.vue";
defineProps<{ title: string }>();
const emit = defineEmits<{ close: [] }>();
const element = ref<HTMLDialogElement>();
onMounted(() => element.value?.showModal());
</script>
<template>
  <dialog
    ref="element"
    class="modal"
    aria-labelledby="modal-title"
    @cancel.prevent="emit('close')"
    @click="
      (event) => {
        if (event.target === element) emit('close');
      }
    "
  >
    <div class="modal-inner">
      <header>
        <h2 id="modal-title">{{ title }}</h2>
        <button
          class="icon-button"
          aria-label="关闭对话框"
          @click="emit('close')"
        >
          <Icon name="close" />
        </button>
      </header>
      <slot />
    </div>
  </dialog>
</template>

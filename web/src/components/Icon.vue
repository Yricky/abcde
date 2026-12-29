<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";

const props = defineProps<{ name: string; size?: number }>();

/**
 * Names from the archived Compose project map to the exact SVG resources
 * stored verbatim under `public/ic` (originally copied from the Kotlin
 * `abcdecoder` resources). Compose switches between `_dark` and light variants.
 */
const compose: Record<string, string> = {
  folder: "folder",
  file: "anyType",
  stub: "stub",
  code: "javaScript",
  search: "search",
  box: "archive",
  grid: "indexCluster",
  settings: "editorConfig",
  home: "homeFolder",
  close: "closeSmallHovered",
  chevron: "chevronRight",
  down: "chevronDown",
  check: "checkmark",
  info: "info",
  key: "greyKey",
  sun: "lightTheme",
  moon: "darkTheme",
  tree: "showAsTree",
  list: "listFiles",
  image: "image",
  method: "method",
  class: "class",
  package: "package",
  json: "json",
  asm: "asm",
  library: "library",
  libraryFolder: "libraryFolder",
  resourcesRoot: "resourcesRoot",
  moduleGroup: "moduleGroup",
  archive: "archive",
  anyType: "anyType",
  indexCluster: "indexCluster",
  listFiles: "listFiles",
  javaScript: "javaScript",
  editorConfig: "editorConfig",
  greyKey: "greyKey",
  showAsTree: "showAsTree",
  lightTheme: "lightTheme",
  darkTheme: "darkTheme",
  checkmark: "checkmark",
  closeSmallHovered: "closeSmallHovered",
};

// Icons that have no counterpart in the Compose resources keep the existing
// inline glyphs so the UI remains complete.
const fallback: Record<string, string> = {
  plus: "M12 5v14M5 12h14",
  copy: "M8 8h12v13H8z M16 8V3H3v13h5",
  warning: "m12 3 10 18H2L12 3Zm0 6v5m0 3v1",
  arrow: "M4 12h16m-6-6 6 6-6 6",
  back: "M20 12H4m6-6-6 6 6 6",
  wrap: "M3 5h18M3 10h14a4 4 0 0 1 0 8h-5m3-3-3 3 3 3M3 17h4",
  clock: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18Zm0 4v6h4",
  link: "m9 15 6-6m-4-3 2-2a5 5 0 0 1 7 7l-2 2m-5 5-2 2a5 5 0 0 1-7-7l2-2",
  more: "M5 12h.1M12 12h.1M19 12h.1",
  refresh: "M20 8a9 9 0 1 0 1 8M20 3v6h-6",
};

const dark = ref(true);
let observer: MutationObserver | undefined;
function readTheme() {
  dark.value = document.documentElement.dataset.theme !== "light";
}
onMounted(() => {
  readTheme();
  observer = new MutationObserver(readTheme);
  observer.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["data-theme"],
  });
});
onBeforeUnmount(() => observer?.disconnect());

const baseUrl = import.meta.env.BASE_URL;
const resource = computed(() => compose[props.name]);
const source = computed(() =>
  resource.value
    ? `${baseUrl}ic/${resource.value}/${resource.value}${dark.value ? "_dark" : ""}.svg`
    : "",
);
const dimension = computed(() => props.size || 18);
</script>
<template>
  <img
    v-if="source"
    class="app-icon"
    :src="source"
    :width="dimension"
    :height="dimension"
    :style="{ width: `${dimension}px`, height: `${dimension}px` }"
    alt=""
    aria-hidden="true"
    draggable="false"
  />
  <svg
    v-else
    class="app-icon"
    :width="dimension"
    :height="dimension"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.6"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <path :d="fallback[name] || fallback.link" />
  </svg>
</template>

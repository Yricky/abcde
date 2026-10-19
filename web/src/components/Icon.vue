<script setup lang="ts">
defineProps<{ name: string; size?: number }>();
const paths: Record<string, string> = {
  folder: "M3 6h6l2 2h10v12H3z",
  file: "M6 3h8l4 4v14H6z M14 3v5h4",
  code: "m8 7-5 5 5 5m8-10 5 5-5 5m-2-13-4 20",
  search: "M10.5 17a6.5 6.5 0 1 0 0-13 6.5 6.5 0 0 0 0 13Zm5-1 5 5",
  box: "m12 3 9 5-9 5-9-5 9-5Zm-9 5v9l9 5 9-5V8M12 13v9M7 5.8l10 5.5",
  grid: "M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z",
  settings:
    "M9 3h6l1 3 3 1 2 5-2 5-3 1-1 3H9l-1-3-3-1-2-5 2-5 3-1 1-3Zm3 5a4 4 0 1 0 0 8 4 4 0 0 0 0-8Z",
  home: "m3 11 9-8 9 8M5 9v12h5v-7h4v7h5V9",
  close: "m6 6 12 12M6 18 18 6",
  chevron: "m9 5 7 7-7 7",
  down: "m6 9 6 6 6-6",
  plus: "M12 5v14M5 12h14",
  copy: "M8 8h12v13H8z M16 8V3H3v13h5",
  check: "m5 12 4 4L19 6",
  info: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18Zm0 8v6m0-10v.5",
  warning: "m12 3 10 18H2L12 3Zm0 6v5m0 3v1",
  arrow: "M4 12h16m-6-6 6 6-6 6",
  back: "M20 12H4m6-6-6 6 6 6",
  key: "M8 14a5 5 0 1 0 0-10 5 5 0 0 0 0 10Zm4-1 9 8m-4-4 3-3m-6 0 3-3",
  sun: "M12 7a5 5 0 1 0 0 10 5 5 0 0 0 0-10ZM12 1v2m0 18v2M1 12h2m18 0h2M4 4l2 2m12 12 2 2M4 20l2-2M18 6l2-2",
  moon: "M20 15A9 9 0 0 1 9 4a9 9 0 1 0 11 11Z",
  tree: "M5 3v15h14M5 7h14M5 12h14M16 4h5v5h-5zM16 15h5v5h-5z",
  list: "M8 5h13M8 12h13M8 19h13M3 5h.1M3 12h.1M3 19h.1",
  wrap: "M3 5h18M3 10h14a4 4 0 0 1 0 8h-5m3-3-3 3 3 3M3 17h4",
  clock: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18Zm0 4v6h4",
  link: "m9 15 6-6m-4-3 2-2a5 5 0 0 1 7 7l-2 2m-5 5-2 2a5 5 0 0 1-7-7l2-2",
  image: "M3 3h18v18H3z M3 17l6-7 5 6 3-3 4 5M16 7h.1",
  more: "M5 12h.1M12 12h.1M19 12h.1",
  refresh: "M20 8a9 9 0 1 0 1 8M20 3v6h-6",
};
</script>
<template>
  <svg
    :width="size || 18"
    :height="size || 18"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.6"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <path :d="paths[name] || paths.file" />
  </svg>
</template>

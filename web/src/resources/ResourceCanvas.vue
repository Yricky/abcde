<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  watch,
} from "vue";
import type { ResourceMatrixRow } from "../api/types";
import { platform } from "../platform";
import {
  ROW_HEIGHT as H,
  ID_WIDTH,
  CELL_WIDTH as W,
  FIXED_WIDTH,
  columnAt,
  visibleRows,
} from "./geometry";
const props = defineProps<{
  session: string;
  total: number;
  groups: string[];
  rows: Map<number, ResourceMatrixRow>;
}>();
const host = ref<HTMLElement>();
const scroll = ref<HTMLElement>();
const horizontal = ref<HTMLElement>();
const canvas = ref<HTMLCanvasElement>();
const field = ref<HTMLTextAreaElement>();
const hex = ref(false);
const popup = ref<{ text: string; x: number; y: number }>();
const activeText = ref("");
const extent = computed(() => ({
  width: `${FIXED_WIDTH + props.groups.length * W + 120}px`,
  height: `${(props.total + 1) * H}px`,
}));
let width = 0,
  height = 0,
  frame = 0,
  mounted = false;
let activeRow = 0,
  activeCol = 0;
let resize: ResizeObserver;
let theme: MutationObserver;
const images = new Map<number, HTMLImageElement>();
const imageQueue: { entry: number; img: HTMLImageElement }[] = [];
let imageRequests = 0;
function pumpImages() {
  while (mounted && imageRequests < 4 && imageQueue.length) {
    const { entry, img } = imageQueue.shift()!;
    imageRequests++;
    img.onload = img.onerror = () => {
      imageRequests--;
      schedule();
      pumpImages();
    };
    platform
      .mediaUrl(props.session, entry)
      .then((url) => {
        img.src = url;
      })
      .catch(() => {
        imageRequests--;
        schedule();
        pumpImages();
      });
  }
}
const color = (style: CSSStyleDeclaration, key: string) =>
  style.getPropertyValue(key).trim();
function schedule() {
  if (!mounted || frame) return;
  frame = requestAnimationFrame(() => {
    frame = 0;
    draw();
  });
}
function thumbnail(entry: number) {
  let img = images.get(entry);
  if (!img) {
    img = new Image();
    imageQueue.push({ entry, img });
    pumpImages();
    images.set(entry, img);
    if (images.size > 256) images.delete(images.keys().next().value!);
  }
  return img.complete && img.naturalWidth ? img : undefined;
}
function clipped(
  ctx: CanvasRenderingContext2D,
  text: string,
  x: number,
  y: number,
  w: number,
) {
  text = text.replace(/[\r\n\t]/g, " ");
  if (ctx.measureText(text).width > w) {
    let lo = 0,
      hi = text.length;
    while (lo < hi) {
      const mid = Math.ceil((lo + hi) / 2);
      if (ctx.measureText(text.slice(0, mid) + "…").width <= w) lo = mid;
      else hi = mid - 1;
    }
    text = text.slice(0, lo) + "…";
  }
  ctx.fillText(text, x, y + H / 2);
}
function draw() {
  const el = canvas.value,
    view = scroll.value;
  if (!el || !view) return;
  width = view.clientWidth;
  height = view.clientHeight;
  const dpr = window.devicePixelRatio || 1;
  const pw = Math.round(width * dpr),
    ph = Math.round(height * dpr);
  if (el.width !== pw || el.height !== ph) {
    el.width = pw;
    el.height = ph;
  }
  el.style.width = `${width}px`;
  el.style.height = `${height}px`;
  const ctx = el.getContext("2d")!;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  const style = getComputedStyle(host.value!);
  const background = color(style, "--surface");
  const ink = color(style, "--code-text");
  const border = color(style, "--line");
  ctx.fillStyle = background;
  ctx.fillRect(0, 0, width, height);
  ctx.font = '14px "JetBrains Mono", monospace';
  ctx.textBaseline = "middle";
  const top = view.scrollTop,
    left = view.scrollLeft;
  const { start, end } = visibleRows(top, height, props.total);
  const first = Math.max(0, Math.floor(left / W));
  const last = Math.min(
    props.groups.length,
    Math.ceil((left + width - FIXED_WIDTH) / W),
  );
  function cell(
    text: string,
    x: number,
    y: number,
    w: number,
    entry?: number | null,
  ) {
    ctx.fillStyle = ink;
    clipped(ctx, text, x, y, w - (entry != null ? H : 0));
    if (entry != null) {
      const img = thumbnail(entry);
      if (img) ctx.drawImage(img, x + w - H + 1, y + 1, H - 2, H - 2);
    }
    ctx.strokeStyle = border;
    ctx.lineWidth = 0.5;
    ctx.strokeRect(x, y, w, H);
  }
  ctx.save();
  ctx.beginPath();
  ctx.rect(0, H, width, Math.max(0, height - H));
  ctx.clip();
  for (let r = start; r < end; r++) {
    const y = (r + 1) * H - top,
      row = props.rows.get(r);
    ctx.save();
    ctx.beginPath();
    ctx.rect(FIXED_WIDTH, H, Math.max(0, width - FIXED_WIDTH), height);
    ctx.clip();
    for (let c = first; c < last; c++) {
      const variant = row?.variants.find(
        (v) => v.qualifier === props.groups[c],
      );
      cell(
        row ? (variant?.value ?? "") : "…",
        FIXED_WIDTH + c * W - left,
        y,
        W,
        variant && /\.(png|jpe?g|gif|webp|svg)$/i.test(variant.value)
          ? variant.media_entry
          : null,
      );
    }
    ctx.restore();
    cell(
      row ? (hex.value ? `0x${row.id.toString(16)}` : String(row.id)) : "…",
      0,
      y,
      ID_WIDTH,
    );
    cell(row?.name ?? "", ID_WIDTH, y, W);
  }
  ctx.restore();
  ctx.fillStyle = ink;
  clipped(ctx, `id(${hex.value ? "HEX" : "DEC"})`, 0, 0, ID_WIDTH);
  clipped(ctx, "name", ID_WIDTH, 0, W);
  ctx.save();
  ctx.beginPath();
  ctx.rect(FIXED_WIDTH, 0, Math.max(0, width - FIXED_WIDTH), H);
  ctx.clip();
  for (let c = first; c < last; c++)
    clipped(ctx, props.groups[c]!, FIXED_WIDTH + c * W - left, 0, W);
  ctx.restore();
}
function moved() {
  popup.value = undefined;
  if (horizontal.value) horizontal.value.scrollLeft = scroll.value!.scrollLeft;
  schedule();
}
function horizontalMoved() {
  scroll.value!.scrollLeft = horizontal.value!.scrollLeft;
}
function wheel(event: WheelEvent) {
  const view = scroll.value!;
  const factor = event.deltaMode === 1 ? H : event.deltaMode === 2 ? height : 1;
  view.scrollTop += event.shiftKey ? 0 : event.deltaY * factor;
  view.scrollLeft += (event.shiftKey ? event.deltaY : event.deltaX) * factor;
}
function valueAt(row: number, col: number) {
  const item = props.rows.get(row);
  if (!item) return "";
  return col === 0
    ? hex.value
      ? `0x${item.id.toString(16)}`
      : String(item.id)
    : col === 1
      ? item.name
      : (item.variants.find((v) => v.qualifier === props.groups[col - 2])
          ?.value ?? "");
}
async function showCell(x: number, y: number) {
  const text = valueAt(activeRow, activeCol);
  activeText.value = text;
  if (!text) return;
  popup.value = {
    text,
    x: Math.max(0, Math.min(x, width - W)),
    y: Math.max(H, Math.min(y, height - 100)),
  };
  await nextTick();
  field.value?.focus();
  field.value?.select();
}
function click(event: MouseEvent) {
  const rect = canvas.value!.getBoundingClientRect();
  const x = event.clientX - rect.left,
    y = event.clientY - rect.top;
  if (y < H) {
    if (x < ID_WIDTH) {
      hex.value = !hex.value;
      schedule();
    }
    return;
  }
  activeRow = Math.floor((y - H + scroll.value!.scrollTop) / H);
  activeCol = columnAt(x, scroll.value!.scrollLeft);
  void showCell(x, y);
}
function key(event: KeyboardEvent) {
  const view = scroll.value!;
  if (event.key === "Escape") {
    popup.value = undefined;
    return;
  }
  if (event.key === "Enter") {
    event.preventDefault();
    void showCell(0, H);
    return;
  }
  if (
    ![
      "ArrowDown",
      "ArrowUp",
      "ArrowLeft",
      "ArrowRight",
      "PageDown",
      "PageUp",
      "Home",
      "End",
    ].includes(event.key)
  )
    return;
  event.preventDefault();
  if (event.key === "Home") activeRow = 0;
  else if (event.key === "End") activeRow = props.total - 1;
  else if (event.key === "ArrowLeft") activeCol--;
  else if (event.key === "ArrowRight") activeCol++;
  else
    activeRow +=
      (event.key.includes("Up") ? -1 : 1) *
      (event.key.startsWith("Page")
        ? Math.max(1, Math.floor(height / H) - 1)
        : 1);
  activeRow = Math.max(0, Math.min(activeRow, props.total - 1));
  activeCol = Math.max(0, Math.min(activeCol, props.groups.length + 1));
  if (activeRow * H < view.scrollTop) view.scrollTop = activeRow * H;
  if ((activeRow + 2) * H > view.scrollTop + height)
    view.scrollTop = (activeRow + 2) * H - height;
  if (activeCol > 1) {
    const x = (activeCol - 2) * W;
    if (x < view.scrollLeft) view.scrollLeft = x;
    if (x + W > view.scrollLeft + width - FIXED_WIDTH)
      view.scrollLeft = x + W - width + FIXED_WIDTH;
  }
  activeText.value = valueAt(activeRow, activeCol);
  schedule();
}
watch(() => [props.rows, props.total, props.groups], schedule);
onMounted(() => {
  mounted = true;
  resize = new ResizeObserver(schedule);
  resize.observe(host.value!);
  theme = new MutationObserver(schedule);
  theme.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["data-theme"],
  });
  void document.fonts.ready.then(schedule);
  window.addEventListener("resize", schedule);
  schedule();
});
onBeforeUnmount(() => {
  mounted = false;
  cancelAnimationFrame(frame);
  resize?.disconnect();
  theme?.disconnect();
  window.removeEventListener("resize", schedule);
  imageQueue.length = 0;
  images.forEach((img) => {
    img.onload = img.onerror = null;
  });
});
</script>
<template>
  <div ref="host" class="resource-grid">
    <div ref="scroll" class="resource-scroll" @scroll="moved">
      <div :style="extent" />
    </div>
    <canvas
      ref="canvas"
      tabindex="0"
      role="grid"
      :aria-rowcount="total + 1"
      :aria-colcount="groups.length + 2"
      :aria-label="`资源索引，${total} 行。点击 id 表头切换进制；点击单元格查看和复制完整内容。方向键移动，Enter 查看。`"
      @click="click"
      @wheel.prevent="wheel"
      @keydown="key"
    />
    <div ref="horizontal" class="resource-horizontal" @scroll="horizontalMoved">
      <div :style="{ width: `${groups.length * W + 120}px` }" />
    </div>
    <span class="sr-only" aria-live="polite">{{ activeText }}</span>
    <textarea
      v-if="popup"
      ref="field"
      class="resource-cell-popup"
      aria-label="资源单元格完整内容"
      readonly
      :value="popup.text"
      :style="{ left: `${popup.x}px`, top: `${popup.y}px` }"
      @blur="popup = undefined"
      @keydown.esc="
        popup = undefined;
        canvas?.focus();
      "
    />
  </div>
</template>

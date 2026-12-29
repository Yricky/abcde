<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import { monaco } from "./monaco";
import Icon from "../components/Icon.vue";

const props = withDefaults(
  defineProps<{
    source: string;
    language?: string;
    location?: { line: number };
    filename: string;
    modelKey: string;
    theme: "dark" | "light";
    fontSize: number;
  }>(),
  { language: "javascript" },
);
const container = ref<HTMLElement>();
const wrapping = ref(false);
const copied = ref("");
const position = ref("行 1，列 1");
let instance: monaco.editor.IStandaloneCodeEditor | undefined;
let model: monaco.editor.ITextModel | undefined;
let copyTimer: ReturnType<typeof setTimeout> | undefined;
const disposables: monaco.IDisposable[] = [];

function revealLocation() {
  const lineNumber = props.location?.line;
  if (!instance || !model || !lineNumber || lineNumber > model.getLineCount()) return;
  instance.setPosition({ lineNumber, column: 1 });
  instance.revealLineInCenter(lineNumber, monaco.editor.ScrollType.Immediate);
}
onMounted(() => {
  const uri = monaco.Uri.parse(
    `inmemory://abcdecoder/${encodeURIComponent(props.modelKey)}/${encodeURIComponent(props.filename)}`,
  );
  model = monaco.editor.createModel(props.source, props.language, uri);
  instance = monaco.editor.create(container.value!, {
    model,
    theme: `abc-${props.theme}`,
    readOnly: true,
    domReadOnly: true,
    automaticLayout: true,
    fontFamily: "JetBrains Mono, monospace",
    fontSize: props.fontSize,
    lineHeight: Math.round(props.fontSize * 1.3),
    padding: { top: 8, bottom: 8 },
    minimap: { enabled: false },
    scrollBeyondLastLine: false,
    lineNumbersMinChars: 4,
    glyphMargin: false,
    renderLineHighlight: "line",
    overviewRulerLanes: 0,
    hideCursorInOverviewRuler: true,
    folding: true,
    stickyScroll: { enabled: false },
    smoothScrolling: true,
    contextmenu: true,
    wordWrap: "off",
    ariaLabel: `${props.filename}，只读代码`,
  });
  disposables.push(
    instance.onDidChangeCursorPosition((event) => {
      position.value = `行 ${event.position.lineNumber}，列 ${event.position.column}`;
    }),
  );
  revealLocation();
});
watch(() => props.location, revealLocation, { flush: "post" });
watch(
  () => props.theme,
  (theme) => monaco.editor.setTheme(`abc-${theme}`),
);
watch(
  () => props.fontSize,
  (fontSize) =>
    instance?.updateOptions({
      fontSize,
      lineHeight: Math.round(fontSize * 1.3),
    }),
);
watch(
  () => props.source,
  (source) => model?.setValue(source),
);
watch(wrapping, (value) =>
  instance?.updateOptions({ wordWrap: value ? "on" : "off" }),
);
onBeforeUnmount(() => {
  clearTimeout(copyTimer);
  disposables.forEach((item) => item.dispose());
  instance?.dispose();
  model?.dispose();
});

async function copy() {
  try {
    await navigator.clipboard.writeText(props.source);
    copied.value = "已复制";
  } catch {
    copied.value = "请选中代码后复制";
  }
  clearTimeout(copyTimer);
  copyTimer = setTimeout(() => {
    copied.value = "";
  }, 1800);
}
</script>
<template>
  <section class="code-shell">
    <div class="editor-toolbar">
      <span aria-hidden="true" class="file-glyph">{{
        language === "ark-asm"
          ? "asm"
          : language === "json-preview"
            ? "{ }"
            : language === "plaintext"
              ? "TXT"
              : language === "typescript" ? "TS" : "JS"
      }}</span
      ><span>{{ filename }}</span
      ><span class="read-only">只读</span>
      <div class="spacer" />
      <span class="copy-feedback" aria-live="polite">{{ copied }}</span
      ><button
        class="icon-button"
        :aria-pressed="wrapping"
        aria-label="自动换行"
        title="自动换行"
        @click="wrapping = !wrapping"
      >
        <Icon name="wrap" /></button
      ><button
        class="icon-button"
        aria-label="在代码中查找"
        title="在代码中查找 ⌘ F"
        @click="instance?.getAction('actions.find')?.run()"
      >
        <Icon name="search" /></button
      ><button
        class="icon-button"
        aria-label="复制代码"
        title="复制代码"
        @click="copy"
      >
        <Icon name="copy" />
      </button>
    </div>
    <div ref="container" class="monaco-host" data-testid="code-editor" />
    <div class="editor-footer">
      <span>{{ position }}</span
      ><span class="spacer" /><span>UTF-8</span
      ><span>{{
        language === "ark-asm"
          ? "Ark 字节码"
          : language === "json-preview"
            ? "JSON"
            : language === "plaintext"
              ? "Text"
              : filename.endsWith(".ts") ? "ArkTS" : "JavaScript"
      }}</span>
    </div>
  </section>
</template>

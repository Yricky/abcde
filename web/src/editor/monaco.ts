import * as monaco from "monaco-editor/editor/editor.api";
import "monaco-editor/editor/browser/coreCommands";
import "monaco-editor/editor/contrib/find/browser/findController";
import "monaco-editor/editor/contrib/folding/browser/folding";
import "monaco-editor/editor/contrib/clipboard/browser/clipboard";
import "monaco-editor/editor/contrib/contextmenu/browser/contextmenu";
import "monaco-editor/editor/contrib/hover/browser/hoverContribution";
import "monaco-editor/languages/definitions/javascript/register";
import "monaco-editor/languages/definitions/typescript/register";
import "monaco-editor/codicon.css";
import EditorWorker from "monaco-editor/editor/editor.worker?worker";

globalThis.MonacoEnvironment = { getWorker: () => new EditorWorker() };

monaco.languages.register({ id: "ark-asm" });
monaco.languages.setMonarchTokensProvider("ark-asm", {
  tokenizer: {
    root: [
      [/#.*$/, "comment"],
      [/^\s*[0-9a-f]{4}\b/, "number.address"],
      [/@(?:method|resource):[\w]+/, "type.identifier"],
      [/"[^"\\]*(?:\\.[^"\\]*)*"/, "string"],
      [/\b(?:v\d+|a\d+)\b/, "variable"],
      [/\b0x[\da-f]+\b/, "number"],
      [/[\w.]+/, "keyword"],
    ],
  },
});
monaco.languages.register({ id: "json-preview" });
monaco.languages.setMonarchTokensProvider("json-preview", {
  tokenizer: {
    root: [
      [/"([^"\\]|\\.)*"(?=\s*:)/, "type.identifier"],
      [/"([^"\\]|\\.)*"/, "string"],
      [/\b(true|false|null)\b/, "keyword"],
      [/-?\d+(\.\d+)?/, "number"],
    ],
  },
});

monaco.editor.defineTheme("abc-dark", {
  base: "vs-dark",
  inherit: true,
  rules: [
    { token: "keyword", foreground: "CBB4EF" },
    { token: "string", foreground: "B8CCA1" },
    { token: "number", foreground: "DFB791" },
    { token: "comment", foreground: "777281" },
    { token: "type.identifier", foreground: "A7C4E7" },
    { token: "number.address", foreground: "777281" },
  ],
  colors: {
    "editor.background": "#1e1d23",
    "editor.foreground": "#dcd8e3",
    "editorLineNumber.foreground": "#67616f",
    "editorLineNumber.activeForeground": "#c9bfda",
    "editor.lineHighlightBackground": "#26242c",
    "editor.selectionBackground": "#51416480",
    "editorCursor.foreground": "#d0bcff",
    "editorIndentGuide.background1": "#35313c",
    "editorWidget.background": "#28252f",
    "editorWidget.border": "#48404f",
    "editor.findMatchBackground": "#6750a4",
    "editor.findMatchHighlightBackground": "#6750a455",
    "scrollbarSlider.background": "#847a9833",
    "minimap.background": "#1e1d23",
  },
});
monaco.editor.defineTheme("abc-light", {
  base: "vs",
  inherit: true,
  rules: [
    { token: "keyword", foreground: "72539B" },
    { token: "string", foreground: "52753E" },
    { token: "type.identifier", foreground: "32648F" },
    { token: "comment", foreground: "8A8392" },
  ],
  colors: {
    "editor.background": "#fffbfe",
    "editor.foreground": "#302b37",
    "editorLineNumber.foreground": "#aaa0af",
    "editor.lineHighlightBackground": "#f4eef8",
    "editor.selectionBackground": "#e5d7f7",
    "editorWidget.background": "#f7f1fa",
    "editorWidget.border": "#ded5e7",
    "minimap.background": "#fffbfe",
  },
});

export { monaco };

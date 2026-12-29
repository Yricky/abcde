import { createApp } from "vue";
import { installAbcdecoder } from "./api/runtime";
import "./style.css";

// Install the pure core Abcdecoder on window._abcde before App.vue (and its
// dependency graph) is evaluated. A host page may pre-inject window._abcde.
if (!window._abcde) {
  const { createAbcdecoder } = await import("abcdecoder");
  installAbcdecoder(await createAbcdecoder());
}

const { default: App } = await import("./App.vue");
createApp(App).mount("#app");

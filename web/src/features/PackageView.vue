<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from "vue";
import CodeEditor from "../editor/CodeEditor.vue";
import Icon from "../components/Icon.vue";
import TaskStatus from "../components/TaskStatus.vue";
import VirtualTree from "../components/VirtualTree.vue";
import MediaPreview from "../components/MediaPreview.vue";
import {
  buildTree,
  flattenTree,
  matchingLeafCount,
  toggleExpanded,
  type TreeRow,
} from "../app/tree";
import type { PackageTabData } from "../app/tabData";
import type {
  CheckStatus,
  Entry,
  SignerVerification,
} from "../api/types";

const props = defineProps<{
  data: PackageTabData;
  theme: "dark" | "light";
  fontSize: number;
}>();
const emit = defineEmits<{
  entry: [kind: "abc" | "resources", entry: number, name: string];
  manifest: [];
}>();
const tab = props.data;
const manifest = tab.tab.object === "manifest";
const expanded = ref<Set<string>>(new Set());
const info = tab.info;
const entries = tab.entries;
const { data, state, error } = info;
const { data: files, state: filesState, error: filesError } = entries;

function load(force = false) {
  if (force || info.state.value === "idle")
    void info.execute({ session: tab.tab.workspace });
}
function loadFiles(force = false) {
  // Complete archive index; no page/offset round trips.
  if (manifest) return;
  if (force || entries.state.value === "idle")
    void entries.execute({ session: tab.tab.workspace });
}
load();
loadFiles();

function formatSize(size: number) {
  if (size > 1048576) return `${(size / 1048576).toFixed(2)}MiB`;
  if (size > 1024) return `${(size / 1024).toFixed(2)}KiB`;
  return `${size}B`;
}
const images = /\.(png|jpe?g|gif|webp|svg)$/i;
function entryIcon(item: Entry) {
  const name = item.name;
  if (item.is_directory) return "folder";
  if (name === "module.json" || name === "pack.info") return "info";
  if (name.endsWith(".index")) return "indexCluster";
  if (name.endsWith(".so")) return "library";
  if (name.endsWith(".abc")) return "listFiles";
  if (name.endsWith(".json")) return "json";
  if (images.test(name)) return "image";
  return "anyType";
}
function folderIcon(path: string) {
  if (!path.includes("/")) {
    if (path === "ets") return "moduleGroup";
    if (path === "libs") return "libraryFolder";
    if (path === "resources") return "resourcesRoot";
  }
  return "folder";
}
const tree = computed(() =>
  buildTree<Entry>(files.value?.items ?? [], {
    pathOf: (item) => item.name,
    keyOf: (item) => String(item.index),
    iconOf: entryIcon,
    metaOf: (item) => formatSize(item.size),
  }),
);
const rows = computed<TreeRow<Entry>[]>(() =>
  flattenTree(tree.value, expanded.value, tab.filter).map((row) =>
    row.kind === "folder" ? { ...row, icon: folderIcon(row.path) } : row,
  ),
);
const shown = computed(() =>
  matchingLeafCount(tree.value, tab.filter),
);
const selectedKey = computed(() =>
  tab.selectedEntry
    ? `${tab.selectedEntry.name}#${tab.selectedEntry.index}`
    : undefined,
);
function toggle(row: TreeRow) {
  const next = new Set(expanded.value);
  toggleExpanded(next, row.path, row.path.split("/"));
  expanded.value = next;
}
function choose(row: TreeRow) {
  if (row.kind !== "leaf") return;
  select(row.value as Entry);
}
function select(item: Entry) {
  tab.selectedEntry = item;
  if (item.is_directory) return;
  if (item.name.endsWith(".abc")) emit("entry", "abc", item.index, item.name);
  else if (item.name.endsWith(".index"))
    emit("entry", "resources", item.index, item.name);
  else if (item.name === "module.json" || item.name === "config.json")
    emit("manifest");
}
const isImage = computed(
  () => tab.selectedEntry && images.test(tab.selectedEntry.name),
);

const configSource = computed(() =>
  JSON.stringify(data.value?.config ?? null, null, 2),
);

// Draggable Config/metadata panel width (persisted locally).
const WIDTH_STORAGE_KEY = "abcdecoder.hapMetaWidth";
const MIN_META_WIDTH = 240;
const MIN_TREE_WIDTH = 260;
const DEFAULT_META_WIDTH = 360;
const layoutEl = ref<HTMLElement>();

function clampWidth(w: number): number {
  const maxByContainer = layoutEl.value
    ? Math.max(MIN_META_WIDTH, layoutEl.value.clientWidth - MIN_TREE_WIDTH)
    : 1200;
  return Math.round(Math.min(Math.max(w, MIN_META_WIDTH), maxByContainer));
}
function readInitialWidth(): number {
  try {
    const saved = Number(localStorage.getItem(WIDTH_STORAGE_KEY));
    if (Number.isFinite(saved) && saved >= MIN_META_WIDTH) {
      return Math.min(Math.round(saved), 1200);
    }
  } catch {
    // Storage optional.
  }
  return DEFAULT_META_WIDTH;
}
const metaWidth = ref(readInitialWidth());
const resizing = ref(false);
const maxMetaWidth = computed(() => {
  if (!layoutEl.value) return 1200;
  return Math.max(MIN_META_WIDTH, layoutEl.value.clientWidth - MIN_TREE_WIDTH);
});

let dragStartX = 0;
let dragStartWidth = 0;
let prevUserSelect = "";
let prevCursor = "";

function persistWidth() {
  try {
    localStorage.setItem(WIDTH_STORAGE_KEY, String(metaWidth.value));
  } catch {
    // Storage optional.
  }
}
function stopResize() {
  if (!resizing.value) return;
  resizing.value = false;
  window.removeEventListener("pointermove", onPointerMove);
  window.removeEventListener("pointerup", stopResize);
  window.removeEventListener("pointercancel", stopResize);
  document.body.style.userSelect = prevUserSelect;
  document.body.style.cursor = prevCursor;
  persistWidth();
}
function onPointerMove(event: PointerEvent) {
  if (!resizing.value) return;
  metaWidth.value = clampWidth(dragStartWidth + (dragStartX - event.clientX));
}
function startResize(event: PointerEvent) {
  if (event.button !== 0) return;
  event.preventDefault();
  dragStartX = event.clientX;
  dragStartWidth = metaWidth.value;
  prevUserSelect = document.body.style.userSelect;
  prevCursor = document.body.style.cursor;
  document.body.style.userSelect = "none";
  document.body.style.cursor = "col-resize";
  resizing.value = true;
  window.addEventListener("pointermove", onPointerMove);
  window.addEventListener("pointerup", stopResize);
  window.addEventListener("pointercancel", stopResize);
}
function resetWidth() {
  metaWidth.value = clampWidth(DEFAULT_META_WIDTH);
  persistWidth();
}
function onResizeKeydown(event: KeyboardEvent) {
  if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
    event.preventDefault();
    const delta = event.key === "ArrowLeft" ? 16 : -16;
    metaWidth.value = clampWidth(metaWidth.value + delta);
    persistWidth();
  } else if (event.key === "Home") {
    event.preventDefault();
    resetWidth();
  }
}
onBeforeUnmount(stopResize);

// Signature verification presentation helpers.
const verification = computed(() => data.value?.verification);
const overallLabel = computed(() => {
  const s = verification.value?.status;
  switch (s) {
    case "verified":
      return "验签通过";
    case "failed":
      return "验签失败";
    case "partial":
      return "部分通过";
    case "unsigned":
      return "未签名";
    case "unsupported":
      return "格式暂不支持";
    default:
      return "未核验";
  }
});
function pillText(s: CheckStatus | undefined): string {
  switch (s) {
    case "verified":
      return "通过";
    case "failed":
      return "失败";
    case "partial":
      return "部分通过";
    case "unsigned":
      return "未签名";
    case "unsupported":
      return "不支持";
    default:
      return "未核验";
  }
}
function pillClass(s: CheckStatus | undefined): string {
  return `verify-pill status-${s ?? "not_applicable"}`;
}
function checkIcon(ok: boolean | null | undefined): string {
  return ok === true ? "check" : ok === false ? "warning" : "info";
}
function checkClass(ok: boolean | null | undefined): string {
  return ok === true ? "check-ok" : ok === false ? "check-bad" : "check-neutral";
}
function formatUnix(sec: number | null | undefined): string {
  if (sec == null) return "-";
  return `${new Date(sec * 1000).toISOString().slice(0, 19).replace("T", " ")} UTC`;
}
function sigAlgoLabel(s: SignerVerification): string {
  if (s.key_type === "RSA") {
    return s.signature_oid === "1.2.840.113549.1.1.10"
      ? `RSA-PSS + ${s.digest_algorithm}`
      : `RSA PKCS#1 v1.5 + ${s.digest_algorithm}`;
  }
  if (s.key_type === "ECDSA") return `ECDSA + ${s.digest_algorithm}`;
  return `${s.key_type} + ${s.digest_algorithm}`;
}
function rootTrustLabel(s: SignerVerification): string {
  switch (s.root_trust) {
    case "self_signed_local_root_unanchored":
      return "自签根证书（本地自签，未锚定设备系统信任库）";
    case "self_signed_openharmony_root_subject":
      return "自签根主题匹配 OpenHarmony 官方根 CA 名称（仍需系统信任库确认）";
    case "issuer_is_openharmony_root_not_in_package":
      return "链顶签发者为 OpenHarmony 根 CA（根证书未内嵌于包内）";
    case "external_root_issuer_not_in_package":
      return `根 CA 未内嵌于包内（链顶签发者：${s.top_issuer}）`;
    default:
      return s.root_trust;
  }
}
</script>
<template>
  <section class="page-layout">
    <nav v-if="!manifest" class="page-rail" aria-label="HAP 页面导航">
      <button
        aria-label="包文件"
        title="包文件"
        :class="{ selected: tab.mode === 'overview' }"
        @click="tab.mode = 'overview'"
      >
        <Icon name="tree" :size="20" /></button
      ><button
        aria-label="签名信息"
        title="签名信息"
        :class="{ selected: tab.mode === 'signature' }"
        @click="tab.mode = 'signature'"
      >
        <Icon name="key" :size="20" />
      </button>
    </nav>
    <div class="page-content">
      <TaskStatus
        :state="state"
        :error="error"
        @cancel="info.cancel"
        @retry="load(true)"
      />
      <CodeEditor
        v-if="tab.mode === 'manifest' && data"
        :source="JSON.stringify(data.config, null, 2)"
        filename="module.json"
        :model-key="JSON.stringify([tab.tab.workspace, 'manifest'])"
        language="json-preview"
        :theme="theme"
        :font-size="fontSize"
      />
      <div
        v-else-if="tab.mode === 'overview'"
        ref="layoutEl"
        class="hap-layout"
      >
        <nav class="hap-file-tree file-tree" aria-label="HAP 包文件">
          <label class="filter-input"
            ><Icon name="search" :size="16" /><input
              v-model="tab.filter"
              aria-label="筛选包文件"
              placeholder="筛选包文件…"
            /><span v-if="files"
              >{{ shown }} / {{ files.total }} 个文件</span
            ></label
          >
          <TaskStatus
            :state="filesState"
            :error="filesError"
            @cancel="entries.cancel"
            @retry="loadFiles(true)"
          />
          <VirtualTree
            v-if="files"
            :rows="rows"
            :selected="selectedKey"
            label="HAP 包文件"
            @toggle="toggle"
            @select="choose"
          />
        </nav>
        <div
          class="panel-splitter"
          :class="{ active: resizing }"
          role="separator"
          aria-orientation="vertical"
          aria-label="调整配置面板宽度"
          :aria-valuemin="MIN_META_WIDTH"
          :aria-valuemax="maxMetaWidth"
          :aria-valuenow="metaWidth"
          tabindex="0"
          title="拖动调节配置面板宽度（双击复位，方向键微调）"
          @pointerdown="startResize"
          @dblclick="resetWidth"
          @keydown="onResizeKeydown"
        />
        <aside class="hap-metadata" :style="{ width: `${metaWidth}px` }">
          <fieldset class="config-fieldset">
            <legend>Config</legend>
            <CodeEditor
              v-if="data"
              :source="configSource"
              filename="module.json"
              :model-key="JSON.stringify([tab.tab.workspace, 'overview-config'])"
              language="json-preview"
              :theme="theme"
              :font-size="fontSize"
            />
          </fieldset>
          <fieldset v-if="tab.selectedEntry" class="entry-fieldset">
            <legend>Entry #{{ tab.selectedEntry.index }}</legend>
            <dl class="detail-dl">
              <dt>名称</dt>
              <dd>{{ tab.selectedEntry.name }}</dd>
              <dt>大小</dt>
              <dd>{{ tab.selectedEntry.size }} bytes</dd>
              <dt>压缩大小</dt>
              <dd>{{ tab.selectedEntry.compressed_size }} bytes</dd>
              <dt>Compression</dt>
              <dd>{{ tab.selectedEntry.compression }}</dd>
            </dl>
            <MediaPreview
              v-if="isImage"
              :session="tab.tab.workspace"
              :entry="tab.selectedEntry.index"
              :name="tab.selectedEntry.name"
            />
          </fieldset>
        </aside>
      </div>
      <div
        v-else-if="data && tab.mode === 'signature'"
        class="scroll-content signature-page"
      >
        <header class="content-heading signature-header">
          <div>
            <span class="eyebrow">签名与 Profile 离线验签</span>
            <h1>Profile 与证书</h1>
            <p>本地完成 HAP 完整性摘要、CMS 签名、证书链与 Profile 绑定的密码学核验。</p>
          </div>
          <span v-if="verification" class="status-label overall-status" :class="pillClass(verification.status)">
            <Icon :name="checkIcon(verification.status === 'verified' ? true : verification.status === 'failed' ? false : undefined)" :size="15" />
            {{ overallLabel }}
          </span>
        </header>

        <template v-if="verification">
          <section class="data-section summary-card">
            <p class="summary-text">{{ verification.summary_text }}</p>
            <details class="trust-notes">
              <summary>验签范围与信任边界说明</summary>
              <ul>
                <li v-for="(note, i) in verification.trust_scope_notes" :key="i">{{ note }}</li>
              </ul>
              <p class="label-muted">核验参考时间：{{ formatUnix(verification.checked_at_unix) }}</p>
            </details>
          </section>

          <!-- Package integrity -->
          <section v-if="verification.package_integrity" class="data-section verify-card">
            <div class="section-heading">
              <h2>HAP 包完整性摘要</h2>
              <span :class="pillClass(verification.package_integrity.status)">
                {{ pillText(verification.package_integrity.status) }}
              </span>
            </div>
            <dl class="detail-dl compact-dl">
              <dt>摘要算法</dt>
              <dd class="mono">{{ verification.package_integrity.digest_algorithm }}</dd>
              <dt>分块数量（1 MiB）</dt>
              <dd>{{ verification.package_integrity.chunk_count }}</dd>
              <dt>摘要容器格式</dt>
              <dd class="mono">{{ verification.package_integrity.digest_format }}</dd>
            </dl>
            <div class="hash-pair">
              <div>
                <span class="label-muted">签名中的摘要（expected）</span>
                <code class="hash-value">{{ verification.package_integrity.expected_digest_hex || "-" }}</code>
              </div>
              <div>
                <span class="label-muted">本地重算摘要（computed）</span>
                <code class="hash-value">{{ verification.package_integrity.computed_digest_hex || "-" }}</code>
              </div>
            </div>
            <p v-if="verification.package_integrity.detail" class="verify-detail">{{ verification.package_integrity.detail }}</p>
          </section>

          <!-- HAP CMS signature & chains -->
          <section v-if="verification.hap_signature" class="data-section verify-card">
            <div class="section-heading">
              <h2>HAP CMS 签名与证书链</h2>
              <span :class="pillClass(verification.hap_signature.status)">
                {{ pillText(verification.hap_signature.status) }}
              </span>
            </div>
            <div v-for="(s, idx) in verification.hap_signature.signers" :key="idx" class="signer-card">
              <div class="signer-head">
                <strong>{{ s.subject }}</strong>
                <span :class="pillClass(s.status)">{{ pillText(s.status) }}</span>
              </div>
              <p class="label-muted mono">{{ sigAlgoLabel(s) }} · 序列号 {{ s.serial_number_hex }}</p>
              <ul class="check-list">
                <li :class="checkClass(s.signature_valid)">
                  <Icon :name="checkIcon(s.signature_valid)" :size="14" />签名值密码学验证通过
                </li>
                <li :class="checkClass(s.message_digest_matched)">
                  <Icon :name="checkIcon(s.message_digest_matched)" :size="14" />messageDigest 属性与内容摘要一致
                </li>
                <li v-if="s.content_type_matched !== null" :class="checkClass(s.content_type_matched)">
                  <Icon :name="checkIcon(s.content_type_matched)" :size="14" />contentType 属性匹配
                </li>
                <li :class="checkClass(s.chain_links_valid)">
                  <Icon :name="checkIcon(s.chain_links_valid)" :size="14" />证书链各层签名验证通过
                </li>
                <li :class="checkClass(s.chain_valid_at_reference_time)">
                  <Icon :name="checkIcon(s.chain_valid_at_reference_time)" :size="14" />证书有效期覆盖参考时间（{{ formatUnix(s.reference_time_unix) }}）
                </li>
                <li class="check-neutral">
                  <Icon name="info" :size="14" />{{ rootTrustLabel(s) }}
                </li>
              </ul>
              <p v-if="s.detail" class="verify-detail">{{ s.detail }}</p>
              <details v-if="s.chain.length" class="chain-details">
                <summary>证书链明细（{{ s.chain.length }} 张）· 顶层指纹 {{ s.top_fingerprint_sha256.slice(0, 16) }}…</summary>
                <div v-for="(node, ni) in s.chain" :key="ni" class="cert-node">
                  <div class="cert-node-head">
                    <strong class="mono">{{ node.subject }}</strong>
                    <span class="cert-tag">{{ node.is_ca ? "CA" : "Leaf" }}</span>
                  </div>
                  <p class="mono label-muted">Issuer：{{ node.issuer }}</p>
                  <p class="label-muted">
                    有效期：{{ formatUnix(node.not_before_unix) }} ~ {{ formatUnix(node.not_after_unix) }}
                    <span :class="checkClass(node.valid_at_reference_time)">
                      {{ node.valid_at_reference_time ? "（参考时间有效）" : "（参考时间无效）" }}
                    </span>
                  </p>
                  <p class="label-muted">
                    本证书签名验证：
                    <span v-if="node.signature_verified_by_issuer === true" class="check-ok">✓ 由上级证书验证通过</span>
                    <span v-else-if="node.signature_verified_by_issuer === false" class="check-bad">✗ 上级签名验证失败</span>
                    <span v-else>上级根证书未内嵌于包内（未在包内闭合）</span>
                  </p>
                </div>
              </details>
            </div>
          </section>

          <!-- Profile verification and consistency -->
          <section class="data-section verify-card">
            <div class="section-heading">
              <h2>Profile 与一致性</h2>
              <span v-if="verification.profile" :class="pillClass(verification.profile.status)">
                {{ verification.profile.status === 'unsigned' ? '明文未签名' : pillText(verification.profile.status) }}
              </span>
            </div>
            <template v-if="verification.profile">
              <p class="label-muted">Profile 封装格式：{{ verification.profile.encoding === 'plain' ? '明文 JSON（无 CMS 签名）' : `CMS SignedData (${verification.profile.encoding})` }}</p>
              <dl v-if="verification.profile.fields" class="detail-dl compact-dl">
                <dt>类型</dt>
                <dd class="mono">{{ verification.profile.fields.profile_type }}</dd>
                <dt>分发类型</dt>
                <dd class="mono">{{ verification.profile.fields.distribution_type ?? "-" }}</dd>
                <dt>bundle-name</dt>
                <dd class="mono">{{ verification.profile.fields.bundle_name ?? "-" }}</dd>
                <dt>Profile 规范版本</dt>
                <dd>{{ verification.profile.fields.profile_spec_version ?? "-" }}</dd>
                <dt>APL / AppFeature</dt>
                <dd class="mono">{{ verification.profile.fields.apl ?? "-" }}</dd>
                <dt>有效期窗口</dt>
                <dd>
                  {{ formatUnix(verification.profile.fields.not_before_unix) }} ~ {{ formatUnix(verification.profile.fields.not_after_unix) }}
                  <span v-if="verification.profile.fields.valid_at_reference_time !== null" :class="checkClass(verification.profile.fields.valid_at_reference_time)">
                    {{ verification.profile.fields.valid_at_reference_time ? "（当前有效）" : "（当前无效）" }}
                  </span>
                </dd>
              </dl>
              <ul v-if="verification.profile.consistency" class="check-list">
                <li :class="checkClass(verification.profile.consistency.bundle_name_matches_hap)">
                  <Icon :name="checkIcon(verification.profile.consistency.bundle_name_matches_hap)" :size="14" />
                  bundle-name 与 HAP 包名一致{{ verification.profile.consistency.wildcard_bundle_name ? "（通配包名）" : "" }}
                </li>
                <li :class="checkClass(verification.profile.consistency.certificate_matches_signer)">
                  <Icon :name="checkIcon(verification.profile.consistency.certificate_matches_signer)" :size="14" />
                  Profile 声明证书与 HAP 签名证书一致
                </li>
                <li :class="checkClass(verification.profile.consistency.public_key_matches_signer)">
                  <Icon :name="checkIcon(verification.profile.consistency.public_key_matches_signer)" :size="14" />
                  声明证书公钥与签名证书公钥一致
                </li>
                <li v-if="verification.profile.cms_signature" :class="checkClass(verification.profile.cms_signature.status === 'verified' ? true : verification.profile.cms_signature.status === 'failed' ? false : undefined)">
                  <Icon :name="checkIcon(verification.profile.cms_signature.status === 'verified' ? true : verification.profile.cms_signature.status === 'failed' ? false : undefined)" :size="14" />
                  Profile CMS 签名验证：{{ pillText(verification.profile.cms_signature.status) }}（{{ verification.profile.cms_signature.signer_count }} 位签名者）
                </li>
              </ul>
              <p v-if="verification.profile.detail" class="verify-detail">{{ verification.profile.detail }}</p>
              <details v-if="verification.profile.cms_signature" class="chain-details">
                <summary>Profile 签名者证书详情</summary>
                <div v-for="(s, i) in verification.profile.cms_signature.signers" :key="i" class="cert-node">
                  <p class="mono">{{ s.subject }}</p>
                  <p class="label-muted">{{ sigAlgoLabel(s) }} · 签名验证 {{ s.signature_valid ? "通过" : "失败" }} · {{ rootTrustLabel(s) }}</p>
                </div>
              </details>
            </template>
            <p v-else class="label-muted">该 HAP 不包含 Profile 子块（0x20000002）。</p>
          </section>

          <!-- Raw parsed metadata kept available in collapsible sections -->
          <details class="data-section raw-section">
            <summary>原始签名块结构（sign_blocks）</summary>
            <pre class="json-block">{{ JSON.stringify(data.sign_blocks, null, 2) }}</pre>
          </details>
          <details class="data-section raw-section">
            <summary>原始 Profile 内容（profile）</summary>
            <pre class="json-block">{{ data.profile ? data.profile.text : "null" }}</pre>
          </details>
          <details class="data-section raw-section">
            <summary>原始证书列表（certificates，{{ data.certificates.length }} 项）</summary>
            <pre class="json-block">{{ JSON.stringify(data.certificates, null, 2) }}</pre>
          </details>
        </template>
        <p v-else class="label-muted">当前数据源未提供验签结果。</p>
      </div>
    </div>
  </section>
</template>

<style scoped>
.signature-page {
  padding-bottom: 16px;
}
.signature-header {
  align-items: flex-start;
  gap: 12px;
}
.overall-status {
  font-size: 13px;
  font-weight: 600;
  padding: 4px 10px;
  border-radius: 999px;
}
.verify-pill {
  display: inline-flex;
  align-items: center;
  padding: 2px 9px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
  background: var(--surface-high);
  color: var(--secondary);
}
.verify-pill.status-verified {
  background: color-mix(in srgb, var(--success) 16%, transparent);
  color: var(--success);
}
.verify-pill.status-failed {
  background: color-mix(in srgb, var(--warning) 22%, transparent);
  color: var(--warning);
}
.verify-pill.status-partial,
.verify-pill.status-unsupported {
  background: color-mix(in srgb, var(--warning) 14%, transparent);
  color: var(--warning);
}
.status-label.verify-pill.status-failed {
  color: var(--warning);
}
.summary-card {
  background: var(--surface-low);
  border: 1px solid var(--line-soft);
  border-radius: 8px;
}
.summary-text {
  margin: 0 0 8px;
  line-height: 1.6;
}
.trust-notes summary,
.chain-details summary,
.raw-section summary {
  cursor: pointer;
  color: var(--secondary);
  font-size: 12px;
}
.trust-notes ul {
  margin: 8px 0;
  padding-left: 18px;
  color: var(--secondary);
  font-size: 12px;
  line-height: 1.6;
}
.verify-card {
  border: 1px solid var(--line-soft);
  border-radius: 8px;
  padding: 14px 16px;
  background: var(--surface);
}
.verify-card .section-heading {
  display: flex;
  align-items: center;
  gap: 10px;
}
.verify-card .section-heading h2 {
  margin: 0;
}
.verify-card .section-heading .verify-pill {
  margin-left: auto;
}
.compact-dl {
  margin: 10px 0;
}
.hash-pair {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin: 8px 0;
}
.hash-value {
  display: block;
  font-family: "JetBrains Mono", monospace;
  font-size: 11px;
  word-break: break-all;
  background: var(--surface-low);
  padding: 6px 8px;
  border-radius: 4px;
  margin-top: 2px;
}
.signer-card {
  border-top: 1px solid var(--line-soft);
  padding-top: 10px;
  margin-top: 10px;
}
.signer-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  overflow-wrap: anywhere;
}
.check-list {
  list-style: none;
  padding: 0;
  margin: 10px 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
  font-size: 12px;
}
.check-list li {
  display: flex;
  align-items: center;
  gap: 7px;
}
.check-ok {
  color: var(--success);
}
.check-bad {
  color: var(--warning);
}
.check-neutral {
  color: var(--muted);
}
.verify-detail {
  color: var(--warning);
  font-size: 12px;
  margin: 6px 0;
  overflow-wrap: anywhere;
}
.chain-details,
.raw-section {
  margin-top: 10px;
}
.cert-node {
  margin-top: 8px;
  padding: 8px 10px;
  background: var(--surface-low);
  border-radius: 6px;
  font-size: 12px;
}
.cert-node p {
  margin: 4px 0;
  overflow-wrap: anywhere;
}
.cert-node-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  overflow-wrap: anywhere;
}
.cert-tag {
  font-size: 10px;
  border: 1px solid var(--line);
  border-radius: 4px;
  padding: 1px 5px;
  color: var(--muted);
}
.raw-section pre {
  margin-top: 8px;
  max-height: 360px;
  overflow: auto;
}
</style>

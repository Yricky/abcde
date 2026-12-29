"""Verify the pure-frontend WASM build against a plain static file server.

Requires:
  - `pnpm --dir web build` producing `web/dist` (uses the `abcdecoder` package browser entry)
  - release CLI binary (`cargo build --release -p abcde-cli`, standalone CLI)
  - Python Playwright + Chromium

The HTTP server serves static files only, mounted under a nested prefix to check
relative asset/worker/wasm URLs, and fails the test if any `/api/` request occurs.
Also checks that `window._abcde` exposes only the core `Abcdecoder` interface and
that `getMedia` `blobUrl` parameter selects base64 vs Blob URL (with large media
preview avoiding base64 `atob` decoding).
"""
import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import mimetypes
from pathlib import Path
import random
import struct
import subprocess
from tempfile import TemporaryDirectory
import threading
from urllib.parse import unquote, urlsplit
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile
import zlib

from playwright.sync_api import expect, sync_playwright

from signed_hap_fixture import build_signed_hap

ROOT = Path(__file__).resolve().parents[2]
ABC_FLOW = ROOT / "rust/core/tests/fixtures/array-flow/o2.abc"
ABC_SENDABLE = ROOT / "rust/core/tests/fixtures/sendable/fieldless-o2.abc"
ABC_ITERATOR = ROOT / "rust/core/tests/fixtures/iterator-unused/o2.abc"
PREFIX = "/pure/sub/"


def resource_index_bytes():
    def put(buf, at, value):
        buf[at:at + 4] = struct.pack("<I", value)

    buf = bytearray(200)
    buf[0:11] = b"Restool 1.0"
    put(buf, 132, 2)
    buf[136:140] = b"KEYS"
    put(buf, 140, 168)
    buf[148:152] = b"KEYS"
    put(buf, 152, 184)
    put(buf, 156, 1)
    put(buf, 160, 0)  # KeyParam::TYPE_LANGUAGE
    put(buf, 164, 0x656E)
    buf[168:172] = b"IDSS"
    put(buf, 172, 1)
    put(buf, 176, 0x12345678)
    put(buf, 180, 200)
    buf[184:188] = b"IDSS"
    put(buf, 188, 1)
    put(buf, 192, 0x12345678)
    for i, data in enumerate([b"first", b"second"]):
        if i == 1:
            put(buf, 196, len(buf))
        buf.extend(struct.pack("<IIIH", 12 + len(data) + 1 + 6, 9, 0x12345678, len(data) + 1))
        buf.extend(data)
        buf.append(0)
        buf.extend(struct.pack("<H", 6))
        buf.extend(b"title\0")
    put(buf, 128, len(buf))
    return bytes(buf)


def tiny_png(size=8):
    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0)
    raw = b"".join(b"\x00" + b"\xe0\x30\x30" * size for _ in range(size))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


def build_hap(path):
    manifest = {
        "app": {"bundleName": "example.wasm", "icon": "$media:pic", "label": "WasmSample",
                "versionName": "1", "versionCode": 1},
        "module": {"name": "entry", "type": "entry", "deviceTypes": ["phone"],
                   "deliveryWithInstall": True, "installationFree": False},
    }
    with ZipFile(path, "w") as archive:
        # Stored manifest exercises zero-copy entry views; deflate entries exercise in-memory inflate.
        archive.writestr("module.json", json.dumps(manifest), compress_type=ZIP_STORED)
        archive.write(ABC_SENDABLE, "ets/modules.abc", ZIP_DEFLATED)
        archive.write(ABC_ITERATOR, "ets/iterator.abc", ZIP_DEFLATED)
        archive.writestr("resources.index", resource_index_bytes(), compress_type=ZIP_DEFLATED)
        archive.writestr("resources/base/media/pic.png", tiny_png(8), compress_type=ZIP_DEFLATED)
        archive.writestr("resources/base/media/big.png", noisy_png(400), compress_type=ZIP_DEFLATED)


def noisy_png(size=400):
    rng = random.Random(42)
    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)
    ihdr = struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0)
    raw = b"".join(b"\x00" + bytes(rng.getrandbits(8) for _ in range(3 * size)) for _ in range(size))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


assert len(noisy_png(400)) > 256 * 1024, "noisy_png(400) must exceed default 256 KiB Blob URL threshold"


def cli_module_views(cli, fixture, record, output_format, entry=None):
    selector = ["--entry", entry] if entry is not None else []
    return {
        mode: subprocess.run(
            [cli, "module", fixture, *selector, "--record", record, "--format", output_format, "--view", mode],
            check=True, capture_output=True, text=True,
        ).stdout.rstrip("\n")
        for mode in ("full", "simplified")
    }


@contextmanager
def static_server(directory, wasm_octet=False):
    root = directory.resolve()
    requests_seen = []

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            path = unquote(urlsplit(self.path).path)
            requests_seen.append(path)
            if not path.startswith(PREFIX):
                self.send_response(404)
                self.end_headers()
                return
            rel = path[len(PREFIX):] or "index.html"
            if rel.endswith("/"):
                rel += "index.html"
            target = (root / rel).resolve()
            if not str(target).startswith(str(root)) or not target.is_file():
                self.send_response(404)
                self.end_headers()
                return
            body = target.read_bytes()
            mime = mimetypes.guess_type(str(target))[0] or "application/octet-stream"
            if target.suffix == ".wasm":
                mime = "application/octet-stream" if wasm_octet else "application/wasm"
            if target.suffix == ".js":
                mime = "text/javascript"
            self.send_response(200)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield f"http://127.0.0.1:{server.server_address[1]}{PREFIX}", requests_seen
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


INIT_SCRIPT = """
Object.defineProperty(navigator, "clipboard", {
    value: { writeText: async text => { window.copiedText = text; } }
});
window.__atobCalls = 0;
const origAtob = window.atob.bind(window);
window.atob = (input) => { window.__atobCalls++; return origAtob(input); };
window.__workerStats = { created: 0, terminated: 0 };
window.__delayNextModuleCallMs = 0;
const OrigWorker = window.Worker;
window.Worker = new Proxy(OrigWorker, {
    construct(Target, args) {
        const raw = new Target(...args);
        window.__workerStats.created++;
        let proxy;
        proxy = new Proxy(raw, {
            get(target, prop) {
                if (prop === "terminate") {
                    return () => {
                        window.__workerStats.terminated++;
                        return target.terminate();
                    };
                }
                if (prop === "postMessage") {
                    return (msg, transfer) => {
                        if (window.__delayNextModuleCallMs > 0 && msg && msg.kind === "call"
                            && msg.request && msg.request.operation === "module") {
                            const delay = window.__delayNextModuleCallMs;
                            window.__delayNextModuleCallMs = 0;
                            window.__heldWorkerCount = (window.__heldWorkerCount || 0);
                            setTimeout(() => target.postMessage(msg, transfer), delay);
                            return;
                        }
                        return target.postMessage(msg, transfer);
                    };
                }
                const value = Reflect.get(target, prop);
                return typeof value === "function" ? value.bind(target) : value;
            },
            set(target, prop, value) {
                return Reflect.set(target, prop, value, target);
            }
        });
        return proxy;
    }
});
"""


def run_checks(directory, cli):
    flow_views = cli_module_views(cli, str(ABC_FLOW), "&arrayflow&1", "esm")

    with TemporaryDirectory() as tmp, static_server(directory) as (url, requests_seen), sync_playwright() as runtime:
        tmp_path = Path(tmp)
        hap = tmp_path / "sample-wasm.hap"
        build_hap(hap)
        index_file = tmp_path / "sample.index"
        index_file.write_bytes(resource_index_bytes())
        bad_file = tmp_path / "broken.abc"
        bad_file.write_bytes(b"definitely not an abc")

        browser = runtime.chromium.launch(headless=True)
        try:
            context = browser.new_context(viewport={"width": 1280, "height": 800})
            context.add_init_script(INIT_SCRIPT)
            page = context.new_page()
            errors, console_errors = [], []
            page.on("pageerror", lambda error: errors.append(str(error)))
            page.on("console", lambda message: console_errors.append(message.text) if message.type == "error" else None)

            page.goto(url)
            pane = page.locator(".tab-pane:visible")
            expect(page.get_by_role("button", name="打开文件", exact=True)).to_be_visible()
            core_info = page.evaluate("""() => {
                const b = window._abcde;
                const desc = Object.getOwnPropertyDescriptor(window, "_abcde");
                const hasFn = (k) => b && typeof b[k] === "function";
                return {
                    present: !!b,
                    openSession: hasFn("openSession"),
                    getHap: hasFn("getHap"),
                    getModule: hasFn("getModule"),
                    getMedia: hasFn("getMedia"),
                    dispose: hasFn("dispose"),
                    forbidden: ["platform", "openPath", "openFile", "mediaUrl", "getStartup", "kind"].filter(k => b && k in b),
                    nonWritable: !!desc && desc.writable === false && desc.configurable === false,
                };
            }""")
            assert core_info == {
                "present": True, "openSession": True, "getHap": True,
                "getModule": True, "getMedia": True, "dispose": True,
                "forbidden": [], "nonWritable": True,
            }, f"window._abcde core contract mismatch: {core_info}"
            print("PASS window._abcde installed before page mount with pure core Abcdecoder interface")

            def button(name):
                return page.get_by_role("button", name=name, exact=True)

            def tab(name):
                return page.get_by_role("tab", name=name, exact=True)

            def copy():
                page.evaluate("window.copiedText = null")
                button("复制代码").click()
                page.wait_for_function("typeof window.copiedText === 'string'")
                return page.evaluate("window.copiedText").rstrip("\n")

            def open_local(path):
                button("首页").click()
                with page.expect_file_chooser() as fc_info:
                    button("打开文件").click()
                fc_info.value.set_files(str(path))
                expect(page.locator(".home-view")).to_have_count(0, timeout=15000)
                expect(page.get_by_role("dialog")).to_have_count(0)

            # 1. Open standalone ABC via browser file picker.
            open_local(ABC_FLOW)
            leaves = pane.locator(".tree-row-leaf")
            expect(leaves.first).to_be_visible()

            # Deterministic cancel-while-running + queued sibling recovery with worker restart.
            stats_before = page.evaluate("window.__workerStats")
            page.evaluate("window.__delayNextModuleCallMs = 4000")
            leaves.filter(has_text="arrayflow").first.click()
            cancel_btn = pane.locator("button", has_text="取消").first
            expect(cancel_btn).to_be_visible(timeout=5000)
            cancel_handle = cancel_btn.element_handle()
            module_tab_handle = page.locator('.document-tabs [role="tab"][aria-selected="true"]').element_handle()
            assert cancel_handle is not None and module_tab_handle is not None

            # Queue a string search behind the running module task on the parent ABC tab.
            page.get_by_role("tab", name="o2.abc", exact=True).click()
            page.get_by_role("button", name="搜索方法和字符串", exact=True).click()
            page.get_by_role("radio", name="引用字符串").check()
            page.get_by_role("textbox", name="搜索内容").fill("a")
            button("查找").click()
            page.wait_for_timeout(250)
            assert pane.locator(".results-heading").count() == 0, "queued search should wait behind active task"
            assert page.evaluate("window.__workerStats.terminated") == stats_before["terminated"]

            # Cancel the active module task: bridge terminates worker, then runs queued search on a fresh worker.
            page.evaluate("(el) => el.click()", cancel_handle)
            expect(pane.locator(".results-heading strong")).to_be_visible(timeout=20000)
            total_text = pane.locator(".results-heading strong").inner_text()
            assert total_text != "0 个结果", total_text
            stats_after = page.evaluate("window.__workerStats")
            assert stats_after["terminated"] >= stats_before["terminated"] + 1, (stats_before, stats_after)
            assert stats_after["created"] >= stats_before["created"] + 1, (stats_before, stats_after)

            # The cancelled module tab reports cancelled and recovers via retry without re-uploading.
            page.evaluate("(el) => el.click()", module_tab_handle)
            module_pane = page.locator(".tab-pane:visible")
            expect(module_pane.get_by_text("操作已取消", exact=False).first).to_be_visible(timeout=5000)
            module_pane.get_by_role("button", name="重试", exact=True).first.click()
            expect(module_pane.locator(".view-lines").first).to_be_visible(timeout=15000)
            expect(module_pane.get_by_role("combobox", name="源码显示")).to_have_value("full")
            assert copy() == flow_views["full"], "retried module did not match CLI"
            module_pane.get_by_role("combobox", name="源码显示").select_option("simplified")
            assert copy() == flow_views["simplified"], "retried simplified module did not match CLI"
            print("PASS worker cancel, queued search survival, session restore and retry; search & source match")

            page.get_by_role("tab", name="o2.abc", exact=True).click()
            page.get_by_role("button", name="ABC 信息", exact=True).click()
            button("检查校验和").click()
            expect(pane.locator(".checksum-row")).to_contain_text("校验和一致")
            print("PASS string search with progress and checksum")

            # 2. Sendable ArkTS full/simplified clipboard parity with CLI.
            sendable_views = cli_module_views(cli, str(ABC_SENDABLE), "&shared&1", "arkts")
            open_local(ABC_SENDABLE)
            pane.locator(".tree-row-leaf").filter(has_text="shared").first.click()
            expect(tab("&shared&1.ts")).to_have_attribute("aria-selected", "true", timeout=15000)
            mode = pane.get_by_role("combobox", name="源码显示")
            expect(mode).to_have_value("full")
            assert copy() == sendable_views["full"]
            mode.select_option("simplified")
            expect(pane.locator(".view-lines")).to_contain_text("use sendable")
            assert copy() == sendable_views["simplified"]
            print("PASS ArkTS full/simplified source parity with CLI")

            # 3. HAP with compressed ABCs, multiple ABC entries, resources.index and PNG media.
            iterator_views = cli_module_views(cli, str(hap), "&iterator_unused&1", "esm", entry="ets/iterator.abc")
            open_local(hap)
            files = page.get_by_role("navigation", name="HAP 包文件")
            expect(files.locator(".filter-input")).to_contain_text("6 / 6")
            config_lines = page.locator(".hap-metadata .config-fieldset .view-lines")
            expect(config_lines).to_contain_text("example.wasm")
            token_spans = page.locator(".hap-metadata .config-fieldset .view-lines span[class*='mtk']")
            assert token_spans.count() > 5, "expected Monaco syntax-highlight token spans"
            meta_box = page.locator(".hap-metadata").bounding_box()
            assert meta_box["height"] > 300, f"Config panel height too small: {meta_box}"
            page.screenshot(path="/tmp/abcdecoder-contract/config-highlight.png")

            # Drag splitter left by 100px widens Config panel and persists width; double-click resets.
            splitter = page.get_by_role("separator", name="调整配置面板宽度")
            sb = splitter.bounding_box()
            w0 = meta_box["width"]
            page.mouse.move(sb["x"] + sb["width"] / 2, sb["y"] + 160)
            page.mouse.down()
            page.mouse.move(sb["x"] + sb["width"] / 2 - 100, sb["y"] + 160, steps=10)
            page.mouse.up()
            w1 = page.locator(".hap-metadata").bounding_box()["width"]
            assert w1 > w0 + 70, f"expected width to grow by ~100px: {w0} -> {w1}"
            saved_w = page.evaluate("Number(localStorage.getItem('abcdecoder.hapMetaWidth'))")
            assert abs(saved_w - w1) < 2, (saved_w, w1)
            splitter.dblclick()
            page.wait_for_timeout(120)
            w_reset = page.locator(".hap-metadata").bounding_box()["width"]
            assert abs(w_reset - 360) < 2, w_reset
            print("PASS Config Monaco JSON highlight and draggable width splitter (resize/persist/reset)")

            file_filter = files.get_by_role("textbox", name="筛选包文件")

            # Image preview goes through core getMedia(blobUrl:true) -> Blob URL.
            file_filter.fill("pic.png")
            files.locator(".tree-row-leaf").filter(has_text="pic.png").click()
            preview_img = page.locator(".hap-metadata img[src^='blob:']").first
            expect(preview_img).to_be_visible(timeout=10000)
            expect(preview_img).to_have_js_property("naturalWidth", 8, timeout=10000)

            # Parameter control check: blobUrl omitted/false returns base64, true returns Blob URL.
            param_modes = page.evaluate("""async () => {
                const b = window._abcde;
                const sessions = await b.listSessions();
                const hs = sessions.find(s => s.kind === "hap" && s.name === "sample-wasm.hap");
                const entries = await b.listEntries({ session: hs.id, query: "pic.png" });
                const entry = entries.items.find(e => e.name.endsWith("pic.png")).index;
                const base64Default = await b.getMedia({ session: hs.id, entry });
                const base64Explicit = await b.getMedia({ session: hs.id, entry, blobUrl: false });
                const blob = await b.getMedia({ session: hs.id, entry, blobUrl: true });
                URL.revokeObjectURL(blob.url);
                return [base64Default.encoding, base64Explicit.encoding, blob.encoding];
            }""")
            assert param_modes == ["base64", "base64", "blob"], param_modes
            print("PASS getMedia blobUrl parameter controls base64 vs Blob URL in browser")

            # Large media preview via platform Blob URL without main-thread base64 decode.
            file_filter.fill("big.png")
            files.locator(".tree-row-leaf").filter(has_text="big.png").click()
            atob_before = page.evaluate("window.__atobCalls")
            big_img = page.locator(".hap-metadata img[src^='blob:']").first
            expect(big_img).to_have_js_property("naturalWidth", 400, timeout=20000)
            expect(big_img).to_have_js_property("naturalHeight", 400, timeout=10000)
            atob_after = page.evaluate("window.__atobCalls")
            assert atob_after == atob_before, f"large media used atob decode: before={atob_before}, after={atob_after}"
            print("PASS large media preview via blobUrl:true Blob URL without atob decoding")

            file_filter.fill("modules.abc")
            files.locator(".tree-row-leaf").filter(has_text="modules.abc").click()
            button("ABC 信息").click()
            button("检查校验和").click()
            expect(pane.locator(".checksum-row")).to_contain_text("校验和一致")
            button("模块列表").click()
            pane.locator(".tree-row-leaf").filter(has_text="shared").first.click()
            expect(pane.get_by_role("combobox", name="源码显示")).to_have_value("full", timeout=15000)
            hap_sendable_views = cli_module_views(cli, str(hap), "&shared&1", "arkts", entry="ets/modules.abc")
            assert copy() == hap_sendable_views["full"]
            pane.get_by_role("combobox", name="源码显示").select_option("simplified")
            assert copy() == hap_sendable_views["simplified"]

            # Method source and disassembly views from decompressed HAP entry.
            tab("结构信息").click()
            pane.locator("button.table-link:visible").filter(has_text="#").first.click()
            expect(tab("方法源码")).to_be_visible()
            tab("反汇编").click()
            expect(pane.locator(".view-lines").first).not_to_be_empty(timeout=10000)
            tab("方法源码").click()
            assert len(copy()) > 0
            print("PASS compressed HAP module and method views")

            # Second ABC entry inside the same HAP.
            button(f"返回 {hap.name}").click()
            files.get_by_role("textbox", name="筛选包文件").fill("iterator.abc")
            files.locator(".tree-row-leaf").filter(has_text="iterator.abc").click()
            pane.locator(".tree-row-leaf").filter(has_text="iterator_unused").click()
            expect(pane.get_by_role("combobox", name="源码显示")).to_have_value("full", timeout=15000)
            assert copy() == iterator_views["full"]
            pane.get_by_role("combobox", name="源码显示").select_option("simplified")
            assert copy() == iterator_views["simplified"]

            # resources.index entry inside HAP opens resource matrix.
            button(f"返回 {hap.name}").click()
            files.get_by_role("textbox", name="筛选包文件").fill("resources.index")
            files.locator(".tree-row-leaf").filter(has_text="resources.index").click()
            expect(pane.locator(".resource-types button").filter(has_text="STRING(1)")).to_be_visible(timeout=15000)
            print("PASS second HAP ABC entry and HAP resources.index matrix")

            # 4. Standalone resources.index upload.
            open_local(index_file)
            expect(pane.locator(".resource-types button").filter(has_text="STRING(1)")).to_be_visible(timeout=15000)
            pane.get_by_role("textbox", name="搜索资源名称或内容").fill("0x12345678")
            expect(pane.locator(".resource-types button").filter(has_text="STRING(1)")).to_be_visible(timeout=15000)
            print("PASS standalone resources.index upload")

            # 4.6 Real OpenSSL-signed HAP end-to-end offline signature verification in browser WASM.
            signed_ok = build_signed_hap(
                tmp_path / "signed-ok.hap", tmp_path / "sign-ok", ABC_SENDABLE.read_bytes(),
                bundle_name="com.e2e.signed", version=3, tamper=False,
            )
            signed_tamper = build_signed_hap(
                tmp_path / "signed-tamper.hap", tmp_path / "sign-bad", ABC_SENDABLE.read_bytes(),
                bundle_name="com.e2e.signed", version=2, tamper=True,
            )
            open_local(signed_ok["path"])
            page.get_by_role("button", name="签名信息", exact=True).click()
            expect(page.locator(".signature-page .overall-status")).to_contain_text("验签通过", timeout=20000)
            integrity_card = page.locator(".verify-card").filter(has_text="HAP 包完整性摘要")
            expect(integrity_card.locator(".verify-pill").first).to_contain_text("通过")
            cms_card = page.locator(".verify-card").filter(has_text="HAP CMS 签名与证书链")
            expect(cms_card.locator(".verify-pill").first).to_contain_text("通过")
            expect(page.locator(".signature-page .check-list li.check-ok").first).to_be_visible()
            assert page.locator(".signature-page .check-list li.check-ok").count() >= 5
            page.screenshot(path="/tmp/abcdecoder-contract/signature-verified.png")
            print("PASS real signed HAP (V3) verifies in browser WASM: integrity + CMS + chain + Profile all pass")

            open_local(signed_tamper["path"])
            page.get_by_role("button", name="签名信息", exact=True).click()
            expect(page.locator(".signature-page .overall-status")).to_contain_text("验签失败", timeout=20000)
            integrity_bad = page.locator(".verify-card").filter(has_text="HAP 包完整性摘要")
            expect(integrity_bad.locator(".verify-pill").first).to_contain_text("失败")
            cms_ok = page.locator(".verify-card").filter(has_text="HAP CMS 签名与证书链")
            expect(cms_ok.locator(".verify-pill").first).to_contain_text("通过")
            page.screenshot(path="/tmp/abcdecoder-contract/signature-failed.png")
            print("PASS tampered entry in signed HAP (V2) fails integrity while CMS signature stays valid")

            # 5. Invalid file surfaces a structured inline error without opening any modal.
            button("首页").click()
            with page.expect_file_chooser() as fc_info:
                button("打开文件").click()
            fc_info.value.set_files(str(bad_file))
            expect(page.locator(".home-view").get_by_role("alert")).to_contain_text("unsupported", timeout=15000)
            expect(page.get_by_role("dialog")).to_have_count(0)
            print("PASS invalid file inline error reporting without modal")

            api_requests = [p for p in requests_seen if p.startswith("/api/")]
            assert not api_requests, f"unexpected backend API requests: {api_requests}"
            assert not errors, f"page errors: {errors}"
            assert not console_errors, f"console errors: {console_errors}"
        finally:
            if browser.is_connected():
                browser.close()

    # Verify fallback when static host serves .wasm without application/wasm MIME.
    with static_server(directory, wasm_octet=True) as (url, requests_seen), sync_playwright() as runtime:
        browser = runtime.chromium.launch(headless=True)
        try:
            page = browser.new_page(viewport={"width": 1280, "height": 800})
            page.goto(url)
            with page.expect_file_chooser() as fc_info:
                page.get_by_role("button", name="打开文件", exact=True).click()
            fc_info.value.set_files(str(ABC_FLOW))
            expect(page.locator(".tab-pane:visible .tree-row-leaf").first).to_be_visible(timeout=15000)
            assert not [p for p in requests_seen if p.startswith("/api/")]
        finally:
            browser.close()
    print("PASS application/octet-stream wasm MIME fallback on pure static hosting")
    print("PASS ALL: pure frontend WASM static build works with zero backend requests")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--dir", type=Path, default=ROOT / "web/dist")
    parser.add_argument("--cli", type=Path, default=ROOT / "rust/target/release/abcde")
    args = parser.parse_args()
    run_checks(args.dir.resolve(), args.cli.resolve())


if __name__ == "__main__":
    main()

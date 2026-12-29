"""Run the embedded UI and compare its actual responses to CLI source views.

Uses only repository fixtures. The child server must acquire its own port.
No task is submitted to a previously running workspace.
"""
import argparse
import json
from contextlib import contextmanager
from pathlib import Path
import re
import select
import signal
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from zipfile import ZIP_DEFLATED, ZipFile

from playwright.sync_api import expect, sync_playwright

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = ROOT / "rust/core/tests/fixtures/sendable/fieldless-o2.abc"
RECORD = "&shared&1"


@contextmanager
def server(binary):
    child = subprocess.Popen(
        [str(binary), "--port", "0"],
        stdout=subprocess.PIPE,
        stderr=sys.stderr,
        text=True,
        bufsize=1,
    )
    base_url = None
    try:
        deadline = time.monotonic() + 15
        while base_url is None:
            if child.poll() is not None:
                raise RuntimeError(f"Test server exited early with status {child.returncode}")
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("Timed out waiting for the test server to report its URL")
            ready, _, _ = select.select([child.stdout], [], [], remaining)
            if not ready:
                continue
            line = child.stdout.readline()
            if not line:
                raise RuntimeError("Test server closed stdout before reporting its listening URL")
            match = re.match(r"^ABCDecoder: (http://127\.0\.0\.1:\d+/)$", line.strip())
            if match:
                base_url = match.group(1)[:-1]
        yield base_url
    finally:
        if child.poll() is None:
            child.send_signal(signal.SIGINT)
            try:
                child.wait(timeout=10)
            except subprocess.TimeoutExpired:
                child.terminate()
                child.wait(timeout=5)
        if child.stdout is not None:
            child.stdout.close()


def cli_views(cli, fixture, record, output_format, entry=None):
    selector = ["--entry", entry] if entry is not None else []
    return {
        mode: subprocess.run(
            [cli, "module", fixture, *selector, "--record", record, "--format", output_format, "--view", mode],
            check=True, capture_output=True, text=True,
        ).stdout.rstrip("\n")
        for mode in ("full", "simplified")
    }


def sample_hap(path):
    """Two distinct ABC entries exercise entry selection and cached tab state."""
    manifest = {
        "app": {"bundleName": "example.regression", "icon": "", "label": "Sample",
                "versionName": "1", "versionCode": 1},
        "module": {"name": "entry", "type": "entry", "deviceTypes": ["phone"],
                   "deliveryWithInstall": True, "installationFree": False},
    }
    with ZipFile(path, "w") as archive:
        archive.writestr("module.json", json.dumps(manifest))
        archive.write(FIXTURE.parents[1] / "iterator-unused/o2.abc", "ets/modules.abc", ZIP_DEFLATED)
        archive.write(ROOT / "rust/server-app/tests/fixtures/lazy-unsupported-body.abc", "ets/other.abc")


def check(directory):
    cli = directory / "abcde"
    sources = cli_views(cli, FIXTURE, RECORD, "arkts")
    assert "import lazy { Test }" in sources["simplified"]
    assert " as __abc_import_" in sources["full"]

    with TemporaryDirectory() as tmp, server(directory / "abcdecoder") as url, sync_playwright() as runtime:
        browser = runtime.chromium.launch(headless=True)
        try:
            page = browser.new_page(viewport={"width": 1220, "height": 760})
            # Keep clipboard operations confined to this test page.
            page.add_init_script("""
                Object.defineProperty(navigator, "clipboard", {
                    value: {writeText: async text => { window.copiedText = text }}
                })
            """)
            errors, operations = [], []
            page.on("pageerror", lambda error: errors.append(str(error)))

            def track(request):
                if request.method == "POST" and request.url == url + "/api/tasks":
                    operations.append(request.post_data_json["operation"])

            page.on("request", track)
            page.goto(url)
            pane = page.locator(".tab-pane:visible")

            def button(name):
                return page.get_by_role("button", name=name, exact=True)

            def tab(name):
                return page.get_by_role("tab", name=name, exact=True)

            def copy():
                page.evaluate("window.copiedText = null")
                button("复制代码").click()
                page.wait_for_function("typeof window.copiedText === 'string'")
                return page.evaluate("window.copiedText").rstrip("\n")

            button("打开文件").click()
            page.get_by_role("textbox", name="文件路径").fill(str(FIXTURE))
            button("打开路径").click()
            pane.locator(".tree-row-leaf").filter(has_text="shared").first.click()
            module = tab(RECORD + ".ts")
            expect(module).to_have_attribute("aria-selected", "true")
            mode = pane.get_by_role("combobox", name="源码显示")
            expect(mode).to_have_value("full")
            assert copy() == sources["full"]
            mode.select_option("simplified")
            expect(pane.locator(".view-lines")).to_contain_text("use sendable")
            assert copy() == sources["simplified"]
            assert "module_calls" not in operations

            for call, opcode in [("Test.no()", "callthis0"), ("Other.value(…)", "callthis2")]:
                tab("导入调用").click()
                report = pane.get_by_role("region", name="导入调用来源")
                locate = report.locator("tr").filter(has_text=call).get_by_role("button")
                pc = int(locate.inner_text().split(" · ")[-1], 16)
                locate.click()
                footer = pane.locator(".editor-footer")
                expect(pane.locator(".view-lines")).to_contain_text(opcode)
                lines = copy().splitlines()
                found = [i for i, text in enumerate(lines, 1) if text.startswith(f"{pc:08x}") and opcode in text]
                assert len(found) == 1, (call, pc, found)
                line = found[0]
                expect(footer).to_contain_text(f"行 {line}，列 1")
                print(f"PASS {call} at 0x{pc:x} on line {line} ({opcode})")
                module.click()
                tab("模块源码").click()
                expect(mode).to_have_value("simplified")
            assert operations.count("module") == operations.count("module_calls") == 1
            assert operations.count("method") == 1
            tab("结构信息").click()
            pane.locator(".shared-class summary").click()
            expect(pane.locator(".shared-class")).to_contain_text("tag")
            # New statement kinds and loop-local captures must reach the editor
            # through the same module response as ordinary ES source.
            for fixture, record, expected, dialect in [
                ("iteration-capture", "iteration_capture", "for (const __abc_item_", "esm"),
                ("counted-capture", "counted_capture", "while (true)", "esm"),
                ("iterator-finally", "iterator_finally", "finally {", "esm"),
                ("enumeration", "enumeration", " in arg0)", "esm"),
                ("commonjs", "legacy", "require", "commonjs"),
                ("bigint", "bigint", "18446744073709551615n", "esm"),
                ("concurrent", "concurrent", '"use concurrent";', "arkts"),
                ("sendable-fields", "sendable_fields", "payload: __abc_SharedType;", "arkts"),
                ("sendable-defaults", "sendable_defaults", "static async total(arg0 = void 0, ...arg1)", "arkts"),
                ("sendable-self", "sendable_self", "return new Holder()", "arkts"),
                ("sendable-static", "sendable_static", "static first: number = -12;", "arkts"),
                ("sendable-derived", "sendable_derived", "class Forward extends", "arkts"),
                ("lazy-reexport", "lazy_reexport", "export { value as current };", "arkts"),
                ("shared-module", "entry", 'from "&ledger&1"', "arkts"),
                ("shared-module", "shared", '"use shared";', "arkts"),
            ]:
                path = FIXTURE.parents[1] / fixture / "o0.abc"
                name = f"&{record}&1"
                views = cli_views(cli, path, name, dialect)
                assert expected in views["simplified"] and views["full"] != views["simplified"]
                before = operations.count("module")
                button("首页").click()
                button("打开文件").click()
                page.get_by_role("textbox", name="文件路径").fill(str(path))
                button("打开路径").click()
                pane.locator(".tree-row-leaf").filter(has_text=re.compile(re.escape(record))).first.click()
                suffix = {"arkts": ".ts", "commonjs": ".cjs", "esm": ".mjs"}[dialect]
                # Two sessions can expose the same record name.
                expect(page.get_by_role("tab", name=name + suffix, exact=True, selected=True)).to_have_count(1)
                expect(mode).to_have_value("full")
                assert copy() == views["full"]
                mode.select_option("simplified")
                assert copy() == views["simplified"]
                mode.select_option("full")
                assert copy() == views["full"]
                assert operations.count("module") == before + 1
                print(f"PASS {fixture} source and clipboard match CLI across both switches")
            lazy = ROOT / "rust/server-app/tests/fixtures/lazy-import.abc"
            detail = json.loads(subprocess.run(
                [cli, "inspect", lazy, "--filter", "#change"], check=True, capture_output=True, text=True,
            ).stdout)["methods"][0]
            methods = {
                view: subprocess.run(
                    [cli, "decompile", lazy, "--method", detail["offset"], "--format", "arkts", "--view", view],
                    check=True, capture_output=True, text=True,
                ).stdout.rstrip("\n")
                for view in ("full", "simplified")
            }
            button("首页").click()
            button("打开文件").click()
            page.get_by_role("textbox", name="文件路径").fill(str(lazy))
            button("打开路径").click()
            pane.locator(".tree-row-leaf").filter(has_text="lazy_probe").first.click()
            tab("结构信息").click()
            pane.locator(".table-link").filter(has_text="#change").click()
            tab("方法源码").click()
            expect(mode).to_have_value("full")
            expect(pane.locator(".editor-toolbar")).to_contain_text(detail["name"] + ".ts")
            expect(pane.locator(".editor-footer")).to_contain_text("ArkTS")
            assert copy() == methods["full"]
            before = operations.count("method")
            mode.select_option("simplified")
            assert copy() == methods["simplified"]
            assert "import lazy { update }" in methods["simplified"]
            mode.select_option("full")
            assert copy() == methods["full"]
            assert operations.count("method") == before
            print("PASS lazy method format, both views, cached switches and clipboard")

            hap = Path(tmp) / "sample.hap"
            sample_hap(hap)
            views = cli_views(cli, hap, "&iterator_unused&1", "esm", entry="ets/modules.abc")
            button("首页").click()
            button("打开文件").click()
            page.get_by_role("textbox", name="文件路径").fill(str(hap))
            button("打开路径").click()
            files = page.get_by_role("navigation", name="HAP 包文件")
            expect(files.locator(".filter-input")).to_contain_text("3 / 3")
            expect(page.locator(".hap-metadata .json-block")).to_contain_text("example.regression")
            files.get_by_role("textbox", name="筛选包文件").fill(".abc")
            expect(files.locator(".filter-input")).to_contain_text("2 / 3")
            files.locator(".tree-row-leaf").filter(has_text="modules.abc").click()
            button("ABC 信息").click()
            button("检查校验和").click()
            expect(pane.locator(".checksum-row")).to_contain_text("校验和一致")
            button("模块列表").click()
            pane.locator(".tree-row-leaf").filter(has_text="iterator_unused").click()
            expect(mode).to_have_value("full")
            assert copy() == views["full"]
            mode.select_option("simplified")
            assert copy() == views["simplified"]
            assert views["simplified"].count("for (const ") == 2

            button("返回 sample.hap").click()
            files.locator(".tree-row-leaf").filter(has_text="other.abc").click()
            pane.locator(".tree-row-leaf").filter(has_text="lazy_unsupported").click()
            expect(pane.locator(".diagnostic")).to_contain_text("unsupported_closure_kind")
            expect(mode.locator('option[value="simplified"]')).to_have_js_property("disabled", True)
            expect(pane.locator(".monaco-editor")).to_have_count(0)
            button("查看结构与方法").click()
            expect(pane.locator(".structure-view")).to_contain_text("· lazy")
            pane.locator(".table-link").filter(has_text="#unsupported").click()
            expect(tab("反汇编")).to_have_attribute("aria-selected", "true")
            expect(pane.locator(".view-lines")).to_contain_text("creategeneratorobj")
            before = len(operations)
            tab("&iterator_unused&1.mjs").click()
            expect(mode).to_have_value("simplified")
            assert copy() == views["simplified"]
            mode.select_option("full")
            assert copy() == views["full"]
            assert len(operations) == before
            print("PASS HAP checksum, iterator views, unsupported module fallback and cached ABC navigation")
            assert not errors, errors
        finally:
            if browser.is_connected():
                browser.close()
    print("PASS embedded HTTP, both source views, cached navigation and shared class structure")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir", type=Path, default=ROOT / "rust/target/release")
    check(parser.parse_args().bin_dir.resolve())

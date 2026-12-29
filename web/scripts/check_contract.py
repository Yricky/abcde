"""Browser UI contract regression using a pre-injected mock `window._abcde`.

No HTTP backend is involved: `add_init_script` installs a mock core Abcdecoder
before any page script executes. The app bootstrap must reuse that exact object.
"""
import argparse
import json
import re
from pathlib import Path
from playwright.sync_api import sync_playwright, expect

METHOD_MAP = {
    'listSessions': 'sessions',
    'closeSession': 'close',
    'getHap': 'hap',
    'listEntries': 'entries',
    'getAbc': 'abc',
    'listModules': 'modules',
    'getModule': 'module',
    'getModuleCalls': 'module_calls',
    'listMethods': 'methods',
    'getMethod': 'method',
    'search': 'search',
    'getChecksum': 'checksum',
    'listResources': 'resources',
    'getResourceMatrix': 'resource_matrix',
    'getResource': 'resource',
    'getMedia': 'media',
}

INIT_TEMPLATE = r"""
(() => {
  const methodMap = __METHOD_MAP__;
  let serial = 0;
  function cancelledError() {
    return { code: "cancelled", message: "操作已取消" };
  }
  function wrap(request, options) {
    const id = String(++serial);
    const signal = options && options.signal;
    return new Promise((resolve, reject) => {
      let settled = false;
      const cleanup = () => { if (signal) signal.removeEventListener("abort", onAbort); };
      const fail = (err) => { if (settled) return; settled = true; cleanup(); reject(err); };
      const succeed = (value) => { if (settled) return; settled = true; cleanup(); resolve(value); };
      const onAbort = () => {
        window.__abcdeMockCancel(id).catch(() => {});
        fail(cancelledError());
      };
      if (signal) {
        if (signal.aborted) { onAbort(); return; }
        signal.addEventListener("abort", onAbort, { once: true });
      }
      if (options && options.onProgress) options.onProgress("queued");
      window.__abcdeMockInvoke(id, JSON.stringify(request)).then((spec) => {
        if (settled) return;
        if (spec.pending) {
          if (spec.progress && options && options.onProgress) options.onProgress("running", spec.progress);
          return;
        }
        setTimeout(() => {
          if (spec.ok) succeed(spec.result);
          else fail({ code: spec.code, message: spec.message });
        }, 5);
      }).catch((err) => fail({ code: "mock_error", message: String(err) }));
    });
  }
  const mock = { __isContractMock: true };
  mock.openSession = (data, options) => {
    const name = (options && options.name) || "input.abc";
    return wrap({ operation: "open", path: "/" + name }, options);
  };
  mock.closeSession = (session, options) => wrap({ operation: "close", session }, options);
  for (const [method, op] of Object.entries(methodMap)) {
    if (method === "closeSession") continue;
    mock[method] = (args, options) => wrap(Object.assign({ operation: op }, args || {}), options);
  }
  mock.dispose = async () => {};
  Object.defineProperty(window, "_abcde", {
    value: mock, writable: false, configurable: false,
  });
  window.__injectedMock = mock;
})();
"""


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--url', default='http://127.0.0.1:4173')
    parser.add_argument('--out', default='/tmp/abcdecoder-contract')
    args = parser.parse_args()
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    requests, cancelled, closed, errors, api_requests = [], [], [], [], []
    changed = False
    method = dict(id='100', name='render', class_name='record/One', offset=100, kind='method', no_code=False)
    full_source = 'const __temporary = 42;\nexport const actual = 42;'
    simplified_source = 'export const actual = 42;'
    modules = [dict(id=f'record/Record{i}', name=f'Record{i}', directory='record', method_count=2) for i in range(101)]
    entries = [dict(index=i, name=f'assets/file{i}.txt', size=20, compressed_size=10, compression=8, is_directory=False) for i in range(101)]
    entries[0]['name'] = 'ets/modules.abc'
    entries[1]['name'] = 'resources.index'
    entries[2]['name'] = 'ets/modules.abc'  # duplicate ZIP path must preserve entry identity

    def listing(items):
        return dict(items=items, total=len(items))

    def result(request):
        op = request['operation']
        if op == 'open':
            kind = 'hap' if request['path'].endswith('.hap') else 'abc' if request['path'].endswith('.abc') else 'index'
            return dict(id=f'session-{request["path"]}', name=request['path'].split('/')[-1], kind=kind, size=4000, path=request['path'])
        if op == 'close':
            closed.append(request['session'])
            return None
        if op == 'hap':
            verification = dict(
                status='verified', checked_at_unix=1800000000,
                summary_text='HAP 包完整性、CMS 签名、证书链签名/有效期以及 Profile 验签与一致性均通过（mock）',
                trust_scope_notes=['mock 离线验签范围说明'],
                package_integrity=dict(status='verified', digest_algorithm='SHA-256', expected_digest_hex='ab'*32, computed_digest_hex='ab'*32, chunk_count=3, digest_format='hap_digest_block', detail=None),
                hap_signature=dict(status='verified', signer_count=1, detail=None, signers=[dict(
                    status='verified', subject='CN=Mock Signer', serial_number_hex='01', key_type='ECDSA', digest_algorithm='SHA-256',
                    signature_oid='1.2.840.10045.4.3.2', signature_valid=True, message_digest_matched=True, content_type_matched=True, detail=None,
                    chain=[dict(subject='CN=Mock Signer', issuer='CN=Mock Root', serial_number_hex='01', not_before_unix=1, not_after_unix=9999999999, valid_at_reference_time=True, is_ca=False, signature_verified_by_issuer=True)],
                    chain_links_valid=True, chain_valid_at_reference_time=True, chain_ends_at_self_signed_root=False, top_issuer='CN=Mock Root', top_fingerprint_sha256='cd'*32, root_trust='external_root_issuer_not_in_package', signing_time_unix=1800000000, reference_time_unix=1800000000
                )]),
                profile=dict(status='verified', encoding='cms_der', cms_signature=None, fields=dict(profile_type='release', distribution_type='enterprise', bundle_name='contract.test', version_name='1.0', apl='normal', profile_spec_version=2, not_before_unix=1, not_after_unix=9999999999, valid_at_reference_time=True), consistency=dict(bundle_name_matches_hap=True, wildcard_bundle_name=False, certificate_matches_signer=True, public_key_matches_signer=True), detail=None),
            )
            return dict(entry_count=len(entries), config={'app': {'bundleName': 'contract.test'}}, profile=None, certificates=[], sign_blocks=None, code_sign='unimplemented', verification=verification)
        if op == 'entries':
            return listing([item for item in entries if request.get('query', '') in item['name']])
        if op == 'modules':
            return listing([item for item in modules if request.get('query', '').lower() in item['name'].lower()])
        if op == 'module':
            item = next(item for item in modules if item['id'] == request['record'])
            return dict(item, source=None if item['id']=='record/Record1' else full_source,
                        simplified_source=None if item['id'] in ['record/Record1','record/Record2'] else simplified_source,
                        simplification_diagnostic='simplification failed: contract diagnostic' if item['id']=='record/Record2' else None,
                        diagnostic='unsupported_capture: contract failure' if item['id']=='record/Record1' else 'intrinsic assumptions: contract diagnostic',
                        source_format='arkts' if item['id']=='record/Record3' else 'esm',
                        source_extension='ts' if item['id']=='record/Record3' else 'mjs',source_validation='oxc',
                        sendable_classes=[dict(name='Packet',owner_method=100,instruction_offset=3,constructor=100,length=0,
                            base_register=0,literal_offset=512,field_literal_offset=537,
                            fields=[dict(name='ready',type_mask=4,is_static=False)],
                            members=[dict(key='decode',method=100,kind='Method',length=1,is_static=True)])],
                        sendable_diagnostics=[],
                        imports=['@ohos.test'], exports=[], fields=[], methods=[method, dict(method,id='200',offset=200,name='external',no_code=True)])
        if op == 'module_calls':
            return dict(total=2,limited=False,cyclic=1,truncated=0,unmapped=0,
                imports=[dict(imported='Reader',local='__abc_import_0',source='./dep',phase='Lazy',module_request_index=0)],
                items=[
                    dict(method=100,pc=15,opcode='callthis1',kind='ExplicitReceiver',argument_count=1,import_index=0,path=['read'],alternatives=1,cycle=False,truncated=False),
                    dict(method=100,pc=33,opcode='callthis0',kind='ExplicitReceiver',argument_count=0,import_index=0,path=['nested',None],alternatives=2,cycle=True,truncated=False)
                ])
        if op == 'methods':
            return listing([method, dict(method,id='200',offset=200,name='external',no_code=True)])
        if op == 'method':
            item = dict(method,id=request['method'],no_code=request['method']=='200')
            simple = 'function render() { return 42; }' if request['view']=='source' and not item['no_code'] else None
            return dict(method=item, simplified_source=simple, simplification_diagnostic=None, text='' if item['no_code'] else 'ldai 42\ncallthis1\ncallthis0' if request['view']=='asm' else '{"debug":true}' if request['view']=='debug' else 'function render() { let __abc_acc = 42; return __abc_acc; }', language='json' if request['view']=='debug' else 'plaintext' if request['view']=='asm' else 'javascript', diagnostic=None, metadata={'rows':[{'instruction':{'offset':pc}} for pc in [0,15,33]]})
        if op == 'abc':
            return dict(version=[13,0,1,0],file_size=4000,checksum=123,class_count=101,method_count=202,header={'magic':'PANDA'})
        if op == 'checksum':
            return dict(stored=123,computed=123,matches=True)
        if op == 'search':
            return dict(listing([] if request['query']=='absent' else [dict(method=method,text='真实引用字符串')]),complete=request['query']!='partial',skipped_references=1 if request['query']=='partial' else 0,skipped_methods=0,diagnostics=[dict(method=method,pc=4,message='unpaired UTF-16 surrogate')] if request['query']=='partial' else [])
        if op == 'resources':
            items=[dict(id=1,name='greeting',type='string',variant_count=4),dict(id=2,name='missing',type='media',variant_count=1)]
            items=[item for item in items if (not request.get('type') or request['type']==item['type']) and request.get('query','') in item['name']]
            return dict(listing(items),version='RestoolV2',groups=['base','ja_JP','es_ES','density=320'],types=['string','media'])
        if op == 'resource_matrix':
            groups=['base','ja_JP','es_ES','density=320']
            items=[dict(id=1,name='greeting',variants=[dict(qualifier=q,value='こんにちは' if q=='ja_JP' else 'value',media_entry=None) for q in groups]),dict(id=2,name='missing',variants=[dict(qualifier='base',value='missing.png',media_entry=None)])]
            kind=request.get('type') or 'string'
            if kind == 'media': items=[item for item in items if item['id']==2]
            else: kind='string'; items=[item for item in items if item['id']==1]
            return dict(listing(items),type=kind,types=['string','media'],counts={'string':1,'media':1},groups=groups)
        if op == 'resource':
            return dict(id=request['resource'],name='greeting' if request['resource']==1 else 'missing',type='string' if request['resource']==1 else 'media',variants=[dict(qualifier=q,value='こんにちは' if q=='ja_JP' else 'value',raw=[1],range={'start':1,'end':2},media=None if request['resource']==1 else {'status':'not_found','path':'missing.png','entry':None}) for q in (['base','ja_JP','es_ES','density=320'] if request['resource']==1 else ['base'])])
        raise AssertionError(op)

    def invoke_mock(task_id, request_json):
        body = json.loads(request_json)
        requests.append(body)
        op = body['operation']
        if changed and str(body.get('session', '')).endswith('.hap'):
            return dict(ok=False, code='source_changed', message='source updated')
        if op == 'open' and body['path'] == '/bad.abc':
            return dict(ok=False, code='unsupported_version', message='unsupported version 99')
        if op == 'module_calls' and body.get('record') == 'record/Record1':
            return dict(ok=False, code='unsupported', message='unsupported_capture: contract failure')
        if op == 'search' and body.get('query') == 'slow':
            return dict(pending=True, progress={'scanned': 10, 'total': 202})
        value = result(body)
        return json.loads(json.dumps(dict(ok=True, result=value), ensure_ascii=False))

    def cancel_mock(task_id):
        cancelled.append(task_id)

    init_script = INIT_TEMPLATE.replace('__METHOD_MAP__', json.dumps(METHOD_MAP))

    with sync_playwright() as p:
        browser=p.chromium.launch(headless=True)
        ctx=browser.new_context(viewport={'width':1440,'height':1000},permissions=['clipboard-read','clipboard-write'])
        ctx.expose_function('__abcdeMockInvoke', invoke_mock)
        ctx.expose_function('__abcdeMockCancel', cancel_mock)
        ctx.add_init_script(init_script)
        view=ctx.new_page()
        view.on('request', lambda req: api_requests.append(req.url) if '/api/' in req.url else None)
        pane=view.locator('.tab-pane:visible')
        view.on('pageerror',lambda error:errors.append(str(error)))
        def button(name):return view.get_by_role('button',name=name,exact=True)
        def tab(name):return view.get_by_role('tab',name=name,exact=True)
        def open_local(name):
            button('首页').click()
            with view.expect_file_chooser() as fc_info:
                button('打开文件').click()
            fc_info.value.set_files({'name': name, 'mimeType': 'application/octet-stream', 'buffer': b'mock file bytes'})
        try:
            view.goto(args.url)
            expect(button('打开文件')).to_be_visible()
            # Bootstrap must have reused the pre-injected mock instance without replacing it.
            assert view.evaluate('window._abcde === window.__injectedMock && window._abcde.__isContractMock === true')
            expect(view.locator('.app-header,.activity-rail,.navigator,.app-status')).to_have_count(0)
            with view.expect_file_chooser() as fc_info:
                button('打开文件').click()
            expect(view.get_by_role('dialog')).to_have_count(0)
            expect(view.get_by_role('textbox',name='文件路径')).to_have_count(0)
            expect(button('系统文件选择')).to_have_count(0)
            assert not requests
            fc_info.value.set_files({'name': 'bad.abc', 'mimeType': 'application/octet-stream', 'buffer': b'mock file bytes'})
            expect(view.locator('.home-view').get_by_role('alert')).to_contain_text('unsupported_version')
            expect(view.get_by_role('dialog')).to_have_count(0)
            open_local('package.hap')
            expect(view.get_by_role('tree',name='HAP 包文件')).to_be_visible()
            expect(view.get_by_text(re.compile(r'101 / 101 个文件'))).to_be_visible()
            view.get_by_role('treeitem',name='assets',exact=True).click()
            expect(view.get_by_text(re.compile(r'101 / 101 个文件'))).to_be_visible()
            button('签名信息').click()
            expect(view.locator('.signature-page .overall-status')).to_contain_text('验签通过')
            expect(view.locator('.signature-page')).to_contain_text('HAP 包完整性摘要')
            expect(view.get_by_text('验签未实现',exact=True)).to_have_count(0)
            button('包文件').click()
            view.get_by_role('textbox',name='筛选包文件').fill('modules')
            view.locator('.hap-file-tree .tree-row-leaf').filter(has_text='modules.abc').first.click()
            expect(view.get_by_role('tree',name='ABC 模块树')).to_be_visible()
            expect(view.get_by_text(re.compile(r'101 / 101 个模块'))).to_be_visible()
            view.get_by_role('treeitem',name='record',exact=True).click()
            pane.locator('.tree-row-leaf').filter(has_text=re.compile(r'^Record0$')).first.click()
            expect(pane.locator('.view-lines')).to_contain_text('actual = 42')
            mode=pane.get_by_role('combobox',name='源码显示')
            expect(pane.locator('.view-tabs').get_by_role('combobox',name='源码显示')).to_be_visible()
            expect(pane.locator('details.source-diagnostic')).to_have_count(0)
            expect(pane.locator('.module-source-mode')).to_have_count(0)
            expect(pane.locator('.view-tabs + .source-layout')).to_have_count(1)
            expect(mode).to_have_value('full')
            expect(mode.locator('option')).to_have_text(['完整源码','简化源码'])
            expect(pane.locator('.view-lines')).to_contain_text('__temporary')
            assert pane.locator('.monaco-editor textarea').first.evaluate('(element)=>element.readOnly')
            before=len(requests)
            mode.select_option('simplified')
            expect(pane.locator('.view-lines')).not_to_contain_text('__temporary')
            button('复制代码').click()
            expect(pane.locator('.copy-feedback')).to_have_text('已复制')
            assert view.evaluate('navigator.clipboard.readText()')==simplified_source
            mode.select_option('full')
            expect(pane.locator('.view-lines')).to_contain_text('__temporary')
            button('复制代码').click()
            expect(pane.locator('.copy-feedback')).to_have_text('已复制')
            assert view.evaluate('navigator.clipboard.readText()')==full_source
            mode.select_option('simplified')
            tab('结构信息').click();tab('模块源码').click()
            expect(mode).to_have_value('simplified')
            expect(pane.locator('.view-lines')).not_to_contain_text('__temporary')
            tab('ets/modules.abc').click();tab('Record0.mjs').click();view.wait_for_timeout(200)
            expect(mode).to_have_value('simplified')
            expect(pane.locator('.view-lines')).not_to_contain_text('__temporary')
            expect(pane.locator('.view-lines')).to_contain_text('actual = 42')
            assert pane.locator('.monaco-editor').bounding_box()['width']>0
            assert len(requests)==before,(before,len(requests),requests[before:])
            pane.get_by_role('button',name='恢复诊断',exact=True).click()
            popup=pane.get_by_role('dialog',name='恢复诊断详情')
            expect(popup).to_be_visible();expect(popup).to_contain_text('intrinsic assumptions')
            view.screenshot(path=str(out/'module-diagnostic-popup.png'))
            view.keyboard.press('Escape')
            expect(pane.get_by_role('dialog',name='恢复诊断详情')).to_have_count(0)
            expect(view.locator('.document-tab.active')).to_have_css('height','28px')
            tab('结构信息').click()
            shared=pane.locator('.shared-class')
            shared.locator('summary').click()
            expect(shared).to_contain_text('Packet')
            expect(shared).to_contain_text('静态方法')
            expect(shared).to_contain_text('实例字段')
            expect(shared).to_contain_text('0x4')
            shared.get_by_role('button',name='decode',exact=True).click()
            expect(pane.locator('.view-lines')).to_contain_text('ldai 42')
            tab('方法源码').click()
            expect(mode).to_have_value('full')
            expect(pane.locator('.view-lines')).to_contain_text('__abc_acc')
            before=len(requests)
            mode.select_option('simplified')
            expect(pane.locator('.view-lines')).to_contain_text('return 42')
            button('复制代码').click()
            expect(pane.locator('.copy-feedback')).to_have_text('已复制')
            assert view.evaluate('navigator.clipboard.readText()')=='function render() { return 42; }'
            tab('反汇编').click()
            expect(mode).to_have_count(0)
            tab('方法源码').click()
            expect(mode).to_have_value('simplified')
            expect(pane.locator('.view-lines')).not_to_contain_text('__abc_acc')
            assert len(requests)==before
            tab('调试信息').click();expect(pane.locator('.view-lines')).to_contain_text('debug')
            assert not any(r['operation']=='module_calls' for r in requests)
            tab('Record0.mjs').click();tab('导入调用').click()
            calls=pane.get_by_role('region',name='导入调用来源')
            expect(calls).to_contain_text('Reader.read(…)')
            expect(calls.get_by_text('Reader.read(…)',exact=True)).to_have_attribute('title','1 个实参')
            expect(calls).to_contain_text('Reader.nested[…]()')
            expect(calls).to_contain_text('循环引用 1')
            query=calls.get_by_role('textbox',name='筛选导入调用')
            query.fill('Reader.read')
            expect(calls.locator('tbody tr')).to_have_count(1)
            calls.get_by_role('button',name='render · 0xf').click()
            expect(pane.locator('.editor-footer')).to_contain_text('行 2，列 1')
            tab('Record0.mjs').click();expect(query).to_have_value('Reader.read')
            tab('模块源码').click();expect(mode).to_have_value('simplified')
            tab('导入调用').click();expect(query).to_have_value('Reader.read')
            query.fill('0x21')
            calls.get_by_role('button',name='render · 0x21').click()
            expect(pane.locator('.editor-footer')).to_contain_text('行 3，列 1')
            assert len([r for r in requests if r['operation']=='module_calls'])==1
            tab('Record0.mjs').click();tab('结构信息').click();pane.locator('.table-link').filter(has_text='external').click();expect(view.get_by_text('此方法没有 Code',exact=True)).to_be_visible()
            tab('ets/modules.abc').click();view.get_by_role('textbox',name='筛选模块').fill('Record1')
            expect(view.get_by_text(re.compile(r'12 / 101 个模块'))).to_be_visible()
            pane.locator('.tree-row-leaf').filter(has_text=re.compile(r'^Record1$')).click()
            expect(view.get_by_text('没有生成完整源码',exact=True)).to_be_visible()
            expect(pane.locator('.diagnostic')).to_contain_text('unsupported_capture')
            expect(mode).to_have_value('full')
            # Playwright's enabled check retargets options inside a label to the
            # enclosing select; inspect the native option state directly.
            expect(mode.locator('option[value=simplified]')).to_have_js_property('disabled',True)
            button('查看结构与方法').click();expect(pane.locator('.table-link').filter(has_text='render')).to_be_visible()
            expect(pane.locator('.shared-class summary')).to_contain_text('Packet')
            tab('导入调用').click()
            expect(pane.get_by_role('alert')).to_contain_text('unsupported_capture')
            tab('结构信息').click()
            expect(pane.locator('.shared-class summary')).to_contain_text('Packet')
            tab('ets/modules.abc').click();view.get_by_role('textbox',name='筛选模块').fill('Record2')
            pane.locator('.tree-row-leaf').filter(has_text=re.compile(r'^Record2$')).click()
            expect(mode).to_have_value('full')
            expect(mode.locator('option[value=simplified]')).to_have_js_property('disabled',True)
            expect(pane.locator('.view-lines')).to_contain_text('__temporary')
            expect(pane.locator('.status-label')).to_have_text('恢复完成')
            pane.get_by_role('button',name='恢复诊断',exact=True).click()
            popup2=pane.get_by_role('dialog',name='恢复诊断详情')
            expect(popup2).to_contain_text('simplification failed')
            popup2.get_by_role('button',name='关闭诊断弹窗').click()
            expect(pane.get_by_role('dialog',name='恢复诊断详情')).to_have_count(0)
            tab('ets/modules.abc').click();view.get_by_role('textbox',name='筛选模块').fill('Record3')
            pane.locator('.tree-row-leaf').filter(has_text=re.compile(r'^Record3$')).click()
            expect(tab('Record3.ts')).to_have_attribute('aria-selected','true')
            expect(pane.locator('.editor-footer')).to_contain_text('ArkTS')
            tab('Record0.mjs').click();tab('模块源码').click()
            expect(mode).to_have_value('simplified')
            expect(pane.locator('.view-lines')).not_to_contain_text('__temporary')
            tab('ets/modules.abc').click();button('ABC 信息').click();expect(view.get_by_text('13.0.1.0',exact=True)).to_be_visible();button('检查校验和').click();expect(view.get_by_text(re.compile('校验和一致'))).to_be_visible()
            button('搜索方法和字符串').click();view.get_by_role('textbox',name='搜索内容').fill('absent');button('查找').click();expect(view.get_by_text('没有匹配结果',exact=True)).to_be_visible()
            view.get_by_role('textbox',name='搜索内容').fill('partial');button('查找').click();expect(pane.locator('.search-page [role=alert]')).to_contain_text('部分引用无法读取，结果可能不完整');expect(pane.locator('.search-result')).to_have_count(1)
            before=len(requests)
            button('模块列表').click();button('搜索方法和字符串').click()
            expect(pane.locator('.search-result')).to_have_count(1)
            assert len(requests)==before,(before,len(requests),requests[before:])
            view.get_by_role('textbox',name='搜索内容').fill('slow');button('查找').click();expect(view.get_by_text('10 / 202',exact=True)).to_be_visible();button('停止').click();expect(view.get_by_role('status')).to_contain_text('操作已取消')
            view.wait_for_timeout(100)
            assert cancelled
            button('返回 package.hap').click();view.get_by_role('textbox',name='筛选包文件').fill('')
            view.locator('.hap-file-tree .tree-row-leaf').filter(has_text='resources.index').click()
            grid=view.get_by_role('grid')
            expect(grid).to_have_attribute('aria-rowcount','2')
            expect(grid).to_have_attribute('aria-colcount','6')
            pane.locator('.resource-types').get_by_role('button',name=re.compile(r'MEDIA')).click()
            expect(grid).to_have_attribute('aria-rowcount','2')
            assert any(r.get('type')=='media' for r in requests)
            view.screenshot(path=str(out/'resources.png'))
            button('返回 package.hap').click()
            view.get_by_role('textbox',name='筛选包文件').fill('modules')
            view.locator('.hap-file-tree .tree-row-leaf').filter(has_text='modules.abc').nth(1).click()
            expect(tab('ets/modules.abc')).to_have_count(2)
            view.get_by_role('treeitem',name='record',exact=True).click()
            pane.locator('.tree-row-leaf').filter(has_text=re.compile(r'^Record0$')).first.click();expect(pane.locator('.view-lines')).to_contain_text('actual = 42')
            assert any(r['operation']=='module' and r.get('entry')==2 for r in requests)
            changed=True
            tab('结构信息').click();pane.locator('.table-link').filter(has_text='render').click();expect(view.get_by_text('文件已经发生变化',exact=True)).to_be_visible();expect(pane.locator('.monaco-editor')).to_have_count(0)
            changed=False
            with view.expect_file_chooser() as reopen_fc:
                button('重新打开文件').click()
            expect(view.get_by_role('dialog')).to_have_count(0)
            reopen_fc.value.set_files({'name': 'package.hap', 'mimeType': 'application/octet-stream', 'buffer': b'mock file bytes'})
            expect(view.get_by_role('navigation',name='HAP 包文件')).to_be_visible()
            open_local('one.abc');open_local('two.index')
            expect(view.locator('.document-tab')).to_have_count(2)
            tab('one.abc').click();expect(pane.get_by_role('tree',name='ABC 模块树')).to_be_visible()
            tab('resources.index').click();expect(pane.get_by_role('grid')).to_be_visible()
            before=len(requests)
            tab('one.abc').click();tab('resources.index').click()
            view.wait_for_timeout(300)
            assert len(requests)==before,(before,len(requests),requests[before:])
            button('关闭标签 resources.index').click();expect(tab('one.abc')).to_have_attribute('aria-selected','true')
            button('关闭标签 one.abc').click();expect(button('打开文件')).to_be_visible()
            button('设置').click();button('浅色').click();view.get_by_role('slider',name='代码字号').fill('16');button('完成').click();view.reload();expect(button('打开文件')).to_be_visible();expect(view.locator('html')).to_have_attribute('data-theme','light');button('设置').click();expect(view.get_by_role('slider',name='代码字号')).to_have_value('16')
            assert not errors,errors
            assert not api_requests,api_requests
            assert len(closed)>=3,closed
            report={'passed':True,'scope':'Mock window._abcde UI contract regression; does not establish WASM parsing correctness (covered by check_wasm_frontend.py).','requests':len(requests),'cancelled':len(cancelled),'closed':len(closed),'browser_errors':errors,'checks':['Compose layout and 28px tab strip','external pre-injected window._abcde reused; direct native file chooser without modal + inline open error','HAP duplicate entry identities and complete virtual tree','ABC modules complete virtual tree and default source','full/simplified source and clipboard switch without refetch; per-tab mode persists across structure and document tabs','unavailable simplification is disabled and separate diagnostic retains full source and recovered status','read-only Monaco, view switching, No Code, null source diagnostic','sendable structure and method navigation','on-demand import calls, filter, cache, disassembly offset navigation and errors','checksum explicit request','search empty/cancel/progress','global resource type filter and dynamic qualifiers','source_changed clears editors and reopens via direct file chooser','tab switch and ABC section switch keep per-tab remote data without refetch','standalone cleanup and persisted preferences']}
            (out/'report.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n')
            print(json.dumps(report,ensure_ascii=False,indent=2))
        except Exception:
            view.screenshot(path=str(out/'failure.png'))
            (out/'failure.txt').write_text(view.locator('body').inner_text())
            raise
        finally:browser.close()

if __name__=='__main__':main()

import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import ts from 'typescript';

const require = createRequire(import.meta.url);
const here = path.dirname(fileURLToPath(import.meta.url));
const tmp = mkdtempSync(path.join(os.tmpdir(), 'abcde-web-task-test-'));
const vueUrl = pathToFileURL(require.resolve('vue')).href;
const sdkUrl = pathToFileURL(
  path.resolve(here, '../../packages/abcdecoder/dist/index.js'),
).href;

function compileTs(relPath, outName, replacements) {
  const srcPath = path.resolve(here, '..', relPath);
  const source = readFileSync(srcPath, 'utf8');
  let code = ts.transpileModule(source, {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext },
  }).outputText;
  code = code.replace('from "vue"', `from ${JSON.stringify(vueUrl)}`);
  for (const [from, to] of replacements) {
    code = code.split(from).join(to);
  }
  const outPath = path.join(tmp, outName);
  writeFileSync(outPath, code);
  return pathToFileURL(outPath).href;
}

globalThis.window = {};

try {
  const runtimeUrl = compileTs('src/api/runtime.ts', 'runtime.mjs', [
    ['from "abcdecoder"', `from ${JSON.stringify(sdkUrl)}`],
  ]);
  const useTaskUrl = compileTs('src/api/useTask.ts', 'useTask.mjs', [
    ['from "./runtime"', `from ${JSON.stringify(runtimeUrl)}`],
  ]);

  const runtime = await import(runtimeUrl);
  const { createTask } = await import(useTaskUrl);
  const { AbcdecoderError } = await import(sdkUrl);

  // 1. window._abcde installation semantics.
  assert.throws(() => runtime.getAbcdecoder(), /not initialized/);
  const external = { getHap: async () => ({}) };
  globalThis.window._abcde = external;
  assert.equal(runtime.installAbcdecoder({}), external, 'must reuse externally pre-injected window._abcde');
  assert.equal(runtime.getAbcdecoder(), external);
  delete globalThis.window._abcde;

  const core = { getModule: async () => null };
  assert.equal(runtime.installAbcdecoder(core), core);
  const desc = Object.getOwnPropertyDescriptor(globalThis.window, '_abcde');
  assert.equal(desc.writable, false);
  assert.equal(desc.configurable, false);
  assert.equal(runtime.installAbcdecoder({}), core, 'must not overwrite installed instance');
  assert.equal(runtime.useAbcdecoder(), core);

  // 2. createTask binds methods on window._abcde, forwards progress and results.
  let receivedArgs, receivedSignal;
  core.getModule = async (args, options) => {
    receivedArgs = args;
    receivedSignal = options.signal;
    options.onProgress?.('running', { scanned: 1, total: 2 });
    return { source: 'ok' };
  };
  const task = createTask('getModule');
  const result = await task.execute({ session: 's1', record: '&a&1' });
  assert.deepEqual(receivedArgs, { session: 's1', record: '&a&1' });
  assert(receivedSignal instanceof AbortSignal);
  assert.equal(result.source, 'ok');
  assert.equal(task.data.value.source, 'ok');
  assert.equal(task.state.value, 'complete');
  assert.equal(task.busy.value, false);

  // 3. Cancelled task must never publish a late resolving result.
  let finishLate;
  core.getModule = () => new Promise((resolve) => { finishLate = resolve; });
  const lateTask = createTask('getModule');
  const latePromise = lateTask.execute({ session: 's1', record: '&a&1' });
  while (!finishLate) await new Promise((r) => setImmediate(r));
  lateTask.cancel();
  finishLate({ source: 'stale' });
  assert.equal(await latePromise, undefined);
  assert.equal(lateTask.data.value, undefined);
  assert.equal(lateTask.state.value, 'cancelled');
  assert.equal(lateTask.busy.value, false);

  // 4. source_changed records invalid session and structured errors are normalized.
  core.getModule = async () => {
    throw { code: 'source_changed', message: 'changed on disk' };
  };
  const changedTask = createTask('getModule');
  assert.equal(await changedTask.execute({ session: 'sess-changed', record: 'R' }), undefined);
  assert.equal(changedTask.error.value.code, 'source_changed');
  assert(changedTask.error.value instanceof AbcdecoderError);
  assert.equal(runtime.invalidSessions['sess-changed'], 'changed on disk');
  assert.equal(changedTask.state.value, 'failed');

  core.getModule = async () => { throw new Error('plain boom'); };
  const failedTask = createTask('getModule');
  await failedTask.execute({ session: 's2', record: 'R' });
  assert.equal(failedTask.error.value.code, 'request_failed');
  assert.match(failedTask.error.value.message, /plain boom/);

  console.log('PASS: window._abcde install/reuse, createTask progress, late cancel suppression, error mapping');
} finally {
  delete globalThis.window;
  rmSync(tmp, { recursive: true, force: true });
}

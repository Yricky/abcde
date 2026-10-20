// Execute newly recovered complete modules from the recorded real ABC corpus.
// Usage: node async_real_modules.cjs /path/to/scan/abc-0
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { pathToFileURL } = require('node:url');

async function main() {
  const directory = path.resolve(process.argv[2]);
  const records = fs.readFileSync(path.join(directory, 'modules.jsonl'), 'utf8')
    .trim().split('\n').map(JSON.parse);
  const checked = [];
  async function load(suffix) {
    const matches = records.filter(r => r.record.endsWith(suffix));
    assert.equal(matches.length, 1);
    const record = matches[0];
    assert.equal(record.status, 'emitted');
    assert.ok(record.async_origins.length > 0);
    const source = path.join(directory, record.source_file);
    const sidecar = JSON.parse(fs.readFileSync(source.replace(/\.mjs$/, '.ir.json')));
    assert.equal(sidecar.metadata.module_requests.length, 0);
    checked.push({ record: record.record, source, async_origins: record.async_origins });
    return import(pathToFileURL(source).href);
  }
  function shape(fn, name, length) {
    assert.equal(fn.name, name);
    assert.equal(fn.length, length);
    assert.equal(Object.prototype.toString.call(fn), '[object AsyncFunction]');
    assert.equal(Object.hasOwn(fn, 'prototype'), false);
    assert.throws(() => Reflect.construct(fn, []), TypeError);
  }
  const { assembleImage } = await load('/image/assemble/ImageStyledString&1.0.0');
  shape(assembleImage, 'assembleImage', 4);
  const image = assembleImage({}, {}, {}, {});
  assert.ok(image instanceof Promise);
  assert.equal(await image, undefined);

  const { default: user } = await load('/depend/BitableUserDepend&1.0.0');
  shape(user.logout, 'logout', 0);
  assert.equal(Object.getOwnPropertyDescriptor(Object.getPrototypeOf(user), 'logout').enumerable, false);
  assert.equal(user.hasLogin(), false);
  const logout = user.logout();
  assert.ok(logout instanceof Promise);
  assert.equal(await logout, false);

  const { ECONetworkServiceTask: Task } = await load('/ECONetwork/ECONetworkServiceTask&1.0.0');
  shape(Task.prototype.execute, 'execute', 0);
  const marker = {};
  const events = [];
  const realTask = { execute() { assert.equal(this, realTask); events.push('call'); return marker; } };
  const task = new Task({}, {}, realTask, []);
  let promise;
  assert.doesNotThrow(() => { promise = task.execute(); });
  assert.ok(promise instanceof Promise);
  assert.deepEqual(events, ['call']);
  assert.equal(await promise, marker);
  realTask.execute = () => { throw marker; };
  assert.doesNotThrow(() => { promise = task.execute(); });
  await assert.rejects(promise, e => e === marker);
  Object.defineProperty(task, 'realTask', { get() { throw marker; } });
  assert.doesNotThrow(() => { promise = task.execute(); });
  await assert.rejects(promise, e => e === marker);
  const thenable = { get then() { events.push('get then'); return resolve => { events.push('then'); resolve(19); }; } };
  const adoption = Task.prototype.execute.call({ realTask: { execute: () => thenable } });
  events.push('caller');
  assert.deepEqual(events, ['call', 'get then', 'caller']);
  assert.equal(await adoption, 19);
  assert.deepEqual(events, ['call', 'get then', 'caller', 'then']);
  console.log(JSON.stringify({ status: 'passed', external_modules_stubbed: 0,
    scope: 'Three complete ESMs; Task constructor receives controlled realTask test objects. No full HAP or Ark VM execution.', checked }));
}
main().catch(error => { console.error(error); process.exitCode = 1; });

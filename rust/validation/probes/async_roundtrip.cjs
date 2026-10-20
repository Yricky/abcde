// node --experimental-vm-modules async_roundtrip.cjs original.js recovered.mjs
const fs = require('node:fs');
const vm = require('node:vm');
const assert = require('node:assert/strict');

async function run(path) {
  const context = vm.createContext({});
  const module = new vm.SourceTextModule(fs.readFileSync(path, 'utf8'), { context });
  await module.link(() => { throw new Error('Unexpected dependency'); });
  await module.evaluate({ timeout: 2000 });
  const { C, echo } = module.namespace;
  const PromiseInContext = vm.runInContext('Promise', context);
  const receiver = new C();
  const results = [];
  const marker = { marker: true };
  for (const call of [x => receiver.value(x), x => echo(x)]) {
    let promise;
    assert.doesNotThrow(() => { promise = call(marker); });
    assert.ok(promise instanceof PromiseInContext);
    assert.equal(await promise, marker);
    results.push(await call(42));
    const events = [];
    const thenable = { get then() {
      events.push('get then');
      return resolve => { events.push('then'); resolve(19); };
    } };
    promise = call(thenable);
    events.push('caller');
    assert.equal(await promise, 19);
    results.push(events);
    const broken = { get then() { throw marker; } };
    assert.doesNotThrow(() => { promise = call(broken); });
    await assert.rejects(promise, error => error === marker);
  }
  let rejection;
  assert.doesNotThrow(() => { rejection = C.fail(marker); });
  await assert.rejects(rejection, error => error === marker);
  assert.equal(await receiver.empty(), undefined);
  receiver.valueField = 31;
  assert.equal(await receiver.read(), 31);
  const differentReceiver = { get valueField() { throw marker; } };
  assert.doesNotThrow(() => { rejection = C.prototype.read.call(differentReceiver); });
  await assert.rejects(rejection, error => error === marker);
  for (const [fn, name, length] of [
    [C.prototype.value, 'value', 1], [C.fail, 'fail', 1],
    [C.prototype.empty, 'empty', 0], [C.prototype.read, 'read', 0], [echo, 'echo', 1],
  ]) {
    assert.equal(fn.name, name);
    assert.equal(fn.length, length);
    assert.equal(Object.hasOwn(fn, 'prototype'), false);
    assert.throws(() => Reflect.construct(fn, []), { name: 'TypeError' });
    results.push([fn.name, fn.length, Object.prototype.toString.call(fn)]);
  }
  assert.equal(Object.getOwnPropertyDescriptor(C.prototype, 'value').enumerable, false);
  assert.equal(Object.getOwnPropertyDescriptor(C, 'fail').enumerable, false);
  return results;
}

(async () => {
  const [original, recovered] = process.argv.slice(2);
  assert.ok(original && recovered, 'Expected original source and recovered MJS paths');
  const expected = await run(original);
  const actual = await run(recovered);
  assert.deepEqual(actual, expected);
  console.log(JSON.stringify({ status: 'passed', results: actual }));
})().catch(error => { console.error(error); process.exitCode = 1; });

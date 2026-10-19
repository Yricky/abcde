import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';
import ts from 'typescript';
const require = createRequire(import.meta.url);
const source = await readFile(new URL('../src/api/client.ts', import.meta.url), 'utf8');
const compiled = ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext } }).outputText.replace('from "vue"', `from ${JSON.stringify(pathToFileURL(require.resolve('vue')).href)}`);
const { runTask, invalidSessions } = await import(`data:text/javascript;base64,${Buffer.from(compiled).toString('base64')}`);
const json = (value) => new Response(JSON.stringify(value), {status:200,headers:{'Content-Type':'application/json'}});
const originalFetch = globalThis.fetch;
try {
  // Closing a view before POST returns must cancel the eventual ID without polling it.
  let finishPost, deletes = 0, gets = 0;
  globalThis.fetch = async (_, options) => {
    if(options?.method === 'POST') return new Promise(resolve => { finishPost = () => resolve(json({id:'late'})); });
    if(options?.method === 'DELETE') {deletes++;return json({});}
    gets++;throw new Error('late task must not be polled');
  };
  const early = new AbortController();
  const pending = runTask('open', {path:'/file.abc'}, early.signal);
  early.abort();finishPost();
  await assert.rejects(pending, {code:'cancelled'});
  assert.equal(deletes,1);assert.equal(gets,0);

  // Losing the polling connection cancels owned server work and keeps the error visible.
  deletes=0;
  globalThis.fetch=async (_,options)=>{
    if(options?.method==='POST')return json({id:'network'});
    if(options?.method==='DELETE'){deletes++;return json({});}
    throw new Error('service disconnected');
  };
  await assert.rejects(runTask('modules',{session:'one'},new AbortController().signal),/service disconnected/);
  assert.equal(deletes,1);

  // Source changes invalidate the file; terminal failures are not cancelled again.
  deletes=0;
  globalThis.fetch=async (_,options)=>{
    if(options?.method==='POST')return json({id:'changed'});
    if(options?.method==='DELETE'){deletes++;return json({});}
    return json({status:'failed',error:{code:'source_changed',message:'changed on disk'}});
  };
  await assert.rejects(runTask('module',{session:'changed-session',record:'R'},new AbortController().signal),{code:'source_changed'});
  assert.equal(invalidSessions['changed-session'],'changed on disk');assert.equal(deletes,0);

  // A cancelled in-flight poll cannot publish a late successful response.
  let finishGet;
  deletes=0;
  globalThis.fetch=async (_,options)=>{
    if(options?.method==='POST')return json({id:'poll'});
    if(options?.method==='DELETE'){deletes++;return json({});}
    return new Promise(resolve=>{finishGet=()=>resolve(json({status:'complete',result:{source:'stale'}}));});
  };
  const active=new AbortController();const late=runTask('module',{session:'one',record:'R'},active.signal);
  while(!finishGet)await new Promise(resolve=>setImmediate(resolve));
  active.abort();finishGet();await assert.rejects(late,{code:'cancelled'});assert.equal(deletes,1);
  console.log('PASS: late task creation, polling network failure, source invalidation, late cancelled result');
} finally {globalThis.fetch=originalFetch;}

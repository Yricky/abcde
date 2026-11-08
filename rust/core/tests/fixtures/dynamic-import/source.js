export function load() {
  return import('node:path');
}
export function caught() {
  try { return import('node:abcde_missing_dynamic_import'); }
  catch (error) { return 'synchronous catch'; }
}
export function chained() {
  try { return import('node:path').then(value => value.sep); }
  catch (error) { return 'synchronous catch'; }
}
export function unknown(value) {
  return import(value);
}
export async function awaited() {
  try { return (await import('node:path')).sep; }
  catch (error) { return error; }
}
export async function rejected() {
  try { return await import('data:text/javascript,throw globalThis.__abcde_import_error'); }
  catch (error) { return error; }
}

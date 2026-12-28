export function visit(items, run, recover, finish) {
  try {
    for (const item of items) run(item);
  } catch (error) {
    recover(error);
  } finally {
    finish();
  }
}

export async function load(items, run, finish) {
  try {
    for (const item of items) await run(item);
  } finally {
    finish();
  }
}

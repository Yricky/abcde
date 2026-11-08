export async function echo(value) { return await value; }
export async function caught(value, log) {
  let saved = 17;
  try { const result = await value; log.push('resumed'); if (result) return result; return saved; }
  catch (error) { log.push(error); return saved; }
}
export async function twice(value, log) { log.push('start'); const first = await value; log.push(first); return await first; }
export async function optional(value, log) {
  try {
    const result = await value;
    const mode = log.maybe?.get();
    if (!mode) return result;
    return log.finish(result);
  } catch (error) { log.push(error); return error; }
}

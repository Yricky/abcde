import { observe } from "dependency";

export async function scan(items) {
  for (const item of items) {
    await observe(item);
  }
}

export function report(items, finish) {
  try {
    for (const item of items) {
      observe(item);
    }
  } catch (e) {
    return finish(e);
  }
  return true;
}

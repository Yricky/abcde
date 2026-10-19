import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import ts from "typescript";
const source = await readFile(
  new URL("../src/resources/geometry.ts", import.meta.url),
  "utf8",
);
const js = ts.transpileModule(source, {
  compilerOptions: {
    target: ts.ScriptTarget.ES2022,
    module: ts.ModuleKind.ESNext,
  },
}).outputText;
const {
  ROW_HEIGHT: H,
  columnAt,
  visibleRows,
} = await import(
  `data:text/javascript;base64,${Buffer.from(js).toString("base64")}`
);
assert.equal(columnAt(159, 960), 0);
assert.equal(columnAt(399, 960), 1);
assert.equal(columnAt(400, 960), 6);
assert.equal(columnAt(639, 0), 2);
assert.equal(columnAt(640, 0), 3);
assert.deepEqual(visibleRows(0, H * 36, 12256), { start: 0, end: 35 });
const across = visibleRows(H * 95, H * 36, 12256);
assert.equal(across.start, 95);
assert.equal(across.end, 130);
assert.deepEqual(visibleRows(H * 12250, H * 36, 12256), {
  start: 12250,
  end: 12256,
});
assert.deepEqual(visibleRows(0, 720, 0), { start: 0, end: 0 });
console.log(
  "PASS: fixed columns, horizontal hit testing, partial viewport, page crossing and final row",
);

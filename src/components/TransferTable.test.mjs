import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");

test("lib/track partage progressRatio et statusLabel", () => {
  assert.ok(existsSync(new URL("../lib/track.ts", import.meta.url)));
  const source = read("../lib/track.ts");
  assert.match(source, /progressRatio/);
  assert.match(source, /statusLabel/);
});

test("TransferTable utilise Table, Progress et les données réelles", () => {
  assert.ok(existsSync(new URL("./TransferTable.tsx", import.meta.url)));
  const source = read("./TransferTable.tsx");
  assert.match(source, /@\/components\/ui\/table/);
  assert.match(source, /@\/components\/ui\/progress/);
  assert.match(source, /item\.speed_bps/);
});

test("App utilise ControlRail, SpeedPanel et TransferTable", () => {
  const source = read("../App.tsx");
  assert.match(source, /<ControlRail/);
  assert.match(source, /<SpeedPanel/);
  assert.match(source, /<TransferTable/);
  assert.doesNotMatch(source, /<TracksPanel/);
});

test("TopBar utilise un header flex compatible avec le prototype", () => {
  assert.match(read("./TopBar.tsx"), /display: "flex"/);
});

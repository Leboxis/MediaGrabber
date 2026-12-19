import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";

test("SpeedPanel est compact et utilise les données réelles", () => {
  const path = new URL("./SpeedPanel.tsx", import.meta.url);
  assert.ok(existsSync(path), "SpeedPanel.tsx doit exister");
  const source = readFileSync(path, "utf8");
  assert.match(source, /formatSpeed/);
  assert.match(source, /<Progress/);
  assert.match(source, /speedBps/);
  assert.match(source, /scanning/);
  assert.match(source, /scanning \? null/);
});

import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";

const packageJson = JSON.parse(
  readFileSync(new URL("../../package.json", import.meta.url), "utf8"),
);

test("la version de l’application est 1.0.4", () => {
  assert.equal(packageJson.version, "1.0.4");
});

test("AppVersion existe et affiche la version depuis package.json", () => {
  const componentPath = new URL("./AppVersion.tsx", import.meta.url);
  assert.ok(existsSync(componentPath), "AppVersion.tsx doit exister");
  const source = readFileSync(componentPath, "utf8");
  assert.match(source, /v\{version\}/);
  assert.match(source, /package\.json/);
});

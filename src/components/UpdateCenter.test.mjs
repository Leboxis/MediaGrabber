import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");

test("le backend annonce available avant downloading", () => {
  const source = read("../../src-tauri/src/updater.rs");
  const available = source.indexOf('emit_update(app, "available"');
  const downloading = source.indexOf('emit_update(app, "downloading"');
  assert.ok(available >= 0, "le statut available doit être émis");
  assert.ok(downloading > available, "available doit précéder downloading");
});

test("le contrat frontend accepte available", () => {
  assert.match(read("../types.ts"), /"available"/);
});

test("App partage un seul état updater avec TopBar", () => {
  const app = read("../App.tsx");
  assert.equal((app.match(/useUpdater\(/g) ?? []).length, 1);
  assert.match(app, /update=\{update\}/);
  assert.match(app, /onCheckUpdate=\{checkForUpdate\}/);
  assert.doesNotMatch(read("./TopBar.tsx"), /subscribeUpdate|checkAndInstallUpdate/);
});

test("le hook expose les actions et les statuts partagés", () => {
  const path = new URL("../lib/useUpdater.ts", import.meta.url);
  assert.ok(existsSync(path), "useUpdater.ts doit exister");
  const source = readFileSync(path, "utf8");
  assert.match(source, /export function useUpdater/);
  assert.match(source, /checkForUpdate/);
  assert.match(source, /updateStatusText/);
  assert.match(source, /isUpdateBusy/);
});

test("le popover annonce la mise à jour et reste accessible", () => {
  const path = new URL("./UpdatePopover.tsx", import.meta.url);
  assert.ok(existsSync(path), "UpdatePopover.tsx doit exister");
  const source = readFileSync(path, "utf8");
  assert.match(source, /role="status"/);
  assert.match(source, /aria-live="polite"/);
  assert.match(source, /Installer et redémarrer/);
  assert.match(source, /aria-label="Fermer"/);
  assert.match(read("./TopBar.tsx"), /<UpdatePopover/);
});

test("les réglages permettent de chercher et installer une mise à jour", () => {
  const settings = read("./SettingsDialog.tsx");
  assert.match(settings, /Mise à jour/);
  assert.match(settings, /onCheckUpdate/);
  assert.match(settings, /isUpdateBusy\(update\)/);
  assert.match(settings, /props\.running/);
  assert.match(settings, /overflow-y-auto/);
  assert.match(
    read("../App.tsx"),
    /<SettingsDialog[^>]*update=\{update\}[^>]*onCheckUpdate=\{checkForUpdate\}/,
  );
});

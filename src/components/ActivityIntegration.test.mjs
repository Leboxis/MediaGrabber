import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");

test("ActivityDialog existe et est intégrée dans TopBar", () => {
  assert.ok(existsSync(new URL("./ActivityDialog.tsx", import.meta.url)));
  assert.match(read("./TopBar.tsx"), /ActivityDialog/);
});

test("JournalPanel n’est plus affiché par défaut dans App", () => {
  assert.doesNotMatch(read("../App.tsx"), /<JournalPanel/);
});

test("le formatage du journal est partagé via logFormat", () => {
  assert.ok(existsSync(new URL("../lib/logFormat.ts", import.meta.url)));
  assert.match(read("./JournalPanel.tsx"), /logFormat/);
});

test("TracksPanel utilise Progress de shadcn", () => {
  assert.match(read("./TracksPanel.tsx"), /@\/components\/ui\/progress/);
});

test("le scroll global est verrouillé et la file reste défilante", () => {
  const css = read("../styles/app.css");
  assert.match(css, /html, body, #root\s*{\s*height: 100%;\s*overflow: hidden;/);
  assert.match(css, /\.tracks\s*{[^}]*overflow-y: auto/);
});

test("les statuts de progression conservent leurs couleurs", () => {
  const css = read("../styles/app.css");
  assert.match(css, /\.track\[data-status="done"\] \[data-slot="progress-indicator"\]/);
  assert.match(css, /\.track\[data-status="failed"\] \[data-slot="progress-indicator"\]/);
  assert.match(css, /\.track\[data-status="pending"\] \[data-slot="progress-indicator"\]/);
});

test("HMR conserve TAURI_DEV_HOST", () => {
  const config = read("../../vite.config.ts");
  assert.match(config, /protocol: "ws",\s*host,/);
});

test("les statuts du journal sont stylés dans la modale", () => {
  const source = read("./ActivityDialog.tsx");
  assert.match(source, /className="journal/);
  assert.match(source, /j-kind/);
  assert.match(source, /j-msg/);
});

test("l’exception responsive <700px est documentée", () => {
  const css = read("../styles/app.css");
  assert.match(css, /Exception responsive <700px/);
  assert.match(css, /html, body, #root\s*{\s*height: 100%;\s*overflow: hidden;/);
  assert.match(css, /\.tracks\s*{[^}]*overflow-y: auto/);
});

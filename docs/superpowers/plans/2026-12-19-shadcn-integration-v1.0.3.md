# Intégration shadcn/ui v1.0.3 — Plan d’implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Intégrer shadcn/ui dans MediaGrabber, afficher discrètement la version 1.0.3, conserver le défilement de la file d’attente, compiler localement et publier la version sur GitHub.

**Architecture:** Conserver React 19, Tauri 2 et le CSS personnalisé existant. Ajouter Tailwind/shadcn via une feuille CSS séparée chargée avant `app.css`, configurer les alias `@/*`, puis intégrer les composants shadcn sans réécrire les state, subscriptions Tauri ou la logique de téléchargement.

**Tech Stack:** React 19, TypeScript, Vite, Tauri 2, Tailwind CSS 4, shadcn/ui (Base UI).

**Spec:** Demandes de l’utilisateur dans la conversation OpenCode du 2026-12-19.

## Global Constraints

- Version finale **1.0.3** dans `package.json`, `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml` et `src-tauri/Cargo.lock`.
- Ne pas écraser la modification existante de `Cargo.lock` ; la version finale du lock doit être 1.0.3.
- Conserver le CSS personnalisé de `src/styles/app.css` et la logique Tauri existante.
- Application desktop dark ; aucun badge « Thème dark » ajouté.
- Aucun défilement global de la page ; la file d’attente doit conserver son défilement propre à la molette.
- Activité récente accessible via un bouton en haut, dans une modale, et non affichée par défaut sous la file d’attente.
- Build local avant tout push ; publication en commit + tag `v1.0.3` + release GitHub.

## Review Focus

- Les subscriptions Tauri et les handlers de `TopBar` doivent continuer à fonctionner.
- Tailwind/shadcn ne doit pas écraser les styles personnalisés existants.
- `overflow: hidden` global ne doit pas empêcher le défilement de `.tracks`.
- Les modales shadcn doivent avoir un titre accessible et rester utilisables au clavier.
- Les versions 1.0.3 doivent être cohérentes dans les quatre fichiers et le tag GitHub.
- La modification préexistante de `Cargo.lock` ne doit pas être perdue.

---

### Task 1: Configurer shadcn sans écraser le setup existant

**Files:**
- Create: `components.json`
- Create: `src/styles/shadcn.css`
- Modify: `vite.config.ts`
- Modify: `tsconfig.json`
- Modify: `package.json`
- Modify: `src/main.tsx`

**Interfaces:**
- Produces: alias `@/*` vers `src/*`, Tailwind v4 et feuille `shadcn.css` chargée avant `app.css`.

- [ ] **Step 1: Ajouter les dépendances et la configuration shadcn**

Exécuter dans le projet : `pnpm add tailwindcss @tailwindcss/vite @base-ui/react class-variance-authority cn tw-animate-css shadcn`.
Créer `components.json` avec les alias `components: @/components`, `utils: @/lib/utils`, `ui: @/components/ui`, `lib: @/lib`, `hooks: @/hooks`, sans modifier `app.css`.
Créer `src/styles/shadcn.css` avec les imports Tailwind/shadcn et les tokens sémantiques nécessaires, en conservant la police Archivo existante.

- [ ] **Step 2: Configurer Vite et TypeScript**

Ajouter le plugin `@tailwindcss/vite` et l’alias `@` dans `vite.config.ts` avec `fileURLToPath(new URL('./src', import.meta.url))`.
Ajouter `baseUrl` et `paths` dans `tsconfig.json`.
Importer `./styles/shadcn.css` avant `./styles/app.css` dans `src/main.tsx`.

- [ ] **Step 3: Vérifier la configuration**

Exécuter `pnpm install` puis `pnpm dlx shadcn@latest info --json`.
Expected: framework Vite, Tailwind v4, alias `@`, aucune erreur de préflight.

### Task 2: Installer et relire les composants shadcn

**Files:**
- Create: `src/components/ui/*.tsx`
- Create: `src/lib/utils.ts`

**Interfaces:**
- Produces: `Button`, `Badge`, `Card`, `Dialog`, `Input`, `Progress`, `Table` depuis `@/components/ui/*`.

- [ ] **Step 1: Installer les composants**

Exécuter `pnpm dlx shadcn@latest add button card dialog input progress table badge`.

- [ ] **Step 2: Relire les fichiers générés**

Vérifier les imports, les compositions `Card*`, `Dialog*`, `Progress*`, `Table*` et les dépendances.
Expected: aucun import cassé ou composant incomplet.

### Task 3: Passer à la version 1.0.3 et ajouter l’indicateur discret

**Files:**
- Modify: `package.json`
- Modify: `src-tauri/tauri.conf.json`
- Modify: `src-tauri/Cargo.toml`
- Modify: `src-tauri/Cargo.lock`
- Create: `src/components/AppVersion.tsx`
- Modify: `src/components/TopBar.tsx`

**Interfaces:**
- Consumes: version lue depuis `package.json` via `resolveJsonModule`.
- Produces: indicateur `v1.0.3` discret dans la marque de `TopBar`.

- [ ] **Step 1: Harmoniser les versions**

Mettre `1.0.3` dans `package.json`, `tauri.conf.json` et `Cargo.toml`.
Mettre à jour `Cargo.lock` avec Cargo, sans annuler la modification préexistante.

- [ ] **Step 2: Ajouter l’indicateur**

Créer `AppVersion.tsx` qui importe `version` depuis `../../package.json` et affiche `v{version}` avec un style discret.
L’intégrer dans `TopBar` sans ajouter de badge « Thème dark ».

- [ ] **Step 3: Vérifier la cohérence**

Vérifier que les quatre fichiers contiennent `1.0.3` et que l’indicateur affiche `v1.0.3`.

### Task 4: Intégrer l’activité et le défilement dans l’app existante

**Files:**
- Create: `src/components/ActivityDialog.tsx`
- Create: `src/lib/logFormat.ts`
- Modify: `src/components/JournalPanel.tsx`
- Modify: `src/components/TopBar.tsx`
- Modify: `src/components/TracksPanel.tsx`
- Modify: `src/App.tsx`
- Modify: `src/styles/app.css`

**Interfaces:**
- Consumes: `LogEntry[]` depuis `AppStateSnapshot.log`.
- Produces: modale `ActivityDialog` ouverte depuis `TopBar`, sans `JournalPanel` par défaut dans `.flow`.

- [ ] **Step 1: Partager le formatage du journal**

Extraire le formatage existant de `JournalPanel` vers `src/lib/logFormat.ts` et le réutiliser dans `JournalPanel` et `ActivityDialog`.

- [ ] **Step 2: Créer la modale d’activité**

Créer `ActivityDialog` avec `Dialog`, `DialogContent`, `DialogHeader`, `DialogTitle`, `DialogDescription` et les entrées du journal.
Ajouter son trigger `Button` dans `TopBar` et passer `snapshot.log` depuis `App.tsx`.
Retirer le `<JournalPanel>` par défaut de `.flow`.

- [ ] **Step 3: Intégrer shadcn Progress et verrouiller le scroll global**

Utiliser `Progress` de shadcn dans `TracksPanel` tout en conservant les statuses et la mémoïsation.
Ajouter dans `app.css` : `html, body, #root { height: 100%; overflow: hidden; }`.
Conserver `.tracks { overflow-y: auto; overscroll-behavior: contain; }` pour le défilement de la file.

- [ ] **Step 4: Vérifier le comportement**

Exécuter `pnpm build`.
Expected: build réussi, aucune erreur TypeScript.

### Task 5: Tests locaux, commit, tag et release GitHub

**Files:**
- Modify: tous les fichiers des tâches 1 à 4
- Include: `docs/superpowers/plans/2026-12-19-shadcn-integration-v1.0.3.md`
- Create: tag Git `v1.0.3` et release GitHub `v1.0.3`

- [ ] **Step 1: Exécuter les vérifications**

Exécuter `pnpm build` et `cargo test --manifest-path src-tauri/Cargo.toml`.
Expected: build frontend et tests Rust réussis.

- [ ] **Step 2: Compiler l’application locale**

Exécuter `pnpm tauri build`.
Expected: build Tauri réussi et artefacts dans `src-tauri/target/release/bundle/`.

- [ ] **Step 3: Tester le rendu et les interactions**

Ouvrir le frontend sur `http://localhost:1420` et vérifier : version `v1.0.3`, bouton d’activité, modale, absence de scroll global et scroll de `.tracks` à la molette.
Expected: `window.scrollY === 0` pendant que `.tracks.scrollTop` augmente.

- [ ] **Step 4: Commiter et pousser**

Relire `git diff` et `git status`, ne pas inclure de fichiers sans rapport.
Créer le commit d’intégration, puis pousser `main` vers `origin`.

- [ ] **Step 5: Publier la version**

Créer le tag `v1.0.3`, le pousser, puis créer la release GitHub `v1.0.3` avec les notes de version et les artefacts du build local si disponibles.
Expected: tag et release visibles sur `https://github.com/Leboxis/MediaGrabber`.

### Task 6: Aligner l’UI sur le prototype shadcn dark

**Files:**
- Modify: `src/App.tsx`
- Modify: `src/components/TopBar.tsx`
- Modify: `src/components/TracksPanel.tsx`
- Create: `src/components/TransferTable.tsx`
- Create: `src/lib/track.ts`
- Modify: `src/styles/app.css`

**Interfaces:**
- Consumes: `AppStateSnapshot`, `ControlRail`, `MetricsGauge`, `ActivityDialog` et les composants shadcn déjà installés.
- Produces: layout du prototype shadcn dark avec vraies données Tauri, sans métriques inventées.

- [ ] **Step 1: Partager la progression et les statuts**

Créer `src/lib/track.ts` avec `progressRatio` et `statusLabel`, puis les réutiliser dans `TracksPanel` et `TransferTable`.

- [ ] **Step 2: Créer la table de transfert**

Créer `TransferTable` avec `Table`, `Progress` et `Badge`, en utilisant les vraies données `TrackSnapshot` et le débit global `speed_bps`.

- [ ] **Step 3: Aligner le layout sur le prototype**

Intégrer `ControlRail` dans la carte d’import, `MetricsGauge` dans la carte de vitesse et `TransferTable` dans la carte de file.
Conserver `TopBar` avec ses actions et appliquer un header flex compatible avec le prototype.

- [ ] **Step 4: Vérifier**

Exécuter `pnpm build`, les tests d’intégration et un test navigateur desktop : version visible, modale d’activité et scroll de la file avec `window.scrollY = 0`.

### Task 7: Préparer la refonte UI en 1.0.4 en local

**Files:**
- Modify: `package.json`
- Modify: `src-tauri/tauri.conf.json`
- Modify: `src-tauri/Cargo.toml`
- Modify: `src-tauri/Cargo.lock`
- Modify: `src/components/AppVersion.test.mjs`
- Create: `release-notes-v1.0.4.md` dans le workspace SDD

- [ ] **Step 1: Faire échouer le test de version**

Mettre le test `AppVersion.test.mjs` en attente de `1.0.4`, puis l’exécuter pour confirmer l’échec avant le bump.

- [ ] **Step 2: Harmoniser les versions en 1.0.4**

Mettre `1.0.4` dans `package.json`, `tauri.conf.json` et `Cargo.toml`, puis mettre à jour `Cargo.lock` avec Cargo.

- [ ] **Step 3: Compiler et tester en local, sans push**

Exécuter `pnpm build`, `pnpm tauri build` avec la clé existante, puis les tests Node et d’intégration. Ne créer ni commit, ni tag, ni release, et ne pousser aucun changement.

### Task 8: Fenêtre sans décorations, réglages en modale et layout demandé

**Files:**
- Modify: `src-tauri/tauri.conf.json`
- Modify: `src-tauri/capabilities/default.json`
- Create: `src/components/WindowControls.tsx`
- Create: `src/components/SettingsDialog.tsx`
- Modify: `src/components/ControlRail.tsx`
- Modify: `src/components/TopBar.tsx`
- Modify: `src/App.tsx`
- Modify: `src/main.tsx`
- Modify: `src/styles/app.css`

- [ ] **Step 1: Configurer la fenêtre sans décorations et les permissions**

Mettre `decorations: false` dans la fenêtre Tauri et ajouter les permissions `core:window:allow-minimize`, `core:window:allow-toggle-maximize`, `core:window:allow-close` et `core:window:allow-start-dragging`.

- [ ] **Step 2: Créer les contrôles de fenêtre et la modale de réglages**

Créer `WindowControls` avec `getCurrentWindow` pour minimiser, agrandir/restaurer et fermer, et `SettingsDialog` avec un bouton icône `Settings` contenant `ControlRail mode="settings"`.

- [ ] **Step 3: Adapter ControlRail et TopBar**

Ajouter `mode="import" | "settings" | "all"` à `ControlRail`, déplacer les actions Start/Stop au-dessus des sélecteurs vidéos/images en mode import, rendre ces boutons et les sélecteurs en icônes seules avec aria-label/title.
Dans `TopBar`, retirer la marque et l’indicateur de repos, ajouter `SettingsDialog` et `WindowControls`, et conserver les actions existantes.

- [ ] **Step 4: Aligner le layout et intégrer les librairies**

Passer la grille à 50/50, réduire la hauteur des cartes d’import/vitesse et augmenter celle de la file. Intégrer `ThemeProvider` + `ThemeToggle` EaseUI et `SmoothScroll root={false}` pour la file.

- [ ] **Step 5: Vérifier**

Exécuter `pnpm build`, les tests Node et un test navigateur si disponible. Ne pas pousser les changements.

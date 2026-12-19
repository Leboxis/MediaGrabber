# Centre de mise à jour — Plan d’implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Partager l’état des mises à jour entre la barre et les réglages, ajouter un popover de disponibilité et conserver l’installation automatique au démarrage.

**Architecture:** Un hook `useUpdater` possédé par `App` écoute l’événement Tauri unique et expose l’état ainsi que l’action manuelle. `TopBar` et `SettingsDialog` deviennent des consommateurs de cet état ; le backend émet un statut `available` avant le téléchargement existant.

**Tech Stack:** React 19, TypeScript, Tauri 2, `tauri-plugin-updater`, Base UI et Tailwind CSS déjà présents.

**Spec:** Demande utilisateur du 2026-12-19 et comportement existant de `src-tauri/src/updater.rs`.

## Global Constraints

- Conserver la recherche automatique 3 secondes après le lancement en release, puis le téléchargement, l’installation et le redémarrage automatiques.
- Ne pas installer pendant un transfert ; conserver le statut `deferred` et désactiver l’action manuelle pendant le transfert.
- Ne pas ajouter de dépendance et ne pas modifier la clé publique, les endpoints ou la configuration de signature.
- Le build local utilise `--no-sign` ; les artefacts publiés doivent rester signés avec la clé privée CI.
- Préserver les modifications de téléchargement déjà présentes dans le workspace.

## Review Focus

- Deux abonnements indépendants pourraient diverger : `App` doit appeler `useUpdater` une seule fois et passer le même état aux deux interfaces ; test statique dans `UpdateCenter.test.mjs`.
- Le popover doit annoncer une version disponible avant le téléchargement : le backend émet `available` avant `downloading` ; test d’ordre dans `UpdateCenter.test.mjs`.
- Un transfert en cours doit bloquer l’action : bouton désactivé et garde backend existante conservée ; test statique et compilation Rust.
- Les statuts terminal et d’erreur doivent rester lisibles et fermables : `UpdatePopover` expose `role="status"`, un libellé et un bouton de fermeture ; test statique et build TypeScript.
- Un build local non signé ne doit pas modifier la configuration de publication : vérification du diff de `tauri.conf.json` et build avec `--no-sign`.

---

### Task 1: Émettre la disponibilité côté backend

**Files:**
- Modify: `src-tauri/src/updater.rs`
- Modify: `src/types.ts`

**Interfaces:**
- Produces: `UpdateStatus.status` accepte `available` ; l’événement `grabber://update` porte `available` avec la version avant `downloading`.

- [x] **Step 1: Ajouter le statut et son émission**

Ajouter `available` à l’union TypeScript et émettre `emit_update(app, "available", Some(version.clone()), None)` après la détection de `update.version`, avant l’émission `downloading` existante.

- [x] **Step 2: Vérifier le contrat**

Exécuter `cargo check --manifest-path src-tauri/Cargo.toml` et chercher dans `UpdateCenter.test.mjs` la présence puis l’ordre des deux émissions.
Expected: compilation Rust réussie et test du contrat vert.

### Task 2: Partager l’état entre App, TopBar et les réglages

**Files:**
- Create: `src/lib/useUpdater.ts`
- Modify: `src/App.tsx`
- Modify: `src/components/TopBar.tsx`
- Modify: `src/components/SettingsDialog.tsx`

**Interfaces:**
- `useUpdater(): { update: UpdateStatus | null; checkForUpdate: () => Promise<void> }`.
- `updateStatusText(update: UpdateStatus | null): string` et `isUpdateBusy(update: UpdateStatus | null): boolean` partagés par les deux vues.
- `TopBar` reçoit `update` et `onCheckUpdate` ; `SettingsDialog` reçoit les mêmes props en plus de `ControlRailProps`.

- [x] **Step 1: Créer le hook unique**

Dans `useUpdater.ts`, abonner une seule fois à `subscribeUpdate`, exposer `checkForUpdate` qui pose `checking`, appelle `checkAndInstallUpdate`, puis conserve le résultat ou transforme l’erreur en statut `error`.

- [x] **Step 2: Consommer le hook dans App**

Appeler `useUpdater` dans `App` et passer `update` / `checkForUpdate` à `TopBar` et `SettingsDialog`. Retirer l’abonnement et l’action updater dupliqués de `TopBar`.

- [x] **Step 3: Vérifier le partage**

Exécuter `pnpm build` et le test statique qui vérifie un seul `useUpdater` dans `App` et l’absence de `subscribeUpdate` dans `TopBar`.
Expected: build TypeScript réussi et test vert.

### Task 3: Ajouter le popover et le bouton des réglages

**Files:**
- Create: `src/components/UpdatePopover.tsx`
- Modify: `src/components/TopBar.tsx`
- Modify: `src/components/SettingsDialog.tsx`

**Interfaces:**
- `UpdatePopover` reçoit `update`, `running` et `onCheckUpdate` ; il affiche le texte partagé, une action `Installer et redémarrer` pour `available` / `deferred`, et une fermeture accessible.
- Le bouton des réglages appelle `onCheckUpdate`, est désactivé pendant `checking` / `downloading` / `installing` ou un transfert, et affiche le statut courant.

- [x] **Step 1: Créer le popover**

Utiliser les classes Tailwind et le `Button` existants. Afficher les statuts `checking`, `available`, `downloading`, `installing`, `deferred`, `up_to_date` et `error` avec `role="status"` et `aria-live="polite"`. Masquer automatiquement `up_to_date` après 4 secondes.

- [x] **Step 2: Intégrer les deux vues**

Rendre le popover dans `TopBar` et ajouter une section `Mise à jour` sous `ControlRail` dans `SettingsDialog`, avec le bouton et le texte d’état.

- [x] **Step 3: Vérifier l’interface**

Exécuter `pnpm build` et `node --test src/components/*.test.mjs`.
Expected: build et tests verts, sans nouveau composant UI ni dépendance.

### Task 4: Ajouter les tests de régression du centre de mise à jour

**Files:**
- Create: `src/components/UpdateCenter.test.mjs`

**Interfaces:**
- Tests Node statiques suivant le style des tests frontend existants.

- [x] **Step 1: Écrire les assertions**

Vérifier l’union `available`, l’ordre `available` puis `downloading` dans `updater.rs`, l’unique hook dans `App`, le passage des props aux deux vues, le bouton des réglages et les attributs accessibles du popover.

- [x] **Step 2: Exécuter les tests**

Run: `node --test src/components/*.test.mjs`.
Expected: tous les tests passent, aucun échec.

### Task 5: Compiler et produire l’installateur local

**Files:**
- Aucun fichier source supplémentaire.

- [x] **Step 1: Exécuter les gates**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`, `cargo build --manifest-path src-tauri/Cargo.toml`, `pnpm build` et `node --test src/components/*.test.mjs`.
Expected: toutes les commandes réussissent.

- [x] **Step 2: Générer les bundles locaux sans signature**

Run: `pnpm tauri build --no-sign`.
Expected: NSIS et MSI générés sans erreur de clé privée.

- [x] **Step 3: Contrôler les artefacts**

Vérifier l’horodatage et la présence de `src-tauri/target/release/bundle/nsis/Media Grabber_1.0.5_x64-setup.exe` et du MSI correspondant. Ne pas publier ces artefacts non signés comme mise à jour.

# Audit UI — zone « Importer des liens »

La zone est passée de boutons-icônes blancs de 30 px à des actions libellées et des bascules sombres cohérentes avec le reste de l'app ; les deux cartes du haut ont maintenant la même hauteur, et le haut de la fenêtre est déclaré comme zone de déplacement Tauri.

Ready to ship: yes, with fixes applied. Le glissement natif reste à valider dans l'app Tauri (l'attribut est en place, le navigateur ne peut pas l'exercer).

## Review record

- Source : capture utilisateur `before-import-1280.png`, captures navigateur `after-import-1280.png` (1280×800) et `after-import-820.png` (820×600), code `src/App.tsx`, `src/components/ControlRail.tsx`, `src/components/TopBar.tsx`, `src/styles/app.css`, `src-tauri/tauri.conf.json`.
- Outil : navigateur intégré sur le build Vite de production ; capture Tauri non exercée.
- Dates : 2026-12-19. Critères : `ui-review/references/criteria.md`.
- Lint/build : aucun script `lint` dans `package.json`. `pnpm build` (tsc + vite) → exit 0. `node --test src/components/*.test.mjs` → exit 0, 16/16. Aucun scanner d'accessibilité configuré dans le projet.
- But de l'écran : coller des liens, choisir vidéos/images, lancer ou arrêter un transfert ; but donné par l'utilisateur.
- DA applicable : tokens de `src/styles/app.css` (bords francs, 1 px, `--ink`/`--paper`/`--rule-strong`, mono pour la mesure). Les tokens d'un autre design system n'ont pas été injectés : la règle installée de l'app prévaut.

## Findings

### should-fix — corrigé

1. **Actions sans libellé et surfaces blanches.** Quatre carrés de 30 px (`Lancer`, `Arrêter`, vidéo, images) avec icônes pleines et fond `--ink` pour les états actifs. Critère 5 (les libellés nomment le résultat) et 10 (cohérence avec le produit). Leurs voisins de la barre supérieure et de la modale Réglages utilisent des boutons bordés et textuels. `button 'Lancer le transfert'`, `button 'Arrêter'`, groupes `Types de médias` dans `before-import-1280.png`. Impact : l'utilisateur doit deviner l'action au survol et l'îlot blanc capte tout le regard. Vérification : les quatre contrôles portent désormais les libellés visibles « Lancer », « Arrêter », « Vidéos », « Images », des bordures 1 px `--rule-strong` et des fonds `--card`/`--card-2` ; visible dans `after-import-1280.png` et `after-import-820.png`.

2. **Hauteurs inégales des deux cartes.** Carte gauche ≈ 286 px, carte droite ≈ 264 px dans `before-import-1280.png` ; `App.tsx` utilisait `items-start`. Critère 10 (cohérence visuelle du produit). Vérification : `items-stretch` en `src/App.tsx:222` ; les deux cartes occupent exactement la même plage verticale dans `after-import-1280.png` et `after-import-820.png`.

3. **Fenêtre sans décoration ni poignée de déplacement.** `tauri.conf.json` déclare `decorations: false` et `TopBar.tsx` n'exposait aucune zone de glissement. Critère 10 (le modèle de fenêtre doit se comporter comme une barre de titre). Vérification : `data-tauri-drag-region` ajouté sur `<header class="bar">` et sur `.bar-actions`, avec curseur `grab`/`grabbing` en `app.css`. La documentation Tauri v2 précise que l'attribut agit sur l'élément auquel il est appliqué et laisse les boutons enfants interactifs. Le déplacement lui-même demanderait un essai dans l'app native.

## Edge cases not shown

- Chargement, chargement lent, erreur réseau, échec après lancement.
- Données partielles, très longues listes de liens, nombres élevés, traduction, texte vide.
- Premier usage et retour avec une grosse file d'attente ; hors ligne ; succès après l'action principale.
- Focus clavier et anneau de focus mesurés avec de vraies touches Tab : non exercés.
- Mouvement réduit, CPU throttlé, actions répétées rapidement : non exercés.
- Comportements tactiles (hover collant, zoom à la saisie, clavier mobile) : non exercés au-delà du rendu à 820 px en émulation tactile.
- Thème clair : non capturé ; seules les valeurs de tokens ont été lues.

## For a person to decide

- Faut-il un double-clic sur la barre pour maximiser la fenêtre ? La doc Tauri le suggère, ce n'est pas implémenté.
- L'état actif des bascules doit-il rester neutre (`--card-2`) ou passer à l'accent vert `--live` ? Choix retenu : neutre, pour rester dans la DA actuelle.
- Le bouton principal doit-il rester en contour ou redevenir un CTA plein ? Choix retenu : contour, demandé par la critique utilisateur sur les blocs blancs.

## Dismissed and left out

- Taille exacte des icônes et préférence de police : goût, aucun critère ne l'impose ; l'app utilise déjà Archivo et IBM Plex Mono.
- Avertissement Vite sur le chunk > 500 kB : non lié à cette zone.

Coverage: vue principale unique ; largeurs 1280×800 et 820×600 ; thème sombre uniquement ; build, 16 tests source, captures visuelles avant/après. Non couvert : glissement natif Tauri, focus clavier, mouvements réduits/throttlés, états de chargement et d'erreur, thème clair.

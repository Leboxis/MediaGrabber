# Media Grabber

Téléchargeur de médias Windows (interface Tauri v2 + React et outil en ligne de commande Rust) avec téléchargement parallèle par morceaux HTTP Range, reprise sur coupure, dédoublonnage SQLite/SHA-256 et sélection automatique de la meilleure qualité disponible.

## Fonctionnalités

- **Téléchargement parallèle** : découpage en morceaux HTTP Range configurables par fichier, repli automatique en flux unique si le serveur ne supporte pas `Accept-Ranges`, tentatives avec backoff exponentiel et rafraîchissement automatique des liens signés expirés (HTTP 403).
- **Reprise et dédoublonnage** : suivi des médias et des morceaux déjà reçus dans `.grabber/state.db` (SQLite WAL) et empreintes SHA-256 pour éviter les doublons.
- **Intégration Windows** :
  - Icône dans la zone de notification (clic gauche pour rouvrir la fenêtre, menu contextuel : *Ouvrir Media Grabber*, *Ouvrir le dossier*, *Quitter*).
  - Fermer la fenêtre pendant un transfert la réduit dans la zone de notification sans interrompre le lot en cours.
  - Notification Windows native à la fin d'un transfert ou en cas d'erreur.
- **Autonomie hors-ligne** : polices `Archivo` et `IBM Plex Mono` embarquées dans le bundle frontend, sans appel réseau externe depuis la WebView.
- **Journaux détaillés** : log global et fichier dédié par média dans `logs/tasks/` avec masquage automatique des paramètres d'URL signées.

## Sites pris en charge

Les extracteurs actifs sont déclarés dans `src-tauri/src/sites/mod.rs` :

- `x-fetish.tube` (`xfetish`)
- `x-video.tube` (`xvideo`)
- `xmegadrive.com` (`xmegadrive`)
- `cum.st` (`cumst`)
- `coomerfans.com` (`coomerfans`) — profils `/u/<service>/<id>[/<slug>]` et posts `/p/<post>/<id>/<service>`, avec renouvellement automatique des URLs signées
- `redgifs.com` (`redgifs`)
- `bunkr.*` (`bunkr`)
- `filester.me` (`filester`)
- `goonbox.*` (`goonbox`)
- `pixeldrain.com` / `pixeldrain.net` (`pixeldrain`) — fichiers `/u/<id>`, listes `/l/<id>` et dossiers `/d/<id>`

## Utilisation

### Interface graphique

Collez un lien par ligne dans la zone dédiée, choisissez les types à inclure (*Vidéos*, *Images*) et une éventuelle limite, puis lancez avec le bouton **Lancer le transfert** (ou `Ctrl+Entrée`).

Le dossier de destination sélectionné est mémorisé dans `MediaGrabber Data/settings.json` (ou dans `%LOCALAPPDATA%\Media Grabber` si le dossier à côté de l'exécutable n'est pas accessible en écriture).

### Ligne de commande (`media-grabber-cli`)

```bash
media-grabber-cli [OPTIONS] <URLS>...
```

Options principales :

| Option | Rôle |
| --- | --- |
| `--config <FICHIER>` | Fichier TOML de configuration (défaut : `config.toml`) |
| `--dest <DOSSIER>` | Dossier de destination (défaut : `storage.base_dir`) |
| `--dry-run` | Analyse et liste les médias sans rien télécharger |
| `--limit <N>` | Limite le nombre de médias téléchargés |
| `--max-pages <N>` | Plafonne le nombre de pages de galerie scannées |
| `--no-videos` / `--no-albums` | Exclut les vidéos ou les albums d'images |
| `--downloads <N>` | Nombre de téléchargements simultanés |
| `--chunk-mb <MO>` | Taille d'un morceau Range en Mo |
| `--chunks-per-file <N>` | Nombre de morceaux simultanés par fichier |

## Configuration (`config.toml`)

Le fichier `config.toml` à la racine (ou le chemin défini par `MEDIA_GRABBER_CONFIG`) fixe les valeurs par défaut :

- `[download]` : `max_concurrent_downloads`, `chunk_size_mb`, `max_chunks_per_file`, `min_size_mb_for_chunks`, `retries`, `backoff_base_s`, `timeout_s`, `page_rate_limit_per_sec`, `refresh_attempts`.
- `[storage]` : `base_dir`, `dedupe`.
- `[log]` : `level`, `dir`, `per_task_files`.

## Développement et build

### Prérequis

- Node.js + `pnpm`
- Rust (toolchain `stable-x86_64-pc-windows-msvc` avec Visual Studio Build Tools, ou `stable-x86_64-pc-windows-gnu` avec MinGW-w64 dans le `PATH`)
- WebView2 Runtime (inclus dans Windows 10/11)

### Commandes

```bash
# Installer les dépendances frontend
pnpm install

# Lancer l'application en développement
pnpm tauri dev

# Compiler le frontend seul
pnpm build

# Lancer la suite de tests Rust
cargo test --manifest-path src-tauri/Cargo.toml

# Générer les exécutables et installeurs Windows (NSIS / MSI)
pnpm tauri build
```

Les installeurs générés se trouvent dans `src-tauri/target/release/bundle/` (`nsis/` et `msi/`).

> Si vous compilez avec la toolchain `stable-x86_64-pc-windows-gnu`, passez `RUSTUP_TOOLCHAIN=stable-x86_64-pc-windows-gnu` (ou `cargo +stable-x86_64-pc-windows-gnu`) avec `gcc` et `ar` dans le `PATH`.

## Structure du projet

```text
├── src/                  # Frontend React 19 + TypeScript (Vite)
├── src-tauri/
│   ├── src/
│   │   ├── bin/cli.rs    # Binaire CLI (media-grabber-cli)
│   │   ├── sites/        # Extracteurs par site
│   │   ├── chunk_engine.rs
│   │   ├── commands.rs   # Commandes IPC Tauri et notifications
│   │   ├── lib.rs        # Initialisation Tauri, system tray, événements fenêtre
│   │   ├── manager.rs    # Orchestration et streaming des tâches
│   │   └── state.rs      # Base SQLite (reprise + SHA-256)
│   ├── capabilities/     # Permissions Tauri v2
│   └── tests/            # Tests d'intégration Rust
├── config.toml
└── package.json
```

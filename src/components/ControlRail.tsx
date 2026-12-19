import { memo, useEffect, useMemo, useRef, useState, type MutableRefObject } from "react";
import { FolderOpen, Play, Square, Video, Image as ImageIcon } from "lucide-react";

import type { ConfigSnapshot, ConfigUpdate, Phase, RunSummary } from "../types";
import { formatBytes, isXfetishInput } from "../lib/format";
import {
  errorMessage,
  isTauriRuntime,
  openDirectory,
  setDestination,
  startDownload,
  stopDownload,
  updateConfig,
} from "../lib/tauri";

export interface ControlRailProps {
  mode?: "import" | "settings" | "all";
  running: boolean;
  phase: Phase;
  scanning: boolean;
  lastError: string;
  summary: RunSummary | null;
  found: number;
  skipped: number;
  done: number;
  failed: number;
  planned: number;
  config: ConfigSnapshot;
  urls?: string;
  onUrlsChange?: (value: string) => void;
  touchedKeysRef?: MutableRefObject<Set<string>>;
}

interface Dials {
  downloads: number;
  chunk: number;
  perFile: number;
}

type DialKey = keyof Dials;

interface Notice {
  text: string;
  error: boolean;
}

const LOCKED = { downloads: 4, chunkMb: 1, perFile: 8 } as const;
const PREVIEW_NOTICE = "Aperçu navigateur : action disponible dans l'application.";

const CONFIG_KEY: Record<DialKey, "max_concurrent_downloads" | "chunk_size_mb" | "max_chunks_per_file"> = {
  downloads: "max_concurrent_downloads",
  chunk: "chunk_size_mb",
  perFile: "max_chunks_per_file",
};

function dialValue(value: number, fallback: number, max: number): number {
  const rounded = Math.round(Number(value));
  if (!Number.isFinite(rounded) || rounded <= 0) return fallback;
  return Math.min(rounded, max);
}

function dialsFromConfig(config: ConfigSnapshot): Dials {
  return {
    downloads: dialValue(config.max_concurrent_downloads, 4, 12),
    chunk: dialValue(config.chunk_size_mb, 8, 32),
    perFile: dialValue(config.max_chunks_per_file, 8, 32),
  };
}

function fillPercent(value: number, min: number, max: number): string {
  const ratio = (value - min) / (max - min);
  return `${Math.round(Math.max(0, Math.min(1, ratio)) * 100)}%`;
}

export const ControlRail = memo(function ControlRail({
  mode = "all",
  running,
  phase,
  scanning,
  lastError,
  summary,
  found,
  skipped,
  done,
  failed,
  planned,
  config,
  urls: controlledUrls,
  onUrlsChange,
  touchedKeysRef: sharedTouchedKeysRef,
}: ControlRailProps) {
  const [localUrls, setLocalUrls] = useState("");
  const urls = controlledUrls ?? localUrls;
  const setUrls = onUrlsChange ?? setLocalUrls;
  const [videos, setVideos] = useState(true);
  const [albums, setAlbums] = useState(true);
  const [limit, setLimit] = useState("");
  const [destDraft, setDestDraft] = useState(config.dest);
  const [dials, setDials] = useState<Dials>(() => dialsFromConfig(config));
  const [localNotice, setLocalNotice] = useState<Notice | null>(null);

  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const destFocused = useRef(false);
  const dialFocus = useRef<DialKey | null>(null);
  const localTouchedKeys = useRef<Set<string>>(new Set());
  const touchedKeys = sharedTouchedKeysRef ?? localTouchedKeys;
  const configTimer = useRef<number | null>(null);
  const pendingConfig = useRef<Dials | null>(null);

  const locked = isXfetishInput(urls);
  const configDest = config.dest;
  const cfgDownloads = config.max_concurrent_downloads;
  const cfgChunk = config.chunk_size_mb;
  const cfgPerFile = config.max_chunks_per_file;

  const urlCount = useMemo(
    () => urls.split("\n").filter((line) => line.trim().length > 0).length,
    [urls],
  );

  useEffect(() => {
    return () => {
      if (configTimer.current !== null) {
        window.clearTimeout(configTimer.current);
        configTimer.current = null;
      }
      if (pendingConfig.current && isTauriRuntime()) {
        const next = pendingConfig.current;
        pendingConfig.current = null;
        void updateConfig({
          max_concurrent_downloads: next.downloads,
          chunk_size_mb: next.chunk,
          max_chunks_per_file: next.perFile,
          overrides: [...touchedKeys.current],
        }).catch(() => {});
      }
    };
  }, [touchedKeys]);

  useEffect(() => {
    if (destFocused.current) return;
    setDestDraft(configDest);
  }, [configDest]);

  useEffect(() => {
    if (locked) return;
    setDials((previous) => {
      const next: Dials = {
        downloads:
          dialFocus.current === "downloads"
            ? previous.downloads
            : dialValue(cfgDownloads, 4, 12),
        chunk:
          dialFocus.current === "chunk" ? previous.chunk : dialValue(cfgChunk, 8, 32),
        perFile:
          dialFocus.current === "perFile" ? previous.perFile : dialValue(cfgPerFile, 8, 32),
      };
      if (
        next.downloads === previous.downloads &&
        next.chunk === previous.chunk &&
        next.perFile === previous.perFile
      ) {
        return previous;
      }
      return next;
    });
  }, [cfgDownloads, cfgChunk, cfgPerFile, locked]);

  useEffect(() => {
    if (running) setLocalNotice(null);
  }, [running]);

  const stateNotice = useMemo<Notice | null>(() => {
    if (phase === "error" && lastError) {
      return { text: lastError, error: true };
    }
    if (!running && phase === "stopped") {
      return { text: "Transfert arrêté — relancez pour reprendre.", error: false };
    }
    if (!running && summary) {
      return {
        text:
          `${summary.downloaded} téléchargé(s) · ${summary.skipped} déjà présent(s) · ` +
          `${summary.failed} échec(s) — ${formatBytes(summary.bytes)} en ${summary.duration_s.toFixed(1).replace(".", ",")} s`,
        error: false,
      };
    }
    if (running) {
      if (scanning) {
        return {
          text: found
            ? `${found} fichier${found > 1 ? "s" : ""} découvert${found > 1 ? "s" : ""}…`
            : "Analyse des liens…",
          error: false,
        };
      }
      const already = skipped + done;
      const restant = Math.max(0, planned - done - failed);
      return found
        ? {
            text: `${already} / ${found} en place · ${restant} restant à récupérer`,
            error: false,
          }
        : null;
    }
    return null;
  }, [phase, lastError, running, scanning, summary, skipped, done, planned, failed, found]);

  const notice = localNotice ?? stateNotice;

  const ensureDesktop = (): boolean => {
    if (isTauriRuntime()) return true;
    setLocalNotice({ text: PREVIEW_NOTICE, error: true });
    return false;
  };

  const queueConfig = (next: Dials) => {
    if (!isTauriRuntime()) return;
    pendingConfig.current = next;
    if (configTimer.current !== null) window.clearTimeout(configTimer.current);
    configTimer.current = window.setTimeout(() => {
      configTimer.current = null;
      pendingConfig.current = null;
      updateConfig({
        max_concurrent_downloads: next.downloads,
        chunk_size_mb: next.chunk,
        max_chunks_per_file: next.perFile,
        overrides: [...touchedKeys.current],
      }).catch((error: unknown) => {
        setLocalNotice({ text: errorMessage(error), error: true });
      });
    }, 200);
  };

  const handleDial = (key: DialKey, value: number) => {
    touchedKeys.current.add(CONFIG_KEY[key]);
    const next = { ...dials, [key]: value };
    setDials(next);
    queueConfig(next);
  };

  const focusDial = (key: DialKey) => {
    dialFocus.current = key;
  };

  const blurDial = (key: DialKey) => {
    if (dialFocus.current === key) dialFocus.current = null;
  };

  const handleStart = () => {
    if (running) return;
    const list = urls
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean);
    if (list.length === 0) {
      setLocalNotice({ text: "Colle au moins un lien.", error: true });
      textareaRef.current?.focus();
      return;
    }
    if (!ensureDesktop()) return;

    setLocalNotice(null);
    const limitValue = Number(limit);
    const configUpdate: ConfigUpdate = locked
      ? {
          max_concurrent_downloads: LOCKED.downloads,
          chunk_size_mb: LOCKED.chunkMb,
          max_chunks_per_file: LOCKED.perFile,
          locked: true,
        }
      : {
          max_concurrent_downloads: dials.downloads,
          chunk_size_mb: dials.chunk,
          max_chunks_per_file: dials.perFile,
          overrides: [...touchedKeys.current],
        };

    startDownload({
      urls: list,
      limit: Number.isFinite(limitValue) && limitValue > 0 ? Math.floor(limitValue) : null,
      videos,
      albums,
      config: configUpdate,
    }).catch((error: unknown) => {
      setLocalNotice({ text: errorMessage(error), error: true });
    });
  };

  const handleStop = () => {
    if (!ensureDesktop()) return;
    stopDownload().catch((error: unknown) => {
      setLocalNotice({ text: errorMessage(error), error: true });
    });
  };

  const handleBrowse = () => {
    if (!ensureDesktop()) return;
    const current = destDraft.trim() || config.dest;
    openDirectory(current || undefined)
      .then((picked) => {
        if (picked) setDestDraft(picked);
      })
      .catch((error: unknown) => {
        setLocalNotice({ text: errorMessage(error), error: true });
      });
  };

  const applyDestination = () => {
    const dest = destDraft.trim();
    if (!dest) {
      setLocalNotice({ text: "Indique un chemin absolu (ex. C:\\Mes vidéos).", error: true });
      return;
    }
    if (!ensureDesktop()) return;

    setDestination(dest)
      .then((response) => {
        setDestDraft(response.dest);
        setLocalNotice({
          text: response.warning
            ? `Destination appliquée, mais non mémorisée : ${response.warning}`
            : "Destination appliquée et mémorisée.",
          error: Boolean(response.warning),
        });
      })
      .catch((error: unknown) => {
        setLocalNotice({ text: errorMessage(error), error: true });
      });
  };

  const actions = (
    <div className="action-row">
      <button
        className="btn btn-go"
        type="button"
        onClick={handleStart}
        disabled={running}
        aria-label="Lancer le transfert"
        title="Lancer le transfert"
      >
        <Play size={14} strokeWidth={1.75} aria-hidden="true" />
        <span className="btn-label">Lancer</span>
      </button>
      <button
        className="btn btn-stop"
        type="button"
        onClick={handleStop}
        disabled={!running}
        aria-label="Arrêter"
        title="Arrêter"
      >
        <Square size={13} strokeWidth={1.75} aria-hidden="true" />
        <span className="btn-label">Arrêter</span>
      </button>
    </div>
  );

  return (
    <aside className={`rail rail-${mode}`}>
      <div className="rail-scroll">
        {(mode === "all" || mode === "import") && (
        <section className="unit">
          <div className="unit-head">
            <h2 className="unit-title">Entrées</h2>
            <span className="unit-meta">
              {urlCount === 0 ? "vide" : `${urlCount} lien${urlCount > 1 ? "s" : ""}`}
            </span>
          </div>

          <div className="unit-body">
            <div className="lbl-row">
              <label className="lbl" htmlFor="urls">
                Un lien par ligne
              </label>
              <span className="lbl-hint" aria-hidden="true">
                Ctrl ↵
              </span>
            </div>
            <textarea
              id="urls"
              className="import-urls"
              ref={textareaRef}
              rows={1}
              spellCheck={false}
              autoComplete="off"
              autoCorrect="off"
              autoCapitalize="off"
              inputMode="url"
              aria-keyshortcuts="Control+Enter"
              placeholder="https://…"
              value={urls}
              onChange={(event) => setUrls(event.target.value)}
              onKeyDown={(event) => {
                if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
                  event.preventDefault();
                  handleStart();
                }
              }}
            />

            {mode === "import" && (
              <div className="import-actions">
                {notice?.text ? (
                  <p
                    className={`notice${notice.error ? " err" : ""}`}
                    role="status"
                    aria-live="polite"
                  >
                    {notice.text}
                  </p>
                ) : null}
                {actions}
              </div>
            )}

            <div className="switches" role="group" aria-label="Types de médias">
              <label className="sw sw-segment" title="Vidéos">
                <input
                  type="checkbox"
                  aria-label="Vidéos"
                  checked={videos}
                  onChange={(event) => setVideos(event.target.checked)}
                />
                <span>
                  <Video size={14} strokeWidth={1.75} aria-hidden="true" />
                  Vidéos
                </span>
              </label>
              <label className="sw sw-segment" title="Images">
                <input
                  type="checkbox"
                  aria-label="Images"
                  checked={albums}
                  onChange={(event) => setAlbums(event.target.checked)}
                />
                <span>
                  <ImageIcon size={14} strokeWidth={1.75} aria-hidden="true" />
                  Images
                </span>
              </label>
            </div>

            <label className="lbl" htmlFor="optLimit">
              Limite <span className="lbl-opt">facultatif</span>
            </label>
            <input
              id="optLimit"
              type="number"
              min={0}
              placeholder="tout télécharger"
              autoComplete="off"
              spellCheck={false}
              value={limit}
              onChange={(event) => setLimit(event.target.value)}
            />
          </div>
        </section>
      )}

      {(mode === "all" || mode === "settings") && (
        <section className="unit">
          <div className="unit-head">
            <h2 className="unit-title">Réglages</h2>
            <span className="unit-meta" data-locked={locked ? "true" : "false"}>
              {locked ? "imposés" : "libres"}
            </span>
          </div>

          <div className="unit-body">
            {locked ? (
              <div className="locked-settings">
                <p className="locked-note">Réglages optimaux imposés pour ce site :</p>
                <dl className="locked-grid">
                  <div>
                    <dt>Fichiers simultanés</dt>
                    <dd>{LOCKED.downloads}</dd>
                  </div>
                  <div>
                    <dt>Morceaux par fichier</dt>
                    <dd>{LOCKED.perFile}</dd>
                  </div>
                  <div>
                    <dt>Taille d'un morceau</dt>
                    <dd>{LOCKED.chunkMb} Mo</dd>
                  </div>
                </dl>
                <p className="foot-note">4 fichiers × 8 morceaux au maximum.</p>
              </div>
            ) : (
              <div className="dials">
                <div className="dial">
                  <div className="dial-head">
                    <label htmlFor="cfgDownloads">Fichiers simultanés</label>
                    <output htmlFor="cfgDownloads">{dials.downloads}</output>
                  </div>
                  <input
                    id="cfgDownloads"
                    type="range"
                    min={1}
                    max={12}
                    step={1}
                    value={dials.downloads}
                    style={{ ["--fill" as string]: fillPercent(dials.downloads, 1, 12) }}
                    onFocus={() => focusDial("downloads")}
                    onBlur={() => blurDial("downloads")}
                    onChange={(event) => handleDial("downloads", Number(event.target.value))}
                  />
                </div>

                <div className="dial">
                  <div className="dial-head">
                    <label htmlFor="cfgChunk">Taille d'un morceau</label>
                    <output htmlFor="cfgChunk">
                      {dials.chunk}
                      <em>Mo</em>
                    </output>
                  </div>
                  <input
                    id="cfgChunk"
                    type="range"
                    min={1}
                    max={32}
                    step={1}
                    value={dials.chunk}
                    style={{ ["--fill" as string]: fillPercent(dials.chunk, 1, 32) }}
                    onFocus={() => focusDial("chunk")}
                    onBlur={() => blurDial("chunk")}
                    onChange={(event) => handleDial("chunk", Number(event.target.value))}
                  />
                </div>

                <div className="dial">
                  <div className="dial-head">
                    <label htmlFor="cfgPerFile">Morceaux par fichier</label>
                    <output htmlFor="cfgPerFile">{dials.perFile}</output>
                  </div>
                  <input
                    id="cfgPerFile"
                    type="range"
                    min={1}
                    max={32}
                    step={1}
                    value={dials.perFile}
                    style={{ ["--fill" as string]: fillPercent(dials.perFile, 1, 32) }}
                    onFocus={() => focusDial("perFile")}
                    onBlur={() => blurDial("perFile")}
                    onChange={(event) => handleDial("perFile", Number(event.target.value))}
                  />
                </div>
              </div>
            )}

            <div className="dest-set">
              <label className="lbl" htmlFor="destInput">
                Destination des fichiers
              </label>
              <input
                id="destInput"
                type="text"
                spellCheck={false}
                autoComplete="off"
                autoCorrect="off"
                autoCapitalize="off"
                placeholder="C:\...\Media Grabber"
                value={destDraft}
                onFocus={() => {
                  destFocused.current = true;
                }}
                onBlur={() => {
                  destFocused.current = false;
                }}
                onChange={(event) => setDestDraft(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    applyDestination();
                  }
                }}
              />
              <div className="dest-actions">
                <button className="btn btn-quiet" type="button" onClick={handleBrowse}>
                  <FolderOpen size={13} strokeWidth={1.75} aria-hidden="true" />
                  Parcourir…
                </button>
                <button className="btn btn-apply" type="button" onClick={applyDestination}>
                  Appliquer
                </button>
              </div>
            </div>

            <p className="foot-note">Qualité source choisie automatiquement.</p>
          </div>
        </section>
      )}
      </div>

      {(mode !== "import") && (
      <div className="rail-actions">
        <p
          className={`notice${notice?.error ? " err" : ""}`}
          role="status"
          aria-live="polite"
        >
          {notice?.text ?? ""}
        </p>
        {mode === "all" ? actions : null}
      </div>
      )}
    </aside>
  );
});

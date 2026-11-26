import { memo, useEffect, useMemo, useRef, useState } from "react";

import type { ConfigSnapshot, ConfigUpdate, Phase, RunSummary, Theme } from "../types";
import { formatBytes, isXfetishInput } from "../lib/format";
import {
  errorMessage,
  isTauriRuntime,
  openDirectory,
  openFolder,
  setDestination,
  startDownload,
  stopDownload,
  updateConfig,
} from "../lib/tauri";

interface ControlRailProps {
  running: boolean;
  phase: Phase;
  lastError: string;
  summary: RunSummary | null;
  found: number;
  skipped: number;
  done: number;
  failed: number;
  planned: number;
  config: ConfigSnapshot;
  theme: Theme;
  onToggleTheme: () => void;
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

const LOCKED = { downloads: 8, chunkMb: 1, perFile: 32 } as const;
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

export const ControlRail = memo(function ControlRail({
  running,
  phase,
  lastError,
  summary,
  found,
  skipped,
  done,
  failed,
  planned,
  config,
  theme,
  onToggleTheme,
}: ControlRailProps) {
  const [urls, setUrls] = useState("");
  const [videos, setVideos] = useState(true);
  const [albums, setAlbums] = useState(true);
  const [limit, setLimit] = useState("");
  const [destDraft, setDestDraft] = useState(config.dest);
  const [dials, setDials] = useState<Dials>(() => dialsFromConfig(config));
  const [localNotice, setLocalNotice] = useState<Notice | null>(null);
  const [folderLabel, setFolderLabel] = useState<"Dossier" | "Ouvert" | "Erreur">("Dossier");

  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const destFocused = useRef(false);
  const dialFocus = useRef<DialKey | null>(null);
  const touchedKeys = useRef<Set<string>>(new Set());
  const configTimer = useRef<number | null>(null);
  const folderTimer = useRef<number | null>(null);

  const locked = isXfetishInput(urls);
  const configDest = config.dest;
  const cfgDownloads = config.max_concurrent_downloads;
  const cfgChunk = config.chunk_size_mb;
  const cfgPerFile = config.max_chunks_per_file;

  useEffect(() => {
    return () => {
      if (configTimer.current !== null) window.clearTimeout(configTimer.current);
      if (folderTimer.current !== null) window.clearTimeout(folderTimer.current);
    };
  }, []);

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
          `${summary.failed} échec(s) — ${formatBytes(summary.bytes)} en ${summary.duration_s} s`,
        error: false,
      };
    }
    if (running) {
      const already = skipped + done;
      const restant = Math.max(0, planned - done - failed);
      return found
        ? {
            text: `${already} / ${found} déjà téléchargés · ${restant} restant à récupérer`,
            error: false,
          }
        : null;
    }
    return null;
  }, [phase, lastError, running, summary, skipped, done, planned, failed, found]);

  const notice = localNotice ?? stateNotice;

  const ensureDesktop = (): boolean => {
    if (isTauriRuntime()) return true;
    setLocalNotice({ text: PREVIEW_NOTICE, error: true });
    return false;
  };

  const queueConfig = (next: Dials) => {
    if (!isTauriRuntime()) return;
    if (configTimer.current !== null) window.clearTimeout(configTimer.current);
    configTimer.current = window.setTimeout(() => {
      configTimer.current = null;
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

  const handleFolder = async () => {
    if (folderTimer.current !== null) window.clearTimeout(folderTimer.current);
    try {
      if (!isTauriRuntime()) throw new Error(PREVIEW_NOTICE);
      await openFolder();
      setFolderLabel("Ouvert");
    } catch (error) {
      setFolderLabel("Erreur");
      setLocalNotice({ text: errorMessage(error), error: true });
    } finally {
      folderTimer.current = window.setTimeout(() => {
        setFolderLabel("Dossier");
        folderTimer.current = null;
      }, 1400);
    }
  };

  return (
    <aside className="rail">
      <section className="unit">
        <h1 className="unit-title">Entrées</h1>
        <label className="lbl" htmlFor="urls">
          Un lien par ligne
        </label>
        <textarea
          id="urls"
          ref={textareaRef}
          rows={5}
          spellCheck={false}
          autoComplete="off"
          autoCorrect="off"
          autoCapitalize="off"
          inputMode="url"
          placeholder="Colle un lien par ligne"
          value={urls}
          onChange={(event) => setUrls(event.target.value)}
          onKeyDown={(event) => {
            if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
              event.preventDefault();
              handleStart();
            }
          }}
        />

        <div className="switches" role="group" aria-label="Types de médias">
          <label className="sw">
            <input
              type="checkbox"
              checked={videos}
              onChange={(event) => setVideos(event.target.checked)}
            />
            <span>Vidéos</span>
          </label>
          <label className="sw">
            <input
              type="checkbox"
              checked={albums}
              onChange={(event) => setAlbums(event.target.checked)}
            />
            <span>Images</span>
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

        <button
          className="btn btn-go"
          type="button"
          onClick={handleStart}
          disabled={running}
        >
          <svg viewBox="0 0 12 12" aria-hidden="true">
            <path d="M2 1l9 5-9 5z" fill="currentColor" />
          </svg>
          Lancer le transfert
        </button>
        <button
          className="btn btn-stop"
          type="button"
          onClick={handleStop}
          disabled={!running}
        >
          Arrêter
        </button>
        <p
          className={`notice${notice?.error ? " err" : ""}`}
          role="status"
          aria-live="polite"
        >
          {notice?.text ?? ""}
        </p>
      </section>

      <section className="unit">
        <div className="unit-head">
          <h2 className="unit-title">Réglages</h2>
          <span className="unit-meta" data-locked={locked ? "true" : "false"}>
            {locked ? "imposés" : "libres"}
          </span>
        </div>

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
            <p className="foot-note">Connexions simultanées non limitées.</p>
          </div>
        ) : (
          <div>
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
                onFocus={() => focusDial("downloads")}
                onBlur={() => blurDial("downloads")}
                onChange={(event) => handleDial("downloads", Number(event.target.value))}
              />
            </div>

            <div className="dial">
              <div className="dial-head">
                <label htmlFor="cfgChunk">Taille d'un morceau</label>
                <output htmlFor="cfgChunk">{dials.chunk}</output>
              </div>
              <input
                id="cfgChunk"
                type="range"
                min={1}
                max={32}
                step={1}
                value={dials.chunk}
                onFocus={() => focusDial("chunk")}
                onBlur={() => blurDial("chunk")}
                onChange={(event) => handleDial("chunk", Number(event.target.value))}
              />
              <span className="dial-unit">Mo</span>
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
              Parcourir…
            </button>
            <button className="btn btn-apply" type="button" onClick={applyDestination}>
              Appliquer
            </button>
          </div>
        </div>

        <p className="foot-note">Qualité source choisie automatiquement.</p>
      </section>

      <div className="rail-utility">
        <button
          className="btn btn-quiet"
          type="button"
          title="Ouvrir le dossier de téléchargement"
          onClick={() => void handleFolder()}
        >
          <svg viewBox="0 0 16 16" aria-hidden="true">
            <path
              d="M1.5 4.5A1.5 1.5 0 0 1 3 3h3.2l1.3 1.6H13a1.5 1.5 0 0 1 1.5 1.5v5.4A1.5 1.5 0 0 1 13 13H3a1.5 1.5 0 0 1-1.5-1.5z"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.3"
              strokeLinejoin="round"
            />
          </svg>
          <span>{folderLabel}</span>
        </button>
        <button
          className="theme-toggle"
          type="button"
          aria-label={theme === "dark" ? "Passer au thème clair" : "Passer au thème sombre"}
          title={theme === "dark" ? "Passer au thème clair" : "Passer au thème sombre"}
          onClick={onToggleTheme}
        >
          <svg className="icon-moon" viewBox="0 0 16 16" aria-hidden="true">
            <path
              d="M13.5 9.6A5.6 5.6 0 0 1 6.4 2.5a5.9 5.9 0 1 0 7.1 7.1z"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.4"
              strokeLinejoin="round"
            />
          </svg>
          <svg className="icon-sun" viewBox="0 0 16 16" aria-hidden="true">
            <circle cx="8" cy="8" r="3" fill="none" stroke="currentColor" strokeWidth="1.4" />
            <path
              d="M8 1v1.6M8 13.4V15M1 8h1.6M13.4 8H15M3.1 3.1l1.1 1.1M11.8 11.8l1.1 1.1M12.9 3.1l-1.1 1.1M4.2 11.8l-1.1 1.1"
              stroke="currentColor"
              strokeWidth="1.4"
              strokeLinecap="round"
            />
          </svg>
        </button>
      </div>
    </aside>
  );
});

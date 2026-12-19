import { memo, useEffect, useRef, useState } from "react";
import { ArrowDownToLine, FolderOpen, Moon, Sun } from "lucide-react";

import type { LogEntry, Phase, Theme, UpdateStatus } from "../types";
import { AppVersion } from "./AppVersion";
import { ActivityDialog } from "./ActivityDialog";
import {
  checkAndInstallUpdate,
  isTauriRuntime,
  openFolder,
  subscribeUpdate,
} from "../lib/tauri";

interface TopBarProps {
  phase: Phase;
  running: boolean;
  theme: Theme;
  onToggleTheme: () => void;
  entries: LogEntry[];
}

const STATUS: Record<Phase, { state: "idle" | "live" | "done" | "err"; label: string }> = {
  idle: { state: "idle", label: "Au repos" },
  scanning: { state: "live", label: "Analyse des liens" },
  ready: { state: "live", label: "Prêt" },
  downloading: { state: "live", label: "Transfert en cours" },
  finished: { state: "done", label: "Transfert terminé" },
  stopped: { state: "idle", label: "Arrêté" },
  error: { state: "err", label: "Erreur" },
};

const FOLDER_LABEL: Record<"idle" | "ok" | "error", string> = {
  idle: "Ouvrir le dossier",
  ok: "Dossier ouvert",
  error: "Dossier inaccessible",
};

export const TopBar = memo(function TopBar({
  phase,
  running,
  theme,
  onToggleTheme,
  entries,
}: TopBarProps) {
  const status = STATUS[phase] ?? STATUS.idle;
  const state = running ? "live" : status.state;
  const label = running ? `${status.label}…` : status.label;

  const [folder, setFolder] = useState<"idle" | "ok" | "error">("idle");
  const [update, setUpdate] = useState<UpdateStatus | null>(null);
  const folderTimer = useRef<number | null>(null);

  useEffect(() => {
    if (!isTauriRuntime()) return undefined;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void subscribeUpdate((next) => {
      if (!disposed) setUpdate(next);
    }).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    return () => {
      if (folderTimer.current !== null) window.clearTimeout(folderTimer.current);
    };
  }, []);

  const handleInstallUpdate = async () => {
    try {
      await checkAndInstallUpdate();
    } catch {
      // statut remonté par événement
    }
  };

  const handleFolder = async () => {
    if (folderTimer.current !== null) window.clearTimeout(folderTimer.current);
    try {
      if (!isTauriRuntime()) throw new Error("aperçu navigateur");
      await openFolder();
      setFolder("ok");
    } catch {
      setFolder("error");
    } finally {
      folderTimer.current = window.setTimeout(() => {
        setFolder("idle");
        folderTimer.current = null;
      }, 1600);
    }
  };

  const themeLabel = theme === "dark" ? "Passer au thème clair" : "Passer au thème sombre";

  return (
    <header className="bar">
      <div className="brand">
        <span className="mark" aria-hidden="true">
          <ArrowDownToLine strokeWidth={2} />
        </span>
        <h1 className="brand-name">Media Grabber</h1>
        <AppVersion />
      </div>

      <div className="status" data-state={state} role="status" aria-live="polite">
        <span className="lamp" aria-hidden="true" />
        <span>{label}</span>
      </div>

      <div className="bar-actions">
        <ActivityDialog entries={entries} />
        {update && (update.status === "downloading" || update.status === "installing" || update.status === "deferred") && (
          <button
            className="bar-btn"
            type="button"
            disabled={update.status !== "deferred" || running}
            onClick={() => void handleInstallUpdate()}
            title="Installer la mise à jour et redémarrer"
          >
            <ArrowDownToLine size={14} strokeWidth={1.75} aria-hidden="true" />
            <span className="bar-btn-label">
              {update.status === "downloading" && `Mise à jour v${update.version ?? ""}…`}
              {update.status === "installing" && "Redémarrage…"}
              {update.status === "deferred" && `Installer v${update.version ?? ""}`}
            </span>
          </button>
        )}
        <button
          className="bar-btn"
          type="button"
          onClick={() => void handleFolder()}
          title="Ouvrir le dossier de téléchargement"
        >
          <FolderOpen size={14} strokeWidth={1.75} aria-hidden="true" />
          <span className="bar-btn-label" data-state={folder}>
            {FOLDER_LABEL[folder]}
          </span>
        </button>
        <button
          className="bar-icon"
          type="button"
          aria-label={themeLabel}
          title={themeLabel}
          onClick={onToggleTheme}
        >
          {theme === "dark" ? (
            <Sun size={15} strokeWidth={1.75} aria-hidden="true" />
          ) : (
            <Moon size={15} strokeWidth={1.75} aria-hidden="true" />
          )}
        </button>
      </div>
    </header>
  );
});

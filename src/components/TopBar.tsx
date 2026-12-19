import { memo, useEffect, useRef, useState, type ReactNode } from "react";
import { ArrowDownToLine, FolderOpen } from "lucide-react";

import type { LogEntry, Phase, UpdateStatus } from "../types";
import { AppVersion } from "./AppVersion";
import { ActivityDialog } from "./ActivityDialog";
import { WindowControls } from "./WindowControls";
import { ThemeToggle } from "./motion/theme-toggle";
import {
  checkAndInstallUpdate,
  isTauriRuntime,
  openFolder,
  subscribeUpdate,
} from "../lib/tauri";

interface TopBarProps {
  phase: Phase;
  running: boolean;
  entries: LogEntry[];
  settingsAction?: ReactNode;
}

const FOLDER_LABEL: Record<"idle" | "ok" | "error", string> = {
  idle: "Ouvrir le dossier",
  ok: "Dossier ouvert",
  error: "Dossier inaccessible",
};

export const TopBar = memo(function TopBar({
  phase,
  running,
  entries,
  settingsAction,
}: TopBarProps) {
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

  return (
    <header
      className="bar"
      data-phase={phase}
      data-tauri-drag-region=""
      style={{ display: "flex", alignItems: "center", justifyContent: "flex-end" }}
    >
      <div className="bar-actions" data-tauri-drag-region="">
        <AppVersion />
        {settingsAction}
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
        <ThemeToggle variant="ripple" className="bar-icon" />
        <WindowControls />
      </div>
    </header>
  );
});

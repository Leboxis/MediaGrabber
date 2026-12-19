import { memo, useEffect, useRef, useState, type ReactNode } from "react";
import { FolderOpen } from "lucide-react";

import type { LogEntry, Phase, UpdateStatus } from "../types";
import { AppVersion } from "./AppVersion";
import { ActivityDialog } from "./ActivityDialog";
import { WindowControls } from "./WindowControls";
import { ThemeToggle } from "./motion/theme-toggle";
import { UpdatePopover } from "./UpdatePopover";
import { isTauriRuntime, openFolder } from "../lib/tauri";

interface TopBarProps {
  phase: Phase;
  running: boolean;
  entries: LogEntry[];
  update: UpdateStatus | null;
  onCheckUpdate: () => void;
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
  update,
  onCheckUpdate,
  settingsAction,
}: TopBarProps) {
  const [folder, setFolder] = useState<"idle" | "ok" | "error">("idle");
  const folderTimer = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (folderTimer.current !== null) window.clearTimeout(folderTimer.current);
    };
  }, []);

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
      <div className="bar-actions">
        <AppVersion />
        {settingsAction}
        <ActivityDialog entries={entries} />
        <UpdatePopover
          update={update}
          running={running}
          onCheckUpdate={onCheckUpdate}
        />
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

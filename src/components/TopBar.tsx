import { memo } from "react";

import type { Phase } from "../types";

interface TopBarProps {
  phase: Phase;
  running: boolean;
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

export const TopBar = memo(function TopBar({ phase, running }: TopBarProps) {
  const status = STATUS[phase] ?? STATUS.idle;
  const state = running ? "live" : status.state;
  const label = running ? `${status.label}…` : status.label;

  return (
    <header className="bar">
      <div className="brand">
        <svg className="glyph" viewBox="0 0 18 18" aria-hidden="true">
          <rect
            x="0.75"
            y="0.75"
            width="16.5"
            height="16.5"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
          />
          <path d="M9 3.5v11M3.5 9h11" stroke="currentColor" strokeWidth="1.5" />
        </svg>
        <b>Media Grabber</b>
      </div>

      <div className="status" data-state={state} role="status" aria-live="polite">
        <span className="lamp" aria-hidden="true" />
        <span>{label}</span>
      </div>

      <div className="bar-actions" />
    </header>
  );
});

import { getCurrentWindow } from "@tauri-apps/api/window";
import { Minus, Square, X } from "lucide-react";

import { isTauriRuntime } from "../lib/tauri";
import { Button } from "./ui/button";

export function WindowControls() {
  const enabled = isTauriRuntime();

  return (
    <div className="flex items-center gap-1" aria-label="Contrôles de fenêtre">
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label="Réduire"
        title="Réduire"
        disabled={!enabled}
        onClick={() => {
          if (enabled) void getCurrentWindow().minimize();
        }}
      >
        <Minus aria-hidden="true" />
      </Button>
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label="Agrandir ou restaurer"
        title="Agrandir ou restaurer"
        disabled={!enabled}
        onClick={() => {
          if (enabled) void getCurrentWindow().toggleMaximize();
        }}
      >
        <Square aria-hidden="true" />
      </Button>
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label="Fermer"
        title="Fermer"
        disabled={!enabled}
        onClick={() => {
          if (enabled) void getCurrentWindow().close();
        }}
      >
        <X aria-hidden="true" />
      </Button>
    </div>
  );
}

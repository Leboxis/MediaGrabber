import { useEffect, useState } from "react";
import { ArrowDownToLine } from "lucide-react";

import type { UpdateStatus } from "../types";
import { isUpdateBusy, updateStatusText } from "../lib/useUpdater";
import { Button } from "./ui/button";

interface UpdatePopoverProps {
  update: UpdateStatus | null;
  running: boolean;
  onCheckUpdate: () => void;
}

export function UpdatePopover({
  update,
  running,
  onCheckUpdate,
}: UpdatePopoverProps) {
  const [closed, setClosed] = useState(false);

  useEffect(() => {
    setClosed(false);
    if (update?.status !== "up_to_date") return undefined;
    const timer = window.setTimeout(() => setClosed(true), 4000);
    return () => window.clearTimeout(timer);
  }, [update]);

  if (!update || closed) return null;

  const actionable =
    update.status === "available" ||
    update.status === "deferred" ||
    update.status === "error";

  return (
    <div className="absolute top-12 right-4 z-50 w-80 rounded-lg border bg-popover p-3 text-popover-foreground shadow-lg">
      <div className="flex items-start gap-2">
        <ArrowDownToLine
          className="mt-0.5 size-4 shrink-0"
          strokeWidth={1.75}
          aria-hidden="true"
        />
        <p className="min-w-0 flex-1 text-sm" role="status" aria-live="polite">
          {updateStatusText(update)}
        </p>
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          aria-label="Fermer"
          onClick={() => setClosed(true)}
        >
          <span aria-hidden="true">×</span>
        </Button>
      </div>
      {actionable && (
        <Button
          type="button"
          size="sm"
          className="mt-3 w-full"
          disabled={running || isUpdateBusy(update)}
          onClick={onCheckUpdate}
        >
          {update.status === "error" ? "Réessayer" : "Installer et redémarrer"}
        </Button>
      )}
      {update.status === "deferred" && running && (
        <p className="mt-2 text-xs text-muted-foreground">
          Installation possible après le transfert en cours.
        </p>
      )}
    </div>
  );
}

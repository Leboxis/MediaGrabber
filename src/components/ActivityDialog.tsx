import { memo, useMemo } from "react";

import type { LogEntry } from "../types";
import { LOG_KINDS, messageFor } from "../lib/logFormat";
import { Button } from "./ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "./ui/dialog";

interface ActivityDialogProps {
  entries: LogEntry[];
}

const MAX_ROWS = 42;

export const ActivityDialog = memo(function ActivityDialog({ entries }: ActivityDialogProps) {
  const rows = useMemo(() => [...entries].reverse().slice(0, MAX_ROWS), [entries]);

  return (
    <Dialog>
      <DialogTrigger
        render={
          <Button
            variant="ghost"
            size="sm"
            className="border-[var(--bar-rule)] bg-[var(--bar-bg)] text-[var(--bar-ink)] hover:bg-[var(--card-2)] hover:text-[var(--bar-ink)]"
          />
        }
      >
        Activité récente
      </DialogTrigger>
      <DialogContent className="max-h-[80vh] sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>Activité récente</DialogTitle>
          <DialogDescription>
            Analyse des liens, départs, fichiers terminés et erreurs.
          </DialogDescription>
        </DialogHeader>
        {rows.length === 0 ? (
          <p className="text-sm text-muted-foreground">Aucun événement pour le moment.</p>
        ) : (
          <ol className="journal flex max-h-[50vh] flex-col gap-2 overflow-y-auto pr-2">
            {rows.map((entry) => {
              const kind = LOG_KINDS[entry.kind] ?? { className: "", label: entry.kind };
              return (
                <li
                  key={entry.id}
                  className={`grid grid-cols-[auto_auto_minmax(0,1fr)] gap-2 text-xs ${kind.className}`}
                >
                  <span className="j-time">{entry.t}</span>
                  <span className="j-kind">{kind.label}</span>
                  <span className="j-msg">{messageFor(entry)}</span>
                </li>
              );
            })}
          </ol>
        )}
      </DialogContent>
    </Dialog>
  );
});

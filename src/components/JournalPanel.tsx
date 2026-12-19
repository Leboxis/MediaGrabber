import { memo, useMemo } from "react";
import { List } from "lucide-react";

import type { LogEntry } from "../types";
import { LOG_KINDS, messageFor } from "../lib/logFormat";

interface JournalPanelProps {
  entries: LogEntry[];
}

const MAX_ROWS = 42;

export const JournalPanel = memo(function JournalPanel({ entries }: JournalPanelProps) {
  const rows = useMemo(() => [...entries].reverse().slice(0, MAX_ROWS), [entries]);

  return (
    <section className="unit unit-flush unit-log">
      <div className="unit-head">
        <h2 className="unit-title">Journal</h2>
        <span className="unit-meta">
          {entries.length ? `${entries.length} ligne${entries.length > 1 ? "s" : ""}` : "vide"}
        </span>
      </div>

      {rows.length === 0 ? (
        <div className="journal-empty">
          <List size={16} strokeWidth={1.6} aria-hidden="true" />
          <p>
            Analyse des liens, départs, fichiers terminés et erreurs s'inscrivent ici pendant
            le transfert.
          </p>
        </div>
      ) : (
        <ol className="journal">
          {rows.map((entry) => {
            const kind = LOG_KINDS[entry.kind] ?? { className: "", label: entry.kind };
            return (
              <li key={entry.id} className={kind.className}>
                <span className="j-time">{entry.t}</span>
                <span className="j-kind">{kind.label}</span>
                <span className="j-msg">{messageFor(entry)}</span>
              </li>
            );
          })}
        </ol>
      )}
    </section>
  );
});

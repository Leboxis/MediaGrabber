import { memo, useMemo } from "react";
import { List } from "lucide-react";

import type { LogEntry } from "../types";
import { formatBytes, shortPath } from "../lib/format";

interface JournalPanelProps {
  entries: LogEntry[];
}

const MAX_ROWS = 42;

const KINDS: Record<string, { className: string; label: string }> = {
  extract_start: { className: "scan", label: "analyse" },
  extract_done: { className: "scan", label: "analyse" },
  item_start: { className: "", label: "départ" },
  item_done: { className: "ok", label: "terminé" },
  item_fail: { className: "err", label: "échec" },
  item_skip: { className: "", label: "présent" },
  error: { className: "err", label: "erreur" },
};

function text(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function number(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) ? value : 0;
}

function messageFor(entry: LogEntry): string {
  switch (entry.kind) {
    case "extract_start":
      return text(entry.data.url) || shortPath(entry.item);
    case "extract_done": {
      const found = number(entry.data.found);
      const note = text(entry.data.note);
      return note ? `${found} média(s) — ${note}` : `${found} média(s)`;
    }
    case "item_done":
      return `${shortPath(entry.item)} · ${formatBytes(number(entry.data.bytes))}`;
    case "item_fail":
      return `${shortPath(entry.item)} — ${text(entry.data.error)}`;
    case "item_skip":
      return shortPath(text(entry.data.rel_path) || entry.item);
    case "error":
      return text(entry.data.error) || "erreur inconnue";
    default:
      return shortPath(entry.item);
  }
}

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
            const kind = KINDS[entry.kind] ?? { className: "", label: entry.kind };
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

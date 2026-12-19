import type { LogEntry } from "../types";
import { formatBytes, shortPath } from "./format";

export const LOG_KINDS: Record<string, { className: string; label: string }> = {
  extract_start: { className: "scan", label: "analyse" },
  extract_done: { className: "scan", label: "analyse" },
  item_start: { className: "", label: "départ" },
  item_done: { className: "ok", label: "terminé" },
  item_fail: { className: "err", label: "échec" },
  item_skip: { className: "", label: "présent" },
  error: { className: "err", label: "erreur" },
};

export function text(value: unknown): string {
  return typeof value === "string" ? value : "";
}

export function number(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) ? value : 0;
}

export function messageFor(entry: LogEntry): string {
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

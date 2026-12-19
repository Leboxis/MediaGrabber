import type { TrackSnapshot, TrackStatus } from "../types";

export function progressRatio(item: TrackSnapshot): number {
  const total = Number(item.total_bytes) || 0;
  const received = Number(item.bytes) || 0;
  const chunksTotal = item.chunks_total || 0;
  const chunksDone = item.chunks_done || 0;
  const ratio =
    received === 0 && chunksTotal > 0
      ? chunksDone / chunksTotal
      : total > 0
        ? received / total
        : 0;
  return Math.max(0, Math.min(1, ratio));
}

export function statusLabel(status: TrackStatus): string {
  switch (status) {
    case "pending":
      return "En attente";
    case "downloading":
      return "En cours";
    case "done":
      return "Terminé";
    case "failed":
      return "Échec";
    case "skipped":
      return "Déjà présent";
  }
}

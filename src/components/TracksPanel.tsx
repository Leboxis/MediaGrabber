import { memo, useMemo } from "react";

import type { TrackSnapshot } from "../types";
import { fileName, formatBytes } from "../lib/format";
import { Progress } from "@/components/ui/progress";

interface TracksPanelProps {
  items: TrackSnapshot[];
  running: boolean;
}

interface TrackRowProps {
  item: TrackSnapshot;
}

const MAX_SEGMENTS = 32;

function progressRatio(item: TrackSnapshot): number {
  const total = Number(item.total_bytes) || 0;
  const received = Number(item.bytes) || 0;
  const chunksTotal = item.chunks_total || 0;
  const chunksDone = item.chunks_done || 0;
  const ratio =
    received === 0 && chunksTotal > 0 ? chunksDone / chunksTotal : total > 0 ? received / total : 0;
  return Math.max(0, Math.min(1, ratio));
}

function sameTrack(a: TrackSnapshot, b: TrackSnapshot): boolean {
  return (
    a.key === b.key &&
    a.rel_path === b.rel_path &&
    a.status === b.status &&
    a.bytes === b.bytes &&
    a.total_bytes === b.total_bytes &&
    a.quality === b.quality &&
    a.chunks_done === b.chunks_done &&
    a.chunks_total === b.chunks_total
  );
}

function ChunkBar({ ratio, chunksTotal }: { ratio: number; chunksTotal: number }) {
  if (chunksTotal <= 0) {
    return (
      <div className="chunkbar is-smooth" aria-hidden="true">
        <i style={{ transform: `scaleX(${ratio.toFixed(4)})` }} />
      </div>
    );
  }

  const count = Math.min(chunksTotal, MAX_SEGMENTS);
  const on = Math.round(ratio * count);

  return (
    <div className="chunkbar" aria-hidden="true">
      {Array.from({ length: count }, (_, index) => (
        <i key={index} data-on={index < on ? "true" : "false"} />
      ))}
    </div>
  );
}

function VoidState() {
  return (
    <div className="void">
      <div className="void-art" aria-hidden="true">
        {[0, 1, 2, 3, 4, 5, 6, 7].map((index) => (
          <i key={index} data-on={index < 3 ? "true" : "false"} />
        ))}
      </div>
      <p>
        Rien en file. Colle des liens dans la colonne de gauche, puis lance le transfert :
        chaque fichier apparaîtra ici, découpé en morceaux.
      </p>
    </div>
  );
}

const TrackRow = memo(
  function TrackRow({ item }: TrackRowProps) {
    const done = item.status === "done";
    const failed = item.status === "failed";
    const pending = item.status === "pending";
    const received = Number(item.bytes) || 0;
    const chunksTotal = item.chunks_total || 0;
    const chunksDone = item.chunks_done || 0;
    const ratio = done ? 1 : progressRatio(item);
    const percent = Math.round(ratio * 100);

    const name = fileName(item.rel_path) || item.rel_path;

    let percentText: string;
    let sizeText: string;
    let chunksText: string;

    if (done) {
      percentText = "100 %";
      sizeText = formatBytes(item.total_bytes || item.bytes);
      chunksText = chunksTotal ? `${chunksTotal} morceaux` : "terminé";
    } else if (failed) {
      percentText = "échec";
      sizeText = received > 0 ? formatBytes(received) : "—";
      chunksText = "interrompu";
    } else if (pending) {
      percentText = "en attente";
      sizeText = item.total_bytes ? formatBytes(item.total_bytes) : "—";
      chunksText = "en file";
    } else {
      percentText = `${percent} %`;
      sizeText = item.total_bytes
        ? `${formatBytes(received)} / ${formatBytes(item.total_bytes)}`
        : formatBytes(received);
      chunksText = chunksTotal
        ? `morceau ${Math.min(chunksDone + 1, chunksTotal)}/${chunksTotal}`
        : "connexion";
    }

    const qualityText = item.quality && item.quality !== "standard" ? item.quality : "";

    return (
      <article className="track" data-status={item.status}>
        <div className="track-body">
          <div className="track-line">
            <span className="track-dot" aria-hidden="true" />
            <span className="track-name" title={item.rel_path}>
              {name}
            </span>
            <span className="track-pct">{percentText}</span>
          </div>
          {chunksTotal <= 0 ? (
            <Progress
              value={Math.round(ratio * 100)}
              className="mt-2 w-full"
              aria-label={`Progression de ${name}`}
            />
          ) : (
            <ChunkBar ratio={ratio} chunksTotal={chunksTotal} />
          )}
        </div>

        <div className="track-side">
          <span className="track-size">{sizeText}</span>
          <span className="track-chunks">{chunksText}</span>
          {qualityText ? <span className="track-q">{qualityText}</span> : null}
        </div>
      </article>
    );
  },
  (previous, next) => sameTrack(previous.item, next.item),
);

export const TracksPanel = memo(function TracksPanel({
  items,
  running,
}: TracksPanelProps) {
  const { live, waiting, shown } = useMemo(() => {
    const downloading = items.filter((item) => item.status === "downloading");
    const queued = items.filter((item) => item.status === "pending").length;
    const finished = items.filter(
      (item) => item.status !== "downloading" && item.status !== "pending",
    );
    const failures = finished.filter((item) => item.status === "failed");
    const settled = finished.filter((item) => item.status !== "failed");
    return {
      live: downloading,
      waiting: queued,
      shown: [...failures, ...downloading, ...settled.slice(-3)],
    };
  }, [items]);

  let meta: string;
  if (running) {
    meta = `${live.length} actif${live.length > 1 ? "s" : ""}`;
    if (waiting > 0) meta += ` · ${waiting} en attente`;
  } else if (shown.length > 0) {
    meta = `${shown.length} fichier${shown.length > 1 ? "s" : ""} récent${shown.length > 1 ? "s" : ""}`;
  } else {
    meta = "aucun transfert";
  }

  return (
    <section className="unit unit-flush unit-tracks">
      <div className="unit-head">
        <h2 className="unit-title">Fichiers</h2>
        <span className="unit-meta" data-live={running ? "true" : "false"}>
          {meta}
        </span>
      </div>

      <div className="tracks">
        {shown.length === 0 ? (
          <VoidState />
        ) : (
          shown.map((item) => <TrackRow key={item.key} item={item} />)
        )}
      </div>
    </section>
  );
});

import { memo, useMemo } from "react";

import type { TrackSnapshot } from "../types";
import { fileName, formatBytes, formatPercent } from "../lib/format";

interface TracksPanelProps {
  items: TrackSnapshot[];
  running: boolean;
}

interface TrackRowProps {
  item: TrackSnapshot;
}

function progressRatio(item: TrackSnapshot): number {
  const total = Number(item.total_bytes) || 0;
  if (total <= 0) return 0;
  const received = Number(item.bytes) || 0;
  const chunksTotal = item.chunks_total || 0;
  const chunksDone = item.chunks_done || 0;
  const ratio =
    received === 0 && chunksTotal > 0 ? chunksDone / chunksTotal : received / total;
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

function VoidState() {
  return (
    <div className="void">
      <svg viewBox="0 0 40 40" aria-hidden="true">
        <rect
          x="2.5"
          y="2.5"
          width="35"
          height="35"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.5"
        />
        <rect x="7" y="12" width="6" height="16" fill="currentColor" opacity="0.3" />
        <rect x="17" y="12" width="6" height="16" fill="currentColor" opacity="0.55" />
        <rect x="27" y="12" width="6" height="16" fill="currentColor" />
      </svg>
      <p>
        Aucun transfert en cours. Colle des liens à gauche et lance : chaque fichier
        apparaîtra ici, découpé en morceaux téléchargés en parallèle.
      </p>
    </div>
  );
}

const TrackRow = memo(
  function TrackRow({ item }: TrackRowProps) {
    const done = item.status === "done";
    const failed = item.status === "failed";
    const received = Number(item.bytes) || 0;
    const chunksTotal = item.chunks_total || 0;
    const chunksDone = item.chunks_done || 0;
    const ratio = done ? 1 : progressRatio(item);
    const percent = formatPercent(received, item.total_bytes);

    const className = `track${done ? " done" : failed ? " fail" : ""}`;
    const name = fileName(item.rel_path) || item.rel_path;

    let percentText: string;
    let sizeText: string;
    let chunksText: string;
    let qualityText: string;

    if (done) {
      percentText = "100 %";
      sizeText = formatBytes(item.total_bytes || item.bytes);
      chunksText = chunksTotal ? `${chunksTotal} morceaux` : "terminé";
      qualityText = item.quality;
    } else if (failed) {
      percentText = "échec";
      sizeText = "—";
      chunksText = "interrompu";
      qualityText = "";
    } else {
      percentText = `${percent} %`;
      sizeText = item.total_bytes
        ? `${formatBytes(received)} / ${formatBytes(item.total_bytes)}`
        : formatBytes(received);
      chunksText = chunksTotal
        ? `morceau ${Math.min(chunksDone + 1, chunksTotal)}/${chunksTotal}`
        : "connexion";
      qualityText = item.quality && item.quality !== "standard" ? item.quality : "";
    }

    return (
      <article className={className}>
        <div className="track-body">
          <div className="track-line">
            <span className="track-name" title={item.rel_path}>
              {name}
            </span>
            <span className="track-pct">{percentText}</span>
          </div>
          <div className="fillbar">
            <i style={{ transform: `scaleX(${ratio.toFixed(4)})` }} />
          </div>
        </div>

        <div className="track-side">
          <span className="track-size">{sizeText}</span>
          <span className="track-chunks">{chunksText}</span>
          <span className="track-q">{qualityText}</span>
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
  const { live, shown } = useMemo(() => {
    const downloading = items.filter((item) => item.status === "downloading");
    const finished = items.filter(
      (item) => item.status !== "downloading" && item.status !== "pending",
    );
    return { live: downloading, shown: [...downloading, ...finished.slice(-4)] };
  }, [items]);

  const meta = running
    ? `${live.length} fichier${live.length > 1 ? "s" : ""} en cours`
    : "aucun transfert";

  return (
    <section className="unit unit-flush unit-tracks">
      <div className="unit-head">
        <h2 className="unit-title">Fichiers en cours</h2>
        <span className="unit-meta">{meta}</span>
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

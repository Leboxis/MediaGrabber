import { memo } from "react";

import { formatBytes, formatSpeed } from "../lib/format";

interface MetricsGaugeProps {
  running: boolean;
  speedBps: number;
  bytes: number;
  done: number;
  active: number;
  failed: number;
  skipped: number;
  found: number;
  planned: number;
}

type SegmentState = "done" | "skip" | "live" | "fail" | "wait";

const MAX_SEGMENTS = 44;

function buildSegments(
  total: number,
  done: number,
  skipped: number,
  active: number,
  failed: number,
): SegmentState[] {
  if (total <= 0) return [];
  const count = Math.min(MAX_SEGMENTS, total);
  const segments: SegmentState[] = [];
  let previous = 0;
  let consumed = 0;

  const groups: Array<[number, SegmentState]> = [
    [done, "done"],
    [skipped, "skip"],
    [active, "live"],
    [failed, "fail"],
  ];

  for (const [value, state] of groups) {
    consumed += value;
    const upTo = Math.round((consumed / total) * count);
    for (let index = previous; index < upTo; index += 1) segments.push(state);
    previous = upTo;
  }

  while (segments.length < count) segments.push("wait");
  return segments.slice(0, count);
}

function plural(value: number, one: string, many: string): string {
  return value > 1 ? `${value} ${many}` : `${value} ${one}`;
}

export const MetricsGauge = memo(function MetricsGauge({
  running,
  speedBps,
  bytes,
  done,
  active,
  failed,
  skipped,
  found,
  planned,
}: MetricsGaugeProps) {
  const settled = done + skipped + failed;
  const total = Math.max(found, planned, settled + active);
  const waiting = Math.max(0, total - settled - active);
  const segments = buildSegments(total, done, skipped, active, failed);

  let note: string;
  if (total === 0) {
    note = "Aucun média en file d'attente";
  } else if (running) {
    const parts: string[] = [];
    if (active > 0) parts.push(plural(active, "en cours", "en cours"));
    if (waiting > 0) parts.push(plural(waiting, "en attente", "en attente"));
    if (failed > 0) parts.push(plural(failed, "échec", "échecs"));
    note = parts.join(" · ") || "Finalisation…";
  } else {
    note = `${plural(done, "téléchargé", "téléchargés")} · ${plural(
      skipped,
      "déjà présent",
      "déjà présents",
    )}`;
    if (failed > 0) note += ` · ${plural(failed, "échec", "échecs")}`;
  }

  const meterLabel =
    total > 0
      ? `${settled} fichiers traités sur ${total} — ${done} téléchargés, ${skipped} déjà présents, ${active} en cours, ${failed} en échec.`
      : "Aucun média en file d'attente.";

  return (
    <section className="gauge" aria-label="Mesures du transfert">
      <div className="gauge-speed">
        <span className="gauge-label">
          Débit
          <i className="gauge-tick" data-live={running ? "true" : "false"} aria-hidden="true" />
        </span>
        <p className="gauge-value">
          <span>{running ? formatSpeed(speedBps) : "0,00"}</span>
          <em>Mo/s</em>
        </p>
      </div>

      <div className="gauge-run">
        <div className="gauge-run-head">
          <span className="gauge-label">Avancement</span>
          <span className="gauge-run-count">
            <b>{settled}</b>
            <i>/</i>
            {total > 0 ? total : "—"} fichiers
          </span>
        </div>
        <div
          className="run-meter"
          data-empty={segments.length === 0 ? "true" : "false"}
          role="img"
          aria-label={meterLabel}
        >
          {segments.map((state, index) => (
            <i key={index} className={`seg seg-${state}`} />
          ))}
        </div>
        <p className="gauge-run-note">{note}</p>
      </div>

      <dl className="gauge-stats">
        <div>
          <dt>Transféré</dt>
          <dd>{formatBytes(bytes)}</dd>
        </div>
        <div>
          <dt>Terminés</dt>
          <dd>{done}</dd>
        </div>
        <div>
          <dt title="Fichiers en cours de téléchargement">En cours</dt>
          <dd>{active}</dd>
        </div>
        <div>
          <dt>Échecs</dt>
          <dd className={failed > 0 ? "has-fail" : undefined}>{failed}</dd>
        </div>
      </dl>
    </section>
  );
});

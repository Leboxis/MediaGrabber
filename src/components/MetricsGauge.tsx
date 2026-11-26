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
}: MetricsGaugeProps) {
  const already = skipped + done;

  return (
    <section className="gauge" aria-label="Mesures du transfert">
      <div className="gauge-main">
        <div className="gauge-speed">
          <span className="gauge-value">{running ? formatSpeed(speedBps) : "0,00"}</span>
          <span className="gauge-unit">Mo/s</span>
        </div>
        <p className="gauge-note" title="Fichiers déjà téléchargés sur le total trouvé">
          <b className={already > 0 ? "has-skip" : undefined}>
            {already} / {found}
          </b>{" "}
          déjà téléchargés
        </p>
      </div>

      <dl className="gauge-grid">
        <div>
          <dt>Transféré</dt>
          <dd>{formatBytes(bytes)}</dd>
        </div>
        <div>
          <dt>Terminés</dt>
          <dd>{done}</dd>
        </div>
        <div>
          <dt title="Fichiers en cours de téléchargement (transferts actifs)">En cours</dt>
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

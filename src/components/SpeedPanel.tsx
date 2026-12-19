import { memo } from "react";

import { formatBytes, formatSpeed } from "../lib/format";
import { Progress, ProgressLabel, ProgressValue } from "./ui/progress";

interface SpeedPanelProps {
  running: boolean;
  scanning: boolean;
  speedBps: number;
  bytes: number;
  done: number;
  active: number;
  failed: number;
  skipped: number;
  found: number;
  planned: number;
}

function Metric({ label, value }: { label: string; value: string | number }) {
  return (
    <div>
      <div className="text-muted-foreground">{label}</div>
      <div className="font-medium tabular-nums">{value}</div>
    </div>
  );
}

export const SpeedPanel = memo(function SpeedPanel({
  running,
  scanning,
  speedBps,
  bytes,
  done,
  active,
  failed,
  skipped,
  found,
  planned,
}: SpeedPanelProps) {
  const settled = done + skipped + failed;
  const total = Math.max(found, planned, settled + active);
  const progress = scanning ? null : total > 0 ? Math.round((settled / total) * 100) : 0;

  return (
    <div className="flex flex-col gap-3">
      <div className="text-3xl font-semibold tabular-nums">
        {running ? formatSpeed(speedBps) : "0,00"}{" "}
        <span className="text-sm font-normal">Mo/s</span>
      </div>
      <div className="grid grid-cols-2 gap-2 text-xs">
        <Metric label="Transféré" value={formatBytes(bytes)} />
        <Metric label="Terminés" value={done} />
        <Metric label="En cours" value={active} />
        <Metric label="Échecs" value={failed} />
      </div>
      <Progress value={progress}>
        <ProgressLabel>{scanning ? "Analyse des liens…" : "Avancement"}</ProgressLabel>
        {!scanning && <ProgressValue />}
      </Progress>
    </div>
  );
});

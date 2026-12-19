import { useEffect, useRef, useState } from "react";

import type {
  AppStateSnapshot,
  ConfigSnapshot,
  LogEntry,
  RunSummary,
  TelemetrySnapshot,
} from "./types";
import {
  getState,
  isTauriRuntime,
  subscribeState,
  subscribeTelemetry,
} from "./lib/tauri";
import { useUpdater } from "./lib/useUpdater";
import { TopBar } from "./components/TopBar";
import { ControlRail } from "./components/ControlRail";
import { SpeedPanel } from "./components/SpeedPanel";
import { TransferTable } from "./components/TransferTable";
import { SettingsDialog } from "./components/SettingsDialog";
import { SmoothScroll } from "./components/motion/smooth-scroll";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "./components/ui/card";

const INITIAL_STATE: AppStateSnapshot = {
  running: false,
  phase: "idle",
  scanning: false,
  active: 0,
  done: 0,
  failed: 0,
  skipped: 0,
  planned: 0,
  found: 0,
  bytes: 0,
  speed_bps: 0,
  last_error: "",
  items: [],
  log: [],
  summary: null,
  config: {
    max_concurrent_downloads: 4,
    chunk_size_mb: 8,
    max_chunks_per_file: 8,
    dest: "",
    dest_warning: null,
  },
};

function sameConfig(a: ConfigSnapshot, b: ConfigSnapshot): boolean {
  return (
    a.max_concurrent_downloads === b.max_concurrent_downloads &&
    a.chunk_size_mb === b.chunk_size_mb &&
    a.max_chunks_per_file === b.max_chunks_per_file &&
    a.dest === b.dest &&
    a.dest_warning === b.dest_warning
  );
}

function sameLog(a: LogEntry[], b: LogEntry[]): boolean {
  if (a.length !== b.length) return false;
  if (a.length === 0) return true;
  return a[a.length - 1].id === b[b.length - 1].id;
}

function sameSummary(a: RunSummary | null, b: RunSummary | null): boolean {
  if (a === b) return true;
  if (a === null || b === null) return false;
  return (
    a.downloaded === b.downloaded &&
    a.skipped === b.skipped &&
    a.failed === b.failed &&
    a.bytes === b.bytes &&
    a.duration_s === b.duration_s
  );
}

function mergeSnapshot(prev: AppStateSnapshot, next: AppStateSnapshot): AppStateSnapshot {
  return {
    ...next,
    config: sameConfig(prev.config, next.config) ? prev.config : next.config,
    log: sameLog(prev.log, next.log) ? prev.log : next.log,
    summary: sameSummary(prev.summary, next.summary) ? prev.summary : next.summary,
    items: prev.items.length === 0 && next.items.length === 0 ? prev.items : next.items,
  };
}

function mergeTelemetry(
  prev: AppStateSnapshot,
  telemetry: TelemetrySnapshot,
): AppStateSnapshot {
  return {
    ...prev,
    running: telemetry.running,
    phase: telemetry.phase,
    scanning: telemetry.scanning,
    active: telemetry.active,
    done: telemetry.done,
    failed: telemetry.failed,
    skipped: telemetry.skipped,
    planned: telemetry.planned,
    found: telemetry.found,
    bytes: telemetry.bytes,
    speed_bps: telemetry.speed_bps,
    items:
      prev.items.length === 0 && telemetry.items.length === 0
        ? prev.items
        : telemetry.items,
  };
}

export default function App() {
  const { update, checkForUpdate } = useUpdater();
  const [snapshot, setSnapshot] = useState<AppStateSnapshot>(INITIAL_STATE);
  const [urls, setUrls] = useState("");
  const touchedKeysRef = useRef<Set<string>>(new Set());

  useEffect(() => {
    if (!isTauriRuntime()) return undefined;

    let disposed = false;
    let unlistenState: (() => void) | undefined;
    let unlistenTelemetry: (() => void) | undefined;
    let pendingTelemetry: TelemetrySnapshot | null = null;
    let rafId: number | null = null;

    const flushTelemetry = () => {
      rafId = null;
      if (disposed || pendingTelemetry === null) return;
      const latest = pendingTelemetry;
      pendingTelemetry = null;
      setSnapshot((prev) => mergeTelemetry(prev, latest));
    };

    void (async () => {
      try {
        const initial = await getState();
        if (!disposed) setSnapshot((prev) => mergeSnapshot(prev, initial));
      } catch {
        // aperçu hors application : l'état local prend le relais
      }

      try {
        const stop = await subscribeState((next) => {
          if (disposed) return;
          pendingTelemetry = null;
          if (rafId !== null) {
            window.cancelAnimationFrame(rafId);
            rafId = null;
          }
          setSnapshot((prev) => mergeSnapshot(prev, next));
        });
        if (disposed) {
          stop();
          return;
        }
        unlistenState = stop;
      } catch {
        // flux temps réel indisponible : l'état chargé reste affiché
      }

      try {
        const stopTelemetry = await subscribeTelemetry((telemetry) => {
          if (disposed) return;
          pendingTelemetry = telemetry;
          if (rafId === null) {
            rafId = window.requestAnimationFrame(flushTelemetry);
          }
        });
        if (disposed) {
          stopTelemetry();
          return;
        }
        unlistenTelemetry = stopTelemetry;
      } catch {
        // télémétrie haute fréquence indisponible : l'état standard prend le relais
      }
    })();

    return () => {
      disposed = true;
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      unlistenState?.();
      unlistenTelemetry?.();
    };
  }, []);

  const controlRailProps = {
    running: snapshot.running,
    phase: snapshot.phase,
    scanning: snapshot.scanning,
    lastError: snapshot.last_error,
    summary: snapshot.summary,
    found: snapshot.found,
    skipped: snapshot.skipped,
    done: snapshot.done,
    failed: snapshot.failed,
    planned: snapshot.planned,
    config: snapshot.config,
    urls,
    onUrlsChange: setUrls,
    touchedKeysRef,
  };

  const speedPanelProps = {
    running: snapshot.running,
    scanning: snapshot.scanning,
    speedBps: snapshot.speed_bps,
    bytes: snapshot.bytes,
    done: snapshot.done,
    active: snapshot.active,
    failed: snapshot.failed,
    skipped: snapshot.skipped,
    found: snapshot.found,
    planned: snapshot.planned,
  };

  return (
    <div className="flex h-screen flex-col overflow-hidden bg-background text-foreground">
      <TopBar
        phase={snapshot.phase}
        running={snapshot.running}
        entries={snapshot.log}
        update={update}
        onCheckUpdate={checkForUpdate}
        settingsAction={
          <SettingsDialog
            {...controlRailProps}
            update={update}
            onCheckUpdate={checkForUpdate}
          />
        }
      />
      <main className="mx-auto flex min-h-0 w-full max-w-7xl flex-1 flex-col gap-4 p-6">
        <section className="grid shrink-0 grid-cols-2 items-stretch gap-4">
          <Card>
            <CardHeader>
              <CardTitle>Importer des liens</CardTitle>
              <CardDescription>
                Collez un ou plusieurs liens, un par ligne.
              </CardDescription>
            </CardHeader>
            <CardContent className="min-w-0">
              <ControlRail {...controlRailProps} mode="import" />
            </CardContent>
          </Card>

          <Card>
            <CardHeader>
              <CardTitle>Vitesse actuelle</CardTitle>
              <CardDescription>Mesures du transfert</CardDescription>
            </CardHeader>
            <CardContent className="min-w-0">
              <SpeedPanel {...speedPanelProps} />
            </CardContent>
          </Card>
        </section>

        <Card className="flex min-h-[200px] flex-1 flex-col">
          <CardHeader>
            <CardTitle>File d’attente</CardTitle>
            <CardDescription>
              Débits, progression et statut de chaque transfert.
            </CardDescription>
          </CardHeader>
          <CardContent
            id="queue-scroll"
            aria-label="File d’attente défilante"
            tabIndex={0}
            className="min-h-0 flex-1"
          >
            <SmoothScroll root={false} className="queue-smooth-scroll h-full overflow-y-auto">
              <TransferTable items={snapshot.items} running={snapshot.running} />
            </SmoothScroll>
          </CardContent>
        </Card>
      </main>
    </div>
  );
}

import { useCallback, useEffect, useState } from "react";

import type {
  AppStateSnapshot,
  ConfigSnapshot,
  LogEntry,
  RunSummary,
  TelemetrySnapshot,
  Theme,
} from "./types";
import {
  getState,
  isTauriRuntime,
  subscribeState,
  subscribeTelemetry,
} from "./lib/tauri";
import { TopBar } from "./components/TopBar";
import { ControlRail } from "./components/ControlRail";
import { MetricsGauge } from "./components/MetricsGauge";
import { TracksPanel } from "./components/TracksPanel";
import { JournalPanel } from "./components/JournalPanel";

const THEME_KEY = "mg-theme";

const INITIAL_STATE: AppStateSnapshot = {
  running: false,
  phase: "idle",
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

function readTheme(): Theme {
  const attribute = document.documentElement.dataset.theme;
  if (attribute === "light" || attribute === "dark") return attribute;
  try {
    const stored = window.localStorage.getItem(THEME_KEY);
    if (stored === "light" || stored === "dark") return stored;
  } catch {
    // stockage indisponible : on garde le thème sombre
  }
  return "dark";
}

export default function App() {
  const [snapshot, setSnapshot] = useState<AppStateSnapshot>(INITIAL_STATE);
  const [theme, setTheme] = useState<Theme>(readTheme);

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try {
      window.localStorage.setItem(THEME_KEY, theme);
    } catch {
      // stockage indisponible : le thème reste appliqué pour la session
    }
  }, [theme]);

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

  const toggleTheme = useCallback(() => {
    setTheme((current) => (current === "dark" ? "light" : "dark"));
  }, []);

  return (
    <>
      <TopBar phase={snapshot.phase} running={snapshot.running} />
      <main className="deck">
        <ControlRail
          running={snapshot.running}
          phase={snapshot.phase}
          lastError={snapshot.last_error}
          summary={snapshot.summary}
          found={snapshot.found}
          skipped={snapshot.skipped}
          done={snapshot.done}
          failed={snapshot.failed}
          planned={snapshot.planned}
          config={snapshot.config}
          theme={theme}
          onToggleTheme={toggleTheme}
        />

        <div className="flow">
          <MetricsGauge
            running={snapshot.running}
            speedBps={snapshot.speed_bps}
            bytes={snapshot.bytes}
            done={snapshot.done}
            active={snapshot.active}
            failed={snapshot.failed}
            skipped={snapshot.skipped}
            found={snapshot.found}
          />
          <TracksPanel items={snapshot.items} running={snapshot.running} />
          <JournalPanel entries={snapshot.log} />
          <p className="rail-foot">
            Destination <code>{snapshot.config.dest || "…"}</code>
          </p>
        </div>
      </main>
    </>
  );
}

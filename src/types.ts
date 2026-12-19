export type MediaType = "video" | "image" | "other";

export type TrackStatus =
  | "pending"
  | "downloading"
  | "done"
  | "failed"
  | "skipped";

export interface TrackSnapshot {
  key: string;
  media_id: string;
  type: MediaType;
  title: string;
  rel_path: string;
  status: TrackStatus;
  bytes: number;
  speed_bps: number;
  total_bytes: number | null;
  quality: string;
  chunks_done: number;
  chunks_total: number;
}

export interface LogEntry {
  id: number;
  t: string;
  kind: string;
  item: string;
  data: Record<string, unknown>;
}

export interface RunSummary {
  downloaded: number;
  skipped: number;
  failed: number;
  bytes: number;
  duration_s: number;
}

export interface ConfigSnapshot {
  max_concurrent_downloads: number;
  chunk_size_mb: number;
  max_chunks_per_file: number;
  dest: string;
  dest_warning: string | null;
}

export type Phase =
  | "idle"
  | "scanning"
  | "ready"
  | "downloading"
  | "finished"
  | "stopped"
  | "error";

export interface TelemetrySnapshot {
  running: boolean;
  phase: Phase;
  scanning: boolean;
  active: number;
  done: number;
  failed: number;
  skipped: number;
  planned: number;
  found: number;
  bytes: number;
  speed_bps: number;
  items: TrackSnapshot[];
}

export interface AppStateSnapshot {
  running: boolean;
  phase: Phase;
  scanning: boolean;
  active: number;
  done: number;
  failed: number;
  skipped: number;
  planned: number;
  found: number;
  bytes: number;
  speed_bps: number;
  last_error: string;
  items: TrackSnapshot[];
  log: LogEntry[];
  summary: RunSummary | null;
  config: ConfigSnapshot;
}

export interface ConfigUpdate {
  max_concurrent_downloads?: number;
  chunk_size_mb?: number;
  max_chunks_per_file?: number;
  locked?: boolean;
  overrides?: string[];
}

export interface StartRequest {
  urls: string[];
  limit: number | null;
  videos: boolean;
  albums: boolean;
  config: ConfigUpdate;
}

export interface StartResponse {
  started: boolean;
}

export interface StopResponse {
  stopping: boolean;
}

export interface DestResponse {
  dest: string;
  warning: string | null;
}

export interface OpenFolderResponse {
  opened: string;
}

export interface UpdateStatus {
  status:
    | "checking"
    | "available"
    | "downloading"
    | "installing"
    | "deferred"
    | "up_to_date"
    | "error";
  version: string | null;
  error: string | null;
}

export type Theme = "dark" | "light";

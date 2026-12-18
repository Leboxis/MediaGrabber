import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";

import type {
  AppStateSnapshot,
  ConfigSnapshot,
  ConfigUpdate,
  DestResponse,
  OpenFolderResponse,
  StartRequest,
  StartResponse,
  StopResponse,
  TelemetrySnapshot,
  UpdateStatus,
} from "../types";

export const STATE_EVENT = "grabber://state";
export const TELEMETRY_EVENT = "grabber://telemetry";
export const UPDATE_EVENT = "grabber://update";

export function isTauriRuntime(): boolean {
  return isTauri();
}

export function getState(): Promise<AppStateSnapshot> {
  return invoke<AppStateSnapshot>("get_state");
}

export function startDownload(req: StartRequest): Promise<StartResponse> {
  return invoke<StartResponse>("start_download", { req });
}

export function stopDownload(): Promise<StopResponse> {
  return invoke<StopResponse>("stop_download");
}

export function updateConfig(cfg: ConfigUpdate): Promise<ConfigSnapshot> {
  return invoke<ConfigSnapshot>("update_config", { cfg });
}

export function setDestination(dest: string): Promise<DestResponse> {
  return invoke<DestResponse>("set_destination", { dest });
}

export function openFolder(): Promise<OpenFolderResponse> {
  return invoke<OpenFolderResponse>("open_folder");
}

export function checkAndInstallUpdate(): Promise<UpdateStatus> {
  return invoke<UpdateStatus>("check_and_install_update");
}

export function subscribeUpdate(
  handler: (update: UpdateStatus) => void,
): Promise<UnlistenFn> {
  return listen<UpdateStatus>(UPDATE_EVENT, (event) => handler(event.payload));
}

export function subscribeState(
  handler: (state: AppStateSnapshot) => void,
): Promise<UnlistenFn> {
  return listen<AppStateSnapshot>(STATE_EVENT, (event) => handler(event.payload));
}

export function subscribeTelemetry(
  handler: (telemetry: TelemetrySnapshot) => void,
): Promise<UnlistenFn> {
  return listen<TelemetrySnapshot>(TELEMETRY_EVENT, (event) =>
    handler(event.payload),
  );
}

export async function openDirectory(defaultPath?: string): Promise<string | null> {
  const selected = await open({
    directory: true,
    multiple: false,
    defaultPath: defaultPath && defaultPath.trim() ? defaultPath : undefined,
  });
  if (Array.isArray(selected)) return selected[0] ?? null;
  return selected ?? null;
}

export function errorMessage(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return String(error ?? "erreur inconnue");
}

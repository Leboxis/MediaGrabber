import { useCallback, useEffect, useState } from "react";

import type { UpdateStatus } from "../types";
import {
  checkAndInstallUpdate,
  errorMessage,
  isTauriRuntime,
  subscribeUpdate,
} from "./tauri";

export function isUpdateBusy(update: UpdateStatus | null): boolean {
  return (
    update?.status === "checking" ||
    update?.status === "downloading" ||
    update?.status === "installing"
  );
}

export function updateStatusText(update: UpdateStatus | null): string {
  if (!update) return "Aucune recherche lancée";
  const version = update.version ? ` v${update.version}` : "";
  switch (update.status) {
    case "checking":
      return "Recherche de mise à jour…";
    case "available":
      return `Mise à jour${version} disponible`;
    case "downloading":
      return `Téléchargement de la mise à jour${version}…`;
    case "installing":
      return "Installation et redémarrage…";
    case "deferred":
      return `Mise à jour${version} prête à installer`;
    case "up_to_date":
      return "Media Grabber est à jour";
    case "error":
      return update.error ?? "Erreur de mise à jour";
  }
}

export function useUpdater() {
  const [update, setUpdate] = useState<UpdateStatus | null>(null);

  useEffect(() => {
    if (!isTauriRuntime()) return undefined;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void subscribeUpdate((next) => {
      if (!disposed) setUpdate(next);
    }).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const checkForUpdate = useCallback(async () => {
    if (!isTauriRuntime()) {
      setUpdate({
        status: "error",
        version: null,
        error: "Mise à jour disponible dans l’application desktop.",
      });
      return;
    }
    setUpdate({ status: "checking", version: null, error: null });
    try {
      const result = await checkAndInstallUpdate();
      setUpdate(result);
    } catch (error) {
      setUpdate({ status: "error", version: null, error: errorMessage(error) });
    }
  }, []);

  return { update, checkForUpdate };
}

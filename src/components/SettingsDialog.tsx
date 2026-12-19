import { Settings } from "lucide-react";

import type { UpdateStatus } from "../types";
import { isUpdateBusy, updateStatusText } from "../lib/useUpdater";
import { ControlRail } from "./ControlRail";
import type { ControlRailProps } from "./ControlRail";
import { Button } from "./ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "./ui/dialog";

interface SettingsDialogProps extends ControlRailProps {
  update: UpdateStatus | null;
  onCheckUpdate: () => void;
}

export function SettingsDialog({
  update,
  onCheckUpdate,
  ...props
}: SettingsDialogProps) {
  const busy = isUpdateBusy(update);
  const installReady =
    update?.status === "available" || update?.status === "deferred";

  return (
    <Dialog>
      <DialogTrigger
        render={
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label="Réglages"
            title="Réglages"
          >
            <Settings aria-hidden="true" />
          </Button>
        }
      />
      <DialogContent className="max-h-[calc(100vh-2rem)] overflow-y-auto sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>Réglages</DialogTitle>
          <DialogDescription>
            Réglages de transfert, destination et mise à jour.
          </DialogDescription>
        </DialogHeader>
        <ControlRail {...props} mode="settings" />
        <section
          className="border-t pt-4"
          aria-labelledby="update-settings-title"
        >
          <div className="flex items-center justify-between gap-4">
            <div className="min-w-0">
              <h3 id="update-settings-title" className="text-sm font-medium">
                Mise à jour
              </h3>
              <p
                className="text-sm text-muted-foreground"
                role="status"
                aria-live="polite"
              >
                {updateStatusText(update)}
              </p>
            </div>
            <Button
              type="button"
              variant="outline"
              disabled={props.running || busy}
              onClick={onCheckUpdate}
            >
              {busy
                ? "Veuillez patienter…"
                : installReady
                  ? "Installer et redémarrer"
                  : "Rechercher une mise à jour"}
            </Button>
          </div>
          {props.running && installReady && (
            <p className="mt-2 text-xs text-muted-foreground">
              Terminez le transfert en cours pour installer la mise à jour.
            </p>
          )}
        </section>
      </DialogContent>
    </Dialog>
  );
}

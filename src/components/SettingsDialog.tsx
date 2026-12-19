import { Settings } from "lucide-react";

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

export function SettingsDialog(props: ControlRailProps) {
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
      <DialogContent className="sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>Réglages</DialogTitle>
          <DialogDescription>
            Réglages de transfert et destination des fichiers.
          </DialogDescription>
        </DialogHeader>
        <ControlRail {...props} mode="settings" />
      </DialogContent>
    </Dialog>
  );
}

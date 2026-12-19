import { memo } from "react";

import type { TrackSnapshot } from "../types";
import { fileName, formatBytes, formatSpeed } from "../lib/format";
import { progressRatio, statusLabel } from "../lib/track";
import { Badge } from "@/components/ui/badge";
import { Progress } from "@/components/ui/progress";
import {
  Table,
  TableBody,
  TableCaption,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";

interface TransferTableProps {
  items: TrackSnapshot[];
  running: boolean;
  speedBps: number;
}

export const TransferTable = memo(function TransferTable({
  items,
  running,
  speedBps,
}: TransferTableProps) {
  if (items.length === 0) {
    return (
      <div className="void">
        <p>Rien en file. Colle des liens dans la colonne de gauche, puis lance le transfert.</p>
      </div>
    );
  }

  return (
    <Table>
      <TableCaption>Transferts en cours et récents</TableCaption>
      <TableHeader>
        <TableRow>
          <TableHead>Fichier</TableHead>
          <TableHead>Progression</TableHead>
          <TableHead>Débit</TableHead>
          <TableHead>Statut</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {items.map((item) => {
          const name = fileName(item.rel_path) || item.title || item.rel_path;
          const ratio = progressRatio(item);
          const total = item.total_bytes ?? item.bytes;
          const speed = running && item.status === "downloading"
            ? `${formatSpeed(speedBps)} Mo/s`
            : "—";
          return (
            <TableRow key={item.key} data-status={item.status}>
              <TableCell>
                <div className="font-medium">{name}</div>
                <div className="text-xs text-muted-foreground">
                  {formatBytes(item.bytes)} / {formatBytes(total)}
                </div>
              </TableCell>
              <TableCell>
                <Progress
                  value={Math.round(ratio * 100)}
                  className="w-40"
                  aria-label={`Progression de ${name}`}
                />
              </TableCell>
              <TableCell className="tabular-nums">{speed}</TableCell>
              <TableCell>
                <Badge
                  variant={
                    item.status === "failed"
                      ? "destructive"
                      : item.status === "done"
                        ? "secondary"
                        : "outline"
                  }
                >
                  {statusLabel(item.status)}
                </Badge>
              </TableCell>
            </TableRow>
          );
        })}
      </TableBody>
    </Table>
  );
});

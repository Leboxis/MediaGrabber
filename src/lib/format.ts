export function formatBytes(value: number): string {
  let n = Number(value) || 0;
  if (n < 0) n = 0;
  if (n < 1000) return `${Math.round(n)} o`;
  const units = ["Ko", "Mo", "Go", "To"];
  let index = -1;
  do {
    n /= 1024;
    index += 1;
  } while (n >= 1024 && index < units.length - 1);
  return `${n.toFixed(n < 10 ? 2 : 1).replace(".", ",")} ${units[index]}`;
}

export function formatSpeed(bytesPerSecond: number): string {
  const mbs = (Number(bytesPerSecond) || 0) / 1024 / 1024;
  return mbs.toFixed(2).replace(".", ",");
}

export function formatPercent(done: number, total: number | null): number {
  if (!total || total <= 0) return 0;
  return Math.max(0, Math.min(100, Math.round((done / total) * 100)));
}

export function fileName(path: string | null | undefined): string {
  if (!path) return "";
  const parts = String(path).split(/[\\/]/).filter(Boolean);
  return parts.length ? parts[parts.length - 1] : "";
}

export function shortPath(path: string | null | undefined): string {
  if (!path) return "";
  const parts = String(path).split(/[\\/]/).filter(Boolean);
  return parts.slice(-2).join("/");
}

export function isXfetishInput(raw: string): boolean {
  const lower = raw.toLowerCase();
  return /x-(?:fetish|video)\.tube/.test(lower) || /(?:^|\s)x\//.test(lower);
}

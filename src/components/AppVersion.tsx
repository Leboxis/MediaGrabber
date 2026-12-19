import { version } from "../../package.json";

export function AppVersion() {
  return (
    <span className="ml-2 text-[10px] text-muted-foreground" title={`Version ${version}`}>
      v{version}
    </span>
  );
}

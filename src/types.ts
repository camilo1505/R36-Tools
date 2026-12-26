// TypeScript types mirroring backend JSON structures (snake_case field names)

export type RomFormat =
  | "single_file"
  | "cue_bin"
  | "gdi"
  | "m3u"
  | "chd"
  | "iso"
  | "cso"
  | "pbp";

export interface RomFile {
  path: string;
  size_bytes: number;
}

export interface RomEntry {
  id: string;
  system_id: string;
  primary_path: string;
  title: string;
  files: RomFile[];
  format: RomFormat;
  size_bytes: number;
  incomplete: boolean;
  missing_files: string[];
}

export interface SystemInventory {
  system_id: string;
  name: string;
  rom_count: number;
  warning_count: number;
  roms: RomEntry[];
}

export interface LibraryInventory {
  root: string;
  name: string;
  scanned_at: string;
  systems: SystemInventory[];
  total_roms: number;
  total_size_bytes: number;
  warnings: string[];
}

export interface RecentLibrary {
  path: string;
  name: string;
  last_opened: string;
}

export interface AppSettings {
  recent_libraries: RecentLibrary[];
}

export type LogLevel = "debug" | "info" | "warn" | "error";

export interface LogEntry {
  timestamp: string;
  level: LogLevel;
  category: string;
  message: string;
  details: string | null;
}

export interface LogSnapshot {
  path: string;
  entries: LogEntry[];
}

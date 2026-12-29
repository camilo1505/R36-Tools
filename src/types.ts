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

// Phase 2: LaunchBox database and metadata DTOs.
// Field names mirror the Rust serde shapes exactly (snake_case).

/** Mirrors `r36_core::launchbox::LaunchBoxStatus`. */
export interface LaunchBoxStatus {
  downloaded: boolean;
  database_path: string;
  size_bytes: number;
  updated_at: string | null;
}

export interface MetadataFields {
  name?: string | null;
  desc?: string | null;
  developer?: string | null;
  publisher?: string | null;
  genre?: string | null;
  players?: string | null;
  releasedate?: string | null;
  rating?: string | null;
  image?: string | null;
  thumbnail?: string | null;
  marquee?: string | null;
  video?: string | null;
  fanart?: string | null;
  titleshot?: string | null;
  screenshot?: string | null;
}

export interface RomMetadataInfo {
  game_found: boolean;
  fields: MetadataFields;
  gamelist_path: string;
  available_images: string[];
}

export type MatchConfidence = "high" | "medium" | "low" | "unmatched";

export type PreviewAction = "add" | "keep_existing" | "skip_existing";

export interface FieldPreview {
  field: string;
  current: string | null;
  proposed: string | null;
  action: PreviewAction;
}

export interface MediaPreview {
  field: string;
  source_type: string;
  url: string;
  target_relative_path: string;
  action: PreviewAction;
}

export interface MetadataPlanEntry {
  rom_id: string;
  system_id: string;
  primary_path: string;
  title: string;
  candidate_title: string | null;
  candidate_id: string | null;
  confidence: MatchConfidence;
  doubtful: boolean;
  selected_by_default: boolean;
  fields: FieldPreview[];
  media: MediaPreview[];
  warnings: string[];
  error: string | null;
}

export interface MetadataPlanSummary {
  total: number;
  matched: number;
  doubtful: number;
  unmatched: number;
  errors: number;
  fields_to_add: number;
  fields_preserved: number;
  media_to_download: number;
  media_skipped_existing: number;
  gamelist_action: string;
}

export interface MetadataPlan {
  id: string;
  root: string;
  system_id: string;
  system_name: string;
  gamelist_path: string;
  gamelist_exists: boolean;
  gamelist_hash: string;
  entries: MetadataPlanEntry[];
  summary: MetadataPlanSummary;
  created_at: string;
  expires_at: string;
  warnings: string[];
}

export interface MetadataApplyResult {
  applied_rom_ids: string[];
  gamelist_path: string;
  gamelist_created: boolean;
  fields_added: number;
  fields_preserved: number;
  media_downloaded: string[];
  media_skipped: string[];
  backup_path: string | null;
  warnings: string[];
}

// Phase 3: Add ROMs planning, execution results and operation queue DTOs.
// Field names and enum values mirror serde snake_case shapes exactly.

/** Mirrors `r36_core::add_roms::ConflictKind`. */
export type ConflictKind =
  | "name"
  | "hash"
  | "name_and_hash"
  | "duplicate_in_batch"
  | "unsupported"
  | "missing_reference"
  | "source_missing"
  | "unknown_system";

/** Mirrors `r36_core::add_roms::AddItemAction`. */
export type AddItemAction = "add" | "skip" | "rename" | "replace";

/** Mirrors `r36_core::add_roms::AddSourceFile`. */
export interface AddSourceFile {
  source_path: string;
  relative_name: string;
  size_bytes: number;
  sha256: string;
}

/** Mirrors `r36_core::add_roms::AddConflict`. */
export interface AddConflict {
  kind: ConflictKind;
  existing_paths: string[];
  duplicate_of: string | null;
  message: string;
}

/** Mirrors `r36_core::add_roms::SystemOption`. */
export interface SystemOption {
  system_id: string;
  name: string;
}

/** Mirrors `r36_core::add_roms::AddMetadataPreview`. */
export interface AddMetadataPreview {
  game_name: string;
  database_id: string;
  platform: string;
  confidence: MatchConfidence;
  doubtful: boolean;
  fields: FieldPreview[];
  media: MediaPreview[];
  warnings: string[];
}

/** Mirrors `r36_core::add_roms::AddPlanItem`. */
export interface AddPlanItem {
  id: string;
  primary_source_path: string;
  title: string;
  format: RomFormat;
  system_id: string | null;
  suggested_system_id: string | null;
  classification_reason: string;
  classification_ambiguous: boolean;
  source_files: AddSourceFile[];
  primary_destination_path: string | null;
  destination_paths: string[];
  renamed_destination_paths: string[];
  size_bytes: number;
  sha256: string;
  conflict: AddConflict | null;
  default_action: AddItemAction;
  blocked: boolean;
  error: string | null;
  warnings: string[];
  selected_by_default: boolean;
  metadata: AddMetadataPreview | null;
}

/** Mirrors `r36_core::add_roms::AddPlanSummary`. */
export interface AddPlanSummary {
  total_items: number;
  total_files: number;
  ready_items: number;
  conflict_items: number;
  blocked_items: number;
  total_bytes: number;
  free_bytes: number;
  space_sufficient: boolean;
  metadata_items: number;
  metadata_fields: number;
  metadata_media: number;
}

/** Mirrors `r36_core::add_roms::AddPlan`. */
export interface AddPlan {
  id: string;
  root: string;
  created_at: string;
  expires_at: string;
  items: AddPlanItem[];
  summary: AddPlanSummary;
  library_systems: string[];
  available_systems: SystemOption[];
  warnings: string[];
}

/** Mirrors `r36_core::add_roms::AddItemDecision`. */
export interface AddItemDecision {
  item_id: string;
  action: AddItemAction;
}

/** Mirrors `r36_core::add_roms::AddProgress`. */
export interface AddProgress {
  phase: string;
  item_index: number;
  item_total: number;
  file_index: number;
  file_total: number;
  bytes_done: number;
  bytes_total: number;
  current_file: string | null;
  message: string;
}

/** Mirrors `r36_core::add_roms::AddOperationStatus`. */
export type AddOperationStatus = "completed" | "cancelled" | "failed";

/** Mirrors `r36_core::add_roms::AddOperationResult`. */
export interface AddOperationResult {
  status: AddOperationStatus;
  items_added: number;
  items_renamed: number;
  items_replaced: number;
  items_skipped: number;
  files_copied: number;
  bytes_copied: number;
  warnings: string[];
  error: string | null;
  duration_ms: number;
  metadata_applied: number;
  metadata_fields_added: number;
  metadata_media_downloaded: number;
}

/** Mirrors `src-tauri` `queue::QueueJobStatus`. */
export type QueueJobStatus =
  | "waiting"
  | "running"
  | "succeeded"
  | "failed"
  | "cancelled";

/** Mirrors `src-tauri` `queue::QueueProgress`. */
export interface QueueProgress {
  percent: number;
  item_index: number;
  item_total: number;
  file_index: number;
  file_total: number;
  bytes_done: number;
  bytes_total: number;
  current_file: string | null;
  phase: string;
  message: string;
  cancelling: boolean;
}

/** Mirrors `src-tauri` `queue::QueueJob`. */
export interface QueueJob {
  id: string;
  kind: string;
  root: string;
  title: string;
  status: QueueJobStatus;
  progress: QueueProgress;
  created_at: string;
  started_at: string | null;
  finished_at: string | null;
  result: AddOperationResult | null;
  error: string | null;
}

/** Mirrors `src-tauri` `queue::QueueSnapshot`. */
export interface QueueSnapshot {
  active: QueueJob[];
  waiting: QueueJob[];
  finished: QueueJob[];
}

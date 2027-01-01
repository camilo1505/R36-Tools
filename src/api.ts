// API layer — wraps Tauri commands and normalizes errors.

import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  AddItemDecision,
  AddPlan,
  AppSettings,
  LaunchBoxStatus,
  LibraryInventory,
  LogLevel,
  LogSnapshot,
  MetadataApplyResult,
  MetadataPlan,
  QueueJob,
  QueueSnapshot,
  RomMetadataInfo,
  TrashPlan,
  TrashSnapshot,
  RestorePlan,
  DeleteTrashPlan,
  UndoPlan,
  HistorySnapshot,
} from "./types";

export async function chooseLibraryFolder(): Promise<string | null> {
  const selected = await open({
    directory: true,
    multiple: false,
    title: "Choose ROM library folder",
  });
  if (selected === null || Array.isArray(selected)) {
    return null;
  }
  return selected;
}

export async function openLibrary(path: string): Promise<LibraryInventory> {
  return invoke<LibraryInventory>("open_library", { path });
}

export async function getSettings(): Promise<AppSettings> {
  return invoke<AppSettings>("get_settings");
}

export async function getLogs(limit?: number): Promise<LogSnapshot> {
  return invoke<LogSnapshot>("get_logs", { limit: limit ?? null });
}

export async function logEvent(
  level: LogLevel,
  category: string,
  message: string,
  details?: string,
): Promise<void> {
  try {
    await invoke("log_event", {
      level,
      category,
      message,
      details: details ?? null,
    });
  } catch (error) {
    // Never let logging failures break the UI.
    if (typeof console !== "undefined") {
      // eslint-disable-next-line no-console
      console.warn("logEvent transport failed", error);
    }
  }
}

// ---------------------------------------------------------------------------
// Phase 2: LaunchBox database and metadata commands.
// Tauri maps camelCase JS argument keys to snake_case Rust parameters.
// ---------------------------------------------------------------------------

export async function getLaunchBoxStatus(): Promise<LaunchBoxStatus> {
  return invoke<LaunchBoxStatus>("get_launchbox_status");
}

export async function updateLaunchBoxDatabase(): Promise<LaunchBoxStatus> {
  return invoke<LaunchBoxStatus>("update_launchbox_database");
}

export async function removeLaunchBoxDatabase(): Promise<LaunchBoxStatus> {
  return invoke<LaunchBoxStatus>("remove_launchbox_database");
}

export async function planMetadata(
  root: string,
  systemId: string,
  romIds: string[],
): Promise<MetadataPlan> {
  return invoke<MetadataPlan>("plan_metadata", { root, systemId, romIds });
}

export async function applyMetadataPlan(
  planId: string,
  selectedRomIds: string[],
): Promise<MetadataApplyResult> {
  return invoke<MetadataApplyResult>("apply_metadata_plan", { planId, selectedRomIds });
}

export async function getRomMetadata(
  root: string,
  systemId: string,
  romId: string,
): Promise<RomMetadataInfo> {
  return invoke<RomMetadataInfo>("get_rom_metadata", { root, systemId, romId });
}

export async function getRomImage(
  root: string,
  systemId: string,
  romId: string,
  field: string,
): Promise<string | null> {
  return invoke<string | null>("get_rom_image", {
    root,
    systemId,
    romId,
    field,
  });
}

// ---------------------------------------------------------------------------
// Phase 3: Add ROMs planning and operation queue commands.
// Tauri maps camelCase JS argument keys to snake_case Rust parameters.
// ---------------------------------------------------------------------------

export async function chooseRomFiles(): Promise<string[]> {
  const selected: string | string[] | null = await open({
    multiple: true,
    directory: false,
    title: "Add ROMs",
  });
  if (selected === null) return [];
  if (Array.isArray(selected)) return selected;
  return selected ? [selected] : [];
}

export async function planAddRom(
  root: string,
  sourcePaths: string[],
  systemOverrides?: Record<string, string>,
): Promise<AddPlan> {
  return invoke<AddPlan>("plan_add_roms", {
    root,
    sourcePaths,
    systemOverrides: systemOverrides ?? null,
  });
}

export async function startAddOperation(
  planId: string,
  decisions: AddItemDecision[],
): Promise<QueueJob> {
  return invoke<QueueJob>("start_add_operation", { planId, decisions });
}

export async function getQueueSnapshot(): Promise<QueueSnapshot> {
  return invoke<QueueSnapshot>("get_queue_snapshot");
}

export async function cancelQueueOperation(
  operationId: string,
): Promise<QueueSnapshot> {
  return invoke<QueueSnapshot>("cancel_queue_operation", {
    operationId,
  });
}

export async function removeQueueOperation(
  operationId: string,
): Promise<QueueSnapshot> {
  return invoke<QueueSnapshot>("remove_queue_operation", {
    operationId,
  });
}

export async function dismissFinishedOperation(
  operationId: string,
): Promise<QueueSnapshot> {
  return invoke<QueueSnapshot>("dismiss_finished_operation", {
    operationId,
  });
}

// ---------------------------------------------------------------------------
// Phase 4: Trash, restore, permanent delete, undo and history commands.
// Tauri maps camelCase JS argument keys to snake_case Rust parameters.
// ---------------------------------------------------------------------------

export async function planTrash(root: string, romIds: string[]): Promise<TrashPlan> {
  return invoke<TrashPlan>("plan_trash", { root, romIds });
}

export async function startTrashOperation(planId: string): Promise<QueueJob> {
  return invoke<QueueJob>("start_trash_operation", { planId });
}

export async function getTrashSnapshot(root: string): Promise<TrashSnapshot> {
  return invoke<TrashSnapshot>("get_trash_snapshot", { root });
}

export async function planRestore(root: string, trashIds: string[]): Promise<RestorePlan> {
  return invoke<RestorePlan>("plan_restore", { root, trashIds });
}

export async function startRestoreOperation(planId: string): Promise<QueueJob> {
  return invoke<QueueJob>("start_restore_operation", { planId });
}

export async function planDeleteTrash(
  root: string,
  trashIds: string[],
  emptyTrash: boolean,
): Promise<DeleteTrashPlan> {
  return invoke<DeleteTrashPlan>("plan_delete_trash", { root, trashIds, emptyTrash });
}

export async function startDeleteTrashOperation(planId: string): Promise<QueueJob> {
  return invoke<QueueJob>("start_delete_trash_operation", { planId });
}

export async function getHistorySnapshot(
  rootFilter?: string | null,
  limit?: number,
): Promise<HistorySnapshot> {
  return invoke<HistorySnapshot>("get_history_snapshot", {
    rootFilter: rootFilter ?? null,
    limit: limit ?? null,
  });
}

export async function planUndo(root: string, operationId: string): Promise<UndoPlan> {
  return invoke<UndoPlan>("plan_undo", { root, operationId });
}

export async function startUndoOperation(planId: string): Promise<QueueJob> {
  return invoke<QueueJob>("start_undo_operation", { planId });
}

export function errorMessage(error: unknown): string {
  if (typeof error === "string") {
    return error;
  }
  if (error instanceof Error) {
    return error.message || error.name || "Unknown error";
  }
  if (error && typeof error === "object") {
    const record = error as Record<string, unknown>;
    if (typeof record.message === "string") return record.message;
    if (typeof record.toString === "function") {
      try {
        return record.toString();
      } catch {
        // ignore
      }
    }
    try {
      return JSON.stringify(error);
    } catch {
      return "Unknown error";
    }
  }
  return "Unknown error";
}

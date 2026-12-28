// API layer — wraps Tauri commands and normalizes errors.

import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  AppSettings,
  LaunchBoxStatus,
  LibraryInventory,
  LogLevel,
  LogSnapshot,
  MetadataApplyResult,
  MetadataPlan,
  RomMetadataInfo,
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

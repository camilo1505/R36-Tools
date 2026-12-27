// API layer — wraps Tauri commands and normalizes errors.

import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  AppSettings,
  ConnectionTestResult,
  LibraryInventory,
  LogLevel,
  LogSnapshot,
  MetadataApplyResult,
  MetadataPlan,
  RomMetadataInfo,
  SaveCredentialsInput,
  ScreenScraperStatus,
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
// Phase 2: ScreenScraper credentials, cache and metadata commands.
// Tauri maps camelCase JS argument keys to snake_case Rust parameters.
// Password values are passed straight through and never logged here.
// ---------------------------------------------------------------------------

export async function getScreenscraperStatus(): Promise<ScreenScraperStatus> {
  return invoke<ScreenScraperStatus>("get_screenscraper_status");
}

export async function saveScreenscraperCredentials(
  input: SaveCredentialsInput,
): Promise<ScreenScraperStatus> {
  return invoke<ScreenScraperStatus>("save_screenscraper_credentials", {
    username: input.username,
    password: input.password,
    developerId: input.developer_id ?? null,
    developerPassword: input.developer_password ?? null,
  });
}

export async function clearScreenscraperCredentials(): Promise<ScreenScraperStatus> {
  return invoke<ScreenScraperStatus>("clear_screenscraper_credentials");
}

export async function testScreenscraperConnection(): Promise<ConnectionTestResult> {
  return invoke<ConnectionTestResult>("test_screenscraper_connection");
}

export async function clearScreenscraperCache(): Promise<ScreenScraperStatus> {
  return invoke<ScreenScraperStatus>("clear_screenscraper_cache");
}

export async function planMetadata(
  root: string,
  systemId: string,
  romIds: string[],
  refresh = false,
): Promise<MetadataPlan> {
  return invoke<MetadataPlan>("plan_metadata", { root, systemId, romIds, refresh });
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

// Formatting utilities for display values.

import type { RomFormat } from "./types";

const MONTHS = [
  "Jan",
  "Feb",
  "Mar",
  "Apr",
  "May",
  "Jun",
  "Jul",
  "Aug",
  "Sep",
  "Oct",
  "Nov",
  "Dec",
];

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${bytes}\u00a0B`;
  const units = ["KB", "MB", "GB", "TB", "PB"];
  let value = bytes / 1024;
  let unitIndex = 0;
  while (value >= 1024 && unitIndex < units.length - 1) {
    value /= 1024;
    unitIndex++;
  }
  return `${value.toFixed(1)}\u00a0${units[unitIndex]}`;
}

export function formatBytesCompact(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${bytes}\u00a0B`;
  const units = ["KB", "MB", "GB", "TB", "PB"];
  let value = bytes / 1024;
  let unitIndex = 0;
  while (value >= 1024 && unitIndex < units.length - 1) {
    value /= 1024;
    unitIndex++;
  }
  if (value < 10) {
    return `${value.toFixed(1)}\u00a0${units[unitIndex]}`;
  }
  return `${Math.round(value).toLocaleString("en-US")}\u00a0${units[unitIndex]}`;
}

export function formatCount(count: number): string {
  if (!Number.isFinite(count) || count < 0) return "0";
  return count.toLocaleString("en-US");
}

export function formatDateTime(iso: string): string {
  if (!iso) return "";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  const day = String(date.getDate()).padStart(2, "0");
  const month = MONTHS[date.getMonth()];
  const year = date.getFullYear();
  const hours = String(date.getHours()).padStart(2, "0");
  const minutes = String(date.getMinutes()).padStart(2, "0");
  return `${day} ${month} ${year} · ${hours}:${minutes}`;
}

export function formatClock(iso: string): string {
  if (!iso) return "";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  const hours = String(date.getHours()).padStart(2, "0");
  const minutes = String(date.getMinutes()).padStart(2, "0");
  const seconds = String(date.getSeconds()).padStart(2, "0");
  return `${hours}:${minutes}:${seconds}`;
}

const FORMAT_LABELS: Record<RomFormat, string> = {
  single_file: "Single file",
  cue_bin: "CUE/BIN",
  gdi: "GDI",
  m3u: "M3U",
  chd: "CHD",
  iso: "ISO",
  cso: "CSO",
  pbp: "PBP",
};

export function formatFormatLabel(format: RomFormat): string {
  return FORMAT_LABELS[format] ?? format;
}

/**
 * Compact format label for table cells. For single_file, returns the file extension
 * (e.g., ".zip") or "File" as fallback. For other formats, returns the friendly label.
 */
export function formatFormatCompact(
  format: RomFormat,
  primaryPath?: string,
): string {
  if (format === "single_file") {
    if (primaryPath) {
      const ext = fileExtension(primaryPath);
      if (ext) return `.${ext.toLowerCase()}`;
    }
    return "File";
  }
  return formatFormatLabel(format);
}

export function fileExtension(path: string): string {
  if (!path) return "";
  const lastDot = path.lastIndexOf(".");
  const lastSep = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  if (lastDot < 0 || lastDot < lastSep) return "";
  return path.slice(lastDot + 1);
}

export function formatSystemTag(systemId: string): string {
  return systemId.toUpperCase();
}

/** Formats a gamelist release date (YYYYMMDDTHHMMSS / ISO) as "23 Jun 2003". */
export function formatReleaseDate(value: string): string {
  const trimmed = value.trim();
  if (!trimmed) return "";
  const yearOnly = /^(\d{4})$/.exec(trimmed);
  if (yearOnly) return yearOnly[1];
  const match =
    /^(\d{4})(\d{2})(\d{2})(?:[T\s].*)?$/.exec(trimmed) ??
    /^(\d{4})-(\d{2})-(\d{2})(?:[T\s].*)?$/.exec(trimmed);
  if (!match) return trimmed;
  const year = Number(match[1]);
  const month = Number(match[2]);
  const day = Number(match[3]);
  if (month < 1 || month > 12 || day < 1 || day > 31) return trimmed;
  // Our metadata writes YYYY0101T000000 when only a release year is known.
  if (month === 1 && day === 1) return String(year);
  return `${String(day).padStart(2, "0")} ${MONTHS[month - 1]} ${year}`;
}

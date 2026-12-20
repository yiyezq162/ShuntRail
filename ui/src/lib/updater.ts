import { Channel, invoke, isTauri } from "@tauri-apps/api/core";

export const APP_CURRENT_VERSION = "0.1.0";
export const GITHUB_RELEASES_API_URL =
  "https://api.github.com/repos/yiyezq162/ShuntRail/releases/latest";
export const GITHUB_RELEASES_PAGE_URL =
  "https://github.com/yiyezq162/ShuntRail/releases/latest";

export type AppUpdateStage =
  | "idle"
  | "checking"
  | "downloading"
  | "installing"
  | "restarting"
  | "done"
  | "error";

export interface AppUpdateInfo {
  current_version: string;
  latest_version: string;
  has_update: boolean;
  release_url: string;
  download_url: string | null;
  asset_name: string | null;
  release_notes: string | null;
  published_at: string | null;
  supports_in_app_install?: boolean;
}

export interface AppUpdateProgress {
  stage: AppUpdateStage;
  downloaded_bytes: number;
  total_bytes: number | null;
  percent: number | null;
  message: string;
}

interface ParsedSemver {
  major: number;
  minor: number;
  patch: number;
  prerelease: string | null;
}

function parseSemver(raw: string): ParsedSemver | null {
  if (typeof raw !== "string") return null;
  const cleaned = raw.trim().replace(/^v/i, "");
  const match = /^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$/.exec(
    cleaned,
  );
  if (!match) return null;
  const major = Number(match[1]);
  const minor = Number(match[2]);
  const patch = Number(match[3]);
  if (
    !Number.isSafeInteger(major) ||
    !Number.isSafeInteger(minor) ||
    !Number.isSafeInteger(patch)
  ) {
    return null;
  }
  return {
    major,
    minor,
    patch,
    prerelease: match[4] ?? null,
  };
}

/**
 * Returns > 0 if `latest` is newer than `current`, 0 if equal, < 0 otherwise.
 */
export function compareSemver(current: string, latest: string): number {
  const cur = parseSemver(current);
  const nxt = parseSemver(latest);
  if (!cur || !nxt) return 0;
  if (nxt.major !== cur.major) return nxt.major > cur.major ? 1 : -1;
  if (nxt.minor !== cur.minor) return nxt.minor > cur.minor ? 1 : -1;
  if (nxt.patch !== cur.patch) return nxt.patch > cur.patch ? 1 : -1;
  if (cur.prerelease === nxt.prerelease) return 0;
  // Stable release is newer than prerelease of same x.y.z
  if (cur.prerelease && !nxt.prerelease) return 1;
  if (!cur.prerelease && nxt.prerelease) return -1;
  return (nxt.prerelease ?? "").localeCompare(cur.prerelease ?? "");
}

export interface GitHubReleaseAsset {
  name?: string;
  browser_download_url?: string;
}

export function selectPlatformReleaseAsset(
  assets: ReadonlyArray<GitHubReleaseAsset>,
  platformHint?: string | null,
): { name: string; url: string } | null {
  if (!Array.isArray(assets) || assets.length === 0) return null;
  const hint = (
    platformHint ??
    (typeof navigator !== "undefined" ? navigator.userAgent : "")
  ).toLowerCase();

  const patterns: RegExp[] = hint.includes("mac") || hint.includes("darwin")
    ? [/\.dmg$/i, /\.app\.tar\.gz$/i, /macos|darwin/i]
    : hint.includes("win")
      ? [/setup\.exe$/i, /\.msi$/i, /\.exe$/i, /windows/i]
      : [/\.appimage$/i, /\.deb$/i, /\.rpm$/i, /linux/i];

  for (const pattern of patterns) {
    const found = assets.find(
      (asset) =>
        typeof asset?.name === "string" &&
        typeof asset?.browser_download_url === "string" &&
        asset.browser_download_url.startsWith("https://") &&
        pattern.test(asset.name),
    );
    if (found?.name && found.browser_download_url) {
      return { name: found.name, url: found.browser_download_url };
    }
  }
  return null;
}

function normalizeUpdateInfo(raw: unknown): AppUpdateInfo | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  const currentVersion =
    typeof obj.current_version === "string" && obj.current_version.trim()
      ? obj.current_version.trim()
      : APP_CURRENT_VERSION;
  const latestVersion =
    typeof obj.latest_version === "string" && obj.latest_version.trim()
      ? obj.latest_version.trim()
      : currentVersion;
  const releaseUrl =
    typeof obj.release_url === "string" &&
    obj.release_url.startsWith("https://")
      ? obj.release_url
      : GITHUB_RELEASES_PAGE_URL;
  const downloadUrl =
    typeof obj.download_url === "string" &&
    obj.download_url.startsWith("https://")
      ? obj.download_url
      : null;
  const hasUpdate =
    obj.has_update === true && compareSemver(currentVersion, latestVersion) > 0;

  return {
    current_version: currentVersion,
    latest_version: latestVersion,
    has_update: hasUpdate,
    release_url: releaseUrl,
    download_url: downloadUrl,
    asset_name:
      typeof obj.asset_name === "string" && obj.asset_name.trim()
        ? obj.asset_name.trim()
        : null,
    release_notes:
      typeof obj.release_notes === "string" && obj.release_notes.trim()
        ? obj.release_notes.trim()
        : null,
    published_at:
      typeof obj.published_at === "string" && obj.published_at.trim()
        ? obj.published_at.trim()
        : null,
    supports_in_app_install: obj.supports_in_app_install !== false,
  };
}

function isCommandUnavailableError(error: unknown): boolean {
  const text =
    error instanceof Error
      ? error.message
      : typeof error === "string"
        ? error
        : "";
  return /unknown command|not found|not allowed|Unexpected IPC/i.test(text);
}

async function fetchLatestFromGitHub(
  platformHint?: string | null,
): Promise<AppUpdateInfo> {
  if (typeof fetch !== "function") {
    throw new Error("当前环境不支持网络检查更新");
  }
  const controller = new AbortController();
  const timeoutId = setTimeout(() => controller.abort(), 6000);
  try {
    const response = await fetch(GITHUB_RELEASES_API_URL, {
      headers: { Accept: "application/vnd.github+json" },
      signal: controller.signal,
    });
    if (!response.ok) {
      throw new Error(`GitHub Releases 返回 HTTP ${response.status}`);
    }
    const payload = (await response.json()) as Record<string, unknown>;
    const tagName =
      typeof payload.tag_name === "string" ? payload.tag_name.trim() : "";
    const latestVersion = tagName.replace(/^v/i, "") || APP_CURRENT_VERSION;
    const htmlUrl =
      typeof payload.html_url === "string" &&
      payload.html_url.startsWith("https://")
        ? payload.html_url
        : GITHUB_RELEASES_PAGE_URL;
    const assets = Array.isArray(payload.assets)
      ? (payload.assets as GitHubReleaseAsset[])
      : [];
    const matched = selectPlatformReleaseAsset(assets, platformHint);
    const hasUpdate = compareSemver(APP_CURRENT_VERSION, latestVersion) > 0;
    return {
      current_version: APP_CURRENT_VERSION,
      latest_version: latestVersion,
      has_update: hasUpdate,
      release_url: htmlUrl,
      download_url: matched?.url ?? null,
      asset_name: matched?.name ?? null,
      release_notes:
        typeof payload.body === "string" && payload.body.trim()
          ? payload.body.trim()
          : null,
      published_at:
        typeof payload.published_at === "string" ? payload.published_at : null,
      supports_in_app_install: false,
    };
  } finally {
    clearTimeout(timeoutId);
  }
}

export async function ipcCheckAppUpdate(
  platformHint?: string | null,
): Promise<AppUpdateInfo> {
  if (isTauri()) {
    try {
      const raw = await invoke<AppUpdateInfo>("check_app_update");
      const normalized = normalizeUpdateInfo(raw);
      if (normalized) return normalized;
    } catch (error) {
      if (!isCommandUnavailableError(error)) {
        throw error;
      }
    }
  }
  return fetchLatestFromGitHub(platformHint);
}

export async function ipcDownloadAndInstallUpdate(
  onProgress: (progress: AppUpdateProgress) => void,
): Promise<void> {
  if (!isTauri()) {
    throw new Error("当前为浏览器预览环境，请前往 GitHub Releases 手动下载更新");
  }
  const channel = new Channel<AppUpdateProgress>();
  channel.onmessage = (progress) => {
    if (!progress || typeof progress !== "object") return;
    onProgress({
      stage: progress.stage ?? "downloading",
      downloaded_bytes:
        typeof progress.downloaded_bytes === "number" &&
        Number.isFinite(progress.downloaded_bytes)
          ? Math.max(0, progress.downloaded_bytes)
          : 0,
      total_bytes:
        typeof progress.total_bytes === "number" &&
        Number.isFinite(progress.total_bytes) &&
        progress.total_bytes > 0
          ? progress.total_bytes
          : null,
      percent:
        typeof progress.percent === "number" &&
        Number.isFinite(progress.percent)
          ? Math.max(0, Math.min(100, Math.round(progress.percent)))
          : null,
      message:
        typeof progress.message === "string" && progress.message.trim()
          ? progress.message
          : "正在更新…",
    });
  };
  await invoke<null>("download_and_install_update", { onProgress: channel });
}

export function formatBytesCompact(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

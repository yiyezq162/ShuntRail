use std::{
    cmp::Ordering,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, ipc::Channel};
use tokio::io::AsyncWriteExt;
use url::Url;

const GITHUB_API_URL: &str = "https://api.github.com/repos/yiyezq162/ShuntRail/releases/latest";
const MAX_API_BYTES: u64 = 2 * 1024 * 1024;
const MAX_DOWNLOAD_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_RELEASE_NOTES_CHARS: usize = 64 * 1024;

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub struct AppUpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_url: String,
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    pub release_notes: Option<String>,
    pub published_at: Option<String>,
    pub supports_in_app_install: bool,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub struct AppUpdateProgress {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
    pub message: String,
}

#[derive(Clone, Debug, Deserialize)]
struct GithubRelease {
    tag_name: Option<String>,
    html_url: Option<String>,
    body: Option<String>,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GithubReleaseAsset>,
}

#[derive(Clone, Debug, Deserialize)]
struct GithubReleaseAsset {
    name: Option<String>,
    browser_download_url: Option<String>,
}

#[derive(Clone, Debug)]
struct SelectedAsset {
    name: String,
    url: String,
    extension: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UpdatePlatform {
    Macos,
    Windows,
    Linux,
    Unsupported,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ParsedVersion {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<PreReleaseIdentifier>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum PreReleaseIdentifier {
    Numeric(u64),
    Text(String),
}

fn current_platform() -> UpdatePlatform {
    match std::env::consts::OS {
        "macos" => UpdatePlatform::Macos,
        "windows" => UpdatePlatform::Windows,
        "linux" => UpdatePlatform::Linux,
        _ => UpdatePlatform::Unsupported,
    }
}

fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn is_secure_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
}

fn host_is(url: &Url, host: &str) -> bool {
    url.host_str()
        .is_some_and(|actual| actual.eq_ignore_ascii_case(host))
}

fn is_allowed_api_url(url: &Url) -> bool {
    is_secure_url(url)
        && host_is(url, "api.github.com")
        && url.path() == "/repos/yiyezq162/ShuntRail/releases/latest"
        && url.query().is_none()
        && url.fragment().is_none()
}

fn is_allowed_release_page_url(url: &Url) -> bool {
    is_secure_url(url)
        && host_is(url, "github.com")
        && url.path().starts_with("/yiyezq162/ShuntRail/releases/")
        && url.query().is_none()
        && url.fragment().is_none()
}

fn is_allowed_asset_url(url: &Url) -> bool {
    is_secure_url(url)
        && host_is(url, "github.com")
        && url
            .path()
            .starts_with("/yiyezq162/ShuntRail/releases/download/")
        && url
            .path_segments()
            .is_some_and(|segments| segments.count() >= 6)
        && url.query().is_none()
        && url.fragment().is_none()
}

fn is_allowed_cdn_url(url: &Url) -> bool {
    is_secure_url(url)
        && (host_is(url, "objects.githubusercontent.com")
            || host_is(url, "github-releases.githubusercontent.com"))
}

fn is_allowed_redirect_url(url: &Url) -> bool {
    is_allowed_api_url(url)
        || is_allowed_release_page_url(url)
        || is_allowed_asset_url(url)
        || is_allowed_cdn_url(url)
}

fn build_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(format!("ShuntRail/{}", current_version()))
        .https_only(true)
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("too many update redirects");
            }
            if is_allowed_redirect_url(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("update redirect outside allowlist")
            }
        }))
        .build()
        .map_err(|_| "无法初始化更新网络客户端".to_owned())
}

async fn read_response_limited(
    mut response: reqwest::Response,
    limit: u64,
) -> Result<Vec<u8>, String> {
    if response
        .content_length()
        .is_some_and(|length| length > limit)
    {
        return Err("更新服务响应过大".to_owned());
    }
    let mut bytes = Vec::new();
    let mut total = 0_u64;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "读取更新服务响应失败".to_owned())?
    {
        total = total
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| "更新服务响应大小无效".to_owned())?;
        if total > limit {
            return Err("更新服务响应过大".to_owned());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn fetch_latest_release(client: &reqwest::Client) -> Result<GithubRelease, String> {
    let api_url = Url::parse(GITHUB_API_URL).expect("static GitHub API URL");
    if !is_allowed_api_url(&api_url) {
        return Err("更新服务地址配置无效".to_owned());
    }
    let response = client
        .get(api_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| "无法连接 GitHub 更新服务".to_owned())?;
    if !response.status().is_success() {
        return Err(format!(
            "GitHub 更新服务返回 HTTP {}",
            response.status().as_u16()
        ));
    }
    let body = read_response_limited(response, MAX_API_BYTES).await?;
    serde_json::from_slice(&body).map_err(|_| "GitHub 更新响应格式无效".to_owned())
}

fn parse_version(raw: &str) -> Option<ParsedVersion> {
    let mut value = raw.trim();
    if let Some(stripped) = value.strip_prefix(['v', 'V']) {
        value = stripped;
    }
    value = value.split_once('+').map_or(value, |(base, _)| base);
    let (core, prerelease) = value
        .split_once('-')
        .map_or((value, None), |(core, prerelease)| (core, Some(prerelease)));
    let mut core_parts = core.split('.');
    let major = parse_version_number(core_parts.next()?)?;
    let minor = parse_version_number(core_parts.next()?)?;
    let patch = parse_version_number(core_parts.next()?)?;
    if core_parts.next().is_some() {
        return None;
    }
    let prerelease = match prerelease {
        None => Vec::new(),
        Some(value) if !value.is_empty() => value
            .split('.')
            .map(|identifier| {
                if identifier.is_empty()
                    || !identifier
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                {
                    return None;
                }
                if identifier.bytes().all(|byte| byte.is_ascii_digit()) {
                    if identifier.len() > 1 && identifier.starts_with('0') {
                        return None;
                    }
                    Some(PreReleaseIdentifier::Numeric(identifier.parse().ok()?))
                } else {
                    Some(PreReleaseIdentifier::Text(identifier.to_owned()))
                }
            })
            .collect::<Option<Vec<_>>>()?,
        Some(_) => return None,
    };
    Some(ParsedVersion {
        major,
        minor,
        patch,
        prerelease,
    })
}

fn parse_version_number(raw: &str) -> Option<u64> {
    if raw.is_empty() || (raw.len() > 1 && raw.starts_with('0')) {
        return None;
    }
    raw.parse().ok()
}

fn compare_versions(current: &str, latest: &str) -> Option<Ordering> {
    let current = parse_version(current)?;
    let latest = parse_version(latest)?;
    for (left, right) in [
        (current.major, latest.major),
        (current.minor, latest.minor),
        (current.patch, latest.patch),
    ] {
        match left.cmp(&right) {
            Ordering::Equal => {}
            ordering => return Some(ordering),
        }
    }
    match (current.prerelease.is_empty(), latest.prerelease.is_empty()) {
        (true, true) => Some(Ordering::Equal),
        (true, false) => Some(Ordering::Greater),
        (false, true) => Some(Ordering::Less),
        (false, false) => {
            for (left, right) in current.prerelease.iter().zip(&latest.prerelease) {
                let ordering = match (left, right) {
                    (PreReleaseIdentifier::Numeric(left), PreReleaseIdentifier::Numeric(right)) => {
                        left.cmp(right)
                    }
                    (PreReleaseIdentifier::Numeric(_), PreReleaseIdentifier::Text(_)) => {
                        Ordering::Less
                    }
                    (PreReleaseIdentifier::Text(_), PreReleaseIdentifier::Numeric(_)) => {
                        Ordering::Greater
                    }
                    (PreReleaseIdentifier::Text(left), PreReleaseIdentifier::Text(right)) => {
                        left.cmp(right)
                    }
                };
                if ordering != Ordering::Equal {
                    return Some(ordering);
                }
            }
            Some(current.prerelease.len().cmp(&latest.prerelease.len()))
        }
    }
}

fn safe_asset_name(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw == "."
        || raw == ".."
        || raw.contains('/')
        || raw.contains('\\')
        || raw.contains('\0')
    {
        return None;
    }
    let path = Path::new(raw);
    (path.file_name().and_then(|name| name.to_str()) == Some(raw)).then(|| raw.to_owned())
}

fn asset_extension(name: &str, platform: UpdatePlatform) -> Option<(&'static str, u8)> {
    let lower = name.to_ascii_lowercase();
    match platform {
        UpdatePlatform::Macos if lower.ends_with(".dmg") => Some(("dmg", 3)),
        UpdatePlatform::Windows if lower.ends_with(".msi") => Some(("msi", 3)),
        UpdatePlatform::Windows if lower.ends_with(".exe") => Some(("exe", 2)),
        UpdatePlatform::Linux if lower.ends_with(".appimage") => Some(("AppImage", 3)),
        UpdatePlatform::Linux if lower.ends_with(".deb") => Some(("deb", 2)),
        UpdatePlatform::Linux if lower.ends_with(".rpm") => Some(("rpm", 1)),
        _ => None,
    }
}

fn architecture_score(name: &str, arch: &str) -> Option<u8> {
    let lower = name.to_ascii_lowercase();
    let has_arm = lower.contains("aarch64") || lower.contains("arm64") || lower.contains("armv8");
    let has_x86 = lower.contains("x86_64")
        || lower.contains("amd64")
        || lower.contains("x64")
        || lower.contains("win64");
    let current_arm = matches!(arch, "aarch64" | "arm64" | "armv8");
    let current_x86 = matches!(arch, "x86_64" | "amd64" | "x64");
    if (current_arm && has_x86) || (current_x86 && has_arm) {
        return None;
    }
    if (current_arm && has_arm) || (current_x86 && has_x86) {
        Some(2)
    } else if !has_arm && !has_x86 {
        Some(1)
    } else {
        None
    }
}

fn select_platform_asset(
    assets: &[GithubReleaseAsset],
    platform: UpdatePlatform,
    arch: &str,
) -> Option<SelectedAsset> {
    let mut candidates = assets
        .iter()
        .filter_map(|asset| {
            let name = safe_asset_name(asset.name.as_deref()?)?;
            let url = Url::parse(asset.browser_download_url.as_deref()?).ok()?;
            if !is_allowed_asset_url(&url) {
                return None;
            }
            let (extension, extension_score) = asset_extension(&name, platform)?;
            let arch_score = architecture_score(&name, arch)?;
            Some((
                SelectedAsset {
                    name,
                    url: url.to_string(),
                    extension,
                },
                extension_score,
                arch_score,
            ))
        })
        .collect::<Vec<_>>();
    candidates.sort_by_key(|(_, extension_score, arch_score)| (*extension_score, *arch_score));
    candidates.pop().map(|(asset, _, _)| asset)
}

fn release_to_info(release: GithubRelease) -> Result<AppUpdateInfo, String> {
    let tag = release
        .tag_name
        .as_deref()
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .ok_or_else(|| "GitHub 更新版本号缺失".to_owned())?;
    let _latest = parse_version(tag).ok_or_else(|| "GitHub 更新版本号无效".to_owned())?;
    let latest_version = tag.strip_prefix(['v', 'V']).unwrap_or(tag).to_owned();
    let current = current_version();
    let has_update = matches!(compare_versions(current, tag), Some(Ordering::Less));
    let release_url = release
        .html_url
        .as_deref()
        .and_then(|url| Url::parse(url).ok())
        .filter(is_allowed_release_page_url)
        .map(|url| url.to_string())
        .ok_or_else(|| "GitHub 更新页面地址无效".to_owned())?;
    let asset = select_platform_asset(&release.assets, current_platform(), std::env::consts::ARCH);
    Ok(AppUpdateInfo {
        current_version: current.to_owned(),
        latest_version,
        has_update,
        release_url,
        download_url: asset.as_ref().map(|asset| asset.url.clone()),
        asset_name: asset.as_ref().map(|asset| asset.name.clone()),
        release_notes: release
            .body
            .map(|body| body.chars().take(MAX_RELEASE_NOTES_CHARS).collect()),
        published_at: release
            .published_at
            .map(|value| value.chars().take(128).collect()),
        supports_in_app_install: asset.is_some(),
    })
}

async fn send_progress(
    channel: &Channel<AppUpdateProgress>,
    stage: &str,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    percent: Option<u8>,
    message: impl Into<String>,
) -> Result<(), String> {
    channel
        .send(AppUpdateProgress {
            stage: stage.to_owned(),
            downloaded_bytes,
            total_bytes,
            percent,
            message: message.into(),
        })
        .map_err(|_| "更新进度通道已关闭".to_owned())
}

fn create_update_directory(root: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(root).map_err(|_| "无法创建应用更新缓存目录".to_owned())?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "系统时间无效".to_owned())?
        .as_nanos();
    for attempt in 0..16_u32 {
        let path = root.join(format!(
            "shuntrail-update-{}-{timestamp}-{attempt}",
            std::process::id()
        ));
        match fs::create_dir(&path) {
            Ok(()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
                        .map_err(|_| "无法保护应用更新缓存目录".to_owned())?;
                }
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err("无法创建应用更新缓存目录".to_owned()),
        }
    }
    Err("无法创建唯一应用更新缓存目录".to_owned())
}

async fn download_asset(
    app: &AppHandle,
    client: &reqwest::Client,
    asset: &SelectedAsset,
    channel: &Channel<AppUpdateProgress>,
) -> Result<PathBuf, String> {
    let root = app
        .path()
        .app_cache_dir()
        .map_err(|_| "无法定位应用更新缓存目录".to_owned())?;
    let directory = create_update_directory(&root)?;
    let part_path = directory.join("package.part");
    let final_path = directory.join(format!("package.{}", asset.extension));
    let result = async {
        let asset_url = Url::parse(&asset.url).map_err(|_| "更新资产地址无效".to_owned())?;
        if !is_allowed_asset_url(&asset_url) {
            return Err("更新资产地址不在允许范围内".to_owned());
        }
        let mut response = client
            .get(asset_url)
            .send()
            .await
            .map_err(|_| "无法下载更新包".to_owned())?;
        if !response.status().is_success() {
            return Err(format!(
                "更新包下载返回 HTTP {}",
                response.status().as_u16()
            ));
        }
        if !is_allowed_cdn_url(response.url()) && !is_allowed_asset_url(response.url()) {
            return Err("更新包下载地址不在允许范围内".to_owned());
        }
        let total_bytes = response.content_length();
        if total_bytes.is_some_and(|length| length > MAX_DOWNLOAD_BYTES) {
            return Err("更新包超过允许大小".to_owned());
        }
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part_path)
            .await
            .map_err(|_| "无法创建更新包缓存文件".to_owned())?;
        let mut downloaded_bytes = 0_u64;
        send_progress(
            channel,
            "downloading",
            0,
            total_bytes,
            Some(0),
            "正在下载更新包",
        )
        .await?;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "下载更新包时网络中断".to_owned())?
        {
            downloaded_bytes = downloaded_bytes
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| "更新包大小无效".to_owned())?;
            if downloaded_bytes > MAX_DOWNLOAD_BYTES {
                return Err("更新包超过允许大小".to_owned());
            }
            file.write_all(&chunk)
                .await
                .map_err(|_| "无法写入更新包缓存文件".to_owned())?;
            let percent = total_bytes.map(|total| {
                downloaded_bytes
                    .saturating_mul(100)
                    .checked_div(total)
                    .unwrap_or(100)
                    .min(100) as u8
            });
            send_progress(
                channel,
                "downloading",
                downloaded_bytes,
                total_bytes,
                percent,
                "正在下载更新包",
            )
            .await?;
        }
        file.flush()
            .await
            .map_err(|_| "无法完成更新包写入".to_owned())?;
        drop(file);
        tokio::fs::rename(&part_path, &final_path)
            .await
            .map_err(|_| "无法准备更新包安装文件".to_owned())?;
        Ok(final_path)
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_dir_all(&directory).await;
    }
    result
}

fn open_installer(path: &Path, extension: &str) -> Result<(), String> {
    if !path.is_file() {
        return Err("更新包文件不存在".to_owned());
    }
    let mut command = match (current_platform(), extension) {
        (UpdatePlatform::Macos, "dmg") => Command::new("/usr/bin/open"),
        (UpdatePlatform::Windows, "msi" | "exe") => Command::new("explorer.exe"),
        (UpdatePlatform::Linux, "AppImage" | "deb" | "rpm") => Command::new("xdg-open"),
        _ => {
            return Err(
                "当前平台没有安全的更新包打开方式，请前往 GitHub Releases 手动安装".to_owned(),
            );
        }
    };
    command
        .arg(path)
        .spawn()
        .map_err(|_| "无法打开系统安装器，请前往 GitHub Releases 手动安装".to_owned())?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn check_app_update() -> Result<AppUpdateInfo, String> {
    let client = build_client()?;
    let release = fetch_latest_release(&client).await?;
    release_to_info(release)
}

#[tauri::command]
#[specta::specta]
pub async fn download_and_install_update(
    app: AppHandle,
    on_progress: Channel<AppUpdateProgress>,
) -> Result<(), String> {
    send_progress(&on_progress, "checking", 0, None, None, "正在检查最新版本").await?;
    let client = build_client()?;
    let release = fetch_latest_release(&client).await?;
    let info = release_to_info(release.clone())?;
    if !info.has_update {
        let message = "当前已经是最新版本";
        let _ = send_progress(&on_progress, "done", 0, None, Some(100), message).await;
        return Err(message.to_owned());
    }
    let asset = select_platform_asset(&release.assets, current_platform(), std::env::consts::ARCH)
        .ok_or_else(|| {
            "当前平台没有可安全安装的更新包，请前往 GitHub Releases 手动下载".to_owned()
        })?;
    let package = download_asset(&app, &client, &asset, &on_progress).await?;
    send_progress(
        &on_progress,
        "installing",
        0,
        None,
        None,
        "更新包已下载，正在打开系统安装器",
    )
    .await?;
    if let Err(error) = open_installer(&package, asset.extension) {
        let _ = send_progress(&on_progress, "error", 0, None, None, &error).await;
        return Err(error);
    }
    send_progress(
        &on_progress,
        "done",
        0,
        None,
        Some(100),
        "更新包已下载并打开，请按系统提示完成安装",
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_allowlist_is_https_and_host_scoped() {
        assert!(is_allowed_api_url(&Url::parse(GITHUB_API_URL).unwrap()));
        assert!(is_allowed_release_page_url(
            &Url::parse("https://github.com/yiyezq162/ShuntRail/releases/latest").unwrap()
        ));
        assert!(is_allowed_asset_url(&Url::parse(
            "https://github.com/yiyezq162/ShuntRail/releases/download/v0.1.1/ShuntRail-x86_64.AppImage"
        )
        .unwrap()));
        assert!(is_allowed_cdn_url(&Url::parse(
            "https://objects.githubusercontent.com/github-production-release-asset/foo?token=redacted"
        )
        .unwrap()));
        assert!(!is_allowed_api_url(
            &Url::parse("http://api.github.com/repos/yiyezq162/ShuntRail/releases/latest").unwrap()
        ));
        assert!(!is_allowed_asset_url(
            &Url::parse(
                "https://evil.example/yiyezq162/ShuntRail/releases/download/v0.1.1/file.AppImage"
            )
            .unwrap()
        ));
    }

    #[test]
    fn versions_follow_semver_prerelease_order() {
        assert_eq!(compare_versions("0.1.0", "0.1.1"), Some(Ordering::Less));
        assert_eq!(compare_versions("0.2.0", "0.1.9"), Some(Ordering::Greater));
        assert_eq!(compare_versions("v0.1.0", "0.1.0"), Some(Ordering::Equal));
        assert_eq!(
            compare_versions("0.1.0-beta.2", "0.1.0-beta.10"),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare_versions("0.1.0-rc.1", "0.1.0"),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare_versions("0.1.0", "0.1.0-beta.1"),
            Some(Ordering::Greater)
        );
        assert_eq!(compare_versions("bad", "0.1.1"), None);
    }

    #[test]
    fn release_info_does_not_report_a_downgrade_as_an_update() {
        let info = release_to_info(GithubRelease {
            tag_name: Some("v0.0.9".into()),
            html_url: Some("https://github.com/yiyezq162/ShuntRail/releases/tag/v0.0.9".into()),
            body: None,
            published_at: None,
            assets: Vec::new(),
        })
        .unwrap();
        assert!(!info.has_update);
    }

    #[test]
    fn asset_selection_rejects_paths_and_scripts() {
        let assets = vec![
            GithubReleaseAsset {
                name: Some("../evil.AppImage".into()),
                browser_download_url: Some("https://github.com/yiyezq162/ShuntRail/releases/download/v0.1.1/evil.AppImage".into()),
            },
            GithubReleaseAsset {
                name: Some("ShuntRail-x86_64.sh".into()),
                browser_download_url: Some("https://github.com/yiyezq162/ShuntRail/releases/download/v0.1.1/ShuntRail-x86_64.sh".into()),
            },
            GithubReleaseAsset {
                name: Some("ShuntRail-x86_64.AppImage".into()),
                browser_download_url: Some("https://github.com/yiyezq162/ShuntRail/releases/download/v0.1.1/ShuntRail-x86_64.AppImage".into()),
            },
        ];
        let selected = select_platform_asset(&assets, UpdatePlatform::Linux, "x86_64").unwrap();
        assert_eq!(selected.name, "ShuntRail-x86_64.AppImage");
        assert_eq!(selected.extension, "AppImage");
    }
}

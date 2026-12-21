use audio_engine::UpdateConfig;
use serde::Deserialize;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const ASSET_EXE_NAME: &str = "voicetalk-router.exe";
const MIN_VALID_EXE_BYTES: u64 = 500_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Downloading {
        version: String,
        downloaded: u64,
        total: Option<u64>,
    },
    ReadyToRestart {
        version: String,
        staged_path: PathBuf,
    },
    AuthRequired,
    Failed(String),
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    url: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

pub struct AutoUpdater {
    state: Arc<Mutex<UpdateState>>,
}

impl AutoUpdater {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(UpdateState::Idle)),
        }
    }

    pub fn state(&self) -> UpdateState {
        self.state
            .lock()
            .map(|g| g.clone())
            .unwrap_or(UpdateState::Idle)
    }

    /// Starts a non-blocking background update check + download (never touches audio threads).
    pub fn check_in_background(&self, cfg: UpdateConfig) {
        if !cfg.enabled || cfg.repo.trim().is_empty() {
            return;
        }

        {
            let Ok(mut guard) = self.state.lock() else {
                return;
            };
            if matches!(
                *guard,
                UpdateState::Checking
                    | UpdateState::Downloading { .. }
                    | UpdateState::ReadyToRestart { .. }
            ) {
                return;
            }
            *guard = UpdateState::Checking;
        }

        let state_arc = Arc::clone(&self.state);
        thread::Builder::new()
            .name("voicetalk-updater".to_string())
            .spawn(move || {
                let outcome = run_check_and_download(&cfg, &state_arc);
                if let Ok(mut guard) = state_arc.lock() {
                    *guard = outcome;
                }
            })
            .ok();
    }
}

/// Removes any leftover `.exe.old` binary created during a previous self-update.
pub fn cleanup_old_binary() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let old = backup_exe_path(&exe);
    if !old.exists() {
        return;
    }
    for _ in 0..5 {
        if fs::remove_file(&old).is_ok() {
            tracing::info!("Cleaned up previous binary backup: {}", old.display());
            return;
        }
        thread::sleep(Duration::from_millis(150));
    }
}

/// Atomically replaces the currently running `.exe` on Windows and spawns the updated binary.
/// Windows permits renaming a running executable, avoiding any external batch script or console flash.
pub fn apply_staged_update_and_restart(staged_path: &Path) -> Result<(), String> {
    validate_pe_binary(staged_path)?;

    let current_exe =
        std::env::current_exe().map_err(|e| format!("현재 실행 파일 경로 확인 실패: {e}"))?;
    let backup = backup_exe_path(&current_exe);

    if backup.exists() {
        let _ = fs::remove_file(&backup);
    }

    fs::rename(&current_exe, &backup)
        .map_err(|e| format!("기존 실행 파일 백업 실패 ({}): {e}", backup.display()))?;

    if let Err(move_err) = move_or_copy(staged_path, &current_exe) {
        let _ = fs::rename(&backup, &current_exe);
        return Err(format!("새 버전 교체 실패: {move_err}"));
    }

    if let Err(spawn_err) = Command::new(&current_exe).spawn() {
        let _ = fs::remove_file(&current_exe);
        let _ = fs::rename(&backup, &current_exe);
        return Err(format!("새 버전 실행 실패: {spawn_err}"));
    }

    Ok(())
}

fn backup_exe_path(exe: &Path) -> PathBuf {
    let mut name = exe.as_os_str().to_os_string();
    name.push(".old");
    PathBuf::from(name)
}

fn staged_exe_path(exe: &Path) -> PathBuf {
    let mut name = exe.as_os_str().to_os_string();
    name.push(".new");
    PathBuf::from(name)
}

fn move_or_copy(src: &Path, dst: &Path) -> std::io::Result<()> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            fs::copy(src, dst)?;
            let _ = fs::remove_file(src);
            Ok(())
        }
    }
}

fn effective_token(cfg: &UpdateConfig) -> Option<String> {
    cfg.github_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            std::env::var("VOICETALK_GITHUB_TOKEN")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
}

/// Extracts the release tag (e.g. `v0.1.5`) from GitHub's `/releases/latest` 302 Location header.
pub fn parse_tag_from_redirect_location(location: &str) -> Option<String> {
    let trimmed = location.trim().trim_end_matches('/');
    let (_, tag) = trimmed.rsplit_once("/tag/")?;
    let clean = tag.split(['?', '#']).next()?.trim();
    if clean.is_empty() {
        None
    } else {
        Some(clean.to_string())
    }
}

fn run_check_and_download(cfg: &UpdateConfig, state: &Arc<Mutex<UpdateState>>) -> UpdateState {
    let repo = cfg.repo.trim();
    let token = effective_token(cfg);

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(6))
        .timeout_read(Duration::from_secs(60))
        .build();

    // If a private token is configured, use authenticated GitHub API;
    // otherwise use rate-limit-free `github.com/{repo}/releases/latest` 302 redirect!
    let (tag_name, download_url, api_asset_url, expected_size) = if let Some(ref tok) = token {
        let url = format!("https://api.github.com/repos/{repo}/releases/latest");
        let release: GithubRelease = match agent
            .get(&url)
            .set("User-Agent", &format!("voicetalk-router/{CURRENT_VERSION}"))
            .set("Accept", "application/vnd.github+json")
            .set("Authorization", &format!("Bearer {tok}"))
            .call()
        {
            Ok(resp) => match resp.into_json() {
                Ok(r) => r,
                Err(e) => return UpdateState::Failed(format!("릴리즈 정보 파싱 실패: {e}")),
            },
            Err(ureq::Error::Status(401 | 403 | 404, _)) => return UpdateState::AuthRequired,
            Err(e) => return UpdateState::Failed(format!("업데이트 확인 실패: {e}")),
        };

        if !is_newer_version(&release.tag_name, CURRENT_VERSION) {
            return UpdateState::UpToDate;
        }
        let Some(asset) = find_exe_asset(&release) else {
            return UpdateState::Failed(format!(
                "{} 릴리즈에 {} 파일이 없습니다",
                release.tag_name, ASSET_EXE_NAME
            ));
        };
        (
            release.tag_name.clone(),
            asset.browser_download_url.clone(),
            Some(asset.url.clone()),
            (asset.size > 0).then_some(asset.size),
        )
    } else {
        // Rate-limit-free public release check via HTTP 302 redirect
        let latest_url = format!("https://github.com/{repo}/releases/latest");
        let no_redir_agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_secs(6))
            .timeout_read(Duration::from_secs(15))
            .build();

        let tag = match no_redir_agent
            .get(&latest_url)
            .set("User-Agent", &format!("voicetalk-router/{CURRENT_VERSION}"))
            .call()
        {
            Ok(resp) if (300..400).contains(&resp.status()) => {
                match resp.header("location").and_then(parse_tag_from_redirect_location) {
                    Some(t) => t,
                    None => return UpdateState::UpToDate,
                }
            }
            Ok(_) => return UpdateState::UpToDate,
            Err(ureq::Error::Status(401 | 403 | 404, _)) => return UpdateState::AuthRequired,
            Err(e) => {
                tracing::debug!("Auto-update check failed: {e}");
                return UpdateState::Failed(format!("업데이트 확인 실패: {e}"));
            }
        };

        if !is_newer_version(&tag, CURRENT_VERSION) {
            return UpdateState::UpToDate;
        }

        let direct_url =
            format!("https://github.com/{repo}/releases/download/{tag}/{ASSET_EXE_NAME}");
        (tag, direct_url, None, None)
    };

    let current_exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return UpdateState::Failed(format!("실행 경로 확인 실패: {e}")),
    };
    let staged = staged_exe_path(&current_exe);

    if let Ok(mut g) = state.lock() {
        *g = UpdateState::Downloading {
            version: tag_name.clone(),
            downloaded: 0,
            total: expected_size,
        };
    }

    let download_resp = if let (Some(ref tok), Some(ref api_url)) = (&token, &api_asset_url) {
        let no_redir_agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_secs(6))
            .timeout_read(Duration::from_secs(60))
            .build();

        match no_redir_agent
            .get(api_url)
            .set("User-Agent", &format!("voicetalk-router/{CURRENT_VERSION}"))
            .set("Accept", "application/octet-stream")
            .set("Authorization", &format!("Bearer {tok}"))
            .call()
        {
            Ok(resp) if (300..400).contains(&resp.status()) => {
                if let Some(loc) = resp.header("location") {
                    agent
                        .get(loc)
                        .set("User-Agent", &format!("voicetalk-router/{CURRENT_VERSION}"))
                        .call()
                } else {
                    return UpdateState::Failed("다운로드 리다이렉트 헤더 없음".to_string());
                }
            }
            other => other,
        }
    } else {
        agent
            .get(&download_url)
            .set("User-Agent", &format!("voicetalk-router/{CURRENT_VERSION}"))
            .call()
    };

    let resp = match download_resp {
        Ok(r) => r,
        Err(e) => return UpdateState::Failed(format!("다운로드 실패: {e}")),
    };

    let content_len = resp
        .header("content-length")
        .and_then(|v| v.parse::<u64>().ok())
        .or(expected_size);

    let mut reader = resp.into_reader();
    let mut file = match File::create(&staged) {
        Ok(f) => f,
        Err(e) => {
            return UpdateState::Failed(format!(
                "임시 파일 생성 실패 ({}): {e}",
                staged.display()
            ))
        }
    };

    let mut buf = [0u8; 64 * 1024];
    let mut downloaded = 0u64;
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if let Err(e) = file.write_all(&buf[..n]) {
                    let _ = fs::remove_file(&staged);
                    return UpdateState::Failed(format!("파일 쓰기 실패: {e}"));
                }
                downloaded += n as u64;
                if let Ok(mut g) = state.lock() {
                    *g = UpdateState::Downloading {
                        version: tag_name.clone(),
                        downloaded,
                        total: content_len,
                    };
                }
            }
            Err(e) => {
                let _ = fs::remove_file(&staged);
                return UpdateState::Failed(format!("다운로드 중단: {e}"));
            }
        }
    }
    let _ = file.flush();
    drop(file);

    if let Err(e) = validate_pe_binary(&staged) {
        let _ = fs::remove_file(&staged);
        return UpdateState::Failed(e);
    }

    UpdateState::ReadyToRestart {
        version: tag_name,
        staged_path: staged,
    }
}

fn find_exe_asset(release: &GithubRelease) -> Option<&GithubAsset> {
    release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(ASSET_EXE_NAME))
        .or_else(|| {
            release
                .assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
        })
}

fn validate_pe_binary(path: &Path) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|e| format!("파일 메타데이터 확인 실패: {e}"))?;
    if meta.len() < MIN_VALID_EXE_BYTES {
        return Err(format!(
            "다운로드 파일 크기가 너무 작습니다 ({} bytes)",
            meta.len()
        ));
    }
    let mut f = File::open(path).map_err(|e| format!("파일 열기 실패: {e}"))?;
    let mut magic = [0u8; 2];
    f.read_exact(&mut magic)
        .map_err(|e| format!("헤더 읽기 실패: {e}"))?;
    if &magic != b"MZ" {
        return Err("유효한 Windows 실행 파일(PE)이 아닙니다".to_string());
    }
    Ok(())
}

/// Parses `v0.1.2` or `0.1.2-beta` into `(major, minor, patch)`.
pub fn parse_semver(tag: &str) -> Option<(u32, u32, u32)> {
    let trimmed = tag.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(remote_tag: &str, current_version: &str) -> bool {
    match (parse_semver(remote_tag), parse_semver(current_version)) {
        (Some(remote), Some(current)) => remote > current,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_v_prefix_and_prerelease() {
        assert!(is_newer_version("v0.1.5", "0.1.4"));
        assert!(is_newer_version("v1.0.0", "0.9.9"));
        assert!(!is_newer_version("v0.1.5", "0.1.5"));
        assert!(!is_newer_version("v0.1.0", "0.1.5"));
        assert!(!is_newer_version("invalid", "0.1.5"));
        assert_eq!(parse_semver("V2.3.4-rc1"), Some((2, 3, 4)));
    }

    #[test]
    fn parses_tag_from_github_latest_redirect() {
        assert_eq!(
            parse_tag_from_redirect_location(
                "https://github.com/kimdaeyang/router/releases/tag/v0.1.5"
            ),
            Some("v0.1.5".to_string())
        );
        assert_eq!(
            parse_tag_from_redirect_location(
                "https://github.com/kimdaeyang/router/releases/tag/v1.2.3/"
            ),
            Some("v1.2.3".to_string())
        );
        assert_eq!(
            parse_tag_from_redirect_location("https://github.com/kimdaeyang/router/releases"),
            None
        );
    }

    #[test]
    fn finds_voicetalk_router_exe_asset() {
        let rel = GithubRelease {
            tag_name: "v0.1.5".into(),
            assets: vec![
                GithubAsset {
                    name: "voicetalk-router-v0.1.5-windows-x64.zip".into(),
                    url: "https://api.github.com/assets/1".into(),
                    browser_download_url: "https://example.com/zip".into(),
                    size: 1000,
                },
                GithubAsset {
                    name: "voicetalk-router.exe".into(),
                    url: "https://api.github.com/assets/2".into(),
                    browser_download_url: "https://example.com/exe".into(),
                    size: 2_000_000,
                },
            ],
        };
        let found = find_exe_asset(&rel).unwrap();
        assert_eq!(found.name, "voicetalk-router.exe");
    }
}

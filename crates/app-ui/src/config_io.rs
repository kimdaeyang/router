use audio_engine::AudioConfig;
use std::fs;
use std::path::{Path, PathBuf};

/// Resolves the default `config/router.toml` path (prefers workspace/cwd, falls back near executable).
pub fn default_config_path() -> PathBuf {
    let cwd_candidate = PathBuf::from("config").join("router.toml");
    if cwd_candidate.exists() {
        return cwd_candidate;
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let exe_candidate = dir.join("config").join("router.toml");
            if exe_candidate.exists() {
                return exe_candidate;
            }
        }
    }

    cwd_candidate
}

/// Loads `AudioConfig` from TOML, falling back cleanly to defaults if missing or invalid.
pub fn load_or_default(path: &Path) -> (AudioConfig, Option<String>) {
    match fs::read_to_string(path) {
        Ok(raw) => match toml::from_str::<AudioConfig>(&raw) {
            Ok(cfg) => match cfg.validate() {
                Ok(()) => (cfg, None),
                Err(e) => (
                    AudioConfig::default(),
                    Some(format!(
                        "설정 파일 검증 실패({}): {e}. 기본 설정을 사용합니다.",
                        path.display()
                    )),
                ),
            },
            Err(e) => (
                AudioConfig::default(),
                Some(format!(
                    "설정 파일 파싱 실패({}): {e}. 기본 설정을 사용합니다.",
                    path.display()
                )),
            ),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (
            AudioConfig::default(),
            Some(format!(
                "설정 파일({})이 없어 기본 설정으로 시작했습니다.",
                path.display()
            )),
        ),
        Err(e) => (
            AudioConfig::default(),
            Some(format!(
                "설정 파일 읽기 오류({}): {e}. 기본 설정을 사용합니다.",
                path.display()
            )),
        ),
    }
}

/// Saves validated `AudioConfig` as pretty-printed TOML, creating parent directories if needed.
pub fn save_config(path: &Path, config: &AudioConfig) -> Result<(), String> {
    config.validate().map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("설정 디렉터리 생성 실패 ({}): {e}", parent.display()))?;
        }
    }
    let body = toml::to_string_pretty(config)
        .map_err(|e| format!("TOML 직렬화 실패: {e}"))?;
    fs::write(path, body)
        .map_err(|e| format!("설정 파일 저장 실패 ({}): {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_workspace_router_toml() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("config")
            .join("router.toml");
        let (cfg, warn) = load_or_default(&path);
        assert!(warn.is_none(), "unexpected config warning: {warn:?}");
        assert_eq!(cfg.sample_rate, 48_000);
        assert_eq!(cfg.buffer_frames, 480);
        assert!((cfg.ramp_ms - 20.0).abs() < 1e-6);
        assert_eq!(cfg.channel_map.writer_in_ch, 0);
        assert_eq!(cfg.channel_map.mixer_in_ch, 1);
    }
}

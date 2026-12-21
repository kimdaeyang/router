use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Transition curve for routing KakaoTalk output between Scarlett 2i2 Out 1 (Writer)
/// and Out 2 (Broadcast Mixer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputTransitionMode {
    /// Fade active output channel completely to 0.0 before fading the destination up.
    /// Guarantees zero cross-bleed between Writer and Broadcast Mixer during switching.
    #[default]
    BreakBeforeMake,
    /// Simultaneous linear crossfade between Out 1 and Out 2.
    Crossfade,
}

/// Identifies a WASAPI audio endpoint by exact ID (preferred) or case-insensitive name substring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceMatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(default)]
    pub name_contains: String,
}

impl DeviceMatch {
    pub fn by_name(name_contains: impl Into<String>) -> Self {
        Self {
            device_id: None,
            name_contains: name_contains.into(),
        }
    }

    pub fn by_id_and_name(device_id: impl Into<String>, name_contains: impl Into<String>) -> Self {
        Self {
            device_id: Some(device_id.into()),
            name_contains: name_contains.into(),
        }
    }
}

/// The VB-Cable and broadcast interface endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSelection {
    /// Captures audio coming out of KakaoTalk (e.g. VB-Cable A Output).
    pub virtual_capture: DeviceMatch,
    /// Renders audio going into KakaoTalk microphone (e.g. VB-Cable B Input).
    pub virtual_render: DeviceMatch,
    /// Captures Scarlett 2i2 inputs (Ch1: Writer Mic, Ch2: Broadcast Mixer N-1).
    pub scarlett_capture: DeviceMatch,
    /// Renders Scarlett 2i2 outputs (Ch1: Writer Monitor, Ch2: Broadcast Mixer Input).
    pub scarlett_render: DeviceMatch,
}

impl Default for DeviceSelection {
    fn default() -> Self {
        Self {
            virtual_capture: DeviceMatch::by_name("CABLE-A Output"),
            virtual_render: DeviceMatch::by_name("CABLE-B Input"),
            scarlett_capture: DeviceMatch::by_name("Scarlett 2i2"),
            scarlett_render: DeviceMatch::by_name("Scarlett 2i2"),
        }
    }
}

/// Separate endpoints for a headset with a microphone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriterDevices {
    pub capture: DeviceMatch,
    pub render: DeviceMatch,
}

/// 0-based channel mapping on the Focusrite Scarlett 2i2 (2-In / 2-Out mono split).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScarlettChannelMap {
    /// 2i2 In 1 (Left) -> Writer microphone.
    pub writer_in_ch: usize,
    /// 2i2 In 2 (Right) -> Broadcast mixer AUX N-1.
    pub mixer_in_ch: usize,
    /// 2i2 Out 1 (Left) -> Writer monitor.
    pub writer_out_ch: usize,
    /// 2i2 Out 2 (Right) -> Broadcast mixer input.
    pub mixer_out_ch: usize,
}

impl Default for ScarlettChannelMap {
    fn default() -> Self {
        Self {
            writer_in_ch: 0,
            mixer_in_ch: 1,
            writer_out_ch: 0,
            mixer_out_ch: 1,
        }
    }
}

impl ScarlettChannelMap {
    pub fn min_capture_channels(&self) -> usize {
        self.writer_in_ch.max(self.mixer_in_ch).saturating_add(1)
    }

    pub fn min_render_channels(&self) -> usize {
        self.writer_out_ch.max(self.mixer_out_ch).saturating_add(1)
    }
}

/// Auto-update configuration checked on startup against GitHub Releases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateConfig {
    #[serde(default = "default_auto_update")]
    pub enabled: bool,
    #[serde(default = "default_update_repo")]
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_token: Option<String>,
}

fn default_auto_update() -> bool {
    true
}

fn default_update_repo() -> String {
    "kimdaeyang/router".to_string()
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            enabled: default_auto_update(),
            repo: default_update_repo(),
            github_token: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioConfig {
    #[serde(default = "default_sample_rate")]
    pub sample_rate: u32,
    #[serde(default = "default_buffer_frames")]
    pub buffer_frames: u32,
    #[serde(default = "default_ramp_ms")]
    pub ramp_ms: f32,
    #[serde(default)]
    pub output_transition_mode: OutputTransitionMode,
    #[serde(default = "default_auto_retry_ms")]
    pub auto_retry_ms: u64,
    #[serde(default)]
    pub channel_map: ScarlettChannelMap,
    #[serde(default)]
    pub devices: DeviceSelection,
    /// Existing configurations use the Scarlett channel map for both roles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writer_devices: Option<WriterDevices>,
    #[serde(default)]
    pub update: UpdateConfig,
}

fn default_sample_rate() -> u32 {
    48_000
}

fn default_buffer_frames() -> u32 {
    480
}

fn default_ramp_ms() -> f32 {
    20.0
}

fn default_auto_retry_ms() -> u64 {
    2000
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            sample_rate: default_sample_rate(),
            buffer_frames: default_buffer_frames(),
            ramp_ms: default_ramp_ms(),
            output_transition_mode: OutputTransitionMode::default(),
            auto_retry_ms: default_auto_retry_ms(),
            channel_map: ScarlettChannelMap::default(),
            devices: DeviceSelection::default(),
            writer_devices: None,
            update: UpdateConfig::default(),
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq)]
pub enum ConfigError {
    #[error("unsupported sample rate {0} Hz (must be 44100 or 48000 Hz)")]
    UnsupportedSampleRate(u32),
    #[error("buffer_frames {0} out of range (must be 128..=2048)")]
    InvalidBufferFrames(u32),
    #[error("ramp_ms {0} out of range (must be 10.0..=30.0 ms)")]
    InvalidRampMs(f32),
    #[error("Scarlett input channels must be distinct (got {0} and {0})")]
    DuplicateInputChannel(usize),
    #[error("Scarlett output channels must be distinct (got {0} and {0})")]
    DuplicateOutputChannel(usize),
    #[error("작가 오디오에서 마이크와 헤드셋을 모두 선택하세요.")]
    MissingWriterDevice,
    #[error("auto_retry_ms must be between 250 and 30000 ms (got {0})")]
    InvalidRetryInterval(u64),
}

impl AudioConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.sample_rate != 48_000 && self.sample_rate != 44_100 {
            return Err(ConfigError::UnsupportedSampleRate(self.sample_rate));
        }
        if !(128..=2048).contains(&self.buffer_frames) {
            return Err(ConfigError::InvalidBufferFrames(self.buffer_frames));
        }
        if !self.ramp_ms.is_finite() || !(10.0..=30.0).contains(&self.ramp_ms) {
            return Err(ConfigError::InvalidRampMs(self.ramp_ms));
        }
        if let Some(writer) = &self.writer_devices {
            if [&writer.capture, &writer.render].iter().any(|device| {
                device.device_id.as_deref().unwrap_or("").trim().is_empty()
                    && device.name_contains.trim().is_empty()
            }) {
                return Err(ConfigError::MissingWriterDevice);
            }
        } else {
            if self.channel_map.writer_in_ch == self.channel_map.mixer_in_ch {
                return Err(ConfigError::DuplicateInputChannel(
                    self.channel_map.writer_in_ch,
                ));
            }
            if self.channel_map.writer_out_ch == self.channel_map.mixer_out_ch {
                return Err(ConfigError::DuplicateOutputChannel(
                    self.channel_map.writer_out_ch,
                ));
            }
        }
        if !(250..=30_000).contains(&self.auto_retry_ms) {
            return Err(ConfigError::InvalidRetryInterval(self.auto_retry_ms));
        }
        Ok(())
    }

    pub fn ramp_samples(&self) -> u32 {
        ((self.sample_rate as f32) * (self.ramp_ms / 1000.0))
            .round()
            .max(1.0) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid() {
        let cfg = AudioConfig::default();
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.ramp_samples(), 960); // 20ms @ 48kHz
    }

    #[test]
    fn rejects_out_of_range_ramp_and_duplicate_channels() {
        let mut cfg = AudioConfig {
            ramp_ms: 5.0,
            ..Default::default()
        };
        assert!(matches!(cfg.validate(), Err(ConfigError::InvalidRampMs(_))));

        cfg.ramp_ms = 35.0;
        assert!(matches!(cfg.validate(), Err(ConfigError::InvalidRampMs(_))));

        cfg.ramp_ms = 15.0;
        cfg.channel_map.mixer_out_ch = 0;
        assert!(matches!(
            cfg.validate(),
            Err(ConfigError::DuplicateOutputChannel(0))
        ));
    }
}

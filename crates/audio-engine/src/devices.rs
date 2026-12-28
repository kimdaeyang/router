use crate::config::DeviceMatch;
use std::fmt;
use thiserror::Error;

/// Audio stream direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioFlow {
    Capture,
    Render,
}

/// Identifies which router endpoint an operation or error refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceRole {
    VirtualCapture,
    VirtualRender,
    ScarlettCapture,
    ScarlettRender,
    WriterCapture,
    WriterRender,
}

impl DeviceRole {
    pub const fn flow(self) -> AudioFlow {
        match self {
            Self::VirtualCapture | Self::ScarlettCapture | Self::WriterCapture => {
                AudioFlow::Capture
            }
            Self::VirtualRender | Self::ScarlettRender | Self::WriterRender => AudioFlow::Render,
        }
    }

    pub const fn label_ko(self) -> &'static str {
        match self {
            DeviceRole::VirtualCapture => "가상 입력 (Kakao Out / Cable A Output)",
            DeviceRole::VirtualRender => "가상 출력 (Kakao In / Cable B Input)",
            Self::ScarlettCapture => "방송 인터페이스 입력",
            Self::ScarlettRender => "방송 인터페이스 출력",
            Self::WriterCapture => "작가 마이크",
            Self::WriterRender => "작가 헤드셋",
        }
    }

    pub const fn as_u8(self) -> u8 {
        match self {
            DeviceRole::VirtualCapture => 1,
            DeviceRole::VirtualRender => 2,
            DeviceRole::ScarlettCapture => 3,
            DeviceRole::ScarlettRender => 4,
            Self::WriterCapture => 5,
            Self::WriterRender => 6,
        }
    }

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(DeviceRole::VirtualCapture),
            2 => Some(DeviceRole::VirtualRender),
            3 => Some(DeviceRole::ScarlettCapture),
            4 => Some(DeviceRole::ScarlettRender),
            5 => Some(Self::WriterCapture),
            6 => Some(Self::WriterRender),
            _ => None,
        }
    }
}

impl fmt::Display for DeviceRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label_ko())
    }
}

/// Metadata describing an active WASAPI endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub flow: AudioFlow,
    pub mix_sample_rate: u32,
    pub mix_channels: u16,
    pub is_default: bool,
}

/// Sample layout detected from WASAPI mix format at stream initialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WasapiSampleFormat {
    F32,
    I16,
    I32,
}

/// Structured errors returned by device enumeration, format validation, and stream lifecycle.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum EngineError {
    #[error("COM/WASAPI 초기화 실패: {0}")]
    ComInit(String),
    #[error("{}", format_device_not_found(*.role, .pattern))]
    DeviceNotFound { role: DeviceRole, pattern: String },
    #[error("{role} ({device_name}) 샘플레이트 불일치: 필요 {expected} Hz, 현재 {actual} Hz (Windows 소리 설정에서 {expected} Hz로 맞춰주세요)")]
    SampleRateMismatch {
        role: DeviceRole,
        device_name: String,
        expected: u32,
        actual: u32,
    },
    #[error("{role} ({device_name}) 채널 수 부족: 최소 {required}ch 필요, 현재 {actual}ch")]
    InsufficientChannels {
        role: DeviceRole,
        device_name: String,
        required: usize,
        actual: u16,
    },
    #[error("{role} ({device_name}) 지원하지 않는 오디오 샘플 포맷입니다")]
    UnsupportedSampleFormat {
        role: DeviceRole,
        device_name: String,
    },
    #[error("{role} 장치가 연결 해제되었거나 포맷이 변경되었습니다 (핫플러그 감지)")]
    DeviceInvalidated { role: DeviceRole },
    #[error("{role} WASAPI 스트림 오류 (HRESULT 0x{hresult:08X}): {context}")]
    StreamFailure {
        role: DeviceRole,
        hresult: u32,
        context: String,
    },
    #[error("설정 오류: {0}")]
    InvalidConfig(String),
    #[error("Windows 전용 WASAPI 백엔드가 현재 플랫폼에서 지원되지 않습니다")]
    UnsupportedPlatform,
}

fn format_device_not_found(role: DeviceRole, pattern: &str) -> String {
    if pattern.trim().is_empty() {
        format!("{role} 장치가 선택되지 않았습니다 (설정에서 오디오 장치를 선택해 주세요)")
    } else {
        format!("{role} 장치를 찾을 수 없습니다 (검색 조건: '{pattern}')")
    }
}

/// Pure format validation helper (testable without hardware).
pub fn validate_device_format(
    info: &AudioDeviceInfo,
    role: DeviceRole,
    expected_sample_rate: u32,
    min_channels: usize,
) -> Result<(), EngineError> {
    if info.mix_sample_rate != expected_sample_rate {
        return Err(EngineError::SampleRateMismatch {
            role,
            device_name: info.name.clone(),
            expected: expected_sample_rate,
            actual: info.mix_sample_rate,
        });
    }
    if (info.mix_channels as usize) < min_channels {
        return Err(EngineError::InsufficientChannels {
            role,
            device_name: info.name.clone(),
            required: min_channels,
            actual: info.mix_channels,
        });
    }
    Ok(())
}

/// Pure device selector matching helper (exact ID first, then case-insensitive substring).
pub fn select_matching_device<'a>(
    devices: &'a [AudioDeviceInfo],
    selector: &DeviceMatch,
    role: DeviceRole,
) -> Result<&'a AudioDeviceInfo, EngineError> {
    if let Some(ref id) = selector.device_id {
        if !id.is_empty() {
            if let Some(found) = devices.iter().find(|d| d.id == *id) {
                return Ok(found);
            }
        }
    }

    let needle = selector.name_contains.trim().to_lowercase();
    if !needle.is_empty() {
        if let Some(found) = devices
            .iter()
            .find(|d| d.name.to_lowercase().contains(&needle))
        {
            return Ok(found);
        }
    }

    let pattern = selector
        .device_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|id| format!("id={id}, name~={}", selector.name_contains))
        .unwrap_or_else(|| selector.name_contains.clone());

    Err(EngineError::DeviceNotFound { role, pattern })
}

#[cfg(windows)]
pub mod win {
    use super::*;
    use windows::core::GUID;
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::Media::Audio::{
        eCapture, eConsole, eRender, IAudioClient, IMMDevice, IMMDeviceEnumerator,
        MMDeviceEnumerator, DEVICE_STATE_ACTIVE, EDataFlow, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
        WAVE_FORMAT_PCM,
    };
    use windows::Win32::Media::KernelStreaming::{
        KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE,
    };
    use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;

    /// Standard KSDATAFORMAT_SUBTYPE_IEEE_FLOAT GUID ({00000003-0000-0010-8000-00aa00389b71}).
    const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
        GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED, STGM_READ,
    };

    /// RAII COM guard that safely handles STA/MTA already-initialized threads (`RPC_E_CHANGED_MODE`).
    pub struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        pub fn init_mta() -> Result<Self, EngineError> {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr.is_ok() {
                Ok(Self {
                    should_uninit: true,
                })
            } else if hr == RPC_E_CHANGED_MODE {
                // Thread already initialized COM in STA mode (e.g. GUI thread); safe to use COM.
                Ok(Self {
                    should_uninit: false,
                })
            } else {
                Err(EngineError::ComInit(format!("HRESULT 0x{:08X}", hr.0 as u32)))
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    pub fn to_data_flow(flow: AudioFlow) -> EDataFlow {
        match flow {
            AudioFlow::Capture => eCapture,
            AudioFlow::Render => eRender,
        }
    }

    pub fn create_enumerator() -> Result<IMMDeviceEnumerator, EngineError> {
        unsafe {
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| EngineError::ComInit(format!("MMDeviceEnumerator: {e}")))
        }
    }

    pub fn read_device_info(
        device: &IMMDevice,
        flow: AudioFlow,
        default_id: Option<&str>,
    ) -> Result<AudioDeviceInfo, EngineError> {
        unsafe {
            let id_pwstr = device
                .GetId()
                .map_err(|e| EngineError::ComInit(format!("IMMDevice::GetId: {e}")))?;
            let id = id_pwstr.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id_pwstr.0 as *const _));

            let name = match device.OpenPropertyStore(STGM_READ) {
                Ok(store) => match store.GetValue(&PKEY_Device_FriendlyName) {
                    Ok(prop) => {
                        let s = prop.to_string();
                        if s.is_empty() {
                            id.clone()
                        } else {
                            s
                        }
                    }
                    Err(_) => id.clone(),
                },
                Err(_) => id.clone(),
            };

            let (mix_sample_rate, mix_channels) =
                match device.Activate::<IAudioClient>(CLSCTX_ALL, None) {
                    Ok(client) => match client.GetMixFormat() {
                        Ok(fmt_ptr) => {
                            let fmt = &*fmt_ptr;
                            let sr = fmt.nSamplesPerSec;
                            let ch = fmt.nChannels;
                            CoTaskMemFree(Some(fmt_ptr as *const _));
                            (sr, ch)
                        }
                        Err(_) => (0, 0),
                    },
                    Err(_) => (0, 0),
                };

            let is_default = default_id.is_some_and(|def| def == id);

            Ok(AudioDeviceInfo {
                id,
                name,
                flow,
                mix_sample_rate,
                mix_channels,
                is_default,
            })
        }
    }

    pub fn enumerate_devices_with(
        enumerator: &IMMDeviceEnumerator,
        flow: AudioFlow,
    ) -> Result<Vec<(IMMDevice, AudioDeviceInfo)>, EngineError> {
        let data_flow = to_data_flow(flow);
        let default_id = unsafe {
            enumerator
                .GetDefaultAudioEndpoint(data_flow, eConsole)
                .ok()
                .and_then(|dev| {
                    dev.GetId().ok().map(|p| {
                        let s = p.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(p.0 as *const _));
                        s
                    })
                })
        };

        let collection = unsafe {
            enumerator
                .EnumAudioEndpoints(data_flow, DEVICE_STATE_ACTIVE)
                .map_err(|e| EngineError::ComInit(format!("EnumAudioEndpoints: {e}")))?
        };

        let count = unsafe {
            collection
                .GetCount()
                .map_err(|e| EngineError::ComInit(format!("GetCount: {e}")))?
        };

        let mut results = Vec::with_capacity(count as usize);
        for i in 0..count {
            if let Ok(dev) = unsafe { collection.Item(i) } {
                if let Ok(info) = read_device_info(&dev, flow, default_id.as_deref()) {
                    results.push((dev, info));
                }
            }
        }
        Ok(results)
    }

    pub fn enumerate_devices(flow: AudioFlow) -> Result<Vec<AudioDeviceInfo>, EngineError> {
        let _com = ComGuard::init_mta()?;
        let enumerator = create_enumerator()?;
        let list = enumerate_devices_with(&enumerator, flow)?;
        Ok(list.into_iter().map(|(_, info)| info).collect())
    }

    pub fn resolve_device(
        enumerator: &IMMDeviceEnumerator,
        selector: &DeviceMatch,
        role: DeviceRole,
    ) -> Result<(IMMDevice, AudioDeviceInfo), EngineError> {
        let entries = enumerate_devices_with(enumerator, role.flow())?;
        let infos: Vec<AudioDeviceInfo> = entries.iter().map(|(_, i)| i.clone()).collect();
        let matched = select_matching_device(&infos, selector, role)?;
        let matched_id = matched.id.clone();

        entries
            .into_iter()
            .find(|(_, info)| info.id == matched_id)
            .ok_or_else(|| EngineError::DeviceNotFound {
                role,
                pattern: selector.name_contains.clone(),
            })
    }

    /// Detects the underlying sample layout of a WASAPI `WAVEFORMATEX`.
    ///
    /// # Safety
    /// `fmt_ptr` must be a valid, non-null pointer to a `WAVEFORMATEX` (and valid as
    /// `WAVEFORMATEXTENSIBLE` when `wFormatTag == WAVE_FORMAT_EXTENSIBLE` and `cbSize >= 22`),
    /// such as one returned by `IAudioClient::GetMixFormat`.
    pub unsafe fn detect_sample_format(
        fmt_ptr: *const WAVEFORMATEX,
        role: DeviceRole,
        device_name: &str,
    ) -> Result<WasapiSampleFormat, EngineError> {
        let fmt = &*fmt_ptr;
        let tag = fmt.wFormatTag as u32;
        let bits = fmt.wBitsPerSample;

        if tag == WAVE_FORMAT_IEEE_FLOAT && bits == 32 {
            return Ok(WasapiSampleFormat::F32);
        }
        if tag == WAVE_FORMAT_PCM {
            return match bits {
                16 => Ok(WasapiSampleFormat::I16),
                32 => Ok(WasapiSampleFormat::I32),
                _ => Err(EngineError::UnsupportedSampleFormat {
                    role,
                    device_name: device_name.to_string(),
                }),
            };
        }
        if tag == WAVE_FORMAT_EXTENSIBLE && fmt.cbSize >= 22 {
            let ext = &*(fmt_ptr as *const WAVEFORMATEXTENSIBLE);
            let sub = ext.SubFormat;
            if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT && bits == 32 {
                return Ok(WasapiSampleFormat::F32);
            }
            if sub == KSDATAFORMAT_SUBTYPE_PCM {
                return match bits {
                    16 => Ok(WasapiSampleFormat::I16),
                    32 => Ok(WasapiSampleFormat::I32),
                    _ => Err(EngineError::UnsupportedSampleFormat {
                        role,
                        device_name: device_name.to_string(),
                    }),
                };
            }
        }

        Err(EngineError::UnsupportedSampleFormat {
            role,
            device_name: device_name.to_string(),
        })
    }
}

pub fn enumerate_devices(flow: AudioFlow) -> Result<Vec<AudioDeviceInfo>, EngineError> {
    #[cfg(windows)]
    {
        win::enumerate_devices(flow)
    }
    #[cfg(not(windows))]
    {
        let _ = flow;
        Err(EngineError::UnsupportedPlatform)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_device(id: &str, name: &str, sr: u32, ch: u16) -> AudioDeviceInfo {
        AudioDeviceInfo {
            id: id.into(),
            name: name.into(),
            flow: AudioFlow::Render,
            mix_sample_rate: sr,
            mix_channels: ch,
            is_default: false,
        }
    }

    #[test]
    fn selects_exact_id_first_then_case_insensitive_name() {
        let devs = vec![
            sample_device("id-1", "Speakers (Focusrite Scarlett 2i2 USB)", 48000, 2),
            sample_device("id-2", "CABLE-B Input (VB-Audio Cable B)", 48000, 2),
        ];

        let by_name = DeviceMatch::by_name("scarlett 2i2");
        let found = select_matching_device(&devs, &by_name, DeviceRole::ScarlettRender).unwrap();
        assert_eq!(found.id, "id-1");

        let by_id = DeviceMatch::by_id_and_name("id-2", "Scarlett 2i2");
        let found2 = select_matching_device(&devs, &by_id, DeviceRole::VirtualRender).unwrap();
        assert_eq!(found2.id, "id-2");
    }

    #[test]
    fn validates_sample_rate_and_channel_count_errors() {
        let bad_sr = sample_device("id-1", "Scarlett 2i2", 44100, 2);
        assert!(matches!(
            validate_device_format(&bad_sr, DeviceRole::ScarlettRender, 48000, 2),
            Err(EngineError::SampleRateMismatch {
                expected: 48000,
                actual: 44100,
                ..
            })
        ));

        let bad_ch = sample_device("id-1", "Mono Mic", 48000, 1);
        assert!(matches!(
            validate_device_format(&bad_ch, DeviceRole::ScarlettCapture, 48000, 2),
            Err(EngineError::InsufficientChannels {
                required: 2,
                actual: 1,
                ..
            })
        ));
    }
}

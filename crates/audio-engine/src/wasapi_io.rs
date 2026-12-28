//! Windows WASAPI real-time audio engine with lock-free SPSC ring buffers,
//! MMCSS "Pro Audio" thread priority, adaptive clock-drift compensation, and
//! IMMNotificationClient hotplug monitoring + automatic retry.

use crate::config::AudioConfig;
use crate::devices::{AudioDeviceInfo, DeviceRole, EngineError};
use crate::state::RouteTarget;
use crate::telemetry::TelemetryAtomics;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Summary of the active endpoints when the engine is running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveEndpoints {
    pub virtual_capture: AudioDeviceInfo,
    pub virtual_render: AudioDeviceInfo,
    pub scarlett_capture: AudioDeviceInfo,
    pub scarlett_render: AudioDeviceInfo,
    pub writer_capture: Option<AudioDeviceInfo>,
    pub writer_render: Option<AudioDeviceInfo>,
}

/// High-level runtime status reported to the UI thread (non-RT).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineStatus {
    Stopped,
    Starting,
    Running(Arc<ActiveEndpoints>),
    Error {
        error: EngineError,
        auto_retry: bool,
    },
}

pub(crate) enum SupervisorCmd {
    Start,
    Stop,
    RetryNow,
    UpdateConfig(Box<AudioConfig>),
    Shutdown,
}

/// Lock-free fault reporting channel from RT threads back to the supervisor thread.
#[derive(Default)]
struct RtFaultState {
    stop_flag: AtomicBool,
    fault_role: AtomicU8,
    fault_hresult: AtomicI32,
}

impl RtFaultState {
    fn new() -> Self {
        Self::default()
    }

    #[inline]
    fn should_stop(&self) -> bool {
        self.stop_flag.load(Ordering::Acquire)
    }

    #[inline]
    fn request_stop(&self) {
        self.stop_flag.store(true, Ordering::Release);
    }

    #[inline]
    fn record_fault(&self, role: DeviceRole, hresult: i32) {
        // First fault wins; zero allocations, zero locks.
        if self
            .fault_role
            .compare_exchange(0, role.as_u8(), Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.fault_hresult.store(hresult, Ordering::Release);
        }
        self.stop_flag.store(true, Ordering::Release);
    }

    fn take_fault(&self) -> Option<(DeviceRole, i32)> {
        let role_raw = self.fault_role.load(Ordering::Acquire);
        DeviceRole::from_u8(role_raw).map(|role| (role, self.fault_hresult.load(Ordering::Acquire)))
    }
}

pub(crate) struct SupervisorHandle {
    cmd_tx: mpsc::Sender<SupervisorCmd>,
    join: Option<JoinHandle<()>>,
}

impl SupervisorHandle {
    pub fn spawn(
        initial_config: AudioConfig,
        route_target: Arc<AtomicU8>,
        telemetry: Arc<TelemetryAtomics>,
        status: Arc<RwLock<EngineStatus>>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("voicetalk-supervisor".to_string())
            .spawn(move || {
                supervisor_loop(initial_config, route_target, telemetry, status, cmd_rx);
            })
            .expect("failed to spawn audio supervisor thread");

        Self {
            cmd_tx,
            join: Some(join),
        }
    }

    pub fn send(&self, cmd: SupervisorCmd) {
        let _ = self.cmd_tx.send(cmd);
    }
}

impl Drop for SupervisorHandle {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(SupervisorCmd::Shutdown);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::devices::win::{create_enumerator, detect_sample_format, resolve_device, ComGuard};
    use crate::devices::{validate_device_format, WasapiSampleFormat};
    use crate::graph::{
        downmix_interleaved_to_mono, DriftCompensatingResampler, DualChannelRamp, KakaoInRouter,
        ScarlettOutRouter,
    };
    use rtrb::{Consumer, Producer, RingBuffer};
    use windows::core::{implement, w, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::Media::Audio::{
        EDataFlow, ERole, IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice,
        IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE,
    };
    use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL};
    use windows::Win32::System::Threading::{
        AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW,
        WaitForSingleObject,
    };
    use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

    /// Wrapper so Win32 `HANDLE` can be safely owned and closed via RAII.
    struct EventHandle(HANDLE);
    unsafe impl Send for EventHandle {}
    impl Drop for EventHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    /// RAII MMCSS "Pro Audio" thread priority guard.
    struct MmcssGuard(Option<HANDLE>);
    impl MmcssGuard {
        fn enter_pro_audio() -> Self {
            let mut task_index = 0u32;
            let handle =
                unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task_index).ok() };
            Self(handle)
        }
    }
    impl Drop for MmcssGuard {
        fn drop(&mut self) {
            if let Some(h) = self.0 {
                unsafe {
                    let _ = AvRevertMmThreadCharacteristics(h);
                }
            }
        }
    }

    /// Hotplug / endpoint state listener registered with `IMMDeviceEnumerator`.
    #[implement(IMMNotificationClient)]
    struct HotplugWatcher {
        changed: Arc<AtomicBool>,
    }

    impl IMMNotificationClient_Impl for HotplugWatcher_Impl {
        fn OnDeviceStateChanged(
            &self,
            _pwstrdeviceid: &PCWSTR,
            _dwnewstate: DEVICE_STATE,
        ) -> windows::core::Result<()> {
            self.changed.store(true, Ordering::Release);
            Ok(())
        }

        fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
            self.changed.store(true, Ordering::Release);
            Ok(())
        }

        fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
            self.changed.store(true, Ordering::Release);
            Ok(())
        }

        fn OnDefaultDeviceChanged(
            &self,
            _flow: EDataFlow,
            _role: ERole,
            _pwstrdefaultdeviceid: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }

        fn OnPropertyValueChanged(
            &self,
            _pwstrdeviceid: &PCWSTR,
            _key: &PROPERTYKEY,
        ) -> windows::core::Result<()> {
            self.changed.store(true, Ordering::Release);
            Ok(())
        }
    }

    pub struct HotplugRegistration {
        enumerator: IMMDeviceEnumerator,
        client: IMMNotificationClient,
        changed: Arc<AtomicBool>,
    }

    impl HotplugRegistration {
        pub fn register(enumerator: IMMDeviceEnumerator) -> Option<Self> {
            let changed = Arc::new(AtomicBool::new(false));
            let watcher = HotplugWatcher {
                changed: Arc::clone(&changed),
            };
            let client: IMMNotificationClient = watcher.into();
            unsafe {
                if enumerator
                    .RegisterEndpointNotificationCallback(&client)
                    .is_ok()
                {
                    Some(Self {
                        enumerator,
                        client,
                        changed,
                    })
                } else {
                    None
                }
            }
        }

        pub fn take_changed(&self) -> bool {
            self.changed.swap(false, Ordering::AcqRel)
        }
    }

    impl Drop for HotplugRegistration {
        fn drop(&mut self) {
            unsafe {
                let _ = self
                    .enumerator
                    .UnregisterEndpointNotificationCallback(&self.client);
            }
        }
    }

    /// Running WASAPI session owned exclusively by the supervisor thread.
    pub struct RunningSession {
        pub endpoints: Arc<ActiveEndpoints>,
        fault: Arc<RtFaultState>,
        threads: Vec<JoinHandle<()>>,
    }

    impl RunningSession {
        pub fn check_fault(&self) -> Option<EngineError> {
            self.fault.take_fault().map(|(role, hr)| {
                if hr == AUDCLNT_E_DEVICE_INVALIDATED.0 {
                    EngineError::DeviceInvalidated { role }
                } else {
                    EngineError::StreamFailure {
                        role,
                        hresult: hr as u32,
                        context: "WASAPI 실시간 스트림이 중단되었습니다".to_string(),
                    }
                }
            })
        }

        pub fn stop(mut self) {
            self.fault.request_stop();
            for handle in self.threads.drain(..) {
                let _ = handle.join();
            }
        }
    }

    struct OpenedStream {
        client: IAudioClient,
        event: EventHandle,
        channels: usize,
        sample_format: WasapiSampleFormat,
        buffer_frame_count: u32,
    }

    fn open_shared_stream(
        device: &IMMDevice,
        info: &AudioDeviceInfo,
        role: DeviceRole,
        config: &AudioConfig,
    ) -> Result<OpenedStream, EngineError> {
        unsafe {
            let client: IAudioClient =
                device
                    .Activate(CLSCTX_ALL, None)
                    .map_err(|e| EngineError::StreamFailure {
                        role,
                        hresult: e.code().0 as u32,
                        context: format!("IAudioClient 활성화 실패 ({}): {e}", info.name),
                    })?;

            let fmt_ptr = client
                .GetMixFormat()
                .map_err(|e| EngineError::StreamFailure {
                    role,
                    hresult: e.code().0 as u32,
                    context: format!("GetMixFormat 실패 ({}): {e}", info.name),
                })?;

            let channels = (*fmt_ptr).nChannels as usize;
            let actual_sr = (*fmt_ptr).nSamplesPerSec;
            let sample_format_res = detect_sample_format(fmt_ptr, role, &info.name);
            let mut flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
            if actual_sr != config.sample_rate {
                if matches!(role, DeviceRole::WriterCapture | DeviceRole::WriterRender) {
                    (*fmt_ptr).nSamplesPerSec = config.sample_rate;
                    (*fmt_ptr).nAvgBytesPerSec =
                        config.sample_rate * u32::from((*fmt_ptr).nBlockAlign);
                    flags |= AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                } else {
                    CoTaskMemFree(Some(fmt_ptr as *const _));
                    return Err(EngineError::SampleRateMismatch {
                        role,
                        device_name: info.name.clone(),
                        expected: config.sample_rate,
                        actual: actual_sr,
                    });
                }
            }

            let sample_format = match sample_format_res {
                Ok(sf) => sf,
                Err(e) => {
                    CoTaskMemFree(Some(fmt_ptr as *const _));
                    return Err(e);
                }
            };

            // Buffer duration in 100-nanosecond units (at least 20ms for shared mode headroom).
            let req_frames = config.buffer_frames.max(480) as i64;
            let hns_duration = (req_frames * 2) * 10_000_000 / (config.sample_rate as i64);

            let init_res = client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                hns_duration,
                0,
                fmt_ptr,
                None,
            );
            CoTaskMemFree(Some(fmt_ptr as *const _));

            init_res.map_err(|e| EngineError::StreamFailure {
                role,
                hresult: e.code().0 as u32,
                context: format!("IAudioClient::Initialize 실패 ({}): {e}", info.name),
            })?;

            let event_raw =
                CreateEventW(None, false, false, None).map_err(|e| EngineError::StreamFailure {
                    role,
                    hresult: e.code().0 as u32,
                    context: format!("CreateEventW 실패: {e}"),
                })?;
            let event = EventHandle(event_raw);

            client
                .SetEventHandle(event.0)
                .map_err(|e| EngineError::StreamFailure {
                    role,
                    hresult: e.code().0 as u32,
                    context: format!("SetEventHandle 실패: {e}"),
                })?;

            let buffer_frame_count =
                client
                    .GetBufferSize()
                    .map_err(|e| EngineError::StreamFailure {
                        role,
                        hresult: e.code().0 as u32,
                        context: format!("GetBufferSize 실패: {e}"),
                    })?;

            Ok(OpenedStream {
                client,
                event,
                channels,
                sample_format,
                buffer_frame_count,
            })
        }
    }

    /// Converts raw interleaved WASAPI capture buffer bytes into `dst_f32` without allocation.
    #[inline]
    unsafe fn decode_capture_samples(
        src_ptr: *const u8,
        frames: usize,
        channels: usize,
        format: WasapiSampleFormat,
        dst_f32: &mut [f32],
    ) {
        let total = frames * channels;
        debug_assert!(dst_f32.len() >= total);
        match format {
            WasapiSampleFormat::F32 => {
                let src = std::slice::from_raw_parts(src_ptr as *const f32, total);
                dst_f32[..total].copy_from_slice(src);
            }
            WasapiSampleFormat::I16 => {
                let src = std::slice::from_raw_parts(src_ptr as *const i16, total);
                const SCALE: f32 = 1.0 / 32768.0;
                for (d, &s) in dst_f32[..total].iter_mut().zip(src.iter()) {
                    *d = (s as f32) * SCALE;
                }
            }
            WasapiSampleFormat::I32 => {
                let src = std::slice::from_raw_parts(src_ptr as *const i32, total);
                const SCALE: f32 = 1.0 / 2147483648.0;
                for (d, &s) in dst_f32[..total].iter_mut().zip(src.iter()) {
                    *d = (s as f32) * SCALE;
                }
            }
        }
    }

    /// Encodes `src_f32` interleaved samples into raw WASAPI render buffer without allocation.
    #[inline]
    unsafe fn encode_render_samples(
        src_f32: &[f32],
        dst_ptr: *mut u8,
        frames: usize,
        channels: usize,
        format: WasapiSampleFormat,
    ) {
        let total = frames * channels;
        debug_assert!(src_f32.len() >= total);
        match format {
            WasapiSampleFormat::F32 => {
                let dst = std::slice::from_raw_parts_mut(dst_ptr as *mut f32, total);
                dst.copy_from_slice(&src_f32[..total]);
            }
            WasapiSampleFormat::I16 => {
                let dst = std::slice::from_raw_parts_mut(dst_ptr as *mut i16, total);
                for (d, &s) in dst.iter_mut().zip(src_f32[..total].iter()) {
                    *d = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
                }
            }
            WasapiSampleFormat::I32 => {
                let dst = std::slice::from_raw_parts_mut(dst_ptr as *mut i32, total);
                for (d, &s) in dst.iter_mut().zip(src_f32[..total].iter()) {
                    *d = (s.clamp(-1.0, 1.0) * 2147483647.0) as i32;
                }
            }
        }
    }

    fn spawn_stream_thread<F>(
        name: &str,
        device_id: String,
        role: DeviceRole,
        config: AudioConfig,
        fault: Arc<RtFaultState>,
        init_tx: mpsc::SyncSender<Result<(), EngineError>>,
        runner: F,
    ) -> JoinHandle<()>
    where
        F: FnOnce(OpenedStream, Arc<RtFaultState>) + Send + 'static,
    {
        thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                let _com = match ComGuard::init_mta() {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };
                let _mmcss = MmcssGuard::enter_pro_audio();

                let enumerator = match create_enumerator() {
                    Ok(e) => e,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };

                let selector = crate::config::DeviceMatch::by_id_and_name(device_id, "");
                let (device, info) = match resolve_device(&enumerator, &selector, role) {
                    Ok(pair) => pair,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };

                let stream = match open_shared_stream(&device, &info, role, &config) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };

                if init_tx.send(Ok(())).is_err() {
                    return;
                }

                runner(stream, fault);
            })
            .expect("failed to spawn WASAPI RT thread")
    }

    /// Resolves and validates all endpoints before starting the real-time session.
    pub fn start_session(
        enumerator: &IMMDeviceEnumerator,
        config: &AudioConfig,
        route_target: Arc<AtomicU8>,
        telemetry: Arc<TelemetryAtomics>,
    ) -> Result<RunningSession, EngineError> {
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let split = config.writer_devices.is_some();
        let map = config.channel_map;
        let resolve = |selector: &crate::config::DeviceMatch, role, min_channels| {
            let (_, info) = resolve_device(enumerator, selector, role)?;
            let sample_rate = match role {
                DeviceRole::WriterCapture | DeviceRole::WriterRender => info.mix_sample_rate,
                _ => config.sample_rate,
            };
            validate_device_format(&info, role, sample_rate, min_channels)?;
            Ok::<_, EngineError>(info)
        };

        use DeviceRole::{
            ScarlettCapture, ScarlettRender, VirtualCapture, VirtualRender, WriterCapture,
            WriterRender,
        };
        let mut endpoints = ActiveEndpoints {
            virtual_capture: resolve(&config.devices.virtual_capture, VirtualCapture, 1)?,
            virtual_render: resolve(&config.devices.virtual_render, VirtualRender, 1)?,
            scarlett_capture: resolve(
                &config.devices.scarlett_capture,
                ScarlettCapture,
                if split {
                    map.mixer_in_ch.saturating_add(1)
                } else {
                    map.min_capture_channels()
                },
            )?,
            scarlett_render: resolve(
                &config.devices.scarlett_render,
                ScarlettRender,
                if split {
                    map.mixer_out_ch.saturating_add(1)
                } else {
                    map.min_render_channels()
                },
            )?,
            writer_capture: None,
            writer_render: None,
        };
        if let Some(writer) = &config.writer_devices {
            let capture = resolve(&writer.capture, WriterCapture, 1)?;
            let render = resolve(&writer.render, WriterRender, 1)?;
            for (role, writer, mixer, cable) in [
                (
                    WriterCapture,
                    &capture,
                    &endpoints.scarlett_capture,
                    &endpoints.virtual_capture,
                ),
                (
                    WriterRender,
                    &render,
                    &endpoints.scarlett_render,
                    &endpoints.virtual_render,
                ),
            ] {
                if writer.id == mixer.id || writer.id == cable.id || mixer.id == cable.id {
                    return Err(EngineError::InvalidConfig(format!(
                        "{role}: 작가, 방송 믹서, 가상 오디오에 각각 다른 장치를 선택하세요."
                    )));
                }
            }
            endpoints.writer_capture = Some(capture);
            endpoints.writer_render = Some(render);
        }

        // Each independent hardware clock gets its own SPSC buffer and drift correction.
        let rb_cap = (config.buffer_frames as usize * 16).max(4096);
        let target_fill = (config.buffer_frames as usize * 5) / 2;
        let fault = Arc::new(RtFaultState::new());
        let mut threads = Vec::with_capacity(6);
        let mut init_rxs = Vec::with_capacity(6);
        type StreamRunner = Box<dyn FnOnce(OpenedStream, Arc<RtFaultState>) + Send>;
        let mut spawn = |name, device: &AudioDeviceInfo, role, runner: StreamRunner| {
            let (tx, rx) = mpsc::sync_channel(1);
            init_rxs.push(rx);
            threads.push(spawn_stream_thread(
                name,
                device.id.clone(),
                role,
                config.clone(),
                Arc::clone(&fault),
                tx,
                runner,
            ));
        };

        let rate = config.sample_rate;
        let ramp_samples = config.ramp_samples();
        let mode = config.output_transition_mode;
        let (output_tx, output_rx) = RingBuffer::<[f32; 1]>::new(rb_cap);
        let output = ResampledInput::new(output_rx, target_fill, rate);
        let inputs = if let (Some(writer_capture), Some(writer_render)) =
            (&endpoints.writer_capture, &endpoints.writer_render)
        {
            let (writer_out_tx, writer_out_rx) = RingBuffer::<[f32; 1]>::new(rb_cap);
            let (writer_in_tx, writer_in_rx) = RingBuffer::<[f32; 1]>::new(rb_cap);
            let (mixer_in_tx, mixer_in_rx) = RingBuffer::<[f32; 1]>::new(rb_cap);
            let writer_out = ResampledInput::new(writer_out_rx, target_fill, rate);

            let tel = Arc::clone(&telemetry);
            let route = Arc::clone(&route_target);
            spawn(
                "rt-virtual-capture",
                &endpoints.virtual_capture,
                VirtualCapture,
                Box::new(move |stream, fault| {
                    let initial = RouteTarget::from_u8(route.load(Ordering::Relaxed));
                    let mut ramp = DualChannelRamp::new(initial, ramp_samples, mode);
                    let mut writer_out_tx = writer_out_tx;
                    let mut mixer_out_tx = output_tx;
                    let mut mono = vec![0.0; stream.scratch_frames()];
                    run_capture(stream, VirtualCapture, &fault, |samples, channels| {
                        let frames = downmix_interleaved_to_mono(samples, channels, &mut mono);
                        ramp.set_target(RouteTarget::from_u8(route.load(Ordering::Relaxed)));
                        let mut overflow = false;
                        let mut peak = 0.0_f32;
                        for &sample in &mono[..frames] {
                            let (writer, mixer) = ramp.next_sample();
                            overflow |= writer_out_tx.push([sample * writer]).is_err();
                            overflow |= mixer_out_tx.push([sample * mixer]).is_err();
                            peak = peak.max(sample.abs());
                        }
                        tel.record_scarlett_out_peaks(peak, 0.0, 0.0);
                        if overflow {
                            tel.inc_kakao_to_scarlett_overrun();
                        }
                    });
                }),
            );

            let tel = Arc::clone(&telemetry);
            spawn(
                "rt-writer-render",
                writer_render,
                WriterRender,
                Box::new(move |stream, fault| {
                    // Duplicate mono voice to both ears on stereo headsets.
                    run_physical_render(stream, WriterRender, writer_out, None, &tel, &fault);
                }),
            );
            let tel = Arc::clone(&telemetry);
            spawn(
                "rt-scarlett-render",
                &endpoints.scarlett_render,
                ScarlettRender,
                Box::new(move |stream, fault| {
                    run_physical_render(
                        stream,
                        ScarlettRender,
                        output,
                        Some(map.mixer_out_ch),
                        &tel,
                        &fault,
                    );
                }),
            );
            let tel = Arc::clone(&telemetry);
            spawn(
                "rt-writer-capture",
                writer_capture,
                WriterCapture,
                Box::new(move |stream, fault| {
                    capture_channels(stream, WriterCapture, [0], writer_in_tx, &tel, &fault);
                }),
            );
            let tel = Arc::clone(&telemetry);
            spawn(
                "rt-scarlett-capture",
                &endpoints.scarlett_capture,
                ScarlettCapture,
                Box::new(move |stream, fault| {
                    capture_channels(
                        stream,
                        ScarlettCapture,
                        [map.mixer_in_ch],
                        mixer_in_tx,
                        &tel,
                        &fault,
                    );
                }),
            );
            TalkInputs::Split {
                writer: ResampledInput::new(writer_in_rx, target_fill, rate),
                mixer: ResampledInput::new(mixer_in_rx, target_fill, rate),
            }
        } else {
            let (input_tx, input_rx) = RingBuffer::<[f32; 2]>::new(rb_cap);
            let tel = Arc::clone(&telemetry);
            spawn(
                "rt-virtual-capture",
                &endpoints.virtual_capture,
                VirtualCapture,
                Box::new(move |stream, fault| {
                    let mut output_tx = output_tx;
                    let mut mono = vec![0.0; stream.scratch_frames()];
                    run_capture(stream, VirtualCapture, &fault, |samples, channels| {
                        let frames = downmix_interleaved_to_mono(samples, channels, &mut mono);
                        let mut overflow = false;
                        for &sample in &mono[..frames] {
                            overflow |= output_tx.push([sample]).is_err();
                        }
                        if overflow {
                            tel.inc_kakao_to_scarlett_overrun();
                        }
                    });
                }),
            );
            let tel = Arc::clone(&telemetry);
            let route = Arc::clone(&route_target);
            spawn(
                "rt-scarlett-render",
                &endpoints.scarlett_render,
                ScarlettRender,
                Box::new(move |stream, fault| {
                    let mut output = output;
                    let max_frames = stream.scratch_frames();
                    let mut pulled = vec![[0.0]; max_frames];
                    let mut mono = vec![0.0; max_frames];
                    let initial = RouteTarget::from_u8(route.load(Ordering::Relaxed));
                    let mut router = ScarlettOutRouter::new(initial, ramp_samples, mode, map);
                    run_render(stream, ScarlettRender, &fault, |samples, channels| {
                        let frames = samples.len() / channels;
                        tel.set_rb_kakao_to_scarlett_fill(output.consumer.slots() as u32);
                        if output.pull(&mut pulled[..frames]) {
                            tel.inc_kakao_to_scarlett_underrun();
                        }
                        for (dest, [sample]) in mono.iter_mut().zip(&pulled[..frames]) {
                            *dest = *sample;
                        }
                        router.set_target(RouteTarget::from_u8(route.load(Ordering::Relaxed)));
                        let peaks = router.process(&mono[..frames], samples, channels);
                        tel.record_scarlett_out_peaks(
                            peaks.kakao_out,
                            peaks.scarlett_out_ch1,
                            peaks.scarlett_out_ch2,
                        );
                    });
                }),
            );
            let tel = Arc::clone(&telemetry);
            spawn(
                "rt-scarlett-capture",
                &endpoints.scarlett_capture,
                ScarlettCapture,
                Box::new(move |stream, fault| {
                    capture_channels(
                        stream,
                        ScarlettCapture,
                        [map.writer_in_ch, map.mixer_in_ch],
                        input_tx,
                        &tel,
                        &fault,
                    );
                }),
            );
            TalkInputs::Shared(ResampledInput::new(input_rx, target_fill, rate))
        };

        spawn(
            "rt-virtual-render",
            &endpoints.virtual_render,
            VirtualRender,
            Box::new(move |stream, fault| {
                run_virtual_render(
                    stream,
                    inputs,
                    ramp_samples,
                    route_target,
                    &telemetry,
                    &fault,
                );
            }),
        );

        // Tear down all streams if any endpoint failed to initialize.
        let mut first_err: Option<EngineError> = None;
        for rx in init_rxs {
            match rx.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
                Err(_) => {
                    if first_err.is_none() {
                        first_err = Some(EngineError::ComInit(
                            "WASAPI 스트림 초기화 타임아웃".to_string(),
                        ));
                    }
                }
            }
        }

        if let Some(err) = first_err {
            fault.request_stop();
            for h in threads {
                let _ = h.join();
            }
            return Err(err);
        }

        Ok(RunningSession {
            endpoints: Arc::new(endpoints),
            fault,
            threads,
        })
    }

    // ---- Real-Time Stream Loops (ZERO allocations, ZERO locks, ZERO logging inside loop) ----

    fn run_capture(
        stream: OpenedStream,
        role: DeviceRole,
        fault: &RtFaultState,
        mut process: impl FnMut(&[f32], usize),
    ) {
        let capture: IAudioCaptureClient = match unsafe { stream.client.GetService() } {
            Ok(c) => c,
            Err(e) => {
                fault.record_fault(role, e.code().0);
                return;
            }
        };

        // Pre-allocate all scratch buffers BEFORE entering the RT loop.
        let max_frames = stream.scratch_frames();
        let mut interleaved = vec![0.0_f32; max_frames * stream.channels];

        if let Err(e) = unsafe { stream.client.Start() } {
            fault.record_fault(role, e.code().0);
            return;
        }

        while !fault.should_stop() {
            let wait = unsafe { WaitForSingleObject(stream.event.0, 100) };
            if wait == WAIT_TIMEOUT {
                continue;
            }
            if wait != WAIT_OBJECT_0 {
                fault.record_fault(role, -1);
                break;
            }

            loop {
                let packet_frames = match unsafe { capture.GetNextPacketSize() } {
                    Ok(n) => n,
                    Err(e) => {
                        fault.record_fault(role, e.code().0);
                        break;
                    }
                };
                if packet_frames == 0 {
                    break;
                }

                let mut data_ptr: *mut u8 = std::ptr::null_mut();
                let mut num_frames = 0u32;
                let mut flags = 0u32;
                if let Err(e) = unsafe {
                    capture.GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                } {
                    fault.record_fault(role, e.code().0);
                    break;
                }

                let n = (num_frames as usize).min(max_frames);
                if (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null() {
                    interleaved[..n * stream.channels].fill(0.0);
                } else {
                    unsafe {
                        decode_capture_samples(
                            data_ptr,
                            n,
                            stream.channels,
                            stream.sample_format,
                            &mut interleaved,
                        );
                    }
                }

                if let Err(e) = unsafe { capture.ReleaseBuffer(num_frames) } {
                    fault.record_fault(role, e.code().0);
                    break;
                }

                process(&interleaved[..n * stream.channels], stream.channels);
            }
        }

        let _ = unsafe { stream.client.Stop() };
    }

    fn run_render(
        stream: OpenedStream,
        role: DeviceRole,
        fault: &RtFaultState,
        mut process: impl FnMut(&mut [f32], usize),
    ) {
        let render: IAudioRenderClient = match unsafe { stream.client.GetService() } {
            Ok(r) => r,
            Err(e) => {
                fault.record_fault(role, e.code().0);
                return;
            }
        };

        let max_frames = stream.scratch_frames();
        let mut out_interleaved = vec![0.0_f32; max_frames * stream.channels];

        unsafe {
            if let Ok(ptr) = render.GetBuffer(stream.buffer_frame_count) {
                std::ptr::write_bytes(
                    ptr,
                    0,
                    (stream.buffer_frame_count as usize)
                        * stream.channels
                        * match stream.sample_format {
                            WasapiSampleFormat::I16 => 2,
                            WasapiSampleFormat::F32 | WasapiSampleFormat::I32 => 4,
                        },
                );
                let _ = render.ReleaseBuffer(stream.buffer_frame_count, 0);
            }
        }

        if let Err(e) = unsafe { stream.client.Start() } {
            fault.record_fault(role, e.code().0);
            return;
        }

        while !fault.should_stop() {
            let wait = unsafe { WaitForSingleObject(stream.event.0, 100) };
            if wait == WAIT_TIMEOUT {
                continue;
            }
            if wait != WAIT_OBJECT_0 {
                fault.record_fault(role, -1);
                break;
            }

            let padding = match unsafe { stream.client.GetCurrentPadding() } {
                Ok(p) => p,
                Err(e) => {
                    fault.record_fault(role, e.code().0);
                    break;
                }
            };
            let frames_to_write = stream.buffer_frame_count.saturating_sub(padding);
            if frames_to_write == 0 {
                continue;
            }

            let n = (frames_to_write as usize).min(max_frames);
            process(&mut out_interleaved[..n * stream.channels], stream.channels);

            match unsafe { render.GetBuffer(n as u32) } {
                Ok(dst_ptr) => {
                    unsafe {
                        encode_render_samples(
                            &out_interleaved[..n * stream.channels],
                            dst_ptr,
                            n,
                            stream.channels,
                            stream.sample_format,
                        );
                    }
                    if let Err(e) = unsafe { render.ReleaseBuffer(n as u32, 0) } {
                        fault.record_fault(role, e.code().0);
                        break;
                    }
                }
                Err(e) => {
                    fault.record_fault(role, e.code().0);
                    break;
                }
            }
        }

        let _ = unsafe { stream.client.Stop() };
    }

    impl OpenedStream {
        fn scratch_frames(&self) -> usize {
            (self.buffer_frame_count as usize).max(2048)
        }
    }

    fn capture_channels<const N: usize>(
        stream: OpenedStream,
        role: DeviceRole,
        channel_indices: [usize; N],
        mut producer: Producer<[f32; N]>,
        telemetry: &TelemetryAtomics,
        fault: &RtFaultState,
    ) {
        run_capture(stream, role, fault, |samples, channels| {
            let mut overflow = false;
            for frame in samples.chunks_exact(channels) {
                let mapped = channel_indices.map(|ch| frame.get(ch).copied().unwrap_or(0.0));
                overflow |= producer.push(mapped).is_err();
            }
            if overflow {
                telemetry.inc_scarlett_to_kakao_overrun();
            }
        });
    }

    struct ResampledInput<const N: usize> {
        consumer: Consumer<[f32; N]>,
        resampler: DriftCompensatingResampler<N>,
    }

    impl<const N: usize> ResampledInput<N> {
        fn new(consumer: Consumer<[f32; N]>, target_fill: usize, rate: u32) -> Self {
            Self {
                consumer,
                resampler: DriftCompensatingResampler::new(target_fill, rate),
            }
        }

        fn pull(&mut self, frames: &mut [[f32; N]]) -> bool {
            let available = self.consumer.slots();
            self.resampler
                .pull_block(frames, available, || self.consumer.pop().ok())
                .underrun_occurred
        }
    }

    enum TalkInputs {
        Shared(ResampledInput<2>),
        Split {
            writer: ResampledInput<1>,
            mixer: ResampledInput<1>,
        },
    }

    impl TalkInputs {
        fn pull(
            &mut self,
            pairs: &mut [[f32; 2]],
            writer_frames: &mut [[f32; 1]],
            mixer_frames: &mut [[f32; 1]],
        ) -> (usize, bool) {
            match self {
                Self::Shared(input) => (input.consumer.slots(), input.pull(pairs)),
                Self::Split { writer, mixer } => {
                    let available = writer.consumer.slots().min(mixer.consumer.slots());
                    let writer_underrun = writer.pull(writer_frames);
                    let mixer_underrun = mixer.pull(mixer_frames);
                    for ((pair, &[mic]), &[return_sample]) in pairs
                        .iter_mut()
                        .zip(writer_frames.iter())
                        .zip(mixer_frames.iter())
                    {
                        *pair = [mic, return_sample];
                    }
                    (available, writer_underrun || mixer_underrun)
                }
            }
        }
    }

    fn run_virtual_render(
        stream: OpenedStream,
        mut inputs: TalkInputs,
        ramp_samples: u32,
        route_target: Arc<AtomicU8>,
        telemetry: &TelemetryAtomics,
        fault: &RtFaultState,
    ) {
        let max_frames = stream.scratch_frames();
        let mut pairs = vec![[0.0; 2]; max_frames];
        let mut writer_frames = vec![[0.0]; max_frames];
        let mut mixer_frames = vec![[0.0]; max_frames];
        let initial = RouteTarget::from_u8(route_target.load(Ordering::Relaxed));
        let mut router = KakaoInRouter::new(initial, ramp_samples);
        run_render(
            stream,
            DeviceRole::VirtualRender,
            fault,
            |samples, channels| {
                let frames = samples.len() / channels;
                let (available, underrun) = inputs.pull(
                    &mut pairs[..frames],
                    &mut writer_frames[..frames],
                    &mut mixer_frames[..frames],
                );
                telemetry.set_rb_scarlett_to_kakao_fill(available as u32);
                if underrun {
                    telemetry.inc_scarlett_to_kakao_underrun();
                }
                router.set_target(RouteTarget::from_u8(route_target.load(Ordering::Relaxed)));
                let peaks = router.process(&pairs[..frames], samples, channels);
                telemetry.record_scarlett_in_peaks(peaks.scarlett_in_ch1, peaks.scarlett_in_ch2);
                telemetry.record_kakao_in_peak(peaks.kakao_in);
            },
        );
    }

    fn run_physical_render(
        stream: OpenedStream,
        role: DeviceRole,
        mut input: ResampledInput<1>,
        channel: Option<usize>,
        telemetry: &TelemetryAtomics,
        fault: &RtFaultState,
    ) {
        let mut mono = vec![[0.0]; stream.scratch_frames()];
        run_render(stream, role, fault, |samples, channels| {
            let frames = samples.len() / channels;
            if role == DeviceRole::ScarlettRender {
                telemetry.set_rb_kakao_to_scarlett_fill(input.consumer.slots() as u32);
            }
            if input.pull(&mut mono[..frames]) {
                telemetry.inc_kakao_to_scarlett_underrun();
            }
            let mut peak = 0.0_f32;
            for (frame, &[sample]) in samples.chunks_exact_mut(channels).zip(&mono[..frames]) {
                if let Some(ch) = channel {
                    frame.fill(0.0);
                    if let Some(dest) = frame.get_mut(ch) {
                        *dest = sample;
                    }
                } else {
                    frame.fill(sample);
                }
                peak = peak.max(sample.abs());
            }
            match role {
                DeviceRole::WriterRender => telemetry.record_scarlett_out_peaks(0.0, peak, 0.0),
                _ => telemetry.record_scarlett_out_peaks(0.0, 0.0, peak),
            }
        });
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn separate_capture_devices_follow_the_same_call_route() {
            let (mut writer_tx, writer_rx) = RingBuffer::new(4096);
            let (mut mixer_tx, mixer_rx) = RingBuffer::new(4096);
            for _ in 0..3000 {
                writer_tx.push([0.25]).unwrap();
                mixer_tx.push([-0.5]).unwrap();
            }
            let mut inputs = TalkInputs::Split {
                writer: ResampledInput::new(writer_rx, 1200, 48_000),
                mixer: ResampledInput::new(mixer_rx, 1200, 48_000),
            };
            let mut pairs = [[0.0; 2]; 480];
            let mut writer = [[0.0]; 480];
            let mut mixer = [[0.0]; 480];
            let mut cable_b = [0.0; 480];
            let mut router = KakaoInRouter::new(RouteTarget::WriterCh1, 4);

            for (route, expected) in [
                (RouteTarget::WriterCh1, 0.25),
                (RouteTarget::MixerCh2, -0.5),
                (RouteTarget::WriterCh1, 0.25),
            ] {
                let (_, underrun) = inputs.pull(&mut pairs, &mut writer, &mut mixer);
                assert!(!underrun);
                router.set_target(route);
                router.process(&pairs, &mut cable_b, 1);
                assert_eq!(cable_b[479], expected);
            }
        }
    }
}

fn set_status(status: &Arc<RwLock<EngineStatus>>, new_status: EngineStatus) {
    if let Ok(mut guard) = status.write() {
        *guard = new_status;
    }
}

#[cfg(windows)]
fn supervisor_loop(
    mut config: AudioConfig,
    route_target: Arc<AtomicU8>,
    telemetry: Arc<TelemetryAtomics>,
    status: Arc<RwLock<EngineStatus>>,
    cmd_rx: mpsc::Receiver<SupervisorCmd>,
) {
    use crate::devices::win::{create_enumerator, ComGuard};
    use platform::{start_session, HotplugRegistration, RunningSession};

    let _com = match ComGuard::init_mta() {
        Ok(c) => c,
        Err(e) => {
            set_status(
                &status,
                EngineStatus::Error {
                    error: e,
                    auto_retry: false,
                },
            );
            return;
        }
    };

    let enumerator = match create_enumerator() {
        Ok(e) => e,
        Err(e) => {
            set_status(
                &status,
                EngineStatus::Error {
                    error: e,
                    auto_retry: false,
                },
            );
            return;
        }
    };

    let hotplug = HotplugRegistration::register(enumerator.clone());
    let mut active_session: Option<RunningSession> = None;
    let mut desired_running = false;
    let mut next_retry_at: Option<Instant> = None;

    loop {
        // Non-blocking drain of pending commands, with 50ms tick timeout for fault/retry checks.
        match cmd_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(SupervisorCmd::Start) => {
                desired_running = true;
                next_retry_at = Some(Instant::now());
            }
            Ok(SupervisorCmd::Stop) => {
                desired_running = false;
                next_retry_at = None;
                if let Some(sess) = active_session.take() {
                    sess.stop();
                }
                set_status(&status, EngineStatus::Stopped);
            }
            Ok(SupervisorCmd::RetryNow) => {
                desired_running = true;
                if let Some(sess) = active_session.take() {
                    sess.stop();
                }
                next_retry_at = Some(Instant::now());
            }
            Ok(SupervisorCmd::UpdateConfig(new_cfg)) => {
                config = *new_cfg;
                if desired_running {
                    if let Some(sess) = active_session.take() {
                        sess.stop();
                    }
                    next_retry_at = Some(Instant::now());
                }
            }
            Ok(SupervisorCmd::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(sess) = active_session.take() {
                    sess.stop();
                }
                set_status(&status, EngineStatus::Stopped);
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }

        // Check for hotplug topology changes (triggers immediate retry when in Error state).
        if let Some(ref hp) = hotplug {
            if hp.take_changed() && desired_running && active_session.is_none() {
                tracing::info!("WASAPI audio topology changed; scheduling immediate reconnect");
                next_retry_at = Some(Instant::now());
            }
        }

        // Check active session for RT stream faults (e.g. USB unplug / format change).
        if let Some(ref sess) = active_session {
            if let Some(err) = sess.check_fault() {
                tracing::warn!("WASAPI stream fault detected: {err}");
                if let Some(sess) = active_session.take() {
                    sess.stop();
                }
                set_status(
                    &status,
                    EngineStatus::Error {
                        error: err,
                        auto_retry: desired_running,
                    },
                );
                if desired_running {
                    next_retry_at =
                        Some(Instant::now() + Duration::from_millis(config.auto_retry_ms));
                }
            }
        }

        // Attempt start / reconnect when scheduled.
        if desired_running && active_session.is_none() {
            if let Some(when) = next_retry_at {
                if Instant::now() >= when {
                    // Only show `Starting` when not already in an Error retry loop, so UI
                    // never flickers between Error -> Starting -> Error every auto_retry_ms.
                    let already_in_error = status
                        .read()
                        .map(|g| matches!(*g, EngineStatus::Error { .. }))
                        .unwrap_or(false);
                    if !already_in_error {
                        set_status(&status, EngineStatus::Starting);
                    }
                    match start_session(
                        &enumerator,
                        &config,
                        Arc::clone(&route_target),
                        Arc::clone(&telemetry),
                    ) {
                        Ok(sess) => {
                            tracing::info!(
                                "WASAPI session started: VCap='{}', VRen='{}', SCap='{}', SRen='{}'",
                                sess.endpoints.virtual_capture.name,
                                sess.endpoints.virtual_render.name,
                                sess.endpoints.scarlett_capture.name,
                                sess.endpoints.scarlett_render.name
                            );
                            let ep = sess.endpoints.clone();
                            active_session = Some(sess);
                            next_retry_at = None;
                            set_status(&status, EngineStatus::Running(ep));
                        }
                        Err(err) => {
                            tracing::warn!("WASAPI session start failed: {err}");
                            set_status(
                                &status,
                                EngineStatus::Error {
                                    error: err,
                                    auto_retry: true,
                                },
                            );
                            next_retry_at =
                                Some(Instant::now() + Duration::from_millis(config.auto_retry_ms));
                        }
                    }
                }
            }
        }
    }
}

#[cfg(not(windows))]
fn supervisor_loop(
    _config: AudioConfig,
    _route_target: Arc<AtomicU8>,
    _telemetry: Arc<TelemetryAtomics>,
    status: Arc<RwLock<EngineStatus>>,
    cmd_rx: mpsc::Receiver<SupervisorCmd>,
) {
    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            SupervisorCmd::Start | SupervisorCmd::RetryNow => {
                set_status(
                    &status,
                    EngineStatus::Error {
                        error: EngineError::UnsupportedPlatform,
                        auto_retry: false,
                    },
                );
            }
            SupervisorCmd::Stop => set_status(&status, EngineStatus::Stopped),
            SupervisorCmd::UpdateConfig(_) => {}
            SupervisorCmd::Shutdown => break,
        }
    }
}

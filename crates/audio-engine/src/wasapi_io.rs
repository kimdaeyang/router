//! Windows WASAPI 4-stream real-time audio engine with lock-free SPSC ring buffers,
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

/// Summary of the 4 active endpoints when the engine is running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveEndpoints {
    pub virtual_capture: AudioDeviceInfo,
    pub virtual_render: AudioDeviceInfo,
    pub scarlett_capture: AudioDeviceInfo,
    pub scarlett_render: AudioDeviceInfo,
}

/// High-level runtime status reported to the UI thread (non-RT).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineStatus {
    Stopped,
    Starting,
    Running(ActiveEndpoints),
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
    use crate::devices::win::{
        create_enumerator, detect_sample_format, resolve_device, ComGuard,
    };
    use crate::devices::{validate_device_format, WasapiSampleFormat};
    use crate::graph::{
        downmix_interleaved_to_mono, extract_scarlett_inputs, DriftCompensatingResampler,
        KakaoInRouter, ScarlettOutRouter,
    };
    use rtrb::{Consumer, Producer, RingBuffer};
    use windows::core::{implement, w, PCWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows::Win32::Media::Audio::{
        IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
        IMMNotificationClient, IMMNotificationClient_Impl, AUDCLNT_BUFFERFLAGS_SILENT,
        AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_EVENTCALLBACK, DEVICE_STATE, EDataFlow, ERole,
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

    /// Running 4-stream session owned exclusively by the supervisor thread.
    pub struct RunningSession {
        pub endpoints: ActiveEndpoints,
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

            let fmt = &*fmt_ptr;
            let channels = fmt.nChannels as usize;
            let actual_sr = fmt.nSamplesPerSec;
            let sample_format_res = detect_sample_format(fmt_ptr, role, &info.name);

            if actual_sr != config.sample_rate {
                CoTaskMemFree(Some(fmt_ptr as *const _));
                return Err(EngineError::SampleRateMismatch {
                    role,
                    device_name: info.name.clone(),
                    expected: config.sample_rate,
                    actual: actual_sr,
                });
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
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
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

    /// Resolves, validates, and starts all 4 WASAPI streams cleanly.
    pub fn start_session(
        enumerator: &IMMDeviceEnumerator,
        config: &AudioConfig,
        route_target: Arc<AtomicU8>,
        telemetry: Arc<TelemetryAtomics>,
    ) -> Result<RunningSession, EngineError> {
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        // Resolve & validate all 4 endpoints before spawning any RT thread.
        let (_, virtual_capture) =
            resolve_device(enumerator, &config.devices.virtual_capture, DeviceRole::VirtualCapture)?;
        validate_device_format(
            &virtual_capture,
            DeviceRole::VirtualCapture,
            config.sample_rate,
            1,
        )?;

        let (_, virtual_render) =
            resolve_device(enumerator, &config.devices.virtual_render, DeviceRole::VirtualRender)?;
        validate_device_format(
            &virtual_render,
            DeviceRole::VirtualRender,
            config.sample_rate,
            1,
        )?;

        let (_, scarlett_capture) = resolve_device(
            enumerator,
            &config.devices.scarlett_capture,
            DeviceRole::ScarlettCapture,
        )?;
        validate_device_format(
            &scarlett_capture,
            DeviceRole::ScarlettCapture,
            config.sample_rate,
            config.channel_map.min_capture_channels(),
        )?;

        let (_, scarlett_render) = resolve_device(
            enumerator,
            &config.devices.scarlett_render,
            DeviceRole::ScarlettRender,
        )?;
        validate_device_format(
            &scarlett_render,
            DeviceRole::ScarlettRender,
            config.sample_rate,
            config.channel_map.min_render_channels(),
        )?;

        let endpoints = ActiveEndpoints {
            virtual_capture: virtual_capture.clone(),
            virtual_render: virtual_render.clone(),
            scarlett_capture: scarlett_capture.clone(),
            scarlett_render: scarlett_render.clone(),
        };

        // SPSC ring buffers: 16x buffer_frames capacity (~160ms max), target fill ~2.5x (~25ms).
        let rb_cap = (config.buffer_frames as usize * 16).max(4096);
        let target_fill = (config.buffer_frames as usize * 5) / 2;

        let (rb1_prod, rb1_cons) = RingBuffer::<[f32; 1]>::new(rb_cap);
        let (rb2_prod, rb2_cons) = RingBuffer::<[f32; 2]>::new(rb_cap);

        let fault = Arc::new(RtFaultState::new());
        let mut threads = Vec::with_capacity(4);
        let mut init_rxs = Vec::with_capacity(4);

        // 1. Virtual Capture (Kakao Out -> RB1)
        {
            let (tx, rx) = mpsc::sync_channel(1);
            init_rxs.push(rx);
            let tel = Arc::clone(&telemetry);
            let cfg = config.clone();
            threads.push(spawn_stream_thread(
                "rt-virtual-capture",
                virtual_capture.id,
                DeviceRole::VirtualCapture,
                cfg,
                Arc::clone(&fault),
                tx,
                move |stream, fault| run_virtual_capture(stream, rb1_prod, tel, fault),
            ));
        }

        // 2. Scarlett Render (RB1 -> Scarlett 2i2 Out 1/2)
        {
            let (tx, rx) = mpsc::sync_channel(1);
            init_rxs.push(rx);
            let tel = Arc::clone(&telemetry);
            let rt = Arc::clone(&route_target);
            let cfg = config.clone();
            threads.push(spawn_stream_thread(
                "rt-scarlett-render",
                scarlett_render.id,
                DeviceRole::ScarlettRender,
                cfg.clone(),
                Arc::clone(&fault),
                tx,
                move |stream, fault| {
                    run_scarlett_render(stream, rb1_cons, target_fill, cfg, rt, tel, fault)
                },
            ));
        }

        // 3. Scarlett Capture (Scarlett 2i2 In 1/2 -> RB2)
        {
            let (tx, rx) = mpsc::sync_channel(1);
            init_rxs.push(rx);
            let tel = Arc::clone(&telemetry);
            let cfg = config.clone();
            threads.push(spawn_stream_thread(
                "rt-scarlett-capture",
                scarlett_capture.id,
                DeviceRole::ScarlettCapture,
                cfg.clone(),
                Arc::clone(&fault),
                tx,
                move |stream, fault| {
                    run_scarlett_capture(stream, rb2_prod, cfg.channel_map, tel, fault)
                },
            ));
        }

        // 4. Virtual Render (RB2 -> Kakao In)
        {
            let (tx, rx) = mpsc::sync_channel(1);
            init_rxs.push(rx);
            let tel = Arc::clone(&telemetry);
            let rt = Arc::clone(&route_target);
            let cfg = config.clone();
            threads.push(spawn_stream_thread(
                "rt-virtual-render",
                virtual_render.id,
                DeviceRole::VirtualRender,
                cfg.clone(),
                Arc::clone(&fault),
                tx,
                move |stream, fault| {
                    run_virtual_render(stream, rb2_cons, target_fill, cfg, rt, tel, fault)
                },
            ));
        }

        // Verify all 4 streams initialized cleanly; if any failed, tear all down.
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
            endpoints,
            fault,
            threads,
        })
    }

    // ---- Real-Time Stream Loops (ZERO allocations, ZERO locks, ZERO logging inside loop) ----

    fn run_virtual_capture(
        stream: OpenedStream,
        mut prod: Producer<[f32; 1]>,
        telemetry: Arc<TelemetryAtomics>,
        fault: Arc<RtFaultState>,
    ) {
        let capture: IAudioCaptureClient = match unsafe { stream.client.GetService() } {
            Ok(c) => c,
            Err(e) => {
                fault.record_fault(DeviceRole::VirtualCapture, e.code().0);
                return;
            }
        };

        // Pre-allocate all scratch buffers BEFORE entering the RT loop.
        let max_frames = (stream.buffer_frame_count as usize).max(2048);
        let mut interleaved = vec![0.0_f32; max_frames * stream.channels];
        let mut mono = vec![0.0_f32; max_frames];

        if let Err(e) = unsafe { stream.client.Start() } {
            fault.record_fault(DeviceRole::VirtualCapture, e.code().0);
            return;
        }

        while !fault.should_stop() {
            let wait = unsafe { WaitForSingleObject(stream.event.0, 100) };
            if wait == WAIT_TIMEOUT {
                continue;
            }
            if wait != WAIT_OBJECT_0 {
                fault.record_fault(DeviceRole::VirtualCapture, -1);
                break;
            }

            loop {
                let packet_frames = match unsafe { capture.GetNextPacketSize() } {
                    Ok(n) => n,
                    Err(e) => {
                        fault.record_fault(DeviceRole::VirtualCapture, e.code().0);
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
                    fault.record_fault(DeviceRole::VirtualCapture, e.code().0);
                    break;
                }

                let n = (num_frames as usize).min(max_frames);
                if (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null() {
                    mono[..n].fill(0.0);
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
                    downmix_interleaved_to_mono(
                        &interleaved[..n * stream.channels],
                        stream.channels,
                        &mut mono[..n],
                    );
                }

                if let Err(e) = unsafe { capture.ReleaseBuffer(num_frames) } {
                    fault.record_fault(DeviceRole::VirtualCapture, e.code().0);
                    break;
                }

                let mut overflowed = false;
                for &sample in &mono[..n] {
                    if prod.push([sample]).is_err() {
                        overflowed = true;
                    }
                }
                if overflowed {
                    telemetry.inc_kakao_to_scarlett_overrun();
                }
            }
        }

        let _ = unsafe { stream.client.Stop() };
    }

    fn run_scarlett_render(
        stream: OpenedStream,
        mut cons: Consumer<[f32; 1]>,
        target_fill: usize,
        config: AudioConfig,
        route_target: Arc<AtomicU8>,
        telemetry: Arc<TelemetryAtomics>,
        fault: Arc<RtFaultState>,
    ) {
        let render: IAudioRenderClient = match unsafe { stream.client.GetService() } {
            Ok(r) => r,
            Err(e) => {
                fault.record_fault(DeviceRole::ScarlettRender, e.code().0);
                return;
            }
        };

        let max_frames = (stream.buffer_frame_count as usize).max(2048);
        let mut pulled = vec![[0.0_f32; 1]; max_frames];
        let mut mono = vec![0.0_f32; max_frames];
        let mut out_interleaved = vec![0.0_f32; max_frames * stream.channels];

        let initial_target = RouteTarget::from_u8(route_target.load(Ordering::Relaxed));
        let mut router = ScarlettOutRouter::new(
            initial_target,
            config.ramp_samples(),
            config.output_transition_mode,
            config.channel_map,
        );
        let mut resampler = DriftCompensatingResampler::<1>::new(target_fill, config.sample_rate);

        // Pre-fill WASAPI buffer with silence before Start() (WASAPI best practice).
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
            fault.record_fault(DeviceRole::ScarlettRender, e.code().0);
            return;
        }

        while !fault.should_stop() {
            let wait = unsafe { WaitForSingleObject(stream.event.0, 100) };
            if wait == WAIT_TIMEOUT {
                continue;
            }
            if wait != WAIT_OBJECT_0 {
                fault.record_fault(DeviceRole::ScarlettRender, -1);
                break;
            }

            let padding = match unsafe { stream.client.GetCurrentPadding() } {
                Ok(p) => p,
                Err(e) => {
                    fault.record_fault(DeviceRole::ScarlettRender, e.code().0);
                    break;
                }
            };
            let frames_to_write = stream.buffer_frame_count.saturating_sub(padding);
            if frames_to_write == 0 {
                continue;
            }

            let n = (frames_to_write as usize).min(max_frames);
            let avail = cons.slots();
            telemetry.set_rb_kakao_to_scarlett_fill(avail as u32);

            let stats = resampler.pull_block(&mut pulled[..n], avail, || cons.pop().ok());
            if stats.underrun_occurred {
                telemetry.inc_kakao_to_scarlett_underrun();
            }

            for i in 0..n {
                mono[i] = pulled[i][0];
            }

            let target = RouteTarget::from_u8(route_target.load(Ordering::Relaxed));
            router.set_target(target);
            let peaks = router.process(
                &mono[..n],
                &mut out_interleaved[..n * stream.channels],
                stream.channels,
            );
            telemetry.record_scarlett_out_peaks(
                peaks.kakao_out,
                peaks.scarlett_out_ch1,
                peaks.scarlett_out_ch2,
            );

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
                        fault.record_fault(DeviceRole::ScarlettRender, e.code().0);
                        break;
                    }
                }
                Err(e) => {
                    fault.record_fault(DeviceRole::ScarlettRender, e.code().0);
                    break;
                }
            }
        }

        let _ = unsafe { stream.client.Stop() };
    }

    fn run_scarlett_capture(
        stream: OpenedStream,
        mut prod: Producer<[f32; 2]>,
        channel_map: crate::config::ScarlettChannelMap,
        telemetry: Arc<TelemetryAtomics>,
        fault: Arc<RtFaultState>,
    ) {
        let capture: IAudioCaptureClient = match unsafe { stream.client.GetService() } {
            Ok(c) => c,
            Err(e) => {
                fault.record_fault(DeviceRole::ScarlettCapture, e.code().0);
                return;
            }
        };

        let max_frames = (stream.buffer_frame_count as usize).max(2048);
        let mut interleaved = vec![0.0_f32; max_frames * stream.channels];
        let mut pairs = vec![[0.0_f32; 2]; max_frames];

        if let Err(e) = unsafe { stream.client.Start() } {
            fault.record_fault(DeviceRole::ScarlettCapture, e.code().0);
            return;
        }

        while !fault.should_stop() {
            let wait = unsafe { WaitForSingleObject(stream.event.0, 100) };
            if wait == WAIT_TIMEOUT {
                continue;
            }
            if wait != WAIT_OBJECT_0 {
                fault.record_fault(DeviceRole::ScarlettCapture, -1);
                break;
            }

            loop {
                let packet_frames = match unsafe { capture.GetNextPacketSize() } {
                    Ok(n) => n,
                    Err(e) => {
                        fault.record_fault(DeviceRole::ScarlettCapture, e.code().0);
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
                    fault.record_fault(DeviceRole::ScarlettCapture, e.code().0);
                    break;
                }

                let n = (num_frames as usize).min(max_frames);
                if (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null() {
                    pairs[..n].fill([0.0, 0.0]);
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
                    extract_scarlett_inputs(
                        &interleaved[..n * stream.channels],
                        stream.channels,
                        channel_map,
                        &mut pairs[..n],
                    );
                }

                if let Err(e) = unsafe { capture.ReleaseBuffer(num_frames) } {
                    fault.record_fault(DeviceRole::ScarlettCapture, e.code().0);
                    break;
                }

                let mut overflowed = false;
                for &pair in &pairs[..n] {
                    if prod.push(pair).is_err() {
                        overflowed = true;
                    }
                }
                if overflowed {
                    telemetry.inc_scarlett_to_kakao_overrun();
                }
            }
        }

        let _ = unsafe { stream.client.Stop() };
    }

    fn run_virtual_render(
        stream: OpenedStream,
        mut cons: Consumer<[f32; 2]>,
        target_fill: usize,
        config: AudioConfig,
        route_target: Arc<AtomicU8>,
        telemetry: Arc<TelemetryAtomics>,
        fault: Arc<RtFaultState>,
    ) {
        let render: IAudioRenderClient = match unsafe { stream.client.GetService() } {
            Ok(r) => r,
            Err(e) => {
                fault.record_fault(DeviceRole::VirtualRender, e.code().0);
                return;
            }
        };

        let max_frames = (stream.buffer_frame_count as usize).max(2048);
        let mut pulled = vec![[0.0_f32; 2]; max_frames];
        let mut out_interleaved = vec![0.0_f32; max_frames * stream.channels];

        let initial_target = RouteTarget::from_u8(route_target.load(Ordering::Relaxed));
        let mut router = KakaoInRouter::new(initial_target, config.ramp_samples());
        let mut resampler = DriftCompensatingResampler::<2>::new(target_fill, config.sample_rate);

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
            fault.record_fault(DeviceRole::VirtualRender, e.code().0);
            return;
        }

        while !fault.should_stop() {
            let wait = unsafe { WaitForSingleObject(stream.event.0, 100) };
            if wait == WAIT_TIMEOUT {
                continue;
            }
            if wait != WAIT_OBJECT_0 {
                fault.record_fault(DeviceRole::VirtualRender, -1);
                break;
            }

            let padding = match unsafe { stream.client.GetCurrentPadding() } {
                Ok(p) => p,
                Err(e) => {
                    fault.record_fault(DeviceRole::VirtualRender, e.code().0);
                    break;
                }
            };
            let frames_to_write = stream.buffer_frame_count.saturating_sub(padding);
            if frames_to_write == 0 {
                continue;
            }

            let n = (frames_to_write as usize).min(max_frames);
            let avail = cons.slots();
            telemetry.set_rb_scarlett_to_kakao_fill(avail as u32);

            let stats = resampler.pull_block(&mut pulled[..n], avail, || cons.pop().ok());
            if stats.underrun_occurred {
                telemetry.inc_scarlett_to_kakao_underrun();
            }

            let target = RouteTarget::from_u8(route_target.load(Ordering::Relaxed));
            router.set_target(target);
            let peaks = router.process(
                &pulled[..n],
                &mut out_interleaved[..n * stream.channels],
                stream.channels,
            );
            telemetry.record_scarlett_in_peaks(peaks.scarlett_in_ch1, peaks.scarlett_in_ch2);
            telemetry.record_kakao_in_peak(peaks.kakao_in);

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
                        fault.record_fault(DeviceRole::VirtualRender, e.code().0);
                        break;
                    }
                }
                Err(e) => {
                    fault.record_fault(DeviceRole::VirtualRender, e.code().0);
                    break;
                }
            }
        }

        let _ = unsafe { stream.client.Stop() };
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
                    set_status(&status, EngineStatus::Starting);
                    match start_session(
                        &enumerator,
                        &config,
                        Arc::clone(&route_target),
                        Arc::clone(&telemetry),
                    ) {
                        Ok(sess) => {
                            tracing::info!(
                                "WASAPI 4-stream session started: VCap='{}', VRen='{}', SCap='{}', SRen='{}'",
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

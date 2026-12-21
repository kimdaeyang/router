pub mod config;
pub mod devices;
pub mod graph;
pub mod state;
pub mod telemetry;
pub mod wasapi_io;

pub use config::{
    AudioConfig, ConfigError, DeviceMatch, DeviceSelection, OutputTransitionMode,
    ScarlettChannelMap, UpdateConfig,
};
pub use devices::{enumerate_devices, AudioDeviceInfo, AudioFlow, DeviceRole, EngineError};
pub use state::{InterlockToken, RouteTarget, RouterState, StateMachine, TransitionError};
pub use telemetry::{linear_to_dbfs, TelemetryAtomics, TelemetrySnapshot};
pub use wasapi_io::{ActiveEndpoints, EngineStatus};

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, RwLock};
use wasapi_io::{SupervisorCmd, SupervisorHandle};

/// High-level handle used by the UI to control the real-time audio router safely.
/// Strictly separates UI state/commands from real-time audio threads.
pub struct AudioEngine {
    config: AudioConfig,
    state_machine: StateMachine,
    route_target: Arc<AtomicU8>,
    telemetry: Arc<TelemetryAtomics>,
    status: Arc<RwLock<EngineStatus>>,
    supervisor: SupervisorHandle,
}

impl AudioEngine {
    pub fn new(config: AudioConfig) -> Self {
        let state_machine = StateMachine::new();
        let route_target = Arc::new(AtomicU8::new(state_machine.route_target().as_u8()));
        let telemetry = Arc::new(TelemetryAtomics::new());
        let status = Arc::new(RwLock::new(EngineStatus::Stopped));
        let supervisor = SupervisorHandle::spawn(
            config.clone(),
            Arc::clone(&route_target),
            Arc::clone(&telemetry),
            Arc::clone(&status),
        );

        Self {
            config,
            state_machine,
            route_target,
            telemetry,
            status,
            supervisor,
        }
    }

    pub fn config(&self) -> &AudioConfig {
        &self.config
    }

    pub fn state(&self) -> RouterState {
        self.state_machine.current()
    }

    pub fn state_machine(&self) -> &StateMachine {
        &self.state_machine
    }

    /// Direct state transition (automatically pushes lock-free target to RT audio threads).
    pub fn transition(&mut self, to: RouterState) -> Result<RouterState, TransitionError> {
        let next = self.state_machine.transition(to)?;
        self.sync_route_target();
        Ok(next)
    }

    /// Starts the mandatory safety interlock flow for `OnAir -> PostCall`.
    pub fn request_post_call_interlock(&mut self) -> Result<InterlockToken, TransitionError> {
        self.state_machine.request_post_call_interlock()
    }

    pub fn cancel_interlock(&mut self) {
        self.state_machine.cancel_interlock();
    }

    /// Completes `OnAir -> PostCall` after user explicitly confirms safety interlock.
    pub fn confirm_post_call(
        &mut self,
        token: InterlockToken,
    ) -> Result<RouterState, TransitionError> {
        let next = self.state_machine.confirm_post_call(token)?;
        self.sync_route_target();
        Ok(next)
    }

    pub fn start(&self) {
        self.supervisor.send(SupervisorCmd::Start);
    }

    pub fn stop(&self) {
        self.supervisor.send(SupervisorCmd::Stop);
    }

    pub fn retry_now(&self) {
        self.supervisor.send(SupervisorCmd::RetryNow);
    }

    pub fn apply_config(&mut self, new_config: AudioConfig) -> Result<(), ConfigError> {
        new_config.validate()?;
        self.config = new_config.clone();
        self.supervisor
            .send(SupervisorCmd::UpdateConfig(Box::new(new_config)));
        Ok(())
    }

    pub fn status(&self) -> EngineStatus {
        self.status
            .read()
            .map(|g| g.clone())
            .unwrap_or(EngineStatus::Stopped)
    }

    pub fn telemetry_snapshot(&self) -> TelemetrySnapshot {
        self.telemetry.take_snapshot()
    }

    pub fn reset_telemetry_counters(&self) {
        self.telemetry.reset_counters();
    }

    #[inline]
    fn sync_route_target(&self) {
        self.route_target.store(
            self.state_machine.route_target().as_u8(),
            Ordering::Release,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn engine_reports_missing_device_error_without_crashing() {
        let mut cfg = AudioConfig::default();
        cfg.devices.virtual_capture = DeviceMatch::by_name("__NON_EXISTENT_VIRTUAL_DEVICE_XYZ__");
        cfg.auto_retry_ms = 5000;

        let engine = AudioEngine::new(cfg);
        engine.start();

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_error = false;
        while Instant::now() < deadline {
            if let EngineStatus::Error { error, auto_retry } = engine.status() {
                assert!(matches!(
                    error,
                    EngineError::DeviceNotFound {
                        role: DeviceRole::VirtualCapture,
                        ..
                    }
                ));
                assert!(auto_retry);
                saw_error = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }

        assert!(saw_error, "expected EngineStatus::Error for missing device");
        engine.stop();
    }
}

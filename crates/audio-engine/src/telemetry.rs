use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Lock-free telemetry shared between real-time audio callbacks and the UI thread.
/// Audio threads only perform relaxed atomic operations; zero locks and zero allocations.
#[derive(Debug, Default)]
pub struct TelemetryAtomics {
    peak_scarlett_in_ch1: AtomicU32,
    peak_scarlett_in_ch2: AtomicU32,
    peak_scarlett_out_ch1: AtomicU32,
    peak_scarlett_out_ch2: AtomicU32,
    peak_kakao_out: AtomicU32,
    peak_kakao_in: AtomicU32,

    rb_kakao_to_scarlett_underruns: AtomicU64,
    rb_kakao_to_scarlett_overruns: AtomicU64,
    rb_scarlett_to_kakao_underruns: AtomicU64,
    rb_scarlett_to_kakao_overruns: AtomicU64,

    rb_kakao_to_scarlett_fill: AtomicU32,
    rb_scarlett_to_kakao_fill: AtomicU32,
}

/// Point-in-time snapshot consumed by the UI at ~60 Hz.
#[derive(Debug, Clone, Copy, Default)]
pub struct TelemetrySnapshot {
    pub peak_scarlett_in_ch1: f32,
    pub peak_scarlett_in_ch2: f32,
    pub peak_scarlett_out_ch1: f32,
    pub peak_scarlett_out_ch2: f32,
    pub peak_kakao_out: f32,
    pub peak_kakao_in: f32,

    pub kakao_to_scarlett_underruns: u64,
    pub kakao_to_scarlett_overruns: u64,
    pub scarlett_to_kakao_underruns: u64,
    pub scarlett_to_kakao_overruns: u64,

    pub rb_kakao_to_scarlett_fill: u32,
    pub rb_scarlett_to_kakao_fill: u32,
}

impl TelemetrySnapshot {
    pub fn total_underruns(&self) -> u64 {
        self.kakao_to_scarlett_underruns + self.scarlett_to_kakao_underruns
    }

    pub fn total_overruns(&self) -> u64 {
        self.kakao_to_scarlett_overruns + self.scarlett_to_kakao_overruns
    }
}

/// Converts linear amplitude (0.0..=1.0+) to dBFS, floored at -60.0 dBFS.
pub fn linear_to_dbfs(linear: f32) -> f32 {
    if linear <= 1e-3 {
        -60.0
    } else {
        (20.0 * linear.log10()).clamp(-60.0, 6.0)
    }
}

/// Stores the maximum of non-negative finite `f32` values using monotonic IEEE-754 bit ordering.
#[inline]
fn atomic_fetch_max_peak(atom: &AtomicU32, peak: f32) {
    let clamped = if peak.is_finite() && peak > 0.0 {
        peak.min(4.0)
    } else {
        0.0
    };
    atom.fetch_max(clamped.to_bits(), Ordering::Relaxed);
}

impl TelemetryAtomics {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn record_scarlett_in_peaks(&self, ch1: f32, ch2: f32) {
        atomic_fetch_max_peak(&self.peak_scarlett_in_ch1, ch1);
        atomic_fetch_max_peak(&self.peak_scarlett_in_ch2, ch2);
    }

    #[inline]
    pub fn record_scarlett_out_peaks(&self, kakao_out: f32, out_ch1: f32, out_ch2: f32) {
        atomic_fetch_max_peak(&self.peak_kakao_out, kakao_out);
        atomic_fetch_max_peak(&self.peak_scarlett_out_ch1, out_ch1);
        atomic_fetch_max_peak(&self.peak_scarlett_out_ch2, out_ch2);
    }

    #[inline]
    pub fn record_kakao_in_peak(&self, kakao_in: f32) {
        atomic_fetch_max_peak(&self.peak_kakao_in, kakao_in);
    }

    #[inline]
    pub fn inc_kakao_to_scarlett_underrun(&self) {
        self.rb_kakao_to_scarlett_underruns
            .fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn inc_kakao_to_scarlett_overrun(&self) {
        self.rb_kakao_to_scarlett_overruns
            .fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn inc_scarlett_to_kakao_underrun(&self) {
        self.rb_scarlett_to_kakao_underruns
            .fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn inc_scarlett_to_kakao_overrun(&self) {
        self.rb_scarlett_to_kakao_overruns
            .fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn set_rb_kakao_to_scarlett_fill(&self, frames: u32) {
        self.rb_kakao_to_scarlett_fill
            .store(frames, Ordering::Relaxed);
    }

    #[inline]
    pub fn set_rb_scarlett_to_kakao_fill(&self, frames: u32) {
        self.rb_scarlett_to_kakao_fill
            .store(frames, Ordering::Relaxed);
    }

    /// Atomically reads and resets transient peak holds while reading cumulative counters.
    pub fn take_snapshot(&self) -> TelemetrySnapshot {
        TelemetrySnapshot {
            peak_scarlett_in_ch1: f32::from_bits(
                self.peak_scarlett_in_ch1.swap(0, Ordering::Relaxed),
            ),
            peak_scarlett_in_ch2: f32::from_bits(
                self.peak_scarlett_in_ch2.swap(0, Ordering::Relaxed),
            ),
            peak_scarlett_out_ch1: f32::from_bits(
                self.peak_scarlett_out_ch1.swap(0, Ordering::Relaxed),
            ),
            peak_scarlett_out_ch2: f32::from_bits(
                self.peak_scarlett_out_ch2.swap(0, Ordering::Relaxed),
            ),
            peak_kakao_out: f32::from_bits(self.peak_kakao_out.swap(0, Ordering::Relaxed)),
            peak_kakao_in: f32::from_bits(self.peak_kakao_in.swap(0, Ordering::Relaxed)),

            kakao_to_scarlett_underruns: self
                .rb_kakao_to_scarlett_underruns
                .load(Ordering::Relaxed),
            kakao_to_scarlett_overruns: self.rb_kakao_to_scarlett_overruns.load(Ordering::Relaxed),
            scarlett_to_kakao_underruns: self
                .rb_scarlett_to_kakao_underruns
                .load(Ordering::Relaxed),
            scarlett_to_kakao_overruns: self.rb_scarlett_to_kakao_overruns.load(Ordering::Relaxed),

            rb_kakao_to_scarlett_fill: self.rb_kakao_to_scarlett_fill.load(Ordering::Relaxed),
            rb_scarlett_to_kakao_fill: self.rb_scarlett_to_kakao_fill.load(Ordering::Relaxed),
        }
    }

    pub fn reset_counters(&self) {
        self.rb_kakao_to_scarlett_underruns
            .store(0, Ordering::Relaxed);
        self.rb_kakao_to_scarlett_overruns
            .store(0, Ordering::Relaxed);
        self.rb_scarlett_to_kakao_underruns
            .store(0, Ordering::Relaxed);
        self.rb_scarlett_to_kakao_overruns
            .store(0, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_telemetry_tracks_max_and_resets_on_snapshot() {
        let t = TelemetryAtomics::new();
        t.record_scarlett_in_peaks(0.2, 0.8);
        t.record_scarlett_in_peaks(0.6, 0.3);
        t.inc_kakao_to_scarlett_underrun();

        let snap1 = t.take_snapshot();
        assert!((snap1.peak_scarlett_in_ch1 - 0.6).abs() < 1e-6);
        assert!((snap1.peak_scarlett_in_ch2 - 0.8).abs() < 1e-6);
        assert_eq!(snap1.total_underruns(), 1);

        let snap2 = t.take_snapshot();
        assert_eq!(snap2.peak_scarlett_in_ch1, 0.0);
        assert_eq!(snap2.peak_scarlett_in_ch2, 0.0);
        assert_eq!(snap2.total_underruns(), 1);
    }
}

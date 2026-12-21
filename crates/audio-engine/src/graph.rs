use crate::config::{OutputTransitionMode, ScarlettChannelMap};
use crate::state::RouteTarget;

/// Sample-accurate dual-channel gain ramp for glitch-free switching.
/// Zero allocations, lock-free, safe for real-time audio callbacks.
#[derive(Debug, Clone)]
pub struct DualChannelRamp {
    mode: OutputTransitionMode,
    ramp_samples: u32,
    target: RouteTarget,
    g_ch1: f32,
    g_ch2: f32,
}

impl DualChannelRamp {
    pub fn new(initial: RouteTarget, ramp_samples: u32, mode: OutputTransitionMode) -> Self {
        let (g_ch1, g_ch2) = match initial {
            RouteTarget::WriterCh1 => (1.0, 0.0),
            RouteTarget::MixerCh2 => (0.0, 1.0),
        };
        Self {
            mode,
            ramp_samples: ramp_samples.max(2),
            target: initial,
            g_ch1,
            g_ch2,
        }
    }

    #[inline]
    pub fn set_target(&mut self, target: RouteTarget) {
        self.target = target;
    }

    #[inline]
    pub fn target(&self) -> RouteTarget {
        self.target
    }

    #[inline]
    pub fn current_gains(&self) -> (f32, f32) {
        (self.g_ch1, self.g_ch2)
    }

    /// Advances the ramp by 1 sample and returns `(gain_ch1, gain_ch2)`.
    #[inline]
    pub fn next_sample(&mut self) -> (f32, f32) {
        match self.mode {
            OutputTransitionMode::Crossfade => {
                let step = 1.0 / (self.ramp_samples as f32);
                match self.target {
                    RouteTarget::WriterCh1 => {
                        self.g_ch1 = (self.g_ch1 + step).min(1.0);
                        self.g_ch2 = (self.g_ch2 - step).max(0.0);
                    }
                    RouteTarget::MixerCh2 => {
                        self.g_ch1 = (self.g_ch1 - step).max(0.0);
                        self.g_ch2 = (self.g_ch2 + step).min(1.0);
                    }
                }
            }
            OutputTransitionMode::BreakBeforeMake => {
                // Split total ramp_samples into two equal halves: fade-out old -> fade-in new.
                let half = (self.ramp_samples / 2).max(1) as f32;
                let step = 1.0 / half;
                match self.target {
                    RouteTarget::WriterCh1 => {
                        if self.g_ch2 > 0.0 {
                            self.g_ch2 = (self.g_ch2 - step).max(0.0);
                        } else if self.g_ch1 < 1.0 {
                            self.g_ch1 = (self.g_ch1 + step).min(1.0);
                        }
                    }
                    RouteTarget::MixerCh2 => {
                        if self.g_ch1 > 0.0 {
                            self.g_ch1 = (self.g_ch1 - step).max(0.0);
                        } else if self.g_ch2 < 1.0 {
                            self.g_ch2 = (self.g_ch2 + step).min(1.0);
                        }
                    }
                }
            }
        }
        (self.g_ch1, self.g_ch2)
    }
}

/// Per-block peak measurements returned by `ScarlettOutRouter`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ScarlettOutPeaks {
    pub kakao_out: f32,
    pub scarlett_out_ch1: f32,
    pub scarlett_out_ch2: f32,
}

/// Routes mono KakaoTalk output (`Kakao Out`) into Scarlett 2i2 interleaved render buffer
/// (`Out 1` = Writer, `Out 2` = Broadcast Mixer) with sample-accurate ramp.
#[derive(Debug, Clone)]
pub struct ScarlettOutRouter {
    ramp: DualChannelRamp,
    channel_map: ScarlettChannelMap,
}

impl ScarlettOutRouter {
    pub fn new(
        initial: RouteTarget,
        ramp_samples: u32,
        mode: OutputTransitionMode,
        channel_map: ScarlettChannelMap,
    ) -> Self {
        Self {
            ramp: DualChannelRamp::new(initial, ramp_samples, mode),
            channel_map,
        }
    }

    #[inline]
    pub fn set_target(&mut self, target: RouteTarget) {
        self.ramp.set_target(target);
    }

    /// Processes `frames` mono samples into interleaved `out_interleaved` with `out_channels` channels.
    /// No allocations, no locks.
    pub fn process(
        &mut self,
        kakao_out_mono: &[f32],
        out_interleaved: &mut [f32],
        out_channels: usize,
    ) -> ScarlettOutPeaks {
        debug_assert!(out_channels >= self.channel_map.min_render_channels());
        let frames = kakao_out_mono
            .len()
            .min(out_interleaved.len() / out_channels.max(1));

        let mut peak_kakao = 0.0_f32;
        let mut peak_ch1 = 0.0_f32;
        let mut peak_ch2 = 0.0_f32;

        let ch1_idx = self.channel_map.writer_out_ch;
        let ch2_idx = self.channel_map.mixer_out_ch;

        for (i, &sample) in kakao_out_mono.iter().take(frames).enumerate() {
            let (g1, g2) = self.ramp.next_sample();
            let out1 = sample * g1;
            let out2 = sample * g2;

            peak_kakao = peak_kakao.max(sample.abs());
            peak_ch1 = peak_ch1.max(out1.abs());
            peak_ch2 = peak_ch2.max(out2.abs());

            let frame_slice = &mut out_interleaved[i * out_channels..(i + 1) * out_channels];
            for s in frame_slice.iter_mut() {
                *s = 0.0;
            }
            if ch1_idx < out_channels {
                frame_slice[ch1_idx] = out1;
            }
            if ch2_idx < out_channels {
                frame_slice[ch2_idx] = out2;
            }
        }

        ScarlettOutPeaks {
            kakao_out: peak_kakao,
            scarlett_out_ch1: peak_ch1,
            scarlett_out_ch2: peak_ch2,
        }
    }
}

/// Per-block peak measurements returned by `KakaoInRouter`.
#[derive(Debug, Clone, Copy, Default)]
pub struct KakaoInPeaks {
    pub scarlett_in_ch1: f32,
    pub scarlett_in_ch2: f32,
    pub kakao_in: f32,
}

/// Mixes Scarlett 2i2 `[in_ch1_writer, in_ch2_mixer]` frames into Virtual Render output
/// (`Kakao In`) using a smooth crossfade ramp so the caller hears zero clicks/pops.
#[derive(Debug, Clone)]
pub struct KakaoInRouter {
    ramp: DualChannelRamp,
}

impl KakaoInRouter {
    pub fn new(initial: RouteTarget, ramp_samples: u32) -> Self {
        Self {
            // Always Crossfade on Kakao In so the caller never hears a silent gap or click.
            ramp: DualChannelRamp::new(initial, ramp_samples, OutputTransitionMode::Crossfade),
        }
    }

    #[inline]
    pub fn set_target(&mut self, target: RouteTarget) {
        self.ramp.set_target(target);
    }

    /// Processes stereo `[writer_in, mixer_in]` frames into interleaved `kakao_in_out`
    /// (duplicating the mono mix across all output channels of the virtual render endpoint).
    pub fn process(
        &mut self,
        scarlett_in_pairs: &[[f32; 2]],
        kakao_in_out: &mut [f32],
        out_channels: usize,
    ) -> KakaoInPeaks {
        let ch = out_channels.max(1);
        let frames = scarlett_in_pairs.len().min(kakao_in_out.len() / ch);

        let mut peak_in1 = 0.0_f32;
        let mut peak_in2 = 0.0_f32;
        let mut peak_kakao = 0.0_f32;

        for (i, &[in1, in2]) in scarlett_in_pairs.iter().take(frames).enumerate() {
            let (g1, g2) = self.ramp.next_sample();
            let mixed = (in1 * g1 + in2 * g2).clamp(-1.0, 1.0);

            peak_in1 = peak_in1.max(in1.abs());
            peak_in2 = peak_in2.max(in2.abs());
            peak_kakao = peak_kakao.max(mixed.abs());

            let frame_slice = &mut kakao_in_out[i * ch..(i + 1) * ch];
            for s in frame_slice.iter_mut() {
                *s = mixed;
            }
        }

        KakaoInPeaks {
            scarlett_in_ch1: peak_in1,
            scarlett_in_ch2: peak_in2,
            kakao_in: peak_kakao,
        }
    }
}

/// Extracts mono downmix from an interleaved capture buffer into `dst` (e.g. Kakao Out).
pub fn downmix_interleaved_to_mono(
    src_interleaved: &[f32],
    src_channels: usize,
    dst: &mut [f32],
) -> usize {
    let ch = src_channels.max(1);
    let frames = (src_interleaved.len() / ch).min(dst.len());
    let inv_ch = 1.0 / (ch as f32);

    if ch == 1 {
        dst[..frames].copy_from_slice(&src_interleaved[..frames]);
    } else {
        for (i, out) in dst.iter_mut().take(frames).enumerate() {
            let base = i * ch;
            let mut sum = 0.0_f32;
            for c in 0..ch {
                sum += src_interleaved[base + c];
            }
            *out = sum * inv_ch;
        }
    }
    frames
}

/// Extracts `(writer_in_ch, mixer_in_ch)` from interleaved Scarlett 2i2 capture buffer.
pub fn extract_scarlett_inputs(
    src_interleaved: &[f32],
    src_channels: usize,
    map: ScarlettChannelMap,
    dst: &mut [[f32; 2]],
) -> usize {
    let ch = src_channels.max(1);
    let frames = (src_interleaved.len() / ch).min(dst.len());
    for (i, pair) in dst.iter_mut().take(frames).enumerate() {
        let base = i * ch;
        let in1 = if map.writer_in_ch < ch {
            src_interleaved[base + map.writer_in_ch]
        } else {
            0.0
        };
        let in2 = if map.mixer_in_ch < ch {
            src_interleaved[base + map.mixer_in_ch]
        } else {
            0.0
        };
        *pair = [in1, in2];
    }
    frames
}

/// Zero-allocation adaptive linear resampler with PI fill-level controller.
/// Compensates for clock drift between Focusrite Scarlett 2i2 hardware clock and
/// OS-timed virtual audio cable clocks so long broadcasts never underrun or overrun.
#[derive(Debug, Clone)]
pub struct DriftCompensatingResampler<const CH: usize> {
    target_fill: f64,
    max_skew: f64,
    kp: f64,
    ki: f64,
    integral: f64,
    frac_pos: f64,
    prev_frame: [f32; CH],
    curr_frame: [f32; CH],
    primed: bool,
    underrun_recovery_gain: f32,
    recovery_step: f32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ResampleBlockStats {
    pub underrun_occurred: bool,
    pub effective_ratio: f64,
}

impl<const CH: usize> DriftCompensatingResampler<CH> {
    /// Creates a new drift compensator targeting `target_fill_frames` buffered in the SPSC queue.
    pub fn new(target_fill_frames: usize, sample_rate: u32) -> Self {
        // 5ms gentle fade-in on recovery from a severe underrun to avoid hard clicks.
        let recovery_samples = ((sample_rate as f32) * 0.005).max(1.0);
        Self {
            target_fill: target_fill_frames.max(64) as f64,
            max_skew: 0.005, // +/- 0.5% (handles up to 5000 ppm crystal drift silently)
            kp: 0.000_025,
            ki: 0.000_000_15,
            integral: 0.0,
            frac_pos: 0.0,
            prev_frame: [0.0; CH],
            curr_frame: [0.0; CH],
            primed: false,
            underrun_recovery_gain: 1.0,
            recovery_step: 1.0 / recovery_samples,
        }
    }

    pub fn reset(&mut self) {
        self.integral = 0.0;
        self.frac_pos = 0.0;
        self.prev_frame = [0.0; CH];
        self.curr_frame = [0.0; CH];
        self.primed = false;
        self.underrun_recovery_gain = 0.0;
    }

    /// Pulls resampled frames into `dst`, using `available_frames` and `pop_frame` from an SPSC consumer.
    /// Zero allocations, lock-free.
    pub fn pull_block<F>(
        &mut self,
        dst: &mut [[f32; CH]],
        available_frames: usize,
        mut pop_frame: F,
    ) -> ResampleBlockStats
    where
        F: FnMut() -> Option<[f32; CH]>,
    {
        // Wait until initial prefill reaches ~50% of target_fill so we start centered.
        if !self.primed {
            if available_frames < ((self.target_fill * 0.5) as usize).max(2) {
                for out in dst.iter_mut() {
                    *out = [0.0; CH];
                }
                return ResampleBlockStats {
                    underrun_occurred: false,
                    effective_ratio: 1.0,
                };
            }
            if let (Some(f0), Some(f1)) = (pop_frame(), pop_frame()) {
                self.prev_frame = f0;
                self.curr_frame = f1;
                self.frac_pos = 0.0;
                self.primed = true;
                self.underrun_recovery_gain = 0.0;
            } else {
                for out in dst.iter_mut() {
                    *out = [0.0; CH];
                }
                return ResampleBlockStats {
                    underrun_occurred: true,
                    effective_ratio: 1.0,
                };
            }
        }

        // PI controller compares post-block fill level against target_fill so steady-state
        // remaining headroom after popping `dst.len()` frames stays centered at `target_fill`.
        let post_block_fill = (available_frames as f64) - (dst.len() as f64);
        let error = post_block_fill - self.target_fill;
        self.integral = (self.integral + error).clamp(-50_000.0, 50_000.0);
        let skew = (self.kp * error + self.ki * self.integral).clamp(-self.max_skew, self.max_skew);
        let ratio = 1.0 + skew;

        let mut underrun = false;

        for out in dst.iter_mut() {
            while self.frac_pos >= 1.0 {
                self.frac_pos -= 1.0;
                if let Some(next) = pop_frame() {
                    self.prev_frame = self.curr_frame;
                    self.curr_frame = next;
                } else {
                    // Underrun: gently decay last frame to 0 to avoid DC pop.
                    underrun = true;
                    self.prev_frame = self.curr_frame;
                    for sample in &mut self.curr_frame {
                        *sample *= 0.92;
                    }
                    self.underrun_recovery_gain = 0.0;
                    break;
                }
            }

            let t = self.frac_pos as f32;
            let gain = if underrun {
                1.0
            } else {
                self.underrun_recovery_gain =
                    (self.underrun_recovery_gain + self.recovery_step).min(1.0);
                self.underrun_recovery_gain
            };

            for c in 0..CH {
                let interp = self.prev_frame[c] + (self.curr_frame[c] - self.prev_frame[c]) * t;
                out[c] = interp * gain;
            }

            self.frac_pos += ratio;
        }

        ResampleBlockStats {
            underrun_occurred: underrun,
            effective_ratio: ratio,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn break_before_make_has_zero_cross_bleed_and_smooth_transitions() {
        let ramp_samples = 960; // 20ms @ 48kHz
        let mut router = ScarlettOutRouter::new(
            RouteTarget::WriterCh1,
            ramp_samples,
            OutputTransitionMode::BreakBeforeMake,
            ScarlettChannelMap::default(),
        );

        let input = vec![1.0_f32; 1200];
        let mut out = vec![0.0_f32; 1200 * 2];

        // Trigger switch to MixerCh2
        router.set_target(RouteTarget::MixerCh2);
        router.process(&input, &mut out, 2);

        let mut prev_out1 = 1.0_f32;
        let mut prev_out2 = 0.0_f32;
        let max_step = 1.0 / ((ramp_samples / 2) as f32) + 1e-4;

        for i in 0..1200 {
            let o1 = out[i * 2];
            let o2 = out[i * 2 + 1];
            // Never both active simultaneously!
            assert!(
                o1 == 0.0 || o2 == 0.0,
                "cross-bleed at sample {i}: out1={o1}, out2={o2}"
            );
            // No sudden pop / discontinuity
            assert!(
                (o1 - prev_out1).abs() <= max_step,
                "discontinuity on out1 at sample {i}: {prev_out1} -> {o1}"
            );
            assert!(
                (o2 - prev_out2).abs() <= max_step,
                "discontinuity on out2 at sample {i}: {prev_out2} -> {o2}"
            );
            prev_out1 = o1;
            prev_out2 = o2;
        }

        // After 960 samples, fully settled on Out 2
        assert!((out[1199 * 2] - 0.0).abs() < 1e-6);
        assert!((out[1199 * 2 + 1] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn kakao_in_crossfade_is_continuous_and_switches_sources() {
        let ramp_samples = 960;
        let mut router = KakaoInRouter::new(RouteTarget::WriterCh1, ramp_samples);

        // Ch1 = +0.5, Ch2 = -0.5
        let in_pairs = vec![[0.5_f32, -0.5_f32]; 1200];
        let mut out = vec![0.0_f32; 1200 * 2]; // stereo virtual device

        router.set_target(RouteTarget::MixerCh2);
        let peaks = router.process(&in_pairs, &mut out, 2);

        assert!((peaks.scarlett_in_ch1 - 0.5).abs() < 1e-6);
        assert!((peaks.scarlett_in_ch2 - 0.5).abs() < 1e-6);

        let mut prev = 0.5_f32;
        for i in 0..1200 {
            let l = out[i * 2];
            let r = out[i * 2 + 1];
            assert_eq!(l, r); // mono duplicated cleanly to stereo
            assert!((l - prev).abs() < 0.005, "click detected at sample {i}: {prev} -> {l}");
            prev = l;
        }

        // Fully transitioned to Ch2 (-0.5)
        assert!((out[1199 * 2] - (-0.5)).abs() < 1e-5);
    }

    #[test]
    fn drift_compensator_tracks_200ppm_clock_mismatch_without_underrun() {
        // Simulate 10 seconds at 48kHz where producer is 200 ppm faster than consumer.
        let sample_rate = 48_000_u32;
        let block = 480_usize; // 10ms
        let target_fill = block * 3; // 1440 frames
        let mut resampler = DriftCompensatingResampler::<1>::new(target_fill, sample_rate);
        let mut queue: VecDeque<[f32; 1]> = VecDeque::with_capacity(block * 10);
        let mut dst = vec![[0.0_f32; 1]; block];

        // Prefill to target_fill
        for _ in 0..target_fill {
            queue.push_back([0.25]);
        }

        let mut frac_prod = 0.0_f64;
        let prod_rate = (block as f64) * 1.0002; // +200 ppm faster producer
        let mut underruns = 0_u32;

        for _ in 0..1000 {
            // 1000 * 10ms = 10 seconds
            frac_prod += prod_rate;
            let to_push = frac_prod.floor() as usize;
            frac_prod -= to_push as f64;
            for _ in 0..to_push {
                queue.push_back([0.25]);
            }

            let avail = queue.len();
            let stats = resampler.pull_block(&mut dst, avail, || queue.pop_front());
            if stats.underrun_occurred {
                underruns += 1;
            }
        }

        assert_eq!(underruns, 0);
        // Queue should stay bounded near target_fill (not runaway growing!)
        assert!(
            (queue.len() as isize - target_fill as isize).abs() < 150,
            "drift compensator failed to stabilize queue fill: len={}, target={target_fill}",
            queue.len()
        );
    }
}

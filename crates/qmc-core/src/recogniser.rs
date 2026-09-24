//! Deterministic port of the rule layer of `MultiLayerRecogniser` (ThinLine / HMCP reference).
//!
//! Every validator must reach a bit-identical result, so all arithmetic is integer fixed-point
//! (`SCALE` = 1e6); floating point and the PyTorch encoder are deliberately NOT ported. The
//! source encoder/classifier was untrained ("neural_max_probability_untrained"), so the rule
//! layer is the only part that carried a decision. `app/filters.py` was not available, so the
//! filter definitions below are this module's own and are documented as such:
//!
//! * moving average: centred window of 3, truncated at the edges;
//! * normalise: z-score `(f - mean) / std` (population std); zero field if std == 0;
//! * mirror symmetry error: mean |z[i] - z[n-1-i]|;
//! * energy proxy: mean squared first difference of z (gradient energy);
//! * noise: population std of (raw - filtered), in raw units.
//!
//! The output is an advisory assessment attached to a contribution. It is not a verdict;
//! acceptance still requires a validator quorum.

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

pub const SCALE: i128 = 1_000_000;
pub const MIN_SAMPLES: usize = 3;
pub const MAX_SAMPLES: usize = 4096;
pub const MAX_ABS_VALUE: i64 = 1_000_000_000_000; // 1e6 in raw units at SCALE

/// A 1-D field sample sequence in fixed-point micro-units (value * 1e6).
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct FieldObservation {
    pub values: Vec<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldLabel {
    StableSymmetric,
    SymmetryBreaking,
    NoisyAnomaly,
    HighEnergyTransition,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct FieldAssessment {
    pub label: FieldLabel,
    /// Rule confidence from the reference implementation, in parts per million.
    pub confidence_ppm: u32,
    pub symmetry_error: i64,
    pub energy_proxy: i64,
    pub noise_level: i64,
    pub mean_field: i64,
}

fn isqrt(v: i128) -> i128 {
    debug_assert!(v >= 0);
    (v as u128).isqrt() as i128
}

fn mean(xs: &[i128]) -> i128 {
    xs.iter().sum::<i128>() / xs.len() as i128
}

fn pop_std(xs: &[i128]) -> i128 {
    let m = mean(xs);
    isqrt(xs.iter().map(|x| (x - m) * (x - m)).sum::<i128>() / xs.len() as i128)
}

pub fn assess(obs: &FieldObservation) -> Result<FieldAssessment, &'static str> {
    let n = obs.values.len();
    if !(MIN_SAMPLES..=MAX_SAMPLES).contains(&n) {
        return Err("observation must contain 3..=4096 samples");
    }
    if obs.values.iter().any(|v| v.unsigned_abs() > MAX_ABS_VALUE as u64) {
        return Err("observation value out of range");
    }
    let raw: Vec<i128> = obs.values.iter().map(|&v| v as i128).collect();

    let filtered: Vec<i128> = (0..n)
        .map(|i| {
            let lo = i.saturating_sub(1);
            let hi = (i + 1).min(n - 1);
            raw[lo..=hi].iter().sum::<i128>() / (hi - lo + 1) as i128
        })
        .collect();

    let m = mean(&filtered);
    let sd = pop_std(&filtered);
    let z: Vec<i128> = filtered.iter().map(|f| if sd == 0 { 0 } else { (f - m) * SCALE / sd }).collect();

    let symmetry_error = (0..n).map(|i| (z[i] - z[n - 1 - i]).abs()).sum::<i128>() / n as i128;
    let energy = z.windows(2).map(|w| (w[1] - w[0]) * (w[1] - w[0]) / SCALE).sum::<i128>() / (n - 1) as i128;
    let residual: Vec<i128> = raw.iter().zip(&filtered).map(|(r, f)| r - f).collect();
    let noise = pop_std(&residual);

    let s = SCALE;
    let (label, confidence_ppm) = if energy > 3 * s {
        (FieldLabel::HighEnergyTransition, 860_000)
    } else if noise > 3 * s / 2 {
        (FieldLabel::NoisyAnomaly, 820_000)
    } else if symmetry_error > s {
        (FieldLabel::SymmetryBreaking, 840_000)
    } else if symmetry_error < s / 5 && energy < 2 * s {
        (FieldLabel::StableSymmetric, 880_000)
    } else {
        (FieldLabel::Unknown, 550_000)
    };

    Ok(FieldAssessment {
        label,
        confidence_ppm,
        symmetry_error: symmetry_error as i64,
        energy_proxy: energy as i64,
        noise_level: noise as i64,
        mean_field: mean(&raw) as i64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(vals: &[f64]) -> FieldObservation {
        FieldObservation { values: vals.iter().map(|v| (v * 1e6).round() as i64).collect() }
    }

    #[test]
    fn symmetric_smooth_field_is_stable() {
        let v: Vec<f64> = (0..33)
            .map(|i| {
                let x = (i as f64 - 16.0) / 16.0;
                1.0 - x * x
            })
            .collect();
        assert_eq!(assess(&obs(&v)).unwrap().label, FieldLabel::StableSymmetric);
    }

    #[test]
    fn ramp_breaks_mirror_symmetry() {
        let v: Vec<f64> = (0..33).map(|i| i as f64 * 0.01).collect();
        assert_eq!(assess(&obs(&v)).unwrap().label, FieldLabel::SymmetryBreaking);
    }

    #[test]
    fn alternating_field_is_high_energy() {
        let v: Vec<f64> = (0..32).map(|i| if i % 2 == 0 { 5.0 } else { -5.0 }).collect();
        assert_eq!(assess(&obs(&v)).unwrap().label, FieldLabel::HighEnergyTransition);
    }

    #[test]
    fn jitter_on_large_smooth_field_is_noisy() {
        let v: Vec<f64> = (0..65)
            .map(|i| {
                let x = (i as f64 - 32.0) / 32.0;
                let jitter = [3.0, -2.0, 1.0, -3.0, 2.5][i % 5];
                100.0 * (1.0 - x * x) + jitter
            })
            .collect();
        assert_eq!(assess(&obs(&v)).unwrap().label, FieldLabel::NoisyAnomaly);
    }

    #[test]
    fn deterministic_and_bounded() {
        let v = obs(&[0.1, 0.4, -0.2, 0.9, 0.3]);
        assert_eq!(assess(&v), assess(&v));
        assert!(assess(&obs(&[1.0, 2.0])).is_err());
        assert!(assess(&FieldObservation { values: vec![i64::MAX, 0, 0] }).is_err());
    }
}

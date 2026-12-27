//! Automated DSP verification metrics (null cancellation, peak, RMS dBFS).

/// Default null-cancellation ceiling mandated by `.antigravity/rules.md`.
pub const DEFAULT_NULL_GATE_DBFS: f64 = -130.0;

/// Result of comparing a reference buffer against an actual rendered buffer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NullReport {
    pub peak_residual_linear: f64,
    pub peak_residual_dbfs: f64,
    pub rms_residual_dbfs: f64,
    pub samples_compared: usize,
}

impl NullReport {
    /// Returns `true` if `peak_residual_dbfs` is strictly below `ceiling_dbfs`.
    #[inline]
    pub fn passes_gate(&self, ceiling_dbfs: f64) -> bool {
        self.peak_residual_dbfs < ceiling_dbfs
    }
}

/// Converts a non-negative linear amplitude to dBFS (`-inf` for exact zero).
#[inline]
pub fn linear_to_dbfs(linear: f64) -> f64 {
    if linear <= 0.0 {
        f64::NEG_INFINITY
    } else {
        20.0 * linear.log10()
    }
}

/// Computes peak amplitude in dBFS for `samples`.
pub fn compute_peak_dbfs(samples: &[f32]) -> f64 {
    let mut peak = 0.0_f64;
    for &s in samples {
        let a = (s as f64).abs();
        if a > peak {
            peak = a;
        }
    }
    linear_to_dbfs(peak)
}

/// Computes RMS amplitude in dBFS for `samples`.
pub fn compute_rms_dbfs(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return f64::NEG_INFINITY;
    }
    let mut sum_sq = 0.0_f64;
    for &s in samples {
        let v = s as f64;
        sum_sq += v * v;
    }
    linear_to_dbfs((sum_sq / samples.len() as f64).sqrt())
}

/// Computes the sample-by-sample residual (`actual - reference`) in double
/// precision. Compares `min(reference.len(), actual.len())` samples.
pub fn compute_null_report(reference: &[f32], actual: &[f32]) -> NullReport {
    let n = reference.len().min(actual.len());
    if n == 0 {
        return NullReport {
            peak_residual_linear: 0.0,
            peak_residual_dbfs: f64::NEG_INFINITY,
            rms_residual_dbfs: f64::NEG_INFINITY,
            samples_compared: 0,
        };
    }

    let mut peak = 0.0_f64;
    let mut sum_sq = 0.0_f64;
    for i in 0..n {
        let diff = (actual[i] as f64) - (reference[i] as f64);
        let abs_diff = diff.abs();
        if abs_diff > peak {
            peak = abs_diff;
        }
        sum_sq += diff * diff;
    }

    NullReport {
        peak_residual_linear: peak,
        peak_residual_dbfs: linear_to_dbfs(peak),
        rms_residual_dbfs: linear_to_dbfs((sum_sq / n as f64).sqrt()),
        samples_compared: n,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_null_reports_negative_infinity() {
        let buf = [0.0_f32, 0.25, -0.5, 0.9];
        let report = compute_null_report(&buf, &buf);
        assert_eq!(report.peak_residual_linear, 0.0);
        assert_eq!(report.peak_residual_dbfs, f64::NEG_INFINITY);
        assert!(report.passes_gate(DEFAULT_NULL_GATE_DBFS));
    }

    #[test]
    fn detected_error_exceeds_gate() {
        let a = [0.0_f32, 0.5, -0.5];
        let b = [0.0_f32, 0.501, -0.5];
        let report = compute_null_report(&a, &b);
        assert!(!report.passes_gate(DEFAULT_NULL_GATE_DBFS));
        assert!(report.peak_residual_dbfs > -61.0 && report.peak_residual_dbfs < -59.0);
    }
}

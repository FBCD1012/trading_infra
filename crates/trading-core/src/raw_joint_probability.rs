//! Pure direction/path fusion contracts; no I/O or upper-layer dependencies.
use crate::probability_math::sigmoid_clamped_35;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub const PATH_FIELDS: [&str; 9] = [
    "log_up_p50",
    "log_up_p80",
    "log_up_p95",
    "log_down_p50",
    "log_down_p80",
    "log_down_p95",
    "p80_asymmetry",
    "p80_asymmetry_change",
    "log_p80_width_change",
];
pub fn logit(p: f64) -> Result<f64> {
    ensure!(
        p.is_finite() && (0.0..=1.0).contains(&p),
        "invalid probability"
    );
    let p = p.clamp(1e-6, 1. - 1e-6);
    Ok((p / (1. - p)).ln())
}
pub fn fusion_feature_names(interaction: bool) -> Vec<String> {
    let mut names = vec!["logit_m2".into(), "logit_m3".into()];
    names.extend(PATH_FIELDS.iter().map(|n| n.to_string()));
    if interaction {
        for z in ["logit_m2", "logit_m3"] {
            names.extend(PATH_FIELDS.iter().map(|r| format!("{z}_x_{r}")));
        }
    }
    names
}
pub fn fusion_features(p2: f64, p3: f64, r: &[f64], interaction: bool) -> Result<Vec<f64>> {
    ensure!(
        r.len() == PATH_FIELDS.len() && r.iter().all(|v| v.is_finite()),
        "invalid path features"
    );
    let z2 = logit(p2)?;
    let z3 = logit(p3)?;
    let mut x = vec![z2, z3];
    x.extend(r);
    if interaction {
        for z in [z2, z3] {
            x.extend(r.iter().map(|v| z * v));
        }
    }
    ensure!(x.iter().all(|v| v.is_finite()), "nonfinite fusion features");
    Ok(x)
}
pub fn path_features(
    up2: [f64; 3],
    down2: [f64; 3],
    up3: [f64; 3],
    down3: [f64; 3],
) -> Result<Vec<f64>> {
    for p in [up2, down2, up3, down3] {
        ensure!(
            p.iter().all(|v| v.is_finite() && *v >= 0.) && p[0] <= p[1] && p[1] <= p[2],
            "invalid excursion quantiles"
        );
    }
    let asym = |u: f64, d: f64| if u + d > 0. { (u - d) / (u + d) } else { 0. };
    let mut r = up3
        .into_iter()
        .chain(down3)
        .map(f64::ln_1p)
        .collect::<Vec<_>>();
    r.extend([
        asym(up3[1], down3[1]),
        asym(up3[1], down3[1]) - asym(up2[1], down2[1]),
        (up3[1] + down3[1]).ln_1p() - (up2[1] + down2[1]).ln_1p(),
    ]);
    ensure!(r.iter().all(|v| v.is_finite()), "nonfinite path features");
    Ok(r)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogisticModel {
    pub feature_names: Vec<String>,
    pub means: Vec<f64>,
    pub scales: Vec<f64>,
    pub coefficients: Vec<f64>,
    pub l2: f64,
    pub actionable: bool,
}
impl LogisticModel {
    pub fn validate(&self) -> Result<()> {
        let n = self.feature_names.len();
        ensure!(
            n > 0
                && self.means.len() == n
                && self.scales.len() == n
                && self.coefficients.len() == n + 1
                && !self.actionable,
            "invalid logistic shape/state"
        );
        ensure!(
            self.means
                .iter()
                .chain(&self.coefficients)
                .all(|v| v.is_finite())
                && self.scales.iter().all(|v| v.is_finite() && *v > 0.)
                && self.l2.is_finite()
                && self.l2 >= 0.,
            "invalid logistic parameters"
        );
        Ok(())
    }
    pub fn predict(&self, x: &[f64]) -> Result<f64> {
        self.validate()?;
        ensure!(
            x.len() == self.means.len() && x.iter().all(|v| v.is_finite()),
            "invalid logistic input"
        );
        let z = self.coefficients[0]
            + x.iter()
                .zip(&self.means)
                .zip(&self.scales)
                .zip(&self.coefficients[1..])
                .map(|(((x, m), s), b)| (x - m) / s * b)
                .sum::<f64>();
        ensure!(z.is_finite(), "nonfinite logistic score");
        Ok(sigmoid_clamped_35(z))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Calibrator {
    pub intercept: f64,
    pub slope: f64,
}
impl Calibrator {
    pub fn apply(&self, p: f64) -> Result<f64> {
        ensure!(
            self.intercept.is_finite() && self.slope.is_finite() && self.slope >= 0.,
            "invalid monotone calibrator"
        );
        Ok(sigmoid_clamped_35(self.intercept + self.slope * logit(p)?).clamp(1e-6, 1. - 1e-6))
    }
}

/// Local sensitivity of the *uncalibrated* interactive probability, not causal attribution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FusionSensitivity {
    pub m2_logit_weight: f64,
    pub m3_logit_weight: f64,
    pub path_probability_gradient: Vec<f64>,
}
pub fn fusion_sensitivity(
    model: &LogisticModel,
    p2: f64,
    p3: f64,
    r: &[f64],
) -> Result<FusionSensitivity> {
    ensure!(
        model.feature_names == fusion_feature_names(true),
        "sensitivity requires interactive feature contract"
    );
    let x = fusion_features(p2, p3, r, true)?;
    let q = model.predict(&x)?;
    let coefficient = |j: usize| model.coefficients[j + 1] / model.scales[j];
    let m2_logit_weight = coefficient(0)
        + r.iter()
            .enumerate()
            .map(|(j, v)| coefficient(11 + j) * v)
            .sum::<f64>();
    let m3_logit_weight = coefficient(1)
        + r.iter()
            .enumerate()
            .map(|(j, v)| coefficient(20 + j) * v)
            .sum::<f64>();
    let path_probability_gradient = (0..9)
        .map(|j| {
            q * (1. - q)
                * (coefficient(2 + j) + coefficient(11 + j) * x[0] + coefficient(20 + j) * x[1])
        })
        .collect::<Vec<_>>();
    ensure!(
        m2_logit_weight.is_finite()
            && m3_logit_weight.is_finite()
            && path_probability_gradient.iter().all(|v| v.is_finite()),
        "nonfinite sensitivity"
    );
    Ok(FusionSensitivity {
        m2_logit_weight,
        m3_logit_weight,
        path_probability_gradient,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_interactions_change_direction_evidence_weight() {
        let mut r = vec![0.; 9];
        let a = fusion_features(0.5, 0.8, &r, true).unwrap();
        r[6] = 1.;
        let b = fusion_features(0.5, 0.8, &r, true).unwrap();
        assert_eq!(a.len(), 29);
        assert_ne!(a[26], b[26]);
        let mut coefficients = vec![0.; 30];
        coefficients[27] = 1.;
        let model = LogisticModel {
            feature_names: (0..29).map(|i| i.to_string()).collect(),
            means: vec![0.; 29],
            scales: vec![1.; 29],
            coefficients,
            l2: 0.1,
            actionable: false,
        };
        assert!((model.predict(&a).unwrap() - 0.5).abs() < 1e-12);
        assert!((model.predict(&b).unwrap() - 0.8).abs() < 1e-10);
    }
    #[test]
    fn malformed_probability_and_paths_rejected() {
        assert!(fusion_features(1.2, 0.5, &[0.; 9], true).is_err());
        assert!(fusion_features(0.5, 0.5, &[f64::NAN; 9], true).is_err());
        assert!(fusion_features(0.5, 0.5, &[0.; 8], true).is_err());
    }
    #[test]
    fn conditional_weight_and_probability_gradient_match_finite_difference() {
        let mut coefficients = vec![0.; 30];
        coefficients[1] = 0.4;
        coefficients[2] = 0.7;
        coefficients[3] = 0.2;
        coefficients[12] = 0.6;
        coefficients[21] = -0.3;
        let model = LogisticModel {
            feature_names: fusion_feature_names(true),
            means: vec![0.2; 29],
            scales: vec![2.; 29],
            coefficients,
            l2: 0.1,
            actionable: false,
        };
        let mut r = vec![0.; 9];
        r[0] = 1.;
        let sensitivity = fusion_sensitivity(&model, 0.7, 0.8, &r).unwrap();
        assert!((sensitivity.m2_logit_weight - 0.5).abs() < 1e-12);
        assert!((sensitivity.m3_logit_weight - 0.2).abs() < 1e-12);
        let before = model
            .predict(&fusion_features(0.7, 0.8, &r, true).unwrap())
            .unwrap();
        r[0] += 1e-6;
        let after = model
            .predict(&fusion_features(0.7, 0.8, &r, true).unwrap())
            .unwrap();
        assert!(((after - before) / 1e-6 - sensitivity.path_probability_gradient[0]).abs() < 1e-6);
    }
}

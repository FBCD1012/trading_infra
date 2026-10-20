//! Research-only conditional mixture fitted directly in probability space.
//! Expert probabilities supplied to fit MUST be out of time; the trainer owns that split.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GateRow {
    pub x: Vec<f64>,
    pub base: f64,
    pub expert: f64,
    pub actual_up: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
enum Node {
    Leaf {
        weight: f64,
        samples: usize,
    },
    Split {
        feature: usize,
        threshold: f64,
        left: Box<Node>,
        right: Box<Node>,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DynamicGate {
    protocol: String,
    width: usize,
    lambda: f64,
    root: Node,
}
const PROTOCOL: &str = "wall_lifecycle_dynamic_gate.v1";
const EPS: f64 = 1e-9;
fn probability(p: f64) -> bool {
    p.is_finite() && (0.0..=1.).contains(&p)
}
fn smooth(p: f64) -> f64 {
    EPS + (1. - 2. * EPS) * p
}
fn objective(rows: &[&GateRow], w: f64, lambda: f64) -> f64 {
    rows.iter()
        .map(|r| {
            let p = smooth(r.base + w * (r.expert - r.base));
            -(if r.actual_up { p.ln() } else { (-p).ln_1p() }) + lambda * w * w
        })
        .sum()
}
fn optimum(rows: &[&GateRow], lambda: f64) -> (f64, f64) {
    let derivative = |w: f64| {
        rows.iter()
            .map(|r| {
                let d = (1. - 2. * EPS) * (r.expert - r.base);
                let p = smooth(r.base + w * (r.expert - r.base));
                d * (p - f64::from(r.actual_up)) / (p * (1. - p)) + 2. * lambda * w
            })
            .sum::<f64>()
    };
    let w = if derivative(0.) >= 0. {
        0.
    } else if derivative(1.) <= 0. {
        1.
    } else {
        let (mut a, mut b) = (0., 1.);
        for _ in 0..64 {
            let m = (a + b) * 0.5;
            if derivative(m) < 0. {
                a = m;
            } else {
                b = m;
            }
        }
        (a + b) * 0.5
    };
    (w, objective(rows, w, lambda))
}
impl Node {
    fn fit(rows: &[&GateRow], depth: usize, min_leaf: usize, lambda: f64) -> Self {
        let (weight, cost) = optimum(rows, lambda);
        let leaf = || Self::Leaf {
            weight,
            samples: rows.len(),
        };
        if depth == 0 || rows.len() < 2 * min_leaf {
            return leaf();
        }
        let mut best = None;
        let mut best_cost = cost - 1e-6;
        for f in 0..rows[0].x.len() {
            let mut sorted = rows.to_vec();
            sorted.sort_by(|a, b| a.x[f].total_cmp(&b.x[f]));
            for i in min_leaf..=sorted.len() - min_leaf {
                if sorted[i - 1].x[f] == sorted[i].x[f] {
                    continue;
                }
                let candidate = optimum(&sorted[..i], lambda).1 + optimum(&sorted[i..], lambda).1;
                if candidate < best_cost {
                    best_cost = candidate;
                    best = Some((f, sorted[i - 1].x[f]));
                }
            }
        }
        let Some((feature, threshold)) = best else {
            return leaf();
        };
        let (left, right): (Vec<_>, Vec<_>) = rows
            .iter()
            .copied()
            .partition(|r| r.x[feature] <= threshold);
        Self::Split {
            feature,
            threshold,
            left: Box::new(Self::fit(&left, depth - 1, min_leaf, lambda)),
            right: Box::new(Self::fit(&right, depth - 1, min_leaf, lambda)),
        }
    }
    fn validate(&self, width: usize, depth: usize) -> Result<()> {
        ensure!(depth <= 2, "GATE_DEPTH");
        match self {
            Self::Leaf { weight, samples } => {
                ensure!(probability(*weight) && *samples > 0, "GATE_LEAF")
            }
            Self::Split {
                feature,
                threshold,
                left,
                right,
            } => {
                ensure!(*feature < width && threshold.is_finite(), "GATE_SPLIT");
                left.validate(width, depth + 1)?;
                right.validate(width, depth + 1)?;
            }
        }
        Ok(())
    }
    fn weight(&self, x: &[f64]) -> f64 {
        match self {
            Self::Leaf { weight, .. } => *weight,
            Self::Split {
                feature,
                threshold,
                left,
                right,
            } => {
                if x[*feature] <= *threshold {
                    left.weight(x)
                } else {
                    right.weight(x)
                }
            }
        }
    }
}
impl DynamicGate {
    pub fn fit(rows: &[GateRow], depth: usize, min_leaf: usize, lambda: f64) -> Result<Self> {
        ensure!(
            !rows.is_empty() && depth <= 2 && min_leaf > 0 && lambda.is_finite() && lambda >= 0.,
            "GATE_FIT_SHAPE"
        );
        let width = rows[0].x.len();
        ensure!(
            width > 0
                && rows.iter().all(|r| r.x.len() == width
                    && r.x.iter().all(|v| v.is_finite())
                    && probability(r.base)
                    && probability(r.expert)),
            "GATE_FIT_VALUES"
        );
        Ok(Self {
            protocol: PROTOCOL.into(),
            width,
            lambda,
            root: Node::fit(&rows.iter().collect::<Vec<_>>(), depth, min_leaf, lambda),
        })
    }
    pub fn weight(&self, x: &[f64]) -> Result<f64> {
        ensure!(
            self.protocol == PROTOCOL && self.lambda.is_finite() && self.lambda >= 0.,
            "GATE_PROTOCOL"
        );
        ensure!(
            x.len() == self.width && x.iter().all(|v| v.is_finite()),
            "GATE_INPUT"
        );
        self.root.validate(self.width, 0)?;
        Ok(self.root.weight(x))
    }
    pub fn blend(&self, base: f64, evidence: Option<(f64, &[f64])>) -> Result<(f64, f64)> {
        ensure!(probability(base), "GATE_BASE");
        let Some((expert, x)) = evidence else {
            return Ok((base, 0.));
        };
        ensure!(probability(expert), "GATE_EXPERT");
        let w = self.weight(x)?;
        Ok((
            if w == 0. {
                base
            } else {
                base + w * (expert - base)
            },
            w,
        ))
    }
}

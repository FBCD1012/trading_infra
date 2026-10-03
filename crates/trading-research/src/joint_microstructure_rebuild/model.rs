use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
pub type Probability = [f64; 3];
#[derive(Clone, Serialize, Deserialize)]
pub struct Model {
    width: usize,
    prior: Probability,
    trees: Vec<Node>,
    learning_rate: f64,
}
#[derive(Clone, Serialize, Deserialize)]
enum Node {
    Leaf(Probability),
    Split {
        feature: usize,
        threshold: f64,
        left: Box<Node>,
        right: Box<Node>,
    },
}
impl Node {
    fn predict(&self, x: &[f64]) -> Probability {
        match self {
            Self::Leaf(p) => *p,
            Self::Split {
                feature,
                threshold,
                left,
                right,
            } => {
                if x[*feature] <= *threshold {
                    left.predict(x)
                } else {
                    right.predict(x)
                }
            }
        }
    }
    fn fit(
        x: &[Vec<f64>],
        r: &[Probability],
        ids: &[usize],
        depth: usize,
        min_leaf: usize,
    ) -> Self {
        let sum: Probability = std::array::from_fn(|k| ids.iter().map(|&i| r[i][k]).sum());
        // L2 shrinkage is on residual leaf values, not on the frozen model.
        let leaf = || Self::Leaf(sum.map(|s| s / (ids.len() as f64 + 10.)));
        if depth == 0 || ids.len() < 2 * min_leaf {
            return leaf();
        }
        let energy =
            |s: Probability, n: usize| s.iter().map(|v| v * v / (n as f64 + 10.)).sum::<f64>();
        let parent = energy(sum, ids.len());
        let mut best = None;
        let mut best_gain = 1e-10;
        for f in 0..x[0].len() {
            let mut sorted = ids.to_vec();
            sorted.sort_by(|&a, &b| x[a][f].total_cmp(&x[b][f]).then(a.cmp(&b)));
            let mut left = [0.; 3];
            for j in 1..sorted.len() {
                for k in 0..3 {
                    left[k] += r[sorted[j - 1]][k];
                }
                if j < min_leaf
                    || sorted.len() - j < min_leaf
                    || x[sorted[j - 1]][f] == x[sorted[j]][f]
                {
                    continue;
                }
                // Evaluate every distinct boundary: a row-index grid can skip
                // the only split of binary Wall-presence/knownness features.
                let right = std::array::from_fn(|k| sum[k] - left[k]);
                let gain = energy(left, j) + energy(right, sorted.len() - j) - parent;
                if gain > best_gain {
                    best_gain = gain;
                    best = Some((f, x[sorted[j - 1]][f]));
                }
            }
        }
        let Some((feature, threshold)) = best else {
            return leaf();
        };
        let (left, right): (Vec<_>, Vec<_>) = ids
            .iter()
            .copied()
            .partition(|&i| x[i][feature] <= threshold);
        Self::Split {
            feature,
            threshold,
            left: Box::new(Self::fit(x, r, &left, depth - 1, min_leaf)),
            right: Box::new(Self::fit(x, r, &right, depth - 1, min_leaf)),
        }
    }
}
fn simplex(v: Probability) -> Probability {
    let mut ordered = v;
    ordered.sort_by(|a, b| b.total_cmp(a));
    let mut sum = 0.;
    let mut theta = 0.;
    for (i, x) in ordered.iter().enumerate() {
        sum += x;
        let t = (sum - 1.) / (i + 1) as f64;
        if *x > t {
            theta = t;
        }
    }
    let p = v.map(|x| (x - theta).max(0.));
    let sum = p.iter().sum::<f64>();
    // Tiny uniform mixture prevents infinite log loss; same map in fit/inference.
    p.map(|x| (1. - 3e-9) * x / sum + 1e-9)
}
impl Model {
    /// Projected probability-space gradient boosting for the multiclass Brier
    /// proper scoring rule. No logit feature transform, no fixed anchor cap.
    pub fn fit(
        x: &[Vec<f64>],
        y: &[usize],
        depth: usize,
        rounds: usize,
        min_leaf: usize,
    ) -> Result<Self> {
        ensure!(
            !x.is_empty() && x.len() == y.len() && depth <= 3 && rounds <= 200 && min_leaf > 0,
            "INVALID_FIT_SHAPE"
        );
        let width = x[0].len();
        ensure!(
            width > 0
                && x.iter()
                    .all(|a| a.len() == width && a.iter().all(|n| n.is_finite()))
                && y.iter().all(|&n| n < 3),
            "INVALID_FIT_VALUES"
        );
        let prior = std::array::from_fn(|k| {
            (y.iter().filter(|&&n| n == k).count() as f64 + 1.) / (y.len() as f64 + 3.)
        });
        let mut model = Self {
            width,
            prior,
            trees: vec![],
            learning_rate: 0.1,
        };
        let mut p = vec![prior; x.len()];
        for _ in 0..rounds {
            let r = y
                .iter()
                .zip(&p)
                .map(|(&y, p)| std::array::from_fn(|k| f64::from(y == k) - p[k]))
                .collect::<Vec<Probability>>();
            let tree = Node::fit(x, &r, &(0..x.len()).collect::<Vec<_>>(), depth, min_leaf);
            for (i, row) in x.iter().enumerate() {
                let d = tree.predict(row);
                p[i] = simplex(std::array::from_fn(|k| {
                    p[i][k] + model.learning_rate * d[k]
                }));
            }
            model.trees.push(tree);
        }
        Ok(model)
    }
    pub fn predict(&self, x: &[f64]) -> Result<Probability> {
        ensure!(
            x.len() == self.width && x.iter().all(|v| v.is_finite()),
            "FEATURE_SHAPE_OR_VALUE"
        );
        let mut p = self.prior;
        for t in &self.trees {
            let d = t.predict(x);
            p = simplex(std::array::from_fn(|k| p[k] + self.learning_rate * d[k]));
        }
        Ok(p)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conditional_wall_changes_direction_without_anchor_cap() {
        let mut x = vec![];
        let mut y = vec![];
        for i in 0..400 {
            let direction = if i % 4 == 0 { 0.2 } else { 0.8 };
            let wall = if i % 5 == 0 { 1. } else { 0. };
            x.push(vec![direction, wall]);
            y.push(usize::from(!(direction > 0.5 && wall == 0.)));
        }
        let m = Model::fit(&x, &y, 2, 80, 10).unwrap();
        assert!(m.predict(&[0.8, 0.]).unwrap()[0].is_finite());
        assert!(m.predict(&[0.8, 0.]).unwrap()[0] > 0.8);
        assert!(m.predict(&[0.8, 1.]).unwrap()[0] < 0.2);
        let restored: Model = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
        assert_eq!(
            m.predict(&[0.8, 1.]).unwrap(),
            restored.predict(&[0.8, 1.]).unwrap()
        );
        for row in &x {
            let p = m.predict(row).unwrap();
            assert!((p.iter().sum::<f64>() - 1.).abs() < 1e-10);
            assert!(p.iter().all(|v| *v > 0. && *v < 1.));
        }
    }
    #[test]
    fn rejects_invalid_training_and_prediction_dimensions() {
        assert!(Model::fit(&[], &[], 2, 20, 10).is_err());
        let m = Model::fit(&vec![vec![0.]; 40], &vec![0; 40], 2, 0, 10).unwrap();
        assert!(m.predict(&[]).is_err());
        assert!(m.predict(&[f64::NAN]).is_err());
    }
}

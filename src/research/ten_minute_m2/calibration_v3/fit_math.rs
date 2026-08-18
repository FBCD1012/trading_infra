use super::*;

pub fn validate_m3_v3_calibration_artifact(
    artifact: &M3V3CalibrationArtifact,
) -> anyhow::Result<()> {
    ensure!(
        artifact.schema_version == M3_V3_CALIBRATION_SCHEMA_VERSION,
        "unsupported M3 v3 calibration schema"
    );
    ensure!(
        artifact.source_candidate == "m3_distance_shadow.v2",
        "M3 v3 source candidate mismatch"
    );
    ensure!(
        !artifact.source_identity_sha256.is_empty(),
        "M3 v3 source identity is empty"
    );
    ensure!(
        !artifact.source_model_version.is_empty(),
        "M3 v3 source model version is empty"
    );
    ensure!(artifact.frozen_cutoff_ms > 0, "M3 v3 cutoff is invalid");
    ensure!(
        artifact.development_events > 0,
        "M3 v3 development cohort is empty"
    );
    ensure!(
        !artifact.actionable,
        "M3 v3 artifact must be non-actionable"
    );
    validate_parameters(&artifact.parameters)?;
    ensure!(
        artifact.artifact_sha256 == artifact_hash(artifact)?,
        "M3 v3 artifact hash mismatch"
    );
    Ok(())
}

pub(super) fn validate_parameters(parameters: &M3V3CalibrationParameters) -> anyhow::Result<()> {
    ensure!(
        parameters.intercept.is_finite(),
        "M3 v3 calibration intercept is invalid"
    );
    ensure!(
        parameters.slope.is_finite() && parameters.slope > 0.0,
        "M3 v3 calibration slope must be finite and positive"
    );
    ensure!(
        parameters.input_clip.is_finite()
            && parameters.input_clip > 0.0
            && parameters.input_clip < 0.5,
        "M3 v3 probability clip is invalid"
    );
    Ok(())
}

pub(super) fn validate_fit_config(config: &M3V3FitConfig) -> anyhow::Result<()> {
    ensure!(config.frozen_cutoff_ms > 0, "M3 v3 cutoff is invalid");
    ensure!(
        config.min_events > config.min_training_events
            && config.min_training_events >= 2
            && config.fold_events > 0,
        "M3 v3 chronological fold configuration is invalid"
    );
    ensure!(
        (0.5..1.0).contains(&config.high_confidence_threshold),
        "M3 v3 high-confidence threshold is invalid"
    );
    ensure!(
        config.input_clip.is_finite() && config.input_clip > 0.0 && config.input_clip < 0.5,
        "M3 v3 input clip is invalid"
    );
    ensure!(
        config.slope_l2_penalty.is_finite() && config.slope_l2_penalty >= 0.0,
        "M3 v3 slope penalty is invalid"
    );
    Ok(())
}

pub(super) fn fit_parameters(
    events: &[M2FutureEvent],
    config: &M3V3FitConfig,
) -> anyhow::Result<M3V3CalibrationParameters> {
    ensure!(
        events.len() >= 2,
        "M3 v3 calibration fit requires two events"
    );
    let logits = events
        .iter()
        .map(|event| {
            let probability = event
                .up_probability
                .clamp(config.input_clip, 1.0 - config.input_clip);
            (probability / (1.0 - probability)).ln()
        })
        .collect::<Vec<_>>();
    let up_rate =
        events.iter().filter(|event| event.actual_up).count() as f64 / events.len() as f64;
    let rate = up_rate.clamp(config.input_clip, 1.0 - config.input_clip);
    let mut intercept = (rate / (1.0 - rate)).ln();
    let mut slope = 1.0_f64;
    for _ in 0..100 {
        let mut gradient = [0.0_f64; 2];
        let mut hessian = [[0.0_f64; 2]; 2];
        for (event, logit) in events.iter().zip(&logits) {
            let probability = sigmoid(intercept + slope * logit);
            let residual = probability - f64::from(event.actual_up);
            let curvature = (probability * (1.0 - probability)).max(1e-9);
            gradient[0] += residual;
            gradient[1] += residual * logit;
            hessian[0][0] += curvature;
            hessian[0][1] += curvature * logit;
            hessian[1][0] += curvature * logit;
            hessian[1][1] += curvature * logit * logit;
        }
        gradient[1] += config.slope_l2_penalty * (slope - 1.0);
        hessian[1][1] += config.slope_l2_penalty.max(1e-9);
        let determinant = hessian[0][0] * hessian[1][1] - hessian[0][1] * hessian[1][0];
        ensure!(
            determinant.is_finite(),
            "M3 v3 calibration Hessian is invalid"
        );
        if determinant.abs() < 1e-12 {
            break;
        }
        let delta_intercept =
            (gradient[0] * hessian[1][1] - gradient[1] * hessian[0][1]) / determinant;
        let delta_slope = (hessian[0][0] * gradient[1] - hessian[1][0] * gradient[0]) / determinant;
        intercept -= delta_intercept.clamp(-5.0, 5.0);
        slope -= delta_slope.clamp(-5.0, 5.0);
        if delta_intercept.abs().max(delta_slope.abs()) < 1e-9 {
            break;
        }
    }
    let parameters = M3V3CalibrationParameters {
        intercept,
        slope,
        input_clip: config.input_clip,
    };
    validate_parameters(&parameters)?;
    Ok(parameters)
}

pub(super) fn artifact_hash(artifact: &M3V3CalibrationArtifact) -> anyhow::Result<String> {
    let mut unsigned = artifact.clone();
    unsigned.artifact_sha256.clear();
    let bytes = serde_json::to_vec(&unsigned)?;
    Ok(sha256_prefixed(&bytes))
}

pub(super) fn fit_beta_parameters(
    events: &[M2FutureEvent],
    input_clip: f64,
    l2_penalty: f64,
) -> anyhow::Result<M3V31BetaParameters> {
    ensure!(
        l2_penalty.is_finite() && l2_penalty >= 0.0,
        "M3 v3.1 beta penalty is invalid"
    );
    let features = events
        .iter()
        .map(|event| {
            let probability = event.up_probability.clamp(input_clip, 1.0 - input_clip);
            [1.0, probability.ln(), -(1.0 - probability).ln()]
        })
        .collect::<Vec<_>>();
    let prior = [0.0_f64, 1.0, 1.0];
    let mut coefficients = prior;
    for _ in 0..100 {
        let mut gradient = [0.0_f64; 3];
        let mut hessian = [[0.0_f64; 3]; 3];
        for (event, feature) in events.iter().zip(&features) {
            let linear = coefficients
                .iter()
                .zip(feature)
                .map(|(coefficient, value)| coefficient * value)
                .sum::<f64>();
            let probability = sigmoid(linear);
            let residual = probability - f64::from(event.actual_up);
            let curvature = (probability * (1.0 - probability)).max(1e-9);
            for row in 0..3 {
                gradient[row] += residual * feature[row];
                for column in 0..3 {
                    hessian[row][column] += curvature * feature[row] * feature[column];
                }
            }
        }
        for index in 0..3 {
            gradient[index] += l2_penalty * (coefficients[index] - prior[index]);
            hessian[index][index] += l2_penalty.max(1e-9);
        }
        let delta = solve_3x3(hessian, gradient).context("M3 v3.1 beta Hessian is singular")?;
        for index in 0..3 {
            coefficients[index] -= delta[index].clamp(-2.0, 2.0);
        }
        coefficients[1] = coefficients[1].max(1e-8);
        coefficients[2] = coefficients[2].max(1e-8);
        if delta.iter().map(|value| value.abs()).fold(0.0, f64::max) < 1e-9 {
            break;
        }
    }
    Ok(M3V31BetaParameters {
        intercept: coefficients[0],
        alpha: coefficients[1],
        beta: coefficients[2],
        input_clip,
        l2_penalty,
    })
}

fn solve_3x3(mut matrix: [[f64; 3]; 3], mut vector: [f64; 3]) -> Option<[f64; 3]> {
    for pivot in 0..3 {
        let best = (pivot..3).max_by(|left, right| {
            matrix[*left][pivot]
                .abs()
                .total_cmp(&matrix[*right][pivot].abs())
        })?;
        if matrix[best][pivot].abs() < 1e-12 {
            return None;
        }
        matrix.swap(pivot, best);
        vector.swap(pivot, best);
        let divisor = matrix[pivot][pivot];
        for column in pivot..3 {
            matrix[pivot][column] /= divisor;
        }
        vector[pivot] /= divisor;
        for row in 0..3 {
            if row == pivot {
                continue;
            }
            let factor = matrix[row][pivot];
            for column in pivot..3 {
                matrix[row][column] -= factor * matrix[pivot][column];
            }
            vector[row] -= factor * vector[pivot];
        }
    }
    vector
        .iter()
        .all(|value| value.is_finite())
        .then_some(vector)
}

pub(super) fn fit_piecewise_parameters(
    events: &[M2FutureEvent],
    input_clip: f64,
    prior_strength: f64,
) -> anyhow::Result<M3V31PiecewiseParameters> {
    ensure!(
        prior_strength.is_finite() && prior_strength > 0.0,
        "M3 v3.1 piecewise prior is invalid"
    );
    let knots = vec![0.0_f64, 0.2, 0.4, 0.6, 0.8, 1.0];
    let mut weights = vec![prior_strength; knots.len()];
    let mut successes = knots
        .iter()
        .map(|knot| prior_strength * knot)
        .collect::<Vec<_>>();
    for event in events {
        let probability = event.up_probability.clamp(0.0, 1.0);
        let upper = knots
            .partition_point(|knot| *knot < probability)
            .min(knots.len() - 1);
        if upper == 0 {
            weights[0] += 1.0;
            successes[0] += f64::from(event.actual_up);
            continue;
        }
        let lower = upper - 1;
        let upper_weight = (probability - knots[lower]) / (knots[upper] - knots[lower]);
        let lower_weight = 1.0 - upper_weight;
        weights[lower] += lower_weight;
        weights[upper] += upper_weight;
        successes[lower] += lower_weight * f64::from(event.actual_up);
        successes[upper] += upper_weight * f64::from(event.actual_up);
    }
    let raw_values = successes
        .iter()
        .zip(&weights)
        .map(|(success, weight)| success / weight)
        .collect::<Vec<_>>();
    let values = weighted_pava(&raw_values, &weights);
    Ok(M3V31PiecewiseParameters {
        knots,
        values,
        input_clip,
        prior_strength,
    })
}

fn weighted_pava(values: &[f64], weights: &[f64]) -> Vec<f64> {
    #[derive(Clone)]
    struct Block {
        start: usize,
        end: usize,
        weight: f64,
        weighted_value: f64,
    }
    let mut blocks = Vec::<Block>::new();
    for (index, (value, weight)) in values.iter().zip(weights).enumerate() {
        blocks.push(Block {
            start: index,
            end: index + 1,
            weight: *weight,
            weighted_value: value * weight,
        });
        while blocks.len() >= 2 {
            let right = blocks.len() - 1;
            let left = right - 1;
            let left_mean = blocks[left].weighted_value / blocks[left].weight;
            let right_mean = blocks[right].weighted_value / blocks[right].weight;
            if left_mean <= right_mean {
                break;
            }
            let right_block = blocks.pop().expect("right PAVA block");
            let left_block = blocks.pop().expect("left PAVA block");
            blocks.push(Block {
                start: left_block.start,
                end: right_block.end,
                weight: left_block.weight + right_block.weight,
                weighted_value: left_block.weighted_value + right_block.weighted_value,
            });
        }
    }
    let mut output = vec![0.0; values.len()];
    for block in blocks {
        let mean = block.weighted_value / block.weight;
        output[block.start..block.end].fill(mean.clamp(0.0, 1.0));
    }
    output
}

pub(super) fn validate_m3_v3_1_method(method: &M3V31CalibrationMethod) -> anyhow::Result<()> {
    match method {
        M3V31CalibrationMethod::Identity { input_clip } => {
            validate_probability_clip(*input_clip)?;
        }
        M3V31CalibrationMethod::Platt(parameters) => validate_parameters(parameters)?,
        M3V31CalibrationMethod::Beta(parameters) => {
            validate_probability_clip(parameters.input_clip)?;
            ensure!(
                parameters.intercept.is_finite(),
                "M3 v3.1 beta intercept is invalid"
            );
            ensure!(
                parameters.alpha.is_finite()
                    && parameters.beta.is_finite()
                    && parameters.alpha >= 0.0
                    && parameters.beta >= 0.0
                    && parameters.alpha + parameters.beta > 0.0,
                "M3 v3.1 beta coefficients must be finite, non-negative, and nonzero"
            );
            ensure!(
                parameters.l2_penalty.is_finite() && parameters.l2_penalty >= 0.0,
                "M3 v3.1 beta penalty is invalid"
            );
        }
        M3V31CalibrationMethod::MonotonePiecewise(parameters) => {
            validate_probability_clip(parameters.input_clip)?;
            ensure!(
                parameters.knots.len() >= 2 && parameters.knots.len() == parameters.values.len(),
                "M3 v3.1 piecewise width is invalid"
            );
            ensure!(
                parameters.knots.first() == Some(&0.0)
                    && parameters.knots.last() == Some(&1.0)
                    && parameters
                        .knots
                        .windows(2)
                        .all(|pair| pair[0].is_finite() && pair[0] < pair[1]),
                "M3 v3.1 piecewise knots are invalid"
            );
            ensure!(
                parameters
                    .values
                    .iter()
                    .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
                    && parameters.values.windows(2).all(|pair| pair[0] <= pair[1]),
                "M3 v3.1 piecewise values are not monotone probabilities"
            );
            ensure!(
                parameters.prior_strength.is_finite() && parameters.prior_strength > 0.0,
                "M3 v3.1 piecewise prior is invalid"
            );
        }
    }
    let mut previous = None;
    for index in 0..=100 {
        let probability = index as f64 / 100.0;
        let value = unchecked_m3_v3_1_probability(method, probability);
        ensure!(
            value.is_finite() && (0.0..1.0).contains(&value),
            "M3 v3.1 method output is invalid"
        );
        if let Some(previous) = previous {
            ensure!(previous <= value + 1e-12, "M3 v3.1 method is not monotone");
        }
        previous = Some(value);
    }
    Ok(())
}

pub(super) fn unchecked_m3_v3_1_probability(
    method: &M3V31CalibrationMethod,
    probability: f64,
) -> f64 {
    match method {
        M3V31CalibrationMethod::Identity { input_clip } => {
            probability.clamp(*input_clip, 1.0 - *input_clip)
        }
        M3V31CalibrationMethod::Platt(parameters) => {
            let p = probability.clamp(parameters.input_clip, 1.0 - parameters.input_clip);
            sigmoid(parameters.intercept + parameters.slope * (p / (1.0 - p)).ln())
        }
        M3V31CalibrationMethod::Beta(parameters) => {
            let p = probability.clamp(parameters.input_clip, 1.0 - parameters.input_clip);
            sigmoid(
                parameters.intercept + parameters.alpha * p.ln() - parameters.beta * (1.0 - p).ln(),
            )
        }
        M3V31CalibrationMethod::MonotonePiecewise(parameters) => piecewise_interpolate(
            parameters,
            probability.clamp(parameters.input_clip, 1.0 - parameters.input_clip),
        ),
    }
}

pub(super) fn validate_probability_clip(input_clip: f64) -> anyhow::Result<()> {
    ensure!(
        input_clip.is_finite() && input_clip > 0.0 && input_clip < 0.5,
        "M3 v3.1 probability clip is invalid"
    );
    Ok(())
}

pub(super) fn piecewise_interpolate(
    parameters: &M3V31PiecewiseParameters,
    probability: f64,
) -> f64 {
    let upper = parameters
        .knots
        .partition_point(|knot| *knot < probability)
        .min(parameters.knots.len() - 1);
    if upper == 0 {
        return parameters.values[0].clamp(parameters.input_clip, 1.0 - parameters.input_clip);
    }
    let lower = upper - 1;
    let width = parameters.knots[upper] - parameters.knots[lower];
    let weight = (probability - parameters.knots[lower]) / width;
    (parameters.values[lower] + weight * (parameters.values[upper] - parameters.values[lower]))
        .clamp(parameters.input_clip, 1.0 - parameters.input_clip)
}

pub(super) fn m3_v3_1_artifact_hash(artifact: &M3V31CalibrationArtifact) -> anyhow::Result<String> {
    let mut unsigned = artifact.clone();
    unsigned.artifact_sha256.clear();
    let bytes = serde_json::to_vec(&unsigned)?;
    Ok(sha256_prefixed(&bytes))
}

pub fn iid_mean_ci_xorshift(
    values: &[f64],
    iterations: usize,
    mut state: u64,
) -> (Option<f64>, Option<f64>) {
    if values.is_empty() || iterations == 0 {
        return (None, None);
    }
    let mut means = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let total = (0..values.len())
            .map(|_| values[xorshift_index(&mut state, values.len())])
            .sum::<f64>();
        means.push(total / values.len() as f64);
    }
    means.sort_by(f64::total_cmp);
    (
        Some(round_quantile(&means, 0.025)),
        Some(round_quantile(&means, 0.975)),
    )
}

pub fn contiguous_block_mean_ci_xorshift(
    values: &[f64],
    iterations: usize,
    block_size: usize,
    mut state: u64,
) -> (f64, f64) {
    let mut means = contiguous_block_means(values, iterations, block_size, |upper| {
        xorshift_index(&mut state, upper)
    });
    means.sort_by(f64::total_cmp);
    (round_quantile(&means, 0.025), round_quantile(&means, 0.975))
}

pub fn contiguous_block_mean_ci_lcg_interpolated(
    values: &[f64],
    iterations: usize,
    block_size: usize,
    mut state: u64,
) -> (f64, f64) {
    let mut means = contiguous_block_means(values, iterations, block_size, |upper| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((state >> 32) as usize) % upper
    });
    means.sort_by(f64::total_cmp);
    (
        interpolated_quantile(&means, 0.025),
        interpolated_quantile(&means, 0.975),
    )
}

pub fn iid_mean_ci_xorshift_star(values: &[f64], iterations: usize) -> (Option<f64>, Option<f64>) {
    if values.is_empty() || iterations == 0 {
        return (None, None);
    }
    if values.len() == 1 {
        return (Some(values[0]), Some(values[0]));
    }
    let mut state = 0x9e37_79b9_7f4a_7c15_u64 ^ values.len() as u64;
    let mut means = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let total = (0..values.len())
            .map(|_| values[xorshift_star_index(&mut state, values.len())])
            .sum::<f64>();
        means.push(total / values.len() as f64);
    }
    means.sort_by(f64::total_cmp);
    let lower = ((iterations as f64) * 0.025).floor() as usize;
    let upper = (((iterations as f64) * 0.975).ceil() as usize)
        .saturating_sub(1)
        .min(means.len() - 1);
    (Some(means[lower]), Some(means[upper]))
}

fn xorshift_index(state: &mut u64, upper: usize) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state as usize) % upper
}

fn contiguous_block_means(
    values: &[f64],
    iterations: usize,
    block_size: usize,
    mut next_index: impl FnMut(usize) -> usize,
) -> Vec<f64> {
    assert!(!values.is_empty() && iterations > 0 && block_size > 0);
    let blocks = values.chunks(block_size).collect::<Vec<_>>();
    let mut means = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let mut total = 0.0;
        let mut count = 0;
        while count < values.len() {
            for value in blocks[next_index(blocks.len())] {
                if count == values.len() {
                    break;
                }
                total += value;
                count += 1;
            }
        }
        means.push(total / count as f64);
    }
    means
}

fn xorshift_star_index(state: &mut u64, upper: usize) -> usize {
    *state ^= *state >> 12;
    *state ^= *state << 25;
    *state ^= *state >> 27;
    let random = state.wrapping_mul(2_685_821_657_736_338_717);
    ((random >> 32) as usize) % upper
}

fn round_quantile(sorted: &[f64], probability: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * probability).round() as usize]
}

fn interpolated_quantile(sorted: &[f64], probability: f64) -> f64 {
    let position = probability * (sorted.len() - 1) as f64;
    let lower = position.floor() as usize;
    let upper = position.ceil() as usize;
    if lower == upper {
        sorted[lower]
    } else {
        let weight = position - lower as f64;
        sorted[lower] * (1.0 - weight) + sorted[upper] * weight
    }
}

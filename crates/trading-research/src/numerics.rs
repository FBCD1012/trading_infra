use anyhow::{ensure, Context};

#[derive(Debug, Clone, Copy)]
pub(crate) struct DenseLinearSolvePolicy<'a> {
    pub empty_system: &'a str,
    pub singular_system: &'a str,
    pub require_finite_pivot: bool,
    pub non_finite_solution: Option<&'a str>,
}

pub(crate) fn solve_dense_linear_system(
    mut matrix: Vec<Vec<f64>>,
    mut rhs: Vec<f64>,
    policy: DenseLinearSolvePolicy<'_>,
) -> anyhow::Result<Vec<f64>> {
    let width = rhs.len();
    for pivot in 0..width {
        let best = (pivot..width)
            .max_by(|left, right| {
                matrix[*left][pivot]
                    .abs()
                    .total_cmp(&matrix[*right][pivot].abs())
            })
            .with_context(|| policy.empty_system.to_owned())?;
        ensure!(
            (!policy.require_finite_pivot || matrix[best][pivot].is_finite())
                && matrix[best][pivot].abs() > 1e-12,
            "{}",
            policy.singular_system
        );
        matrix.swap(pivot, best);
        rhs.swap(pivot, best);
        let divisor = matrix[pivot][pivot];
        for column in pivot..width {
            matrix[pivot][column] /= divisor;
        }
        rhs[pivot] /= divisor;
        for row in 0..width {
            if row == pivot {
                continue;
            }
            let factor = matrix[row][pivot];
            for column in pivot..width {
                matrix[row][column] -= factor * matrix[pivot][column];
            }
            rhs[row] -= factor * rhs[pivot];
        }
    }
    if let Some(message) = policy.non_finite_solution {
        ensure!(rhs.iter().all(|value| value.is_finite()), "{message}");
    }
    Ok(rhs)
}

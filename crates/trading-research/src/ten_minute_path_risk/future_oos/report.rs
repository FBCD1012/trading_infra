use super::*;

pub fn build_path_risk_oos_report(state: &PathRiskRuntimeState) -> PathRiskOosReport {
    let phase_reports = PathRiskPhase::ALL
        .into_iter()
        .map(|phase| {
            let states = state
                .events
                .iter()
                .filter_map(|event| event.phases.get(&phase))
                .collect::<Vec<_>>();
            let settlements = states
                .iter()
                .filter_map(|phase_state| phase_state.settlement.as_ref())
                .collect::<Vec<_>>();
            let ratio = |pick: fn(&PathRiskRuntimeSettlement) -> bool| {
                (!settlements.is_empty()).then(|| {
                    settlements
                        .iter()
                        .filter(|settlement| pick(settlement))
                        .count() as f64
                        / settlements.len() as f64
                })
            };
            PathRiskPhaseOosReport {
                phase,
                predictions: states
                    .iter()
                    .filter(|state| state.prediction.is_some())
                    .count(),
                settlements: settlements.len(),
                upper_p50_coverage: ratio(|value| value.upper_p50_covered),
                upper_p80_coverage: ratio(|value| value.upper_p80_covered),
                upper_p95_coverage: ratio(|value| value.upper_p95_covered),
                lower_p50_coverage: ratio(|value| value.lower_p50_covered),
                lower_p80_coverage: ratio(|value| value.lower_p80_covered),
                lower_p95_coverage: ratio(|value| value.lower_p95_covered),
            }
        })
        .collect();
    let mut rejection_counts = BTreeMap::new();
    for reason in state.events.iter().flat_map(|event| {
        event
            .phases
            .values()
            .filter_map(|phase| phase.reason.as_deref())
    }) {
        *rejection_counts.entry(reason.to_string()).or_insert(0) += 1;
    }
    PathRiskOosReport {
        schema_version: PATH_RISK_RUNTIME_SCHEMA_VERSION.into(),
        identity_sha256: state.identity_sha256.clone(),
        independent_windows: state.events.len(),
        phase_reports,
        rejection_counts,
        actionable: false,
    }
}

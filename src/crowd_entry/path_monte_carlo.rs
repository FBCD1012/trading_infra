use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::crowd_entry::forecast::{ForecastDirection, ZoneBand};

pub const CROWD_PATH_VERSION: &str = "crowd_entry_path_mc.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SettlementRelation {
    Follow,
    Opposite,
    Flat,
    Unresolved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PathMechanism {
    Direct,
    LiquiditySweepReclaim,
    LiquiditySweepNoReclaim,
    Absorption,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CrowdPathJointOutcome {
    pub settlement_relation: SettlementRelation,
    pub path_mechanism: PathMechanism,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CrowdPathOutcome {
    Follow,
    AbsorbReverse,
    SweepReverse,
    DirectOpposite,
    Unresolved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CrowdPathAdvice {
    Follow,
    AbsorbReverse,
    SweepReverse,
    Opposite,
    Observe,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CrowdPathContextV1 {
    pub primary_direction: ForecastDirection,
    pub entry_zone: ZoneBand,
    pub adverse_liquidity_zone: ZoneBand,
}

impl CrowdPathContextV1 {
    pub fn from_structural_zones(
        primary_direction: ForecastDirection,
        entry_zone: ZoneBand,
        structural_zones: &[ZoneBand],
    ) -> Result<Self> {
        ensure!(valid_zone(entry_zone), "invalid crowd entry zone");
        let adverse_liquidity_zone = match primary_direction {
            ForecastDirection::Long => structural_zones
                .iter()
                .copied()
                .filter(|zone| valid_zone(*zone) && zone.upper < entry_zone.lower)
                .max_by(|left, right| left.center.total_cmp(&right.center)),
            ForecastDirection::Short => structural_zones
                .iter()
                .copied()
                .filter(|zone| valid_zone(*zone) && zone.lower > entry_zone.upper)
                .min_by(|left, right| left.center.total_cmp(&right.center)),
        }
        .map(Ok)
        .unwrap_or_else(|| fallback_adverse_zone(primary_direction, entry_zone))?;
        Ok(Self {
            primary_direction,
            entry_zone,
            adverse_liquidity_zone,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathClassificationContext {
    pub primary_direction: ForecastDirection,
    pub entry_zone: ZoneBand,
    pub absorption: f64,
    pub opposing_depth_refill_pct: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrowdPathTrace {
    pub entry_zone_touched: bool,
    pub primary_flow_activated: bool,
    pub adverse_liquidity_touched: bool,
    pub reclaimed_entry_zone: bool,
    pub terminal_price: f64,
    pub window_open_price: f64,
    pub post_activation_buy_qty: f64,
    pub post_activation_sell_qty: f64,
    pub max_favorable_excursion_bps: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct CrowdPathTracker {
    context: CrowdPathContextV1,
    entry_zone_touched: bool,
    primary_flow_activated: bool,
    adverse_liquidity_touched: bool,
    reclaimed_entry_zone: bool,
    post_touch_buy_qty: f64,
    post_touch_sell_qty: f64,
    activation_price: Option<f64>,
    max_favorable_excursion_bps: f64,
}

impl CrowdPathTracker {
    pub fn new(context: CrowdPathContextV1, initial_price: f64) -> Self {
        Self {
            context,
            entry_zone_touched: point_in_zone(initial_price, context.entry_zone),
            primary_flow_activated: false,
            adverse_liquidity_touched: false,
            reclaimed_entry_zone: false,
            post_touch_buy_qty: 0.0,
            post_touch_sell_qty: 0.0,
            activation_price: None,
            max_favorable_excursion_bps: 0.0,
        }
    }

    pub fn observe_step(
        &mut self,
        previous_price: f64,
        current_price: f64,
        aggressive_buy_qty: f64,
        aggressive_sell_qty: f64,
    ) {
        if !self.entry_zone_touched
            && segment_crosses_zone(previous_price, current_price, self.context.entry_zone)
        {
            self.entry_zone_touched = true;
        }
        if !self.entry_zone_touched {
            return;
        }

        self.post_touch_buy_qty += aggressive_buy_qty.max(0.0);
        self.post_touch_sell_qty += aggressive_sell_qty.max(0.0);
        if !self.primary_flow_activated && self.primary_flow_matches() {
            self.primary_flow_activated = true;
            self.activation_price = Some(current_price);
        }
        if !self.primary_flow_activated {
            return;
        }

        if segment_crosses_zone(
            previous_price,
            current_price,
            self.context.adverse_liquidity_zone,
        ) {
            self.adverse_liquidity_touched = true;
        }
        if self.adverse_liquidity_touched
            && segment_crosses_zone(previous_price, current_price, self.context.entry_zone)
        {
            self.reclaimed_entry_zone = true;
        }
        if let Some(activation_price) = self.activation_price {
            let favorable_bps = match self.context.primary_direction {
                ForecastDirection::Long => (current_price / activation_price - 1.0) * 10_000.0,
                ForecastDirection::Short => (activation_price / current_price - 1.0) * 10_000.0,
            };
            self.max_favorable_excursion_bps =
                self.max_favorable_excursion_bps.max(favorable_bps.max(0.0));
        }
    }

    pub fn finish(
        self,
        terminal_price: f64,
        window_open_price: f64,
        absorption: f64,
        opposing_depth_refill_pct: f64,
    ) -> (CrowdPathOutcome, CrowdPathTrace) {
        let trace = CrowdPathTrace {
            entry_zone_touched: self.entry_zone_touched,
            primary_flow_activated: self.primary_flow_activated,
            adverse_liquidity_touched: self.adverse_liquidity_touched,
            reclaimed_entry_zone: self.reclaimed_entry_zone,
            terminal_price,
            window_open_price,
            post_activation_buy_qty: self.post_touch_buy_qty,
            post_activation_sell_qty: self.post_touch_sell_qty,
            max_favorable_excursion_bps: self.max_favorable_excursion_bps,
        };
        let classification = PathClassificationContext {
            primary_direction: self.context.primary_direction,
            entry_zone: self.context.entry_zone,
            absorption,
            opposing_depth_refill_pct,
        };
        (classify_path(&classification, &trace), trace)
    }

    fn primary_flow_matches(&self) -> bool {
        let gross = self.post_touch_buy_qty + self.post_touch_sell_qty;
        if gross <= 0.0 {
            return false;
        }
        let signed = self.post_touch_buy_qty - self.post_touch_sell_qty;
        match self.context.primary_direction {
            ForecastDirection::Long => signed / gross >= 0.05,
            ForecastDirection::Short => -signed / gross >= 0.05,
        }
    }
}

pub fn classify_path(
    context: &PathClassificationContext,
    trace: &CrowdPathTrace,
) -> CrowdPathOutcome {
    if !trace.entry_zone_touched || !trace.primary_flow_activated {
        return CrowdPathOutcome::Unresolved;
    }
    let terminal_relation = match context.primary_direction {
        ForecastDirection::Long => trace.terminal_price.total_cmp(&trace.window_open_price),
        ForecastDirection::Short => trace.window_open_price.total_cmp(&trace.terminal_price),
    };
    if terminal_relation.is_eq() {
        return CrowdPathOutcome::Unresolved;
    }
    if terminal_relation.is_gt() {
        return CrowdPathOutcome::Follow;
    }
    if trace.adverse_liquidity_touched {
        return CrowdPathOutcome::SweepReverse;
    }

    let gross_flow = trace.post_activation_buy_qty + trace.post_activation_sell_qty;
    let signed_flow = trace.post_activation_buy_qty - trace.post_activation_sell_qty;
    let flow_dominance = gross_flow > 0.0
        && match context.primary_direction {
            ForecastDirection::Long => signed_flow / gross_flow >= 0.05,
            ForecastDirection::Short => -signed_flow / gross_flow >= 0.05,
        };
    let entry_half_width_bps = (context.entry_zone.upper - context.entry_zone.lower)
        / (2.0 * context.entry_zone.center)
        * 10_000.0;
    let weak_favorable_excursion = trace.max_favorable_excursion_bps <= entry_half_width_bps + 1e-9;
    let opposing_mechanism = context.absorption >= 0.50 || context.opposing_depth_refill_pct >= 5.0;
    if flow_dominance && weak_favorable_excursion && opposing_mechanism {
        CrowdPathOutcome::AbsorbReverse
    } else {
        CrowdPathOutcome::DirectOpposite
    }
}

pub fn classify_path_joint(
    context: &PathClassificationContext,
    trace: &CrowdPathTrace,
) -> CrowdPathJointOutcome {
    if !trace.entry_zone_touched || !trace.primary_flow_activated {
        return CrowdPathJointOutcome {
            settlement_relation: SettlementRelation::Unresolved,
            path_mechanism: PathMechanism::None,
        };
    }
    let terminal_relation = match context.primary_direction {
        ForecastDirection::Long => trace.terminal_price.total_cmp(&trace.window_open_price),
        ForecastDirection::Short => trace.window_open_price.total_cmp(&trace.terminal_price),
    };
    let settlement_relation = if terminal_relation.is_gt() {
        SettlementRelation::Follow
    } else if terminal_relation.is_lt() {
        SettlementRelation::Opposite
    } else {
        SettlementRelation::Flat
    };
    if settlement_relation == SettlementRelation::Flat {
        return CrowdPathJointOutcome {
            settlement_relation,
            path_mechanism: PathMechanism::None,
        };
    }

    let path_mechanism = if trace.adverse_liquidity_touched {
        if trace.reclaimed_entry_zone {
            PathMechanism::LiquiditySweepReclaim
        } else {
            PathMechanism::LiquiditySweepNoReclaim
        }
    } else if has_absorption_mechanism(context, trace) {
        PathMechanism::Absorption
    } else {
        PathMechanism::Direct
    };
    CrowdPathJointOutcome {
        settlement_relation,
        path_mechanism,
    }
}

fn has_absorption_mechanism(context: &PathClassificationContext, trace: &CrowdPathTrace) -> bool {
    let gross_flow = trace.post_activation_buy_qty + trace.post_activation_sell_qty;
    let signed_flow = trace.post_activation_buy_qty - trace.post_activation_sell_qty;
    let flow_dominance = gross_flow > 0.0
        && match context.primary_direction {
            ForecastDirection::Long => signed_flow / gross_flow >= 0.05,
            ForecastDirection::Short => -signed_flow / gross_flow >= 0.05,
        };
    let entry_half_width_bps = (context.entry_zone.upper - context.entry_zone.lower)
        / (2.0 * context.entry_zone.center)
        * 10_000.0;
    let weak_favorable_excursion = trace.max_favorable_excursion_bps <= entry_half_width_bps + 1e-9;
    let opposing_mechanism = context.absorption >= 0.50 || context.opposing_depth_refill_pct >= 5.0;
    flow_dominance && weak_favorable_excursion && opposing_mechanism
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrowdPathEstimateV1 {
    pub version: String,
    pub primary_direction: ForecastDirection,
    pub entry_zone: ZoneBand,
    pub adverse_liquidity_zone: ZoneBand,
    pub path_count: usize,
    pub p_entry_zone_touch: f64,
    pub p_primary_activation: f64,
    pub p_follow: f64,
    pub p_absorb_reverse: f64,
    pub p_sweep_reverse: f64,
    pub p_direct_opposite: f64,
    pub p_unresolved: f64,
    pub p_follow_given_activation: Option<f64>,
    pub p_absorb_reverse_given_activation: Option<f64>,
    pub p_sweep_reverse_given_activation: Option<f64>,
    pub p_direct_opposite_given_activation: Option<f64>,
    pub p_reclaim_given_sweep: Option<f64>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CrowdPathCounts {
    total: usize,
    entry_zone_touch: usize,
    primary_activation: usize,
    follow: usize,
    absorb_reverse: usize,
    sweep_reverse: usize,
    direct_opposite: usize,
    unresolved: usize,
    reclaimed_sweep: usize,
}

impl CrowdPathCounts {
    pub fn record(
        &mut self,
        outcome: CrowdPathOutcome,
        entry_zone_touched: bool,
        primary_flow_activated: bool,
        reclaimed_entry_zone: bool,
    ) {
        self.total += 1;
        self.entry_zone_touch += usize::from(entry_zone_touched);
        self.primary_activation += usize::from(primary_flow_activated);
        match outcome {
            CrowdPathOutcome::Follow => self.follow += 1,
            CrowdPathOutcome::AbsorbReverse => self.absorb_reverse += 1,
            CrowdPathOutcome::SweepReverse => {
                self.sweep_reverse += 1;
                self.reclaimed_sweep += usize::from(reclaimed_entry_zone);
            }
            CrowdPathOutcome::DirectOpposite => self.direct_opposite += 1,
            CrowdPathOutcome::Unresolved => self.unresolved += 1,
        }
    }

    pub fn into_estimate(
        self,
        primary_direction: ForecastDirection,
        entry_zone: ZoneBand,
        adverse_liquidity_zone: ZoneBand,
    ) -> Result<CrowdPathEstimateV1> {
        ensure!(self.total > 0, "crowd path count must be positive");
        ensure!(valid_zone(entry_zone), "invalid crowd entry zone");
        ensure!(
            valid_zone(adverse_liquidity_zone),
            "invalid adverse liquidity zone"
        );
        let outcome_total = self.follow
            + self.absorb_reverse
            + self.sweep_reverse
            + self.direct_opposite
            + self.unresolved;
        ensure!(
            outcome_total == self.total,
            "crowd path outcomes must partition paths"
        );
        ensure!(
            self.primary_activation <= self.entry_zone_touch,
            "crowd path activation exceeds zone touches"
        );
        let total = self.total as f64;
        let activation = self.primary_activation;
        let estimate = CrowdPathEstimateV1 {
            version: CROWD_PATH_VERSION.to_owned(),
            primary_direction,
            entry_zone,
            adverse_liquidity_zone,
            path_count: self.total,
            p_entry_zone_touch: self.entry_zone_touch as f64 / total,
            p_primary_activation: activation as f64 / total,
            p_follow: self.follow as f64 / total,
            p_absorb_reverse: self.absorb_reverse as f64 / total,
            p_sweep_reverse: self.sweep_reverse as f64 / total,
            p_direct_opposite: self.direct_opposite as f64 / total,
            p_unresolved: self.unresolved as f64 / total,
            p_follow_given_activation: ratio(self.follow, activation),
            p_absorb_reverse_given_activation: ratio(self.absorb_reverse, activation),
            p_sweep_reverse_given_activation: ratio(self.sweep_reverse, activation),
            p_direct_opposite_given_activation: ratio(self.direct_opposite, activation),
            p_reclaim_given_sweep: ratio(self.reclaimed_sweep, self.sweep_reverse),
        };
        estimate.validate()?;
        Ok(estimate)
    }
}

impl CrowdPathEstimateV1 {
    pub fn validate(&self) -> Result<()> {
        for probability in [
            self.p_entry_zone_touch,
            self.p_primary_activation,
            self.p_follow,
            self.p_absorb_reverse,
            self.p_sweep_reverse,
            self.p_direct_opposite,
            self.p_unresolved,
        ] {
            ensure!(
                valid_probability(probability),
                "invalid crowd path probability"
            );
        }
        for probability in [
            self.p_follow_given_activation,
            self.p_absorb_reverse_given_activation,
            self.p_sweep_reverse_given_activation,
            self.p_direct_opposite_given_activation,
            self.p_reclaim_given_sweep,
        ]
        .into_iter()
        .flatten()
        {
            ensure!(
                valid_probability(probability),
                "invalid conditional crowd path probability"
            );
        }
        let outcome_sum = self.p_follow
            + self.p_absorb_reverse
            + self.p_sweep_reverse
            + self.p_direct_opposite
            + self.p_unresolved;
        ensure!(
            approx_one(outcome_sum),
            "crowd path outcomes must sum to one"
        );
        let conditional = [
            self.p_follow_given_activation,
            self.p_absorb_reverse_given_activation,
            self.p_sweep_reverse_given_activation,
            self.p_direct_opposite_given_activation,
        ];
        if conditional.iter().any(Option::is_some) {
            ensure!(
                conditional.iter().all(Option::is_some),
                "conditional crowd path probabilities must be complete"
            );
            ensure!(
                approx_one(conditional.into_iter().flatten().sum()),
                "conditional crowd path probabilities must sum to one"
            );
        }
        Ok(())
    }
}

pub fn select_path_advice(
    estimate: &CrowdPathEstimateV1,
    advice_threshold: f64,
) -> CrowdPathAdvice {
    if estimate.p_primary_activation < 0.50
        || !advice_threshold.is_finite()
        || !(0.5..1.0).contains(&advice_threshold)
    {
        return CrowdPathAdvice::Observe;
    }
    let (Some(follow), Some(absorb), Some(sweep), Some(direct)) = (
        estimate.p_follow_given_activation,
        estimate.p_absorb_reverse_given_activation,
        estimate.p_sweep_reverse_given_activation,
        estimate.p_direct_opposite_given_activation,
    ) else {
        return CrowdPathAdvice::Observe;
    };
    if follow >= advice_threshold {
        CrowdPathAdvice::Follow
    } else if absorb >= advice_threshold {
        CrowdPathAdvice::AbsorbReverse
    } else if sweep >= advice_threshold {
        CrowdPathAdvice::SweepReverse
    } else if direct >= advice_threshold || absorb + sweep + direct >= advice_threshold {
        CrowdPathAdvice::Opposite
    } else {
        CrowdPathAdvice::Observe
    }
}

fn ratio(numerator: usize, denominator: usize) -> Option<f64> {
    (denominator > 0).then_some(numerator as f64 / denominator as f64)
}

fn fallback_adverse_zone(
    primary_direction: ForecastDirection,
    entry_zone: ZoneBand,
) -> Result<ZoneBand> {
    let width = entry_zone.upper - entry_zone.lower;
    let center = match primary_direction {
        ForecastDirection::Long => entry_zone.center - width,
        ForecastDirection::Short => entry_zone.center + width,
    };
    ensure!(center > 0.0, "fallback adverse liquidity zone is invalid");
    let half_width_bps = width / (2.0 * entry_zone.center) * 10_000.0;
    ZoneBand::normalized(center, half_width_bps)
}

fn point_in_zone(price: f64, zone: ZoneBand) -> bool {
    price.is_finite() && price >= zone.lower && price <= zone.upper
}

fn segment_crosses_zone(previous_price: f64, current_price: f64, zone: ZoneBand) -> bool {
    if !previous_price.is_finite() || !current_price.is_finite() {
        return false;
    }
    previous_price.min(current_price) <= zone.upper
        && previous_price.max(current_price) >= zone.lower
}

fn valid_probability(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}

fn valid_zone(zone: ZoneBand) -> bool {
    zone.lower.is_finite()
        && zone.center.is_finite()
        && zone.upper.is_finite()
        && zone.lower > 0.0
        && zone.lower < zone.center
        && zone.center < zone.upper
}

fn approx_one(value: f64) -> bool {
    (value - 1.0).abs() <= 1e-9
}

#[cfg(test)]
mod tests {
    use crate::crowd_entry::forecast::{ForecastDirection, ZoneBand};

    use super::{
        CrowdPathAdvice, CrowdPathContextV1, CrowdPathCounts, CrowdPathEstimateV1,
        CrowdPathOutcome, CrowdPathTrace, PathClassificationContext, PathMechanism,
        SettlementRelation, classify_path, classify_path_joint, select_path_advice,
    };

    fn context(direction: ForecastDirection) -> PathClassificationContext {
        PathClassificationContext {
            primary_direction: direction,
            entry_zone: ZoneBand::normalized(100.0, 10.0).unwrap(),
            absorption: 0.80,
            opposing_depth_refill_pct: 8.0,
        }
    }

    fn activated_trace(terminal_price: f64) -> CrowdPathTrace {
        CrowdPathTrace {
            entry_zone_touched: true,
            primary_flow_activated: true,
            adverse_liquidity_touched: false,
            reclaimed_entry_zone: false,
            terminal_price,
            window_open_price: 100.0,
            post_activation_buy_qty: 60.0,
            post_activation_sell_qty: 40.0,
            max_favorable_excursion_bps: 4.0,
        }
    }

    #[test]
    fn long_path_classifies_follow_at_fixed_settlement() {
        assert_eq!(
            classify_path(&context(ForecastDirection::Long), &activated_trace(101.0)),
            CrowdPathOutcome::Follow
        );
    }

    #[test]
    fn swept_reclaimed_path_can_still_settle_with_crowd() {
        let mut trace = activated_trace(101.0);
        trace.adverse_liquidity_touched = true;
        trace.reclaimed_entry_zone = true;

        let outcome = classify_path_joint(&context(ForecastDirection::Long), &trace);

        assert_eq!(outcome.settlement_relation, SettlementRelation::Follow);
        assert_eq!(outcome.path_mechanism, PathMechanism::LiquiditySweepReclaim);
    }

    #[test]
    fn swept_unreclaimed_path_can_still_settle_with_crowd() {
        let mut trace = activated_trace(101.0);
        trace.adverse_liquidity_touched = true;

        let outcome = classify_path_joint(&context(ForecastDirection::Long), &trace);

        assert_eq!(outcome.settlement_relation, SettlementRelation::Follow);
        assert_eq!(
            outcome.path_mechanism,
            PathMechanism::LiquiditySweepNoReclaim
        );
    }

    #[test]
    fn absorbed_path_keeps_opposite_settlement_separate_from_mechanism() {
        let outcome =
            classify_path_joint(&context(ForecastDirection::Long), &activated_trace(99.0));

        assert_eq!(outcome.settlement_relation, SettlementRelation::Opposite);
        assert_eq!(outcome.path_mechanism, PathMechanism::Absorption);
    }

    #[test]
    fn unexplained_opposite_path_is_direct() {
        let mut classification = context(ForecastDirection::Long);
        classification.absorption = 0.10;
        classification.opposing_depth_refill_pct = 0.0;
        let mut trace = activated_trace(99.0);
        trace.max_favorable_excursion_bps = 20.0;

        let outcome = classify_path_joint(&classification, &trace);

        assert_eq!(outcome.settlement_relation, SettlementRelation::Opposite);
        assert_eq!(outcome.path_mechanism, PathMechanism::Direct);
    }

    #[test]
    fn flat_path_has_no_invented_mechanism() {
        let outcome =
            classify_path_joint(&context(ForecastDirection::Long), &activated_trace(100.0));

        assert_eq!(outcome.settlement_relation, SettlementRelation::Flat);
        assert_eq!(outcome.path_mechanism, PathMechanism::None);
    }

    #[test]
    fn inactive_path_is_unresolved_without_mechanism() {
        let mut trace = activated_trace(101.0);
        trace.entry_zone_touched = false;
        trace.primary_flow_activated = false;

        let outcome = classify_path_joint(&context(ForecastDirection::Long), &trace);

        assert_eq!(outcome.settlement_relation, SettlementRelation::Unresolved);
        assert_eq!(outcome.path_mechanism, PathMechanism::None);
    }

    #[test]
    fn short_path_classifies_follow_at_fixed_settlement() {
        let mut trace = activated_trace(99.0);
        trace.post_activation_buy_qty = 40.0;
        trace.post_activation_sell_qty = 60.0;
        assert_eq!(
            classify_path(&context(ForecastDirection::Short), &trace),
            CrowdPathOutcome::Follow
        );
    }

    #[test]
    fn adverse_zone_touch_has_priority_over_absorption_reversal() {
        let mut trace = activated_trace(99.0);
        trace.adverse_liquidity_touched = true;
        trace.reclaimed_entry_zone = true;
        assert_eq!(
            classify_path(&context(ForecastDirection::Long), &trace),
            CrowdPathOutcome::SweepReverse
        );
    }

    #[test]
    fn opposite_settlement_without_sweep_can_be_absorption_reversal() {
        assert_eq!(
            classify_path(&context(ForecastDirection::Long), &activated_trace(99.0)),
            CrowdPathOutcome::AbsorbReverse
        );
    }

    #[test]
    fn opposite_settlement_without_mechanism_is_direct_opposite() {
        let mut context = context(ForecastDirection::Long);
        context.absorption = 0.10;
        context.opposing_depth_refill_pct = 0.0;
        let mut trace = activated_trace(99.0);
        trace.max_favorable_excursion_bps = 20.0;
        assert_eq!(
            classify_path(&context, &trace),
            CrowdPathOutcome::DirectOpposite
        );
    }

    #[test]
    fn path_without_zone_touch_or_activation_is_unresolved() {
        let mut trace = activated_trace(101.0);
        trace.entry_zone_touched = false;
        trace.primary_flow_activated = false;
        assert_eq!(
            classify_path(&context(ForecastDirection::Long), &trace),
            CrowdPathOutcome::Unresolved
        );
    }

    #[test]
    fn unconditional_and_activation_conditional_probabilities_are_conserved() {
        let mut counts = CrowdPathCounts::default();
        counts.record(CrowdPathOutcome::Follow, true, true, false);
        counts.record(CrowdPathOutcome::AbsorbReverse, true, true, false);
        counts.record(CrowdPathOutcome::SweepReverse, true, true, true);
        counts.record(CrowdPathOutcome::DirectOpposite, true, true, false);
        counts.record(CrowdPathOutcome::Unresolved, false, false, false);

        let estimate = counts
            .into_estimate(
                ForecastDirection::Long,
                ZoneBand::normalized(100.0, 10.0).unwrap(),
                ZoneBand::normalized(99.0, 10.0).unwrap(),
            )
            .unwrap();

        assert!((estimate.p_entry_zone_touch - 0.8).abs() < 1e-12);
        assert!((estimate.p_primary_activation - 0.8).abs() < 1e-12);
        assert!(
            (estimate.p_follow
                + estimate.p_absorb_reverse
                + estimate.p_sweep_reverse
                + estimate.p_direct_opposite
                + estimate.p_unresolved
                - 1.0)
                .abs()
                < 1e-12
        );
        assert_eq!(estimate.p_follow_given_activation, Some(0.25));
        assert_eq!(estimate.p_absorb_reverse_given_activation, Some(0.25));
        assert_eq!(estimate.p_sweep_reverse_given_activation, Some(0.25));
        assert_eq!(estimate.p_direct_opposite_given_activation, Some(0.25));
        assert_eq!(estimate.p_reclaim_given_sweep, Some(1.0));
    }

    #[test]
    fn conditional_probabilities_stay_absent_without_activation() {
        let mut counts = CrowdPathCounts::default();
        counts.record(CrowdPathOutcome::Unresolved, false, false, false);
        let estimate = counts
            .into_estimate(
                ForecastDirection::Short,
                ZoneBand::normalized(100.0, 10.0).unwrap(),
                ZoneBand::normalized(101.0, 10.0).unwrap(),
            )
            .unwrap();

        assert_eq!(estimate.p_follow_given_activation, None);
        assert_eq!(estimate.p_absorb_reverse_given_activation, None);
        assert_eq!(estimate.p_sweep_reverse_given_activation, None);
        assert_eq!(estimate.p_direct_opposite_given_activation, None);
        assert_eq!(estimate.p_reclaim_given_sweep, None);
    }

    #[test]
    fn long_context_selects_nearest_non_overlapping_lower_zone() {
        let entry = ZoneBand::normalized(100.0, 10.0).unwrap();
        let far_lower = ZoneBand::normalized(97.0, 10.0).unwrap();
        let nearest_lower = ZoneBand::normalized(99.0, 10.0).unwrap();
        let upper = ZoneBand::normalized(101.0, 10.0).unwrap();

        let context = CrowdPathContextV1::from_structural_zones(
            ForecastDirection::Long,
            entry,
            &[far_lower, upper, nearest_lower],
        )
        .unwrap();

        assert_eq!(context.adverse_liquidity_zone, nearest_lower);
    }

    #[test]
    fn short_context_selects_nearest_non_overlapping_upper_zone() {
        let entry = ZoneBand::normalized(100.0, 10.0).unwrap();
        let lower = ZoneBand::normalized(99.0, 10.0).unwrap();
        let nearest_upper = ZoneBand::normalized(101.0, 10.0).unwrap();
        let far_upper = ZoneBand::normalized(103.0, 10.0).unwrap();

        let context = CrowdPathContextV1::from_structural_zones(
            ForecastDirection::Short,
            entry,
            &[far_upper, lower, nearest_upper],
        )
        .unwrap();

        assert_eq!(context.adverse_liquidity_zone, nearest_upper);
    }

    #[test]
    fn missing_adverse_structure_uses_one_full_zone_width_fallback() {
        let entry = ZoneBand::normalized(100.0, 10.0).unwrap();
        let width = entry.upper - entry.lower;
        let long_context =
            CrowdPathContextV1::from_structural_zones(ForecastDirection::Long, entry, &[]).unwrap();
        let short_context =
            CrowdPathContextV1::from_structural_zones(ForecastDirection::Short, entry, &[])
                .unwrap();

        assert!((long_context.adverse_liquidity_zone.center - (entry.center - width)).abs() < 0.03);
        assert!(
            (short_context.adverse_liquidity_zone.center - (entry.center + width)).abs() < 0.03
        );
        let bucket_tolerance = entry.center * 1e-5;
        assert!(long_context.adverse_liquidity_zone.upper <= entry.lower + bucket_tolerance);
        assert!(short_context.adverse_liquidity_zone.lower >= entry.upper - bucket_tolerance);
    }

    fn advice_estimate(
        activation: f64,
        follow: f64,
        absorb: f64,
        sweep: f64,
        direct: f64,
    ) -> CrowdPathEstimateV1 {
        CrowdPathEstimateV1 {
            version: super::CROWD_PATH_VERSION.to_owned(),
            primary_direction: ForecastDirection::Long,
            entry_zone: ZoneBand::normalized(100.0, 10.0).unwrap(),
            adverse_liquidity_zone: ZoneBand::normalized(99.0, 10.0).unwrap(),
            path_count: 20_000,
            p_entry_zone_touch: 0.80,
            p_primary_activation: activation,
            p_follow: activation * follow,
            p_absorb_reverse: activation * absorb,
            p_sweep_reverse: activation * sweep,
            p_direct_opposite: activation * direct,
            p_unresolved: 1.0 - activation,
            p_follow_given_activation: Some(follow),
            p_absorb_reverse_given_activation: Some(absorb),
            p_sweep_reverse_given_activation: Some(sweep),
            p_direct_opposite_given_activation: Some(direct),
            p_reclaim_given_sweep: Some(0.50),
        }
    }

    #[test]
    fn advice_observes_when_unconditional_activation_is_too_low() {
        let estimate = advice_estimate(0.49, 0.60, 0.15, 0.15, 0.10);
        assert_eq!(
            select_path_advice(&estimate, 0.57),
            CrowdPathAdvice::Observe
        );
    }

    #[test]
    fn advice_follows_when_follow_dominates_after_activation() {
        let estimate = advice_estimate(0.70, 0.60, 0.15, 0.15, 0.10);
        assert_eq!(select_path_advice(&estimate, 0.57), CrowdPathAdvice::Follow);
    }

    #[test]
    fn advice_names_absorption_reversal_when_it_dominates() {
        let estimate = advice_estimate(0.70, 0.15, 0.60, 0.15, 0.10);
        assert_eq!(
            select_path_advice(&estimate, 0.57),
            CrowdPathAdvice::AbsorbReverse
        );
    }

    #[test]
    fn advice_names_sweep_reversal_when_it_dominates() {
        let estimate = advice_estimate(0.70, 0.15, 0.15, 0.60, 0.10);
        assert_eq!(
            select_path_advice(&estimate, 0.57),
            CrowdPathAdvice::SweepReverse
        );
    }

    #[test]
    fn advice_uses_opposite_when_reverse_sum_dominates_without_one_mechanism() {
        let estimate = advice_estimate(0.70, 0.30, 0.25, 0.20, 0.25);
        assert_eq!(
            select_path_advice(&estimate, 0.57),
            CrowdPathAdvice::Opposite
        );
    }
}

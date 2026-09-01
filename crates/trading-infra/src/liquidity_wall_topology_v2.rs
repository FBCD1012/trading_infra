use anyhow::{Context, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use trading_core::{
    liquidity_domain::LiquiditySide,
    liquidity_wall_v2::{EmpiricalLiquiditySegmentV1, LiquiditySegmentBoundaryReasonV1},
};

const CUMULATIVE_SHARE_REASON: u8 = 1;
const LIQUIDITY_GAP_REASON: u8 = 1 << 1;
const COVERAGE_END_REASON: u8 = 1 << 2;
const KNOWN_REASON_MASK: u8 = CUMULATIVE_SHARE_REASON | LIQUIDITY_GAP_REASON | COVERAGE_END_REASON;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WallTopologyObservation {
    pub observed_at: DateTime<Utc>,
    pub trustworthy_bid_coverage_bps: f64,
    pub trustworthy_ask_coverage_bps: f64,
    pub depth_sequence_continuous: bool,
    pub bid_segments: Vec<EmpiricalLiquiditySegmentV1>,
    pub ask_segments: Vec<EmpiricalLiquiditySegmentV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CompactWallTopologyV2 {
    pub schema_version: String,
    pub observed_at_ms: i64,
    pub trustworthy_bid_coverage_bps: f64,
    pub trustworthy_ask_coverage_bps: f64,
    pub depth_sequence_continuous: bool,
    pub bids: CompactSegmentColumnsV2,
    pub asks: CompactSegmentColumnsV2,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CompactSegmentColumnsV2 {
    pub inner_bps: Vec<f64>,
    pub outer_bps: Vec<f64>,
    pub inner_price: Vec<f64>,
    pub outer_price: Vec<f64>,
    pub level_count: Vec<usize>,
    pub quantity: Vec<f64>,
    pub notional_usdt: Vec<f64>,
    pub side_notional_share: Vec<f64>,
    pub cumulative_notional_share: Vec<f64>,
    pub boundary_reason_mask: Vec<u8>,
    pub boundary_target_shares: Vec<Vec<f64>>,
    pub boundary_gap_bps: Vec<Option<f64>>,
}

impl CompactWallTopologyV2 {
    pub fn encode(observation: &WallTopologyObservation) -> anyhow::Result<Self> {
        validate_finite(
            observation.trustworthy_bid_coverage_bps,
            "trustworthy bid coverage",
        )?;
        validate_finite(
            observation.trustworthy_ask_coverage_bps,
            "trustworthy ask coverage",
        )?;
        Ok(Self {
            schema_version: "wall_topology.v2".into(),
            observed_at_ms: observation.observed_at.timestamp_millis(),
            trustworthy_bid_coverage_bps: observation.trustworthy_bid_coverage_bps,
            trustworthy_ask_coverage_bps: observation.trustworthy_ask_coverage_bps,
            depth_sequence_continuous: observation.depth_sequence_continuous,
            bids: CompactSegmentColumnsV2::encode(LiquiditySide::Below, &observation.bid_segments)?,
            asks: CompactSegmentColumnsV2::encode(LiquiditySide::Above, &observation.ask_segments)?,
        })
    }

    pub fn decode(&self) -> anyhow::Result<WallTopologyObservation> {
        ensure!(
            self.schema_version == "wall_topology.v2",
            "unsupported wall topology schema: {}",
            self.schema_version
        );
        validate_finite(
            self.trustworthy_bid_coverage_bps,
            "trustworthy bid coverage",
        )?;
        validate_finite(
            self.trustworthy_ask_coverage_bps,
            "trustworthy ask coverage",
        )?;
        let observed_at = DateTime::<Utc>::from_timestamp_millis(self.observed_at_ms)
            .context("invalid wall topology observation time")?;
        Ok(WallTopologyObservation {
            observed_at,
            trustworthy_bid_coverage_bps: self.trustworthy_bid_coverage_bps,
            trustworthy_ask_coverage_bps: self.trustworthy_ask_coverage_bps,
            depth_sequence_continuous: self.depth_sequence_continuous,
            bid_segments: self.bids.decode(LiquiditySide::Below)?,
            ask_segments: self.asks.decode(LiquiditySide::Above)?,
        })
    }
}

impl CompactSegmentColumnsV2 {
    fn encode(
        side: LiquiditySide,
        segments: &[EmpiricalLiquiditySegmentV1],
    ) -> anyhow::Result<Self> {
        let mut columns = Self::default();
        for segment in segments {
            ensure!(segment.side == side, "wall topology segment side mismatch");
            validate_segment(segment)?;
            columns.inner_bps.push(segment.inner_bps);
            columns.outer_bps.push(segment.outer_bps);
            columns.inner_price.push(segment.inner_price);
            columns.outer_price.push(segment.outer_price);
            columns.level_count.push(segment.level_count);
            columns.quantity.push(segment.quantity);
            columns.notional_usdt.push(segment.notional_usdt);
            columns
                .side_notional_share
                .push(segment.side_notional_share);
            columns
                .cumulative_notional_share
                .push(segment.cumulative_notional_share);
            columns
                .boundary_reason_mask
                .push(encode_reasons(&segment.boundary_reasons)?);
            columns
                .boundary_target_shares
                .push(segment.boundary_target_shares.clone());
            columns.boundary_gap_bps.push(segment.boundary_gap_bps);
        }
        Ok(columns)
    }

    fn decode(&self, side: LiquiditySide) -> anyhow::Result<Vec<EmpiricalLiquiditySegmentV1>> {
        let lengths = [
            self.inner_bps.len(),
            self.outer_bps.len(),
            self.inner_price.len(),
            self.outer_price.len(),
            self.level_count.len(),
            self.quantity.len(),
            self.notional_usdt.len(),
            self.side_notional_share.len(),
            self.cumulative_notional_share.len(),
            self.boundary_reason_mask.len(),
            self.boundary_target_shares.len(),
            self.boundary_gap_bps.len(),
        ];
        ensure!(
            lengths.iter().all(|length| *length == lengths[0]),
            "compact wall topology column length mismatch: {lengths:?}"
        );
        let mut segments = Vec::with_capacity(lengths[0]);
        for index in 0..lengths[0] {
            let segment = EmpiricalLiquiditySegmentV1 {
                side,
                inner_bps: self.inner_bps[index],
                outer_bps: self.outer_bps[index],
                inner_price: self.inner_price[index],
                outer_price: self.outer_price[index],
                level_count: self.level_count[index],
                quantity: self.quantity[index],
                notional_usdt: self.notional_usdt[index],
                side_notional_share: self.side_notional_share[index],
                cumulative_notional_share: self.cumulative_notional_share[index],
                boundary_reasons: decode_reasons(self.boundary_reason_mask[index])?,
                boundary_target_shares: self.boundary_target_shares[index].clone(),
                boundary_gap_bps: self.boundary_gap_bps[index],
            };
            validate_segment(&segment)?;
            segments.push(segment);
        }
        Ok(segments)
    }
}

fn validate_segment(segment: &EmpiricalLiquiditySegmentV1) -> anyhow::Result<()> {
    for (label, value) in [
        ("inner BPS", segment.inner_bps),
        ("outer BPS", segment.outer_bps),
        ("inner price", segment.inner_price),
        ("outer price", segment.outer_price),
        ("quantity", segment.quantity),
        ("notional", segment.notional_usdt),
        ("side share", segment.side_notional_share),
        ("cumulative share", segment.cumulative_notional_share),
    ] {
        validate_finite(value, label)?;
    }
    ensure!(
        segment.inner_bps <= segment.outer_bps,
        "wall topology segment order is invalid"
    );
    ensure!(
        segment.level_count > 0,
        "wall topology segment has no levels"
    );
    for target in &segment.boundary_target_shares {
        validate_finite(*target, "boundary target share")?;
    }
    if let Some(gap) = segment.boundary_gap_bps {
        validate_finite(gap, "boundary gap BPS")?;
    }
    let mask = encode_reasons(&segment.boundary_reasons)?;
    ensure!(
        decode_reasons(mask)? == segment.boundary_reasons,
        "wall topology boundary reasons are not in canonical order"
    );
    Ok(())
}

fn validate_finite(value: f64, label: &str) -> anyhow::Result<()> {
    ensure!(value.is_finite(), "wall topology {label} is not finite");
    Ok(())
}

fn encode_reasons(reasons: &[LiquiditySegmentBoundaryReasonV1]) -> anyhow::Result<u8> {
    let mut mask = 0;
    for reason in reasons {
        let bit = match reason {
            LiquiditySegmentBoundaryReasonV1::CumulativeNotionalShare => CUMULATIVE_SHARE_REASON,
            LiquiditySegmentBoundaryReasonV1::LiquidityGap => LIQUIDITY_GAP_REASON,
            LiquiditySegmentBoundaryReasonV1::ActualCoverageEnd => COVERAGE_END_REASON,
        };
        ensure!(mask & bit == 0, "duplicate wall topology boundary reason");
        mask |= bit;
    }
    Ok(mask)
}

fn decode_reasons(mask: u8) -> anyhow::Result<Vec<LiquiditySegmentBoundaryReasonV1>> {
    ensure!(
        mask & !KNOWN_REASON_MASK == 0,
        "unknown wall topology boundary reason mask: {mask}"
    );
    let mut reasons = Vec::with_capacity(3);
    if mask & CUMULATIVE_SHARE_REASON != 0 {
        reasons.push(LiquiditySegmentBoundaryReasonV1::CumulativeNotionalShare);
    }
    if mask & LIQUIDITY_GAP_REASON != 0 {
        reasons.push(LiquiditySegmentBoundaryReasonV1::LiquidityGap);
    }
    if mask & COVERAGE_END_REASON != 0 {
        reasons.push(LiquiditySegmentBoundaryReasonV1::ActualCoverageEnd);
    }
    Ok(reasons)
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};
    use trading_core::{
        liquidity_domain::LiquiditySide,
        liquidity_wall_v2::{EmpiricalLiquiditySegmentV1, LiquiditySegmentBoundaryReasonV1},
    };

    use super::{CompactWallTopologyV2, WallTopologyObservation};

    fn segment(side: LiquiditySide, index: usize) -> EmpiricalLiquiditySegmentV1 {
        EmpiricalLiquiditySegmentV1 {
            side,
            inner_bps: 0.1 + index as f64,
            outer_bps: 0.9 + index as f64,
            inner_price: 79_000.25 + index as f64,
            outer_price: 78_999.75 - index as f64,
            level_count: index + 3,
            quantity: 1.25 + index as f64,
            notional_usdt: 100_000.5 + index as f64,
            side_notional_share: 0.01 + index as f64 / 1_000.0,
            cumulative_notional_share: 0.05 + index as f64 / 100.0,
            boundary_reasons: vec![
                LiquiditySegmentBoundaryReasonV1::CumulativeNotionalShare,
                LiquiditySegmentBoundaryReasonV1::LiquidityGap,
            ],
            boundary_target_shares: vec![0.05, 0.15],
            boundary_gap_bps: Some(0.25 + index as f64),
        }
    }

    fn observation() -> WallTopologyObservation {
        WallTopologyObservation {
            observed_at: Utc.timestamp_millis_opt(1_788_242_400_123).unwrap(),
            trustworthy_bid_coverage_bps: 49.25,
            trustworthy_ask_coverage_bps: 50.75,
            depth_sequence_continuous: true,
            bid_segments: vec![
                segment(LiquiditySide::Below, 0),
                segment(LiquiditySide::Below, 1),
            ],
            ask_segments: vec![segment(LiquiditySide::Above, 2)],
        }
    }

    #[test]
    fn compact_columns_round_trip_every_topology_value_exactly() {
        let expected = observation();
        let compact = CompactWallTopologyV2::encode(&expected).unwrap();
        let actual = compact.decode().unwrap();

        assert_eq!(actual, expected);
        for (actual, expected) in actual
            .bid_segments
            .iter()
            .chain(&actual.ask_segments)
            .zip(expected.bid_segments.iter().chain(&expected.ask_segments))
        {
            assert_eq!(actual.inner_bps.to_bits(), expected.inner_bps.to_bits());
            assert_eq!(
                actual.notional_usdt.to_bits(),
                expected.notional_usdt.to_bits()
            );
            assert_eq!(
                actual.boundary_gap_bps.map(f64::to_bits),
                expected.boundary_gap_bps.map(f64::to_bits)
            );
        }
    }

    #[test]
    fn malformed_column_lengths_fail_closed() {
        let mut compact = CompactWallTopologyV2::encode(&observation()).unwrap();
        compact.bids.inner_bps.pop();
        let error = compact.decode().unwrap_err().to_string();
        assert!(error.contains("column length"), "{error}");
    }

    #[test]
    fn json_round_trip_preserves_compact_topology_exactly() {
        let expected = CompactWallTopologyV2::encode(&observation()).unwrap();
        let json = serde_json::to_vec(&expected).unwrap();
        let actual: CompactWallTopologyV2 = serde_json::from_slice(&json).unwrap();

        assert_eq!(actual, expected);
        assert_eq!(actual.decode().unwrap(), observation());
    }

    #[test]
    fn unknown_boundary_reason_mask_fails_closed() {
        let mut compact = CompactWallTopologyV2::encode(&observation()).unwrap();
        compact.bids.boundary_reason_mask[0] = 1 << 7;
        let error = compact.decode().unwrap_err().to_string();
        assert!(
            error.contains("unknown wall topology boundary reason"),
            "{error}"
        );
    }

    #[test]
    fn non_finite_values_fail_closed() {
        let mut compact = CompactWallTopologyV2::encode(&observation()).unwrap();
        compact.asks.quantity[0] = f64::NAN;
        let error = compact.decode().unwrap_err().to_string();
        assert!(error.contains("not finite"), "{error}");
    }

    #[test]
    fn segment_on_wrong_side_cannot_be_encoded() {
        let mut input = observation();
        input.bid_segments[0].side = LiquiditySide::Above;
        let error = CompactWallTopologyV2::encode(&input)
            .unwrap_err()
            .to_string();
        assert!(error.contains("side mismatch"), "{error}");
    }

    #[test]
    fn non_canonical_boundary_reasons_cannot_be_encoded() {
        let mut input = observation();
        input.bid_segments[0].boundary_reasons.reverse();
        let error = CompactWallTopologyV2::encode(&input)
            .unwrap_err()
            .to_string();
        assert!(error.contains("canonical order"), "{error}");
    }
}

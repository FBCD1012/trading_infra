use anyhow::{Context, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use trading_core::{
    liquidity_domain::LiquiditySide,
    liquidity_wall_v2::{
        EmpiricalLiquiditySegmentV1, LiquiditySegmentBoundaryReasonV1, LiquidityVacuumRegionV1,
    },
};

const CUMULATIVE_SHARE_REASON: u8 = 1;
const LIQUIDITY_GAP_REASON: u8 = 1 << 1;
const COVERAGE_END_REASON: u8 = 1 << 2;
const KNOWN_REASON_MASK: u8 = CUMULATIVE_SHARE_REASON | LIQUIDITY_GAP_REASON | COVERAGE_END_REASON;
const BINARY_MAGIC: &[u8; 8] = b"WTV2BIN1";
const VACUUM_BLOCK_MAGIC: &[u8; 8] = b"WTVAC001";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WallTopologyObservation {
    pub observed_at: DateTime<Utc>,
    pub trustworthy_bid_coverage_bps: f64,
    pub trustworthy_ask_coverage_bps: f64,
    pub depth_sequence_continuous: bool,
    pub bid_segments: Vec<EmpiricalLiquiditySegmentV1>,
    pub ask_segments: Vec<EmpiricalLiquiditySegmentV1>,
    #[serde(default)]
    pub vacuum_regions: Vec<LiquidityVacuumRegionV1>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct TopologyDerivationContextV2 {
    pub mid_price: f64,
    pub bid_total_notional_usdt: f64,
    pub ask_total_notional_usdt: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CompactWallTopologyV2 {
    pub schema_version: String,
    pub observed_at_ms: i64,
    pub trustworthy_bid_coverage_bps: f64,
    pub trustworthy_ask_coverage_bps: f64,
    pub depth_sequence_continuous: bool,
    pub derivation: TopologyDerivationContextV2,
    pub bids: CompactSegmentColumnsV2,
    pub asks: CompactSegmentColumnsV2,
    #[serde(default)]
    pub vacuum_regions: Vec<LiquidityVacuumRegionV1>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CompactSegmentColumnsV2 {
    pub inner_price: Vec<f64>,
    pub outer_price: Vec<f64>,
    pub level_count: Vec<usize>,
    pub quantity: Vec<f64>,
    pub notional_usdt: Vec<f64>,
    pub cumulative_notional_share: Vec<f64>,
    pub boundary_reason_mask: Vec<u8>,
    pub boundary_target_shares: Vec<Vec<f64>>,
    pub boundary_gap_bps: Vec<Option<f64>>,
}

impl CompactWallTopologyV2 {
    pub fn encode(
        observation: &WallTopologyObservation,
        derivation: TopologyDerivationContextV2,
    ) -> anyhow::Result<Self> {
        validate_finite(
            observation.trustworthy_bid_coverage_bps,
            "trustworthy bid coverage",
        )?;
        validate_derivation_context(derivation)?;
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
            derivation,
            bids: CompactSegmentColumnsV2::encode(
                LiquiditySide::Below,
                derivation.mid_price,
                derivation.bid_total_notional_usdt,
                &observation.bid_segments,
            )?,
            asks: CompactSegmentColumnsV2::encode(
                LiquiditySide::Above,
                derivation.mid_price,
                derivation.ask_total_notional_usdt,
                &observation.ask_segments,
            )?,
            vacuum_regions: observation.vacuum_regions.clone(),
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
            bid_segments: self.bids.decode(
                LiquiditySide::Below,
                self.derivation.mid_price,
                self.derivation.bid_total_notional_usdt,
            )?,
            ask_segments: self.asks.decode(
                LiquiditySide::Above,
                self.derivation.mid_price,
                self.derivation.ask_total_notional_usdt,
            )?,
            vacuum_regions: self
                .vacuum_regions
                .iter()
                .map(|region| {
                    validate_vacuum_region(region, observed_at)?;
                    Ok(region.clone())
                })
                .collect::<anyhow::Result<Vec<_>>>()?,
        })
    }

    pub fn encode_binary(&self) -> anyhow::Result<Vec<u8>> {
        self.decode()?;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(BINARY_MAGIC);
        put_i64(&mut bytes, self.observed_at_ms);
        for value in [
            self.trustworthy_bid_coverage_bps,
            self.trustworthy_ask_coverage_bps,
            self.derivation.mid_price,
            self.derivation.bid_total_notional_usdt,
            self.derivation.ask_total_notional_usdt,
        ] {
            put_f64(&mut bytes, value);
        }
        bytes.push(u8::from(self.depth_sequence_continuous));
        encode_binary_side(&mut bytes, &self.bids)?;
        encode_binary_side(&mut bytes, &self.asks)?;
        if !self.vacuum_regions.is_empty() {
            let payload = serde_json::to_vec(&self.vacuum_regions)?;
            ensure!(
                payload.len() <= u32::MAX as usize,
                "compact topology vacuum block exceeds limit"
            );
            bytes.extend_from_slice(VACUUM_BLOCK_MAGIC);
            put_u32(&mut bytes, payload.len() as u32);
            bytes.extend_from_slice(&payload);
        }
        Ok(bytes)
    }

    pub fn decode_binary(bytes: &[u8]) -> anyhow::Result<Self> {
        let mut cursor = BinaryCursor::new(bytes);
        ensure!(
            cursor.take(8)? == BINARY_MAGIC,
            "invalid compact topology binary magic"
        );
        let mut value = Self {
            schema_version: "wall_topology.v2".into(),
            observed_at_ms: cursor.i64()?,
            trustworthy_bid_coverage_bps: cursor.f64()?,
            trustworthy_ask_coverage_bps: cursor.f64()?,
            derivation: TopologyDerivationContextV2 {
                mid_price: cursor.f64()?,
                bid_total_notional_usdt: cursor.f64()?,
                ask_total_notional_usdt: cursor.f64()?,
            },
            depth_sequence_continuous: match cursor.u8()? {
                0 => false,
                1 => true,
                _ => anyhow::bail!("invalid compact topology binary boolean"),
            },
            bids: decode_binary_side(&mut cursor)?,
            asks: decode_binary_side(&mut cursor)?,
            vacuum_regions: Vec::new(),
        };
        if cursor.remaining() > 0 {
            ensure!(
                cursor.take(8)? == VACUUM_BLOCK_MAGIC,
                "invalid compact topology vacuum block magic"
            );
            let payload_len = cursor.u32()? as usize;
            ensure!(
                payload_len <= 64 * 1024 * 1024,
                "compact topology vacuum block exceeds limit"
            );
            value.vacuum_regions = serde_json::from_slice(cursor.take(payload_len)?)
                .context("invalid compact topology vacuum block")?;
        }
        ensure!(
            cursor.remaining() == 0,
            "trailing compact topology binary bytes"
        );
        value.decode()?;
        Ok(value)
    }
}

fn encode_binary_side(bytes: &mut Vec<u8>, side: &CompactSegmentColumnsV2) -> anyhow::Result<()> {
    let count = side.inner_price.len();
    ensure!(
        count <= u32::MAX as usize,
        "too many compact topology segments"
    );
    put_u32(bytes, count as u32);
    for values in [
        &side.inner_price,
        &side.outer_price,
        &side.quantity,
        &side.notional_usdt,
        &side.cumulative_notional_share,
    ] {
        for value in values {
            put_f64(bytes, *value);
        }
    }
    for value in &side.level_count {
        ensure!(
            *value <= u32::MAX as usize,
            "compact topology level count overflow"
        );
        put_u32(bytes, *value as u32);
    }
    bytes.extend_from_slice(&side.boundary_reason_mask);
    for targets in &side.boundary_target_shares {
        ensure!(
            targets.len() <= u8::MAX as usize,
            "too many boundary target shares"
        );
        bytes.push(targets.len() as u8);
        for target in targets {
            put_f64(bytes, *target);
        }
    }
    for gap in &side.boundary_gap_bps {
        bytes.push(u8::from(gap.is_some()));
        if let Some(gap) = gap {
            put_f64(bytes, *gap);
        }
    }
    Ok(())
}

fn decode_binary_side(cursor: &mut BinaryCursor<'_>) -> anyhow::Result<CompactSegmentColumnsV2> {
    let count = cursor.u32()? as usize;
    ensure!(
        count <= 100_000,
        "compact topology binary segment count exceeds limit"
    );
    let mut read_f64s =
        || -> anyhow::Result<Vec<f64>> { (0..count).map(|_| cursor.f64()).collect() };
    let inner_price = read_f64s()?;
    let outer_price = read_f64s()?;
    let quantity = read_f64s()?;
    let notional_usdt = read_f64s()?;
    let cumulative_notional_share = read_f64s()?;
    let level_count = (0..count)
        .map(|_| cursor.u32().map(|value| value as usize))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let boundary_reason_mask = cursor.take(count)?.to_vec();
    let mut boundary_target_shares = Vec::with_capacity(count);
    for _ in 0..count {
        let target_count = cursor.u8()? as usize;
        boundary_target_shares.push(
            (0..target_count)
                .map(|_| cursor.f64())
                .collect::<anyhow::Result<Vec<_>>>()?,
        );
    }
    let mut boundary_gap_bps = Vec::with_capacity(count);
    for _ in 0..count {
        boundary_gap_bps.push(match cursor.u8()? {
            0 => None,
            1 => Some(cursor.f64()?),
            _ => anyhow::bail!("invalid compact topology binary option"),
        });
    }
    Ok(CompactSegmentColumnsV2 {
        inner_price,
        outer_price,
        level_count,
        quantity,
        notional_usdt,
        cumulative_notional_share,
        boundary_reason_mask,
        boundary_target_shares,
        boundary_gap_bps,
    })
}

fn put_u32(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn put_i64(bytes: &mut Vec<u8>, value: i64) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn put_f64(bytes: &mut Vec<u8>, value: f64) {
    bytes.extend_from_slice(&value.to_bits().to_le_bytes());
}

struct BinaryCursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> BinaryCursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }
    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.offset)
    }
    fn take(&mut self, count: usize) -> anyhow::Result<&'a [u8]> {
        let end = self
            .offset
            .checked_add(count)
            .context("binary offset overflow")?;
        ensure!(
            end <= self.bytes.len(),
            "truncated compact topology binary record"
        );
        let value = &self.bytes[self.offset..end];
        self.offset = end;
        Ok(value)
    }
    fn u8(&mut self) -> anyhow::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> anyhow::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
    fn i64(&mut self) -> anyhow::Result<i64> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into()?))
    }
    fn f64(&mut self) -> anyhow::Result<f64> {
        Ok(f64::from_bits(u64::from_le_bytes(
            self.take(8)?.try_into()?,
        )))
    }
}

impl CompactSegmentColumnsV2 {
    fn encode(
        side: LiquiditySide,
        mid_price: f64,
        total_notional_usdt: f64,
        segments: &[EmpiricalLiquiditySegmentV1],
    ) -> anyhow::Result<Self> {
        let mut columns = Self::default();
        for segment in segments {
            ensure!(segment.side == side, "wall topology segment side mismatch");
            validate_segment(segment)?;
            ensure!(
                distance_bps(segment.inner_price, mid_price).to_bits()
                    == segment.inner_bps.to_bits()
                    && distance_bps(segment.outer_price, mid_price).to_bits()
                        == segment.outer_bps.to_bits(),
                "wall topology BPS cannot be reconstructed bit-exactly"
            );
            ensure!(
                (segment.notional_usdt / total_notional_usdt).to_bits()
                    == segment.side_notional_share.to_bits(),
                "wall topology side share cannot be reconstructed bit-exactly"
            );
            columns.inner_price.push(segment.inner_price);
            columns.outer_price.push(segment.outer_price);
            columns.level_count.push(segment.level_count);
            columns.quantity.push(segment.quantity);
            columns.notional_usdt.push(segment.notional_usdt);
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

    fn decode(
        &self,
        side: LiquiditySide,
        mid_price: f64,
        total_notional_usdt: f64,
    ) -> anyhow::Result<Vec<EmpiricalLiquiditySegmentV1>> {
        let lengths = [
            self.inner_price.len(),
            self.outer_price.len(),
            self.level_count.len(),
            self.quantity.len(),
            self.notional_usdt.len(),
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
                inner_bps: distance_bps(self.inner_price[index], mid_price),
                outer_bps: distance_bps(self.outer_price[index], mid_price),
                inner_price: self.inner_price[index],
                outer_price: self.outer_price[index],
                level_count: self.level_count[index],
                quantity: self.quantity[index],
                notional_usdt: self.notional_usdt[index],
                side_notional_share: self.notional_usdt[index] / total_notional_usdt,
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

fn validate_vacuum_region(
    region: &LiquidityVacuumRegionV1,
    observed_at: DateTime<Utc>,
) -> anyhow::Result<()> {
    for (label, value) in [
        ("vacuum inner price", region.inner_price),
        ("vacuum outer price", region.outer_price),
        ("vacuum inner BPS", region.inner_bps),
        ("vacuum outer BPS", region.outer_bps),
        ("vacuum maximum gap BPS", region.maximum_gap_bps),
        ("vacuum cumulative gap BPS", region.cumulative_gap_bps),
        (
            "vacuum density before",
            region.density_before_levels_per_bps,
        ),
        ("vacuum density after", region.density_after_levels_per_bps),
        ("vacuum local median gap BPS", region.local_median_gap_bps),
        ("vacuum local threshold BPS", region.local_gap_threshold_bps),
    ] {
        validate_finite(value, label)?;
    }
    ensure!(
        region.observed_at == observed_at,
        "vacuum observation time does not match topology"
    );
    ensure!(
        region.inner_level_index < region.outer_level_index
            && region.inner_bps < region.outer_bps
            && region.abnormal_gap_count > 0
            && region.maximum_gap_bps > 0.0
            && region.cumulative_gap_bps >= region.maximum_gap_bps
            && !region.config_hash.trim().is_empty(),
        "invalid compact topology vacuum region"
    );
    Ok(())
}

fn validate_derivation_context(context: TopologyDerivationContextV2) -> anyhow::Result<()> {
    for (label, value) in [
        ("mid price", context.mid_price),
        ("bid total notional", context.bid_total_notional_usdt),
        ("ask total notional", context.ask_total_notional_usdt),
    ] {
        validate_finite(value, label)?;
        ensure!(value > 0.0, "wall topology {label} is not positive");
    }
    Ok(())
}

fn distance_bps(price: f64, mid_price: f64) -> f64 {
    10_000.0 * (price - mid_price).abs() / mid_price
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
        liquidity_wall_v2::{
            EmpiricalLiquiditySegmentV1, LiquiditySegmentBoundaryReasonV1, LiquidityVacuumRegionV1,
        },
    };

    use super::{
        CompactWallTopologyV2, TopologyDerivationContextV2, WallTopologyObservation, distance_bps,
    };

    const MID: f64 = 79_000.0;

    fn context() -> TopologyDerivationContextV2 {
        TopologyDerivationContextV2 {
            mid_price: MID,
            bid_total_notional_usdt: 500_000.0,
            ask_total_notional_usdt: 200_000.0,
        }
    }

    fn segment(side: LiquiditySide, index: usize) -> EmpiricalLiquiditySegmentV1 {
        let inner_price = match side {
            LiquiditySide::Below => MID - 1.0 - index as f64,
            LiquiditySide::Above => MID + 1.0 + index as f64,
        };
        let outer_price = match side {
            LiquiditySide::Below => MID - 2.0 - index as f64,
            LiquiditySide::Above => MID + 2.0 + index as f64,
        };
        let notional_usdt = 100_000.5 + index as f64;
        let total = match side {
            LiquiditySide::Below => context().bid_total_notional_usdt,
            LiquiditySide::Above => context().ask_total_notional_usdt,
        };
        EmpiricalLiquiditySegmentV1 {
            side,
            inner_bps: distance_bps(inner_price, MID),
            outer_bps: distance_bps(outer_price, MID),
            inner_price,
            outer_price,
            level_count: index + 3,
            quantity: 1.25 + index as f64,
            notional_usdt,
            side_notional_share: notional_usdt / total,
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
            vacuum_regions: vec![vacuum_region()],
        }
    }

    fn vacuum_region() -> LiquidityVacuumRegionV1 {
        LiquidityVacuumRegionV1 {
            side: LiquiditySide::Above,
            observed_at: Utc.timestamp_millis_opt(1_788_242_400_123).unwrap(),
            inner_level_index: 20,
            outer_level_index: 24,
            inner_price: MID + 10.0,
            outer_price: MID + 15.0,
            inner_bps: distance_bps(MID + 10.0, MID),
            outer_bps: distance_bps(MID + 15.0, MID),
            abnormal_gap_count: 2,
            maximum_gap_bps: 0.4,
            cumulative_gap_bps: 0.7,
            density_before_levels_per_bps: 4.0,
            density_after_levels_per_bps: 0.5,
            local_median_gap_bps: 0.1,
            local_gap_threshold_bps: 0.3,
            config_hash: "sha256:test".into(),
        }
    }

    #[test]
    fn compact_columns_round_trip_every_topology_value_exactly() {
        let expected = observation();
        let compact = CompactWallTopologyV2::encode(&expected, context()).unwrap();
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
        let mut compact = CompactWallTopologyV2::encode(&observation(), context()).unwrap();
        compact.bids.inner_price.pop();
        let error = compact.decode().unwrap_err().to_string();
        assert!(error.contains("column length"), "{error}");
    }

    #[test]
    fn json_round_trip_preserves_compact_topology_exactly() {
        let expected = CompactWallTopologyV2::encode(&observation(), context()).unwrap();
        let json = serde_json::to_vec(&expected).unwrap();
        let actual: CompactWallTopologyV2 = serde_json::from_slice(&json).unwrap();

        assert_eq!(actual, expected);
        assert_eq!(actual.decode().unwrap(), observation());
    }

    #[test]
    fn binary_round_trip_preserves_compact_topology_exactly() {
        let expected = CompactWallTopologyV2::encode(&observation(), context()).unwrap();
        let bytes = expected.encode_binary().unwrap();
        let actual = CompactWallTopologyV2::decode_binary(&bytes).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(actual.decode().unwrap(), observation());
    }

    #[test]
    fn legacy_json_without_vacuum_regions_defaults_to_empty() {
        let mut value =
            serde_json::to_value(CompactWallTopologyV2::encode(&observation(), context()).unwrap())
                .unwrap();
        value.as_object_mut().unwrap().remove("vacuum_regions");

        let compact: CompactWallTopologyV2 = serde_json::from_value(value).unwrap();

        assert!(compact.vacuum_regions.is_empty());
        assert!(compact.decode().unwrap().vacuum_regions.is_empty());
    }

    #[test]
    fn legacy_binary_without_vacuum_block_still_loads_as_empty() {
        let mut legacy = observation();
        legacy.vacuum_regions.clear();
        let compact = CompactWallTopologyV2::encode(&legacy, context()).unwrap();
        let bytes = compact.encode_binary().unwrap();

        let decoded = CompactWallTopologyV2::decode_binary(&bytes).unwrap();

        assert!(decoded.vacuum_regions.is_empty());
        assert_eq!(decoded.decode().unwrap(), legacy);
    }

    #[test]
    fn truncated_vacuum_binary_block_fails_closed() {
        let compact = CompactWallTopologyV2::encode(&observation(), context()).unwrap();
        let mut bytes = compact.encode_binary().unwrap();
        bytes.truncate(bytes.len() - 3);

        let error = CompactWallTopologyV2::decode_binary(&bytes)
            .unwrap_err()
            .to_string();

        assert!(
            error.contains("truncated compact topology binary record"),
            "{error}"
        );
    }

    #[test]
    fn vacuum_binary_encoding_is_deterministic() {
        let compact = CompactWallTopologyV2::encode(&observation(), context()).unwrap();
        assert_eq!(
            compact.encode_binary().unwrap(),
            compact.encode_binary().unwrap()
        );
    }

    #[test]
    fn unknown_boundary_reason_mask_fails_closed() {
        let mut compact = CompactWallTopologyV2::encode(&observation(), context()).unwrap();
        compact.bids.boundary_reason_mask[0] = 1 << 7;
        let error = compact.decode().unwrap_err().to_string();
        assert!(
            error.contains("unknown wall topology boundary reason"),
            "{error}"
        );
    }

    #[test]
    fn non_finite_values_fail_closed() {
        let mut compact = CompactWallTopologyV2::encode(&observation(), context()).unwrap();
        compact.asks.quantity[0] = f64::NAN;
        let error = compact.decode().unwrap_err().to_string();
        assert!(error.contains("not finite"), "{error}");
    }

    #[test]
    fn segment_on_wrong_side_cannot_be_encoded() {
        let mut input = observation();
        input.bid_segments[0].side = LiquiditySide::Above;
        let error = CompactWallTopologyV2::encode(&input, context())
            .unwrap_err()
            .to_string();
        assert!(error.contains("side mismatch"), "{error}");
    }

    #[test]
    fn non_canonical_boundary_reasons_cannot_be_encoded() {
        let mut input = observation();
        input.bid_segments[0].boundary_reasons.reverse();
        let error = CompactWallTopologyV2::encode(&input, context())
            .unwrap_err()
            .to_string();
        assert!(error.contains("canonical order"), "{error}");
    }
}

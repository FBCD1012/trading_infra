#!/usr/bin/env python3
"""Causal Binance Vision primitives for ten-minute research replay."""

from __future__ import annotations

import hashlib
import csv
import copy
import gzip
import io
import json
import math
import os
import pathlib
import tempfile
import zipfile
from bisect import bisect_left, bisect_right
from collections import Counter
from typing import NamedTuple


PROTOCOL_VERSION = "ten_minute_binance_vision_replay.v1"
PATH_PROTOCOL_VERSION = "ten_minute_binance_vision_path_replay.v1"
PATH_V2_PROTOCOL_VERSION = "ten_minute_path_risk_v2_dataset.v1"
EVENT_COLUMNS = (
    "event_cluster_id",
    "window_start_ms",
    "target_settlement_ms",
    "phase",
    "scheduled_observation_ms",
    "observation_time_ms",
    "snapshot_age_ms",
    "strike_price",
    "current_price",
    "distance_to_strike_bps",
    "remaining_volatility_bps",
    "remaining_secs",
    "z_remaining",
    "price_change_60s_bps",
    "settlement_time_ms",
    "settlement_lag_ms",
    "settlement_price",
    "actual_up",
    "source_quality",
)


class AggregateTrade(NamedTuple):
    aggregate_id: int
    price: float
    quantity: float
    first_trade_id: int
    last_trade_id: int
    timestamp_ms: int
    buyer_was_maker: bool


class Kline(NamedTuple):
    open_time_ms: int
    close_time_ms: int
    close: float


def normalize_timestamp_ms(value: str | int) -> int:
    timestamp = int(value)
    if timestamp > 10_000_000_000_000:
        timestamp //= 1_000
    return timestamp


def parse_agg_trade_rows(rows: list[list[str]]) -> list[AggregateTrade]:
    by_id: dict[int, AggregateTrade] = {}
    for row in rows:
        trade = _parse_agg_trade_row(row)
        if trade is None:
            continue
        previous = by_id.get(trade.aggregate_id)
        if previous is not None and previous != trade:
            raise ValueError(
                f"conflicting aggregate trade id={trade.aggregate_id}"
            )
        by_id[trade.aggregate_id] = trade
    return sorted(by_id.values(), key=lambda trade: (trade.timestamp_ms, trade.aggregate_id))


def _parse_agg_trade_row(row: list[str]) -> AggregateTrade | None:
    if not row or row[0].strip().lower() in {
        "agg_trade_id",
        "aggregate tradeid",
        "id",
    }:
        return None
    if len(row) < 7:
        raise ValueError("aggregate trade row has fewer than seven columns")
    trade = AggregateTrade(
        aggregate_id=int(row[0]),
        price=float(row[1]),
        quantity=float(row[2]),
        first_trade_id=int(row[3]),
        last_trade_id=int(row[4]),
        timestamp_ms=normalize_timestamp_ms(row[5]),
        buyer_was_maker=row[6].strip().lower() == "true",
    )
    if trade.price <= 0 or trade.quantity < 0:
        raise ValueError("aggregate trade contains invalid price or quantity")
    return trade


def parse_kline_rows(rows: list[list[str]]) -> list[Kline]:
    klines = []
    for row in rows:
        if not row or row[0].strip().lower() in {"open_time", "open time"}:
            continue
        if len(row) < 7:
            raise ValueError("kline row has fewer than seven columns")
        kline = Kline(
            open_time_ms=normalize_timestamp_ms(row[0]),
            close_time_ms=normalize_timestamp_ms(row[6]),
            close=float(row[4]),
        )
        if kline.close <= 0 or kline.close_time_ms < kline.open_time_ms:
            raise ValueError("kline contains invalid price or time boundary")
        klines.append(kline)
    return sorted(klines, key=lambda kline: (kline.close_time_ms, kline.open_time_ms))


def zip_csv_rows(data: bytes) -> list[list[str]]:
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        names = sorted(name for name in archive.namelist() if name.lower().endswith(".csv"))
        if len(names) != 1:
            raise ValueError(f"archive must contain exactly one CSV, found={len(names)}")
        with archive.open(names[0]) as raw:
            text = io.TextIOWrapper(raw, encoding="utf-8", newline="")
            return list(csv.reader(text))


def parse_replay_agg_trade_zip(data: bytes) -> list[AggregateTrade]:
    """Stream only trade regions required by T0, M2, M3 and settlement math."""
    by_id: dict[int, AggregateTrade] = {}
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        names = sorted(name for name in archive.namelist() if name.lower().endswith(".csv"))
        if len(names) != 1:
            raise ValueError(f"archive must contain exactly one CSV, found={len(names)}")
        with archive.open(names[0]) as raw:
            text = io.TextIOWrapper(raw, encoding="utf-8", newline="")
            for row in csv.reader(text):
                parsed = parse_agg_trade_rows([row])
                if not parsed:
                    continue
                trade = parsed[0]
                offset_ms = trade.timestamp_ms % 600_000
                if not (offset_ms <= 10_000 or 58_000 <= offset_ms <= 180_000):
                    continue
                previous = by_id.get(trade.aggregate_id)
                if previous is not None and previous != trade:
                    raise ValueError(
                        f"conflicting aggregate trade id={trade.aggregate_id}"
                    )
                by_id[trade.aggregate_id] = trade
    return sorted(by_id.values(), key=lambda trade: (trade.timestamp_ms, trade.aggregate_id))


def iter_agg_trade_zip_path(path: pathlib.Path):
    """Yield one verified archive in its causal exchange order without retaining it."""
    previous = None
    with zipfile.ZipFile(path) as archive:
        names = sorted(name for name in archive.namelist() if name.lower().endswith(".csv"))
        if len(names) != 1:
            raise ValueError(f"archive must contain exactly one CSV, found={len(names)}")
        with archive.open(names[0]) as raw:
            text = io.TextIOWrapper(raw, encoding="utf-8", newline="")
            for row in csv.reader(text):
                item = _parse_agg_trade_row(row)
                if item is None:
                    continue
                if previous is not None:
                    previous_key = (previous.timestamp_ms, previous.aggregate_id)
                    current_key = (item.timestamp_ms, item.aggregate_id)
                    if current_key < previous_key:
                        raise ValueError("aggregate trade archive is not causally ordered")
                    if item.aggregate_id == previous.aggregate_id:
                        if item != previous:
                            raise ValueError(
                                f"conflicting aggregate trade id={item.aggregate_id}"
                            )
                        continue
                previous = item
                yield item


def verify_checksum(data: bytes, checksum_text: str) -> str:
    parts = checksum_text.strip().split()
    if not parts or len(parts[0]) != 64:
        raise ValueError("invalid checksum document")
    expected = parts[0].lower()
    actual = hashlib.sha256(data).hexdigest()
    if actual != expected:
        raise ValueError(f"checksum mismatch expected={expected} actual={actual}")
    return actual


def sha256_text(value: str) -> str:
    return hashlib.sha256(value.encode("utf-8")).hexdigest()


def build_artifact_payloads(
    events: list[dict], manifest_fields: dict, audit: dict
) -> dict[str, str]:
    ordered_events = sorted(events, key=lambda event: event["window_start_ms"])
    dataset_payload = {
        "schema_version": PROTOCOL_VERSION,
        "source_quality": "reconstructed",
        "events": ordered_events,
    }
    dataset_text = _json_text(dataset_payload)
    audit_text = _json_text(audit)
    csv_text = _events_csv(ordered_events)
    manifest = {
        "protocol_version": PROTOCOL_VERSION,
        "source_quality": "reconstructed",
        **manifest_fields,
        "accepted_events": len(ordered_events),
        "artifact_sha256": {
            "reconstructed_events.csv": sha256_text(csv_text),
            "reconstructed_dataset.json": sha256_text(dataset_text),
            "overlap_audit.json": sha256_text(audit_text),
        },
    }
    return {
        "manifest.json": _json_text(manifest),
        "reconstructed_events.csv": csv_text,
        "reconstructed_dataset.json": dataset_text,
        "overlap_audit.json": audit_text,
    }


def record_extrema_path(
    trades: list[AggregateTrade],
    observation_time_ms: int,
    observation_price: float,
    target_settlement_ms: int,
    settlement_price: float,
) -> list[dict[str, float | int]]:
    """Losslessly retain record extrema needed by the Path Risk targets."""
    if observation_price <= 0 or settlement_price <= 0:
        raise ValueError("path prices must be positive")
    if target_settlement_ms <= observation_time_ms:
        raise ValueError("path settlement must follow observation")
    points: list[dict[str, float | int]] = [{"offset_ms": 0, "return_bps": 0.0}]
    max_up_bps = 0.0
    max_down_bps = 0.0
    ordered = sorted(trades, key=lambda trade: (trade.timestamp_ms, trade.aggregate_id))
    for item in ordered:
        if item.timestamp_ms <= observation_time_ms:
            continue
        if item.timestamp_ms > target_settlement_ms:
            break
        return_bps = (item.price / observation_price - 1.0) * 10_000.0
        is_record_up = return_bps > max_up_bps
        is_record_down = -return_bps > max_down_bps
        if not (is_record_up or is_record_down):
            continue
        if is_record_up:
            max_up_bps = return_bps
        if is_record_down:
            max_down_bps = -return_bps
        points.append(
            {
                "offset_ms": item.timestamp_ms - observation_time_ms,
                "return_bps": return_bps,
            }
        )
    settlement_point = {
        "offset_ms": target_settlement_ms - observation_time_ms,
        "return_bps": (settlement_price / observation_price - 1.0) * 10_000.0,
    }
    if points[-1]["offset_ms"] == settlement_point["offset_ms"]:
        points[-1] = settlement_point
    elif points[-1] != settlement_point:
        points.append(settlement_point)
    return points


def build_reconstructed_path_events(
    events: list[dict], trades: list[AggregateTrade]
) -> list[dict]:
    ordered = sorted(trades, key=lambda trade: (trade.timestamp_ms, trade.aggregate_id))
    timestamps = [item.timestamp_ms for item in ordered]
    output = []
    for source_event in sorted(events, key=lambda item: item["window_start_ms"]):
        event = copy.deepcopy(source_event)
        if event.get("source_quality") != "reconstructed":
            raise ValueError("path training requires source_quality=reconstructed")
        target_ms = int(event["target_settlement_ms"])
        settlement_price = float(event["settlement_price"])
        for phase_name in ("m2", "m3"):
            phase = event["phases"][phase_name]
            observation_ms = int(phase["observation_time_ms"])
            observation_price = float(phase["current_price"])
            path_start = bisect_right(timestamps, observation_ms)
            path_end = bisect_right(timestamps, target_ms)
            path_points = record_extrema_path(
                ordered[path_start:path_end],
                observation_time_ms=observation_ms,
                observation_price=observation_price,
                target_settlement_ms=target_ms,
                settlement_price=settlement_price,
            )
            changes = {}
            for seconds in (10, 30, 60, 180):
                base = _first_trade_in_window(
                    ordered,
                    timestamps,
                    observation_ms - seconds * 1_000,
                    observation_ms,
                )
                if base is None:
                    raise ValueError(
                        f"missing {seconds}s momentum base for {event['event_cluster_id']} {phase_name}"
                    )
                changes[str(seconds)] = (
                    observation_price / base.price - 1.0
                ) * 10_000.0
            max_up = max(float(point["return_bps"]) for point in path_points)
            max_down = max(-float(point["return_bps"]) for point in path_points)
            phase.update(
                {
                    "price_change_bps": changes,
                    "max_up_bps": max_up,
                    "max_down_bps": max_down,
                    "max_up_offset_ms": next(
                        int(point["offset_ms"])
                        for point in path_points
                        if float(point["return_bps"]) == max_up
                    ),
                    "max_down_offset_ms": next(
                        int(point["offset_ms"])
                        for point in path_points
                        if -float(point["return_bps"]) == max_down
                    ),
                    "path_points": path_points,
                }
            )
        event["actionable"] = False
        output.append(event)
    return output


def build_reconstructed_path_events_streaming(
    events: list[dict], trades, include_v2_features: bool = False
) -> list[dict]:
    ordered_events = sorted(events, key=lambda item: item["window_start_ms"])
    by_window = {}
    states = {}
    for source_event in ordered_events:
        event = copy.deepcopy(source_event)
        if event.get("source_quality") != "reconstructed":
            raise ValueError("path training requires source_quality=reconstructed")
        window_start = int(event["window_start_ms"])
        if window_start in by_window:
            raise ValueError(f"duplicate reconstructed event window={window_start}")
        event["actionable"] = False
        by_window[window_start] = event
        for phase_name in ("m2", "m3"):
            phase = event["phases"][phase_name]
            future_variation = _new_variation_accumulator()
            future_variation["last_price"] = float(phase["current_price"])
            states[(window_start, phase_name)] = {
                "bases": {10: None, 30: None, 60: None, 180: None},
                "variation": {
                    seconds: _new_variation_accumulator()
                    for seconds in (10, 30, 60, 180)
                },
                "future_variation": future_variation,
                "points": [{"offset_ms": 0, "return_bps": 0.0}],
                "max_up": 0.0,
                "max_down": 0.0,
            }

    previous_key = None
    for item in trades:
        key = (item.timestamp_ms, item.aggregate_id)
        if previous_key is not None and key < previous_key:
            raise ValueError("aggregate trade stream is not causally ordered")
        previous_key = key
        bucket = item.timestamp_ms // 600_000 * 600_000
        for window_start in (bucket, bucket + 600_000):
            event = by_window.get(window_start)
            if event is None:
                continue
            target_ms = int(event["target_settlement_ms"])
            for phase_name in ("m2", "m3"):
                phase = event["phases"][phase_name]
                observation_ms = int(phase["observation_time_ms"])
                state = states[(window_start, phase_name)]
                for seconds, base in state["bases"].items():
                    if (
                        base is None
                        and observation_ms - seconds * 1_000
                        <= item.timestamp_ms
                        <= observation_ms
                    ):
                        state["bases"][seconds] = item
                if include_v2_features:
                    for seconds, accumulator in state["variation"].items():
                        if observation_ms - seconds * 1_000 <= item.timestamp_ms <= observation_ms:
                            _observe_variation_trade(accumulator, item)
                if not (observation_ms < item.timestamp_ms <= target_ms):
                    continue
                if include_v2_features:
                    _observe_variation_trade(state["future_variation"], item)
                return_bps = (
                    item.price / float(phase["current_price"]) - 1.0
                ) * 10_000.0
                is_record_up = return_bps > state["max_up"]
                is_record_down = -return_bps > state["max_down"]
                if is_record_up:
                    state["max_up"] = return_bps
                if is_record_down:
                    state["max_down"] = -return_bps
                if is_record_up or is_record_down:
                    state["points"].append(
                        {
                            "offset_ms": item.timestamp_ms - observation_ms,
                            "return_bps": return_bps,
                        }
                    )

    output = []
    for window_start in sorted(by_window):
        event = by_window[window_start]
        target_ms = int(event["target_settlement_ms"])
        settlement_price = float(event["settlement_price"])
        for phase_name in ("m2", "m3"):
            phase = event["phases"][phase_name]
            observation_ms = int(phase["observation_time_ms"])
            observation_price = float(phase["current_price"])
            state = states[(window_start, phase_name)]
            missing = [seconds for seconds, base in state["bases"].items() if base is None]
            if missing:
                raise ValueError(
                    f"missing momentum bases={missing} for {event['event_cluster_id']} {phase_name}"
                )
            settlement_point = {
                "offset_ms": target_ms - observation_ms,
                "return_bps": (settlement_price / observation_price - 1.0) * 10_000.0,
            }
            if state["points"][-1]["offset_ms"] == settlement_point["offset_ms"]:
                state["points"][-1] = settlement_point
            elif state["points"][-1] != settlement_point:
                state["points"].append(settlement_point)
            max_up = max(float(point["return_bps"]) for point in state["points"])
            max_down = max(-float(point["return_bps"]) for point in state["points"])
            phase.update(
                {
                    "price_change_bps": {
                        str(seconds): (
                            observation_price / state["bases"][seconds].price - 1.0
                        )
                        * 10_000.0
                        for seconds in (10, 30, 60, 180)
                    },
                    "max_up_bps": max_up,
                    "max_down_bps": max_down,
                    "max_up_offset_ms": next(
                        int(point["offset_ms"])
                        for point in state["points"]
                        if float(point["return_bps"]) == max_up
                    ),
                    "max_down_offset_ms": next(
                        int(point["offset_ms"])
                        for point in state["points"]
                        if -float(point["return_bps"]) == max_down
                    ),
                    "path_points": state["points"],
                }
            )
            if include_v2_features:
                variation_by_horizon = {
                    str(seconds): _finish_variation_accumulator(
                        state["variation"][seconds]
                    )
                    for seconds in (10, 30, 60, 180)
                }
                long_horizon = variation_by_horizon["180"]
                if long_horizon is None:
                    raise ValueError(
                        f"insufficient 180s variation history for {event['event_cluster_id']} {phase_name}"
                    )
                scaled_volatilities = [
                    math.sqrt(value["realized_variance"])
                    * math.sqrt(180.0 / float(seconds))
                    for seconds, value in (
                        (seconds, variation_by_horizon[str(seconds)])
                        for seconds in (10, 30, 60, 180)
                    )
                    if value is not None
                ]
                mean_volatility = sum(scaled_volatilities) / len(scaled_volatilities)
                phase["historical_features_v2"] = {
                    "variation_by_horizon_secs": variation_by_horizon,
                    "volatility_of_volatility": math.sqrt(
                        sum(
                            (value - mean_volatility) ** 2
                            for value in scaled_volatilities
                        )
                        / len(scaled_volatilities)
                    ),
                    "trade_arrival_intensity_180s": long_horizon["trade_count"] / 180.0,
                    "aggressive_trade_imbalance_180s": long_horizon[
                        "aggressive_trade_imbalance"
                    ],
                    "high_low_range_180s_bps": long_horizon["high_low_range_bps"],
                    "microstructure_features": None,
                }
                future_path_variation = _finish_variation_accumulator(
                    state["future_variation"]
                )
                if future_path_variation is None:
                    raise ValueError(
                        f"insufficient future variation path for {event['event_cluster_id']} {phase_name}"
                    )
                phase["future_path_variation_v2"] = future_path_variation
        output.append(event)
    return output


def _new_variation_accumulator() -> dict:
    return {
        "last_price": None,
        "previous_return": None,
        "returns": 0,
        "realized_variance": 0.0,
        "positive_semivariance": 0.0,
        "negative_semivariance": 0.0,
        "bipower_sum": 0.0,
        "quartic_sum": 0.0,
        "trade_count": 0,
        "buy_quote": 0.0,
        "sell_quote": 0.0,
        "high": None,
        "low": None,
    }


def _observe_variation_trade(accumulator: dict, item: AggregateTrade) -> None:
    accumulator["trade_count"] += 1
    quote_notional = item.price * item.quantity
    side = "sell_quote" if item.buyer_was_maker else "buy_quote"
    accumulator[side] += quote_notional
    accumulator["high"] = (
        item.price if accumulator["high"] is None else max(accumulator["high"], item.price)
    )
    accumulator["low"] = (
        item.price if accumulator["low"] is None else min(accumulator["low"], item.price)
    )
    previous_price = accumulator["last_price"]
    accumulator["last_price"] = item.price
    if previous_price is None:
        return
    log_return = math.log(item.price / previous_price)
    squared = log_return * log_return
    accumulator["returns"] += 1
    accumulator["realized_variance"] += squared
    accumulator[
        "positive_semivariance" if log_return > 0.0 else "negative_semivariance"
    ] += squared
    previous_return = accumulator["previous_return"]
    if previous_return is not None:
        accumulator["bipower_sum"] += abs(previous_return) * abs(log_return)
    accumulator["previous_return"] = log_return
    accumulator["quartic_sum"] += log_return**4


def _finish_variation_accumulator(accumulator: dict) -> dict | None:
    if accumulator["returns"] < 1:
        return None
    realized_variance = accumulator["realized_variance"]
    bipower_variation = math.pi / 2.0 * accumulator["bipower_sum"]
    jump_variation = max(realized_variance - bipower_variation, 0.0)
    quote_total = accumulator["buy_quote"] + accumulator["sell_quote"]
    return {
        "realized_variance": realized_variance,
        "positive_semivariance": accumulator["positive_semivariance"],
        "negative_semivariance": accumulator["negative_semivariance"],
        "bipower_variation": bipower_variation,
        "jump_variation": jump_variation,
        "jump_ratio": jump_variation / realized_variance if realized_variance > 0.0 else 0.0,
        "realized_quarticity": accumulator["returns"]
        / 3.0
        * accumulator["quartic_sum"],
        "trade_count": accumulator["trade_count"],
        "aggressive_trade_imbalance": (
            (accumulator["buy_quote"] - accumulator["sell_quote"]) / quote_total
            if quote_total > 0.0
            else 0.0
        ),
        "high_low_range_bps": (
            accumulator["high"] / accumulator["low"] - 1.0
        )
        * 10_000.0,
    }


def build_path_v2_observation_features(
    trades: list[AggregateTrade],
    scheduled_observation_ms: int,
    max_observation_age_ms: int,
) -> dict:
    if not trades:
        raise ValueError("Path Risk V2 trade history is empty")
    if scheduled_observation_ms < 0 or max_observation_age_ms < 0:
        raise ValueError("Path Risk V2 observation timing is invalid")
    previous_key = None
    trade_ids = set()
    for trade in trades:
        if trade.timestamp_ms < 0 or trade.price <= 0.0 or trade.quantity <= 0.0:
            raise ValueError("Path Risk V2 trades contain invalid values")
        key = (trade.timestamp_ms, trade.aggregate_id)
        if previous_key is not None and key <= previous_key:
            raise ValueError("Path Risk V2 trades are not causally ordered")
        if trade.aggregate_id in trade_ids:
            raise ValueError("Path Risk V2 trades contain duplicate aggregate IDs")
        previous_key = key
        trade_ids.add(trade.aggregate_id)
    causal = [trade for trade in trades if trade.timestamp_ms <= scheduled_observation_ms]
    if not causal:
        raise ValueError("Path Risk V2 causal observation trade is missing")
    observation = causal[-1]
    if scheduled_observation_ms - observation.timestamp_ms > max_observation_age_ms:
        raise ValueError("Path Risk V2 observation trade is stale")
    history_start_ms = observation.timestamp_ms - 180_000
    if not any(trade.timestamp_ms <= history_start_ms for trade in trades):
        raise ValueError("Path Risk V2 trade history does not cover 180 seconds")
    selected = [
        trade
        for trade in trades
        if history_start_ms <= trade.timestamp_ms <= observation.timestamp_ms
    ]
    if len(selected) < 2:
        raise ValueError("Path Risk V2 180-second history has insufficient trades")

    changes = {}
    variations = {}
    scaled_volatilities = []
    for seconds in (10, 30, 60, 180):
        start_ms = observation.timestamp_ms - seconds * 1_000
        horizon_trades = [trade for trade in selected if trade.timestamp_ms >= start_ms]
        if not horizon_trades:
            raise ValueError("Path Risk V2 horizon base trade is missing")
        changes[str(seconds)] = (
            observation.price / horizon_trades[0].price - 1.0
        ) * 10_000.0
        accumulator = _new_variation_accumulator()
        for trade in horizon_trades:
            _observe_variation_trade(accumulator, trade)
        variation = _finish_variation_accumulator(accumulator)
        variations[str(seconds)] = variation
        if variation is not None:
            scaled_volatilities.append(
                math.sqrt(variation["realized_variance"])
                * math.sqrt(180.0 / float(seconds))
            )
    long_horizon = variations["180"]
    if long_horizon is None:
        raise ValueError("Path Risk V2 180-second variation is unavailable")
    mean_volatility = sum(scaled_volatilities) / len(scaled_volatilities)
    volatility_of_volatility = math.sqrt(
        sum((value - mean_volatility) ** 2 for value in scaled_volatilities)
        / len(scaled_volatilities)
    )
    return {
        "schema_version": "path_risk_v2_observation_features.v1",
        "observation_time_ms": observation.timestamp_ms,
        "current_price": observation.price,
        "price_change_bps": changes,
        "variation_by_horizon_secs": variations,
        "volatility_of_volatility": volatility_of_volatility,
        "trade_arrival_intensity_180s": long_horizon["trade_count"] / 180.0,
        "aggressive_trade_imbalance_180s": long_horizon[
            "aggressive_trade_imbalance"
        ],
        "high_low_range_180s_bps": long_horizon["high_low_range_bps"],
        "source_first_trade_id": selected[0].aggregate_id,
        "source_last_trade_id": selected[-1].aggregate_id,
        "source_trade_count": len(selected),
        "source_coverage_start_ms": selected[0].timestamp_ms,
        "source_coverage_end_ms": selected[-1].timestamp_ms,
        "actionable": False,
    }


def build_path_artifact_payloads(
    path_events: list[dict], manifest_fields: dict
) -> dict[str, str]:
    ordered_events = copy.deepcopy(
        sorted(path_events, key=lambda event: event["window_start_ms"])
    )
    if any(event.get("actionable") is not False for event in ordered_events):
        raise ValueError("reconstructed path events must be non-actionable")
    for event in ordered_events:
        for phase_name in ("m2", "m3"):
            event["phases"][phase_name].pop("historical_features_v2", None)
            event["phases"][phase_name].pop("future_path_variation_v2", None)
    dataset_text = _json_text(
        {
            "schema_version": PATH_PROTOCOL_VERSION,
            "source_quality": "reconstructed",
            "actionable": False,
            "events": ordered_events,
        }
    )
    manifest = {
        "protocol_version": PATH_PROTOCOL_VERSION,
        "source_quality": "reconstructed",
        "actionable": False,
        **manifest_fields,
        "accepted_events": len(ordered_events),
        "artifact_sha256": {"path_dataset_v1.json": sha256_text(dataset_text)},
    }
    return {
        "path_dataset_v1.json": dataset_text,
        "source_manifest_v1.json": _json_text(manifest),
    }


def build_path_v2_artifact_payloads(
    path_events: list[dict], manifest_fields: dict
) -> dict[str, str]:
    ordered_events = []
    for source_event in sorted(path_events, key=lambda event: event["window_start_ms"]):
        event = {
            key: copy.deepcopy(value)
            for key, value in source_event.items()
            if key != "phases"
        }
        event["phases"] = {
            phase_name: {
                key: copy.deepcopy(value)
                for key, value in source_event["phases"][phase_name].items()
                if key != "path_points"
            }
            for phase_name in ("m2", "m3")
        }
        ordered_events.append(event)
    if any(event.get("actionable") is not False for event in ordered_events):
        raise ValueError("reconstructed Path Risk V2 events must be non-actionable")
    for event in ordered_events:
        for phase_name in ("m2", "m3"):
            features = event["phases"][phase_name].get("historical_features_v2")
            if not isinstance(features, dict):
                raise ValueError(
                    f"missing historical V2 features for {event['event_cluster_id']} {phase_name}"
                )
            if features.get("microstructure_features") is not None:
                raise ValueError("historical V2 data cannot contain microstructure features")
            if not isinstance(
                event["phases"][phase_name].get("future_path_variation_v2"), dict
            ):
                raise ValueError(
                    f"missing future V2 path variation for {event['event_cluster_id']} {phase_name}"
                )
    dataset_text = _json_text(
        {
            "schema_version": PATH_V2_PROTOCOL_VERSION,
            "source_quality": "reconstructed",
            "actionable": False,
            "events": ordered_events,
        }
    )
    manifest = {
        "protocol_version": PATH_V2_PROTOCOL_VERSION,
        "source_quality": "reconstructed",
        "actionable": False,
        **manifest_fields,
        "accepted_events": len(ordered_events),
        "accepted_phase_rows": len(ordered_events) * 2,
        "artifact_sha256": {"path_v2_dataset_v1.json": sha256_text(dataset_text)},
    }
    return {
        "path_v2_dataset_v1.json": dataset_text,
        "source_manifest_v2.json": _json_text(manifest),
    }


def write_artifact_directory(output_dir: pathlib.Path, payloads: dict[str, str]) -> None:
    output_dir = pathlib.Path(output_dir)
    if output_dir.exists():
        raise FileExistsError(f"artifact output already exists: {output_dir}")
    output_dir.parent.mkdir(parents=True, exist_ok=True)
    staging = pathlib.Path(
        tempfile.mkdtemp(prefix=f".{output_dir.name}.staging-", dir=output_dir.parent)
    )
    try:
        for filename, payload in sorted(payloads.items()):
            path = staging / filename
            path.write_text(payload, encoding="utf-8")
            with path.open("rb") as handle:
                os.fsync(handle.fileno())
        os.replace(staging, output_dir)
    except Exception:
        for path in staging.iterdir():
            path.unlink()
        staging.rmdir()
        raise


def compress_path_dataset(output_dir: pathlib.Path) -> pathlib.Path:
    return _compress_verified_dataset(
        output_dir,
        source_name="path_dataset_v1.json",
        manifest_name="source_manifest_v1.json",
    )


def compress_path_v2_dataset(output_dir: pathlib.Path) -> pathlib.Path:
    return _compress_verified_dataset(
        output_dir,
        source_name="path_v2_dataset_v1.json",
        manifest_name="source_manifest_v2.json",
    )


def _compress_verified_dataset(
    output_dir: pathlib.Path, source_name: str, manifest_name: str
) -> pathlib.Path:
    output_dir = pathlib.Path(output_dir)
    source = output_dir / source_name
    manifest_path = output_dir / manifest_name
    if not source.is_file() or not manifest_path.is_file():
        raise FileNotFoundError(f"path artifact is incomplete: {output_dir}")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    expected = manifest["artifact_sha256"][source_name]
    compressed = output_dir / f"{source_name}.gz"
    temporary = output_dir / f".{compressed.name}.part-{os.getpid()}"
    if compressed.exists() or temporary.exists():
        raise FileExistsError(f"compressed path dataset already exists: {compressed}")
    source_digest = hashlib.sha256()
    try:
        with source.open("rb") as input_handle, temporary.open("wb") as raw_output:
            with gzip.GzipFile(
                filename=source_name,
                mode="wb",
                fileobj=raw_output,
                compresslevel=6,
                mtime=0,
            ) as gzip_output:
                for block in iter(lambda: input_handle.read(1024 * 1024), b""):
                    source_digest.update(block)
                    gzip_output.write(block)
            raw_output.flush()
            os.fsync(raw_output.fileno())
        if source_digest.hexdigest() != expected:
            raise ValueError("path dataset checksum changed before compression")
        restored_digest = hashlib.sha256()
        with gzip.open(temporary, "rb") as restored:
            for block in iter(lambda: restored.read(1024 * 1024), b""):
                restored_digest.update(block)
        if restored_digest.hexdigest() != expected:
            raise ValueError("compressed path dataset failed round-trip verification")
        os.replace(temporary, compressed)
        source.unlink()
        return compressed
    except Exception:
        temporary.unlink(missing_ok=True)
        raise


def audit_live_overlap(
    events: list[dict], live_rows: list[dict[str, str]], minimum_common_events: int
) -> dict:
    reconstructed: dict[tuple[int, str], tuple[dict, dict]] = {}
    for event in events:
        for phase_name, phase in event["phases"].items():
            reconstructed[(event["window_start_ms"], phase_name)] = (event, phase)
    live: dict[tuple[int, str], dict[str, str]] = {}
    for row in live_rows:
        phase_name = row.get("phase", "").lower()
        target_ms = _int_field(row, "target_settlement_ms")
        if phase_name not in {"m2", "m3"} or target_ms is None:
            continue
        live[(target_ms - 600_000, phase_name)] = row
    common_keys = sorted(set(reconstructed) & set(live))
    event_phase_counts = Counter(window for window, _ in common_keys)
    complete_events = sum(count == 2 for count in event_phase_counts.values())
    label_matches = 0
    boundary_matches = 0
    phase_errors: dict[str, dict[str, list[tuple[float, int]]]] = {
        "m2": _empty_error_fields(),
        "m3": _empty_error_fields(),
    }
    for key in common_keys:
        event, phase = reconstructed[key]
        row = live[key]
        live_actual = row.get("actual_up", "").strip().lower() == "true"
        label_matches += live_actual == event["actual_up"]
        boundary_matches += (
            _int_field(row, "scheduled_phase_time_ms")
            == phase["scheduled_observation_ms"]
            and _int_field(row, "target_settlement_ms")
            == event["target_settlement_ms"]
        )
        for field, live_field, reconstructed_value in (
            ("strike_price", "strike_price", event["strike_price"]),
            ("current_price", "current_price", phase["current_price"]),
            (
                "distance_to_strike_bps",
                "distance_to_strike_bps",
                phase["distance_to_strike_bps"],
            ),
            (
                "remaining_volatility_bps",
                "remaining_volatility_bps",
                event["m0_remaining_volatility_bps"],
            ),
            ("z_remaining", "z_remaining", phase["z_remaining"]),
            (
                "price_change_60s_bps",
                "price_change_60s_bps",
                phase["price_change_60s_bps"],
            ),
        ):
            live_value = _float_field(row, live_field)
            if live_value is not None:
                phase_errors[key[1]][field].append(
                    (abs(live_value - reconstructed_value), event["window_start_ms"])
                )
    common_count = len(common_keys)
    label_rate = label_matches / common_count if common_count else 0.0
    boundary_rate = boundary_matches / common_count if common_count else 0.0
    blockers = []
    if complete_events < minimum_common_events:
        blockers.append("insufficient_overlap")
    if common_count and label_rate < 1.0:
        blockers.append("label_mismatch")
    if common_count and boundary_rate < 1.0:
        blockers.append("boundary_mismatch")
    return {
        "common_events": len(event_phase_counts),
        "complete_common_events": complete_events,
        "common_phase_rows": common_count,
        "minimum_common_events": minimum_common_events,
        "label_match_rate": label_rate,
        "boundary_match_rate": boundary_rate,
        "phase_errors": {
            phase: {field: _error_summary(values) for field, values in fields.items()}
            for phase, fields in phase_errors.items()
        },
        "hard_blockers": blockers,
        "eligible_for_expansion": not blockers,
    }


def _json_text(value: object) -> str:
    return json.dumps(value, ensure_ascii=False, sort_keys=True, indent=2) + "\n"


def _events_csv(events: list[dict]) -> str:
    output = io.StringIO(newline="")
    writer = csv.DictWriter(output, fieldnames=EVENT_COLUMNS, lineterminator="\n")
    writer.writeheader()
    for event in events:
        for phase_name in ("m2", "m3"):
            phase = event["phases"][phase_name]
            writer.writerow(
                {
                    "event_cluster_id": event["event_cluster_id"],
                    "window_start_ms": event["window_start_ms"],
                    "target_settlement_ms": event["target_settlement_ms"],
                    "phase": phase_name,
                    "scheduled_observation_ms": phase["scheduled_observation_ms"],
                    "observation_time_ms": phase["observation_time_ms"],
                    "snapshot_age_ms": phase["snapshot_age_ms"],
                    "strike_price": event["strike_price"],
                    "current_price": phase["current_price"],
                    "distance_to_strike_bps": phase["distance_to_strike_bps"],
                    "remaining_volatility_bps": event["m0_remaining_volatility_bps"],
                    "remaining_secs": phase["remaining_secs"],
                    "z_remaining": phase["z_remaining"],
                    "price_change_60s_bps": phase["price_change_60s_bps"],
                    "settlement_time_ms": event["settlement_time_ms"],
                    "settlement_lag_ms": event["settlement_lag_ms"],
                    "settlement_price": event["settlement_price"],
                    "actual_up": str(event["actual_up"]).lower(),
                    "source_quality": "reconstructed",
                }
            )
    return output.getvalue()


def _empty_error_fields() -> dict[str, list[tuple[float, int]]]:
    return {
        "strike_price": [],
        "current_price": [],
        "distance_to_strike_bps": [],
        "remaining_volatility_bps": [],
        "z_remaining": [],
        "price_change_60s_bps": [],
    }


def _error_summary(
    values: list[tuple[float, int]],
) -> dict[str, float | int | None]:
    if not values:
        return {
            "n": 0,
            "mean_abs": None,
            "p50_abs": None,
            "p95_abs": None,
            "p99_abs": None,
            "max_abs": None,
            "max_event_window_start_ms": None,
        }
    ordered = sorted(values)
    errors = [value for value, _ in ordered]
    maximum, maximum_event = max(values, key=lambda item: item[0])
    return {
        "n": len(values),
        "mean_abs": sum(errors) / len(errors),
        "p50_abs": _quantile(errors, 0.50),
        "p95_abs": _quantile(errors, 0.95),
        "p99_abs": _quantile(errors, 0.99),
        "max_abs": maximum,
        "max_event_window_start_ms": maximum_event,
    }


def _quantile(ordered_values: list[float], probability: float) -> float:
    if len(ordered_values) == 1:
        return ordered_values[0]
    position = (len(ordered_values) - 1) * probability
    lower = math.floor(position)
    upper = math.ceil(position)
    if lower == upper:
        return ordered_values[lower]
    fraction = position - lower
    return ordered_values[lower] * (1.0 - fraction) + ordered_values[upper] * fraction


def _int_field(row: dict[str, str], name: str) -> int | None:
    value = row.get(name)
    return int(value) if value not in (None, "") else None


def _float_field(row: dict[str, str], name: str) -> float | None:
    value = row.get(name)
    return float(value) if value not in (None, "") else None


def reconstruct_ten_minute_events(
    trades: list[AggregateTrade],
    klines: list[Kline],
    range_start_ms: int,
    range_end_ms: int,
) -> tuple[list[dict], dict[str, int]]:
    if range_start_ms % 600_000 or range_end_ms % 600_000:
        raise ValueError("replay range must align to UTC ten-minute boundaries")
    if range_start_ms >= range_end_ms:
        raise ValueError("replay range must be non-empty")
    ordered_trades = sorted(trades, key=lambda trade: (trade.timestamp_ms, trade.aggregate_id))
    timestamps = [trade.timestamp_ms for trade in ordered_trades]
    ordered_klines = sorted(klines, key=lambda kline: kline.close_time_ms)
    kline_close_times = [kline.close_time_ms for kline in ordered_klines]
    events: list[dict] = []
    rejections: Counter[str] = Counter()
    for window_start_ms in range(range_start_ms, range_end_ms, 600_000):
        target_settlement_ms = window_start_ms + 600_000
        anchor = _first_trade_at_or_after(ordered_trades, timestamps, window_start_ms)
        if anchor is None:
            rejections["missing_anchor_trade"] += 1
            continue
        if anchor.timestamp_ms - window_start_ms > 10_000:
            rejections["late_anchor_trade"] += 1
            continue
        settlement = _first_trade_at_or_after(
            ordered_trades, timestamps, target_settlement_ms
        )
        if settlement is None:
            rejections["missing_settlement_trade"] += 1
            continue
        settlement_lag_ms = settlement.timestamp_ms - target_settlement_ms
        if settlement_lag_ms > 5_000:
            rejections["late_settlement_trade"] += 1
            continue
        if settlement.price == anchor.price:
            rejections["flat_settlement"] += 1
            continue
        remaining_volatility = _remaining_volatility_bps(
            ordered_klines,
            kline_close_times,
            anchor.timestamp_ms,
            target_settlement_ms,
        )
        if remaining_volatility is None:
            rejections["remaining_volatility_unavailable"] += 1
            continue
        phases: dict[str, dict] = {}
        phase_rejection = None
        for phase, elapsed_ms, remaining_secs in (
            ("m2", 120_000, 480),
            ("m3", 180_000, 420),
        ):
            scheduled_ms = window_start_ms + elapsed_ms
            observation = _last_trade_at_or_before(
                ordered_trades, timestamps, scheduled_ms
            )
            if observation is None:
                phase_rejection = f"missing_{phase}_trade"
                break
            snapshot_age_ms = scheduled_ms - observation.timestamp_ms
            if snapshot_age_ms > 2_000:
                phase_rejection = f"stale_{phase}_trade"
                break
            momentum_base = _first_trade_in_window(
                ordered_trades,
                timestamps,
                observation.timestamp_ms - 60_000,
                observation.timestamp_ms,
            )
            if momentum_base is None:
                phase_rejection = f"missing_{phase}_momentum"
                break
            distance_to_strike_bps = (observation.price / anchor.price - 1.0) * 10_000.0
            denominator = remaining_volatility * math.sqrt(remaining_secs / 600.0)
            phases[phase] = {
                "phase": phase,
                "scheduled_observation_ms": scheduled_ms,
                "observation_time_ms": observation.timestamp_ms,
                "snapshot_age_ms": snapshot_age_ms,
                "current_price": observation.price,
                "distance_to_strike_bps": distance_to_strike_bps,
                "remaining_secs": remaining_secs,
                "z_remaining": distance_to_strike_bps / denominator,
                "price_change_60s_bps": (
                    observation.price / momentum_base.price - 1.0
                )
                * 10_000.0,
            }
        if phase_rejection is not None:
            rejections[phase_rejection] += 1
            continue
        events.append(
            {
                "event_cluster_id": f"binance-vision-v1-{window_start_ms}",
                "window_start_ms": window_start_ms,
                "target_settlement_ms": target_settlement_ms,
                "anchor_time_ms": anchor.timestamp_ms,
                "anchor_lag_ms": anchor.timestamp_ms - window_start_ms,
                "strike_price": anchor.price,
                "settlement_time_ms": settlement.timestamp_ms,
                "settlement_lag_ms": settlement_lag_ms,
                "settlement_price": settlement.price,
                "actual_up": settlement.price > anchor.price,
                "m0_remaining_volatility_bps": remaining_volatility,
                "source_quality": "reconstructed",
                "phases": phases,
            }
        )
    return events, dict(sorted(rejections.items()))


def _first_trade_at_or_after(
    trades: list[AggregateTrade], timestamps: list[int], target_ms: int
) -> AggregateTrade | None:
    index = bisect_left(timestamps, target_ms)
    return trades[index] if index < len(trades) else None


def _last_trade_at_or_before(
    trades: list[AggregateTrade], timestamps: list[int], target_ms: int
) -> AggregateTrade | None:
    index = bisect_right(timestamps, target_ms) - 1
    return trades[index] if index >= 0 else None


def _first_trade_in_window(
    trades: list[AggregateTrade],
    timestamps: list[int],
    start_ms: int,
    end_ms: int,
) -> AggregateTrade | None:
    index = bisect_left(timestamps, start_ms)
    if index >= len(trades) or trades[index].timestamp_ms > end_ms:
        return None
    return trades[index]


def _remaining_volatility_bps(
    klines: list[Kline],
    close_times: list[int],
    anchor_time_ms: int,
    target_settlement_ms: int,
) -> float | None:
    start = bisect_left(close_times, anchor_time_ms - 600_000)
    end = bisect_right(close_times, anchor_time_ms)
    selected = [kline for kline in klines[start:end] if kline.close > 0]
    if len(selected) < 2:
        return None
    variance_sum = sum(
        (math.log(right.close / left.close) * 10_000.0) ** 2
        for left, right in zip(selected, selected[1:])
    )
    coverage_ms = max(selected[-1].close_time_ms - selected[0].close_time_ms, 60_000)
    remaining_ms = max(target_settlement_ms - anchor_time_ms, 0)
    return max(math.sqrt(variance_sum) * math.sqrt(remaining_ms / coverage_ms), 0.01)

#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

log_path="${1:-logs/decisions.jsonl}"
tail_lines="${TAIL_LINES:-20}"

if [[ ! -f "$log_path" ]]; then
  mkdir -p "$(dirname "$log_path")"
  touch "$log_path"
fi

echo "[monitor] strategy analysis: ${log_path}"
echo "[monitor] showing last ${tail_lines} lines, then following. Ctrl-C to stop."

tail -n "$tail_lines" -F "$log_path" | ruby -rjson -rtime -e '
def digv(obj, *path)
  path.reduce(obj) { |memo, key| memo.is_a?(Hash) ? memo[key] : nil }
end

def fmt_price(value)
  return "-" if value.nil?
  format("%.2f", value.to_f)
end

def fmt_num(value, digits = 1)
  return "-" if value.nil?
  format("%.#{digits}f", value.to_f)
end

def fmt_pct(value, digits = 1)
  return "-" if value.nil?
  format("%.#{digits}f%%", value.to_f * 100.0)
end

def fmt_bool(value)
  value == true ? "Y" : "N"
end

def fmt_latency(feed)
  return "-" if feed.nil?
  timing = feed["timing_v2"]
  age = timing.nil? ? feed["total_latency_ms"] : (timing["schema_version"] == "feed_timing.v2" ? timing["event_age_ms"] : nil)
  measured = timing && timing["schema_version"] == "feed_timing.v2" ? feed["total_latency_ms"] : nil
  "age=#{age.nil? ? "-" : age}ms,measured=#{measured.nil? ? "-" : measured}ms"
end

def max_event_age(latency)
  feeds = %w[depth agg_trade book_ticker].map { |key| latency[key] }.compact
  return latency["max_total_latency_ms"] unless feeds.any? { |feed| feed["timing_v2"] }
  feeds.map do |feed|
    timing = feed["timing_v2"]
    timing.nil? ? feed["total_latency_ms"] : (timing["schema_version"] == "feed_timing.v2" ? timing["event_age_ms"] : nil)
  end.compact.max
end

def fmt_ts(ms)
  return "-" if ms.nil?
  Time.at(ms.to_i / 1000.0).localtime.strftime("%H:%M:%S")
end

def fmt_plan(plan)
  return "位置=等待盘口生成" if plan.nil?
  "参考入场=#{fmt_price(plan["entry_price"])} 观察区=#{fmt_price(plan["entry_zone_low"])}-#{fmt_price(plan["entry_zone_high"])} 固定结算=10m(+0.8R/-1R)"
end

def fmt_candidate(candidate, selected_label = nil)
  status = candidate["matched"] == true ? "Y" : "N"
  selected = candidate["rule_label"] == selected_label ? "*" : ""
  grade = candidate["expectancy_grade"] || "-"
  score = candidate["score"].to_i
  exp = candidate["expectancy_r"]
  win = candidate["win_rate"]
  blockers = Array(candidate["blockers"])
  exp_text = candidate["matched"] == true && !exp.nil? ? format("%+.3fR", exp.to_f) : "-"
  win_text = candidate["matched"] == true && !win.nil? ? format("%.1f%%", win.to_f * 100.0) : "-"
  suffix = blockers.empty? ? "" : " 卡点=#{blockers.join(";")}"
  "#{selected}#{candidate["rule_label"]}=#{status}(#{grade}/#{score}/#{exp_text}/#{win_text})#{suffix}"
end

def fmt_param_blocks(features, payload, monitor)
  k35 = features["kline_structure"] || {}
  st1 = features["supertrend_1m"] || {}
  st5 = features["supertrend_5m"] || {}
  pb = features["pullback"] || {}
  latency = payload["latency"] || {}
  trade_flow = monitor["trade_flow"] || {}
  high_quality = features["fakeout_rate"].to_f >= 0.50 && features["wick_noise"].to_f <= 0.45
  lines = []
  lines << "  参数/结构 35K=#{k35["bias"] || "-"}:#{k35["setup"] || "-"} ready=#{fmt_bool(k35["ready"])} q=#{k35["quality_score"] || "-"} pos=#{fmt_num(k35["position_in_range"], 2)} range=#{fmt_price(k35["range_low_35"])}-#{fmt_price(k35["range_high_35"])} sweep=#{fmt_bool(k35["sweep_reclaim"])}"
  lines << "  参数/趋势 ST1=#{st1["direction"] || "-"} dist=#{fmt_num(st1["distance_bps"], 1)}bps flip=#{st1["flip_age"] || "-"} | ST5=#{st5["direction"] || "-"} dist=#{fmt_num(st5["distance_bps"], 1)}bps flip=#{st5["flip_age"] || "-"} | ret5m=#{fmt_pct(features["futures_ret_5m"], 2)} spot5m=#{fmt_pct(features["spot_ret_5m"], 2)}"
  lines << "  参数/回踩 EMA栈=#{pb["ema_stack_direction"] || "-"} depth=#{fmt_num(pb["depth_bps"], 1)}bps touchEMA25=#{fmt_bool(pb["touched_ema25"])} touchST=#{fmt_bool(pb["touched_supertrend"])} reclaimEMA7=#{fmt_bool(pb["reclaimed_ema7"])} confirmBars=#{pb["confirmation_bars_after_touch"] || 0}"
  lines << "  参数/质量 HQ=#{high_quality ? "Y" : "N"}(fakeout>=0.50 && wick<=0.45) fakeout=#{fmt_num(features["fakeout_rate"], 2)} wick=#{fmt_num(features["wick_noise"], 2)} atrSpike=#{fmt_num(features["atr_spike"], 2)} cross=#{features["window_cross_count"] || 0} windowRet=#{fmt_pct(features["window_ret"], 2)}"
  lines << "  参数/盘口 conf=#{payload["data_confidence"] || "-"} exec=#{fmt_bool(payload["is_execution_grade"] == true && latency["is_execution_grade"] == true)} ob=#{payload["orderbook_status"] || "-"} CVD=#{trade_flow["cvd_trend"] || "-"} depthPressure=#{monitor["depth_pressure"] || "-"} timing(depth/agg/book)=#{fmt_latency(latency["depth"])}/#{fmt_latency(latency["agg_trade"])}/#{fmt_latency(latency["book_ticker"])} max_event_age=#{max_event_age(latency) || "-"}ms"
  lines
end

ARGF.each_line do |line|
  line = line.strip
  next if line.empty?

  begin
    d = JSON.parse(line)
  rescue JSON::ParserError
    next
  end

  ts = fmt_ts(d["ts"])
  minute = d["scan_minute"]
  health = d["data_health"]
  price = digv(d, "liquidity_context", "snapshot", "liquidity_map", "current_price")
  payload = digv(d, "liquidity_context", "snapshot") || {}
  alpha = d["alpha_decision"]
  candidates = Array(d["alpha_candidates"])
  matched_candidates = candidates.select { |candidate| candidate["matched"] == true }
  features = d["features"] || {}
  k35 = features["kline_structure"] || {}
  st1 = features["supertrend_1m"] || {}
  st5 = features["supertrend_5m"] || {}
  monitor = payload["monitor"] || digv(payload, "liquidity_map", "monitor") || {}
  trade_flow = monitor["trade_flow"] || {}
  cvd = trade_flow["cvd_trend"] || "-"
  pressure = monitor["depth_pressure"] || "-"
  reasons = Array(d["reasons"]).first(3).join(" / ")

  if alpha
    signal = alpha["signal"] || {}
    liquidity = alpha["liquidity"] || {}
    blockers = Array(alpha["blockers"]).join("；")
    blockers = "无" if blockers.empty?
    grade = signal["expectancy_grade"] || "-"
    score = signal["score"] || "-"
    exp = signal["expectancy_r"].nil? ? "-" : format("%+.3fR", signal["expectancy_r"].to_f)
    win = signal["win_rate"].nil? ? "-" : format("%.1f%%", signal["win_rate"].to_f * 100.0)
    puts "[#{ts}] Alpha命中 #{signal["rule_label"] || "-"} dir=#{signal["direction"] || "-"} 等级=#{grade} score=#{score} 期望=#{exp} 胜率=#{win} candidates=#{matched_candidates.length}/#{candidates.length} price=#{fmt_price(price)} data=#{health} cvd=#{cvd} depth=#{pressure}"
    puts "  #{fmt_plan(alpha["plan"])} 盘口确认=#{liquidity["confirmed"] == true ? "通过" : "未通过"} 执行=#{alpha["execution_allowed"] == true ? "true" : "false"}"
    puts "  卡点=#{blockers}"
    fmt_param_blocks(features, payload, monitor).each { |param_line| puts param_line }
    unless candidates.empty?
      detail = candidates
        .sort_by { |candidate| -candidate["score"].to_i }
        .map do |candidate|
          if candidate["rule_label"] == signal["rule_label"]
            candidate = candidate.merge(
              "score" => signal["score"],
              "expectancy_grade" => signal["expectancy_grade"],
              "expectancy_r" => signal["expectancy_r"],
              "win_rate" => signal["win_rate"]
            )
          end
          fmt_candidate(candidate, signal["rule_label"])
        end
      puts "  汇总候选:"
      detail.each { |candidate_line| puts "    #{candidate_line}" }
    end
  else
    puts "[#{ts}] Alpha未命中 第#{minute}分钟 candidates=#{matched_candidates.length}/#{candidates.length} price=#{fmt_price(price)} data=#{health} 35K=#{k35["bias"] || "-"}:#{k35["setup"] || "-"} q=#{k35["quality_score"] || "-"} ST1=#{st1["direction"] || "-"} ST5=#{st5["direction"] || "-"} CVD=#{cvd} depth=#{pressure}"
    puts "  过滤=#{reasons}" unless reasons.empty?
    fmt_param_blocks(features, payload, monitor).each { |param_line| puts param_line }
    unless candidates.empty?
      detail = candidates
        .sort_by { |candidate| -candidate["score"].to_i }
        .map { |candidate| fmt_candidate(candidate) }
      puts "  候选:"
      detail.each { |candidate_line| puts "    #{candidate_line}" }
    end
  end

  STDOUT.flush
end
'

//! Read-only projection of the current collection generation; never admits samples.
use crate::continuous_depth_collection::{TrainingProgress, LOCAL_CLOCK_PROTOCOL};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq)]
pub struct CollectionProgress {
    pub counts: Option<TrainingProgress>,
    pub state: String,
    pub depth_blocked: bool,
    pub process: Option<crate::wall_process_collection::ProcessProgress>,
    pub entry_wall: Option<crate::entry_wall_live::EntryWallLiveProgress>,
    pub generation_count: usize,
}

impl CollectionProgress {
    fn unavailable(state: &str) -> Self {
        Self {
            counts: None,
            state: state.into(),
            depth_blocked: false,
            process: None,
            entry_wall: None,
            generation_count: 0,
        }
    }

    pub fn read(path: &Path) -> Self {
        let report = match Self::read_value(path) {
            Ok(report) => report,
            Err(state) => return Self::unavailable(state),
        };
        let now = chrono::Utc::now().timestamp_millis();
        if report["schema_version"] == "continuous_collection_registry.v1" {
            Self::from_registry(path, &report, now)
        } else {
            Self::from_report(&report, now)
        }
    }

    fn read_value(path: &Path) -> Result<Value, &'static str> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err("未启动/无报告");
            }
            Err(_) => return Err("报告不可读"),
        };
        const LIMIT: u64 = 2 * 1024 * 1024;
        let mut bytes = Vec::new();
        if file.take(LIMIT + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > LIMIT {
            return Err("报告不可读/过大");
        }
        serde_json::from_slice(&bytes).map_err(|_| "报告无效")
    }

    fn resolve_report_path(registry_path: &Path, value: &Value) -> Option<PathBuf> {
        let path = PathBuf::from(value.as_str()?);
        Some(if path.is_absolute() {
            path
        } else {
            registry_path.parent()?.join(path)
        })
    }

    fn add_counts(
        total: &mut crate::continuous_depth_collection::TrainingSampleCounts,
        source: &crate::continuous_depth_collection::TrainingSampleCounts,
        include_pending: bool,
    ) -> Option<()> {
        total.settled = total.settled.checked_add(source.settled)?;
        total.rejected = total.rejected.checked_add(source.rejected)?;
        total.flat = total.flat.checked_add(source.flat)?;
        total.unavailable = total.unavailable.checked_add(source.unavailable)?;
        if include_pending {
            total.pending = total.pending.checked_add(source.pending)?;
        }
        Some(())
    }

    fn from_registry(registry_path: &Path, registry: &Value, now: i64) -> Self {
        if registry["actionable"] != false {
            return Self::unavailable("代际索引无效");
        }
        let Some(current_path) =
            Self::resolve_report_path(registry_path, &registry["current_report"])
        else {
            return Self::unavailable("代际索引无效");
        };
        let Some(report_values) = registry["reports"].as_array() else {
            return Self::unavailable("代际索引无效");
        };
        if report_values.is_empty() || report_values.len() > 64 {
            return Self::unavailable("代际索引无效");
        }
        let mut report_paths = Vec::with_capacity(report_values.len());
        let mut unique = BTreeSet::new();
        for value in report_values {
            let Some(path) = Self::resolve_report_path(registry_path, value) else {
                return Self::unavailable("代际索引无效");
            };
            if !unique.insert(path.clone()) {
                return Self::unavailable("代际索引重复");
            }
            report_paths.push(path);
        }
        if !unique.contains(&current_path) {
            return Self::unavailable("当前代际未登记");
        }
        let mut current = match Self::read_value(&current_path) {
            Ok(report) if report["schema_version"] != "continuous_collection_registry.v1" => {
                Self::from_report(&report, now)
            }
            _ => return Self::unavailable("当前代际报告不可用"),
        };
        if current.counts.is_none() {
            return Self::unavailable("当前代际报告无效");
        }
        let mut totals = TrainingProgress::default();
        for path in &report_paths {
            let report = match Self::read_value(path) {
                Ok(report) if report["schema_version"] != "continuous_collection_registry.v1" => {
                    report
                }
                _ => return Self::unavailable("代际报告不可用"),
            };
            let progress = Self::from_report(&report, now);
            let Some(counts) = progress.counts else {
                return Self::unavailable("代际报告无效");
            };
            let include_pending = path == &current_path;
            if Self::add_counts(&mut totals.trade, &counts.trade, include_pending).is_none()
                || Self::add_counts(&mut totals.continuous, &counts.continuous, include_pending)
                    .is_none()
            {
                return Self::unavailable("代际计数溢出");
            }
        }
        current.counts = Some(totals);
        current.generation_count = report_paths.len();
        current
    }

    pub fn from_report(report: &Value, now: i64) -> Self {
        if report["schema_version"] != LOCAL_CLOCK_PROTOCOL || report["actionable"] != false {
            return Self::unavailable("协议不匹配");
        }
        if report["progress_protocol"] != "training_sample_progress.v1" {
            return Self::unavailable("计数待升级");
        }
        let counts: TrainingProgress =
            match serde_json::from_value(report["training_progress"].clone()) {
                Ok(value) => value,
                Err(_) => return Self::unavailable("计数待升级/不完整"),
            };
        if counts.continuous.settled > counts.trade.settled
            || counts.continuous.pending > counts.trade.pending
        {
            return Self::unavailable("计数异常");
        }
        let Some(updated) = report["updated_at_ms"].as_i64() else {
            return Self::unavailable("报告时钟异常");
        };
        if updated <= 0 || updated > now {
            return Self::unavailable("报告时钟异常");
        }
        let state = if report["runtime_status"] == "STOPPED" {
            "已停止"
        } else if now.saturating_sub(updated) > 30000 {
            "报告过期"
        } else {
            match report["runtime_status"].as_str() {
                Some("COLLECTING") => "采集中",
                Some("WARMING_UP") => "预热中",
                Some(s) if s.starts_with("DEGRADED") => "输入受限",
                Some(_) => "等待完整窗口",
                None => "状态未知",
            }
        };
        Self {
            counts: Some(counts),
            state: state.into(),
            depth_blocked: !report["depth_health_rejection"].is_null(),
            process: serde_json::from_value::<crate::wall_process_collection::ProcessProgress>(
                report["process_progress"].clone(),
            )
            .ok()
            .filter(|p| {
                p.schema_version == "wall_process_progress.v1"
                    && p.paired
                        .checked_add(p.pending)
                        .and_then(|n| n.checked_add(p.pair_rejected))
                        == Some(p.loaded)
            }),
            entry_wall: serde_json::from_value::<crate::entry_wall_live::EntryWallLiveProgress>(
                report["entry_wall_progress"].clone(),
            )
            .ok()
            .filter(|progress| progress.schema_version == crate::entry_wall_live::PROTOCOL),
            generation_count: 1,
        }
    }

    pub fn lines(&self) -> [String; 4] {
        let process = self
            .process
            .as_ref()
            .map(|p| format!("{}｜{}", p.line(), self.state))
            .unwrap_or_else(|| format!("过程样本 待升级/未加载｜{}", self.state));
        let Some(counts) = &self.counts else {
            return [
                format!("动态成交  [--] --/1000 | {}", self.state),
                format!("连续半径  [--] --/1000 | {}", self.state),
                process,
                format!("入场后10m 待升级/未采集｜{}", self.state),
            ];
        };
        let [trade, continuous] = [
            (&counts.trade, "动态成交"),
            (&counts.continuous, "连续半径"),
        ]
        .map(|(n, label)| {
            let state = if label == "连续半径"
                && self.depth_blocked
                && self.state != "已停止"
                && self.state != "报告过期"
            {
                "盘口受限"
            } else {
                &self.state
            };
            let bounded = n.settled.min(1000);
            let filled = (bounded * 28 + 500) / 1000;
            let generation = if self.generation_count > 1 {
                format!(" | 累计代际{}", self.generation_count)
            } else {
                String::new()
            };
            format!(
                "{label}  [{}{}] {}/1000 {:.1}% | 待结算{} | 排除{} | 平价{} | 缺结算{} | {}{}",
                "█".repeat(filled),
                "░".repeat(28 - filled),
                n.settled,
                bounded as f64 / 10.,
                n.pending,
                n.rejected,
                n.flat,
                n.unavailable,
                state,
                generation
            )
        });
        let entry_wall = self
            .entry_wall
            .as_ref()
            .map(|progress| format!("{}｜{}", progress.line(), self.state))
            .unwrap_or_else(|| format!("入场后10m 待升级/未采集｜{}", self.state));
        [trade, continuous, process, entry_wall]
    }
}

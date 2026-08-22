use super::*;

pub(super) async fn dispatch(command: Command) -> anyhow::Result<()> {
    match command {
        Command::TenMinuteM0Train {
            config,
            path,
            dataset_dir,
            internal_model,
            poly_model,
            validation_state,
            lead5m_dataset_dir,
            lead5m_model,
            lead5m_audit,
        } => {
            let config = load_required_config(&config)?;
            let m0 = &config.ten_minute_m0_probability;
            anyhow::ensure!(m0.enabled, "ten-minute M0 probability research is disabled");
            anyhow::ensure!(
                !m0.allow_paper && !m0.allow_live && !m0.auto_register,
                "ten-minute M0 probability training must remain research-only"
            );
            let input_protocol = config.ten_minute_pricing.candidate_input_protocol();
            let source_protocol_hash = candidate_state::candidate_protocol_hash(
                &config.ten_minute_candidate_mining,
                &input_protocol,
            );
            let request = command_dispatch::m0_train::M0TrainRequest {
                markouts: path
                    .unwrap_or_else(|| PathBuf::from(&config.ten_minute_pricing.markouts_path)),
                dataset_dir,
                source_protocol_hash,
                feature_version: config.ten_minute_candidate_mining.feature_version.clone(),
                max_markout_lag_ms: config.ten_minute_pricing.max_markout_lag_ms,
                sample_capture_max_delay_ms: config.ten_minute_pricing.sample_capture_max_delay_ms,
                poly_quote_max_age_ms: m0.poly_quote_max_age_ms,
                model_protocol_hash: m0.protocol_hash(),
                requirements: ten_minute_m0_validation::M0ValidationRequirements {
                    min_future_events: m0.min_future_events,
                    min_future_span_hours: m0.min_future_span_hours,
                    min_events_per_session: m0.min_events_per_session,
                    min_events_per_volatility_bucket: m0.min_events_per_volatility_bucket,
                    min_high_confidence_events: m0.min_high_confidence_events,
                    max_ece: m0.max_ece,
                    ..Default::default()
                },
                internal_model: internal_model
                    .unwrap_or_else(|| PathBuf::from(&m0.internal_model_path)),
                poly_model: poly_model.unwrap_or_else(|| PathBuf::from(&m0.poly_model_path)),
                validation_state: validation_state
                    .unwrap_or_else(|| PathBuf::from(&m0.validation_state_path)),
                lead5m_dataset_dir,
                lead5m_model,
                lead5m_audit,
            };
            command_dispatch::m0_train::train(request)?;
        }
        Command::TenMinuteM0BuildDataset {
            config,
            settlement_db,
            markouts,
            microstructure_samples,
            depth_behavior,
            depth_delta,
            depth_compact_root,
            output_dir,
            dataset_id,
            cutoff_ms,
        } => {
            let config = load_required_config(&config)?;
            let cutoff_ms = cutoff_ms.unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
            let settlement_db =
                settlement_db.unwrap_or_else(|| PathBuf::from(&config.settlement.database_path));
            let markouts =
                markouts.unwrap_or_else(|| PathBuf::from(&config.ten_minute_pricing.markouts_path));
            let microstructure_samples = microstructure_samples.unwrap_or_else(|| {
                PathBuf::from(&config.alert.microstructure_state_samples_csv_path)
            });
            let depth_behavior = depth_behavior
                .unwrap_or_else(|| PathBuf::from(&config.alert.depth_behavior_windows_csv_path));
            let depth_delta = depth_delta
                .unwrap_or_else(|| PathBuf::from(&config.alert.depth_delta_tape_csv_path));
            let explicit_depth_compact_root = depth_compact_root.is_some();
            let depth_compact_root = depth_compact_root.unwrap_or_else(|| {
                PathBuf::from(&config.microstructure_samples.depth_compact_archive_root)
            });
            let output_dir = output_dir.unwrap_or_else(|| PathBuf::from("artifacts/research_runs"));
            let dataset_id =
                dataset_id.unwrap_or_else(|| format!("ten_minute_m0_dataset_{cutoff_ms}"));
            let input_protocol = config.ten_minute_pricing.candidate_input_protocol();
            let protocol_hash = candidate_state::candidate_protocol_hash(
                &config.ten_minute_candidate_mining,
                &input_protocol,
            );
            let admission = ten_minute_m0_dataset::M0CoreAdmissionConfigV1 {
                expected_adapter_version: "ten_minute_pricing_adapter.v1".to_string(),
                expected_payload_version: "ten_minute_pricing_payload.v1".to_string(),
                expected_result_version: "ten_minute_pricing_result.v1".to_string(),
                expected_feature_version: config
                    .ten_minute_candidate_mining
                    .feature_version
                    .clone(),
                expected_protocol_hash: protocol_hash,
                expected_price_protocol: "first-post-boundary-agg-trade.v1".to_string(),
                sample_capture_max_delay_ms: config.ten_minute_pricing.sample_capture_max_delay_ms,
                max_settlement_lag_ms: config.ten_minute_pricing.max_markout_lag_ms,
            };
            command_dispatch::m0_dataset::build_dataset(
                command_dispatch::m0_dataset::M0DatasetRequest {
                    settlement_db,
                    markouts,
                    microstructure_samples,
                    depth_behavior,
                    depth_delta,
                    depth_compact_root,
                    explicit_depth_compact_root,
                    output_dir,
                    dataset_id,
                    cutoff_ms,
                    futures_pair: config.futures_pair.clone(),
                    admission,
                },
            )?;
        }
        Command::TenMinuteM0BuildLead5mDataset {
            core_dataset_dir,
            poly_markouts,
            output_dir,
            dataset_id,
            max_capture_delay_ms,
            max_quote_age_ms,
        } => {
            command_dispatch::m0_lead5m::build_dataset(
                command_dispatch::m0_lead5m::Lead5mDatasetRequest {
                    core_dataset_dir,
                    poly_markouts,
                    output_dir,
                    dataset_id,
                    max_capture_delay_ms,
                    max_quote_age_ms,
                },
            )?;
        }
        Command::TenMinuteM0Lead5mOos { command } => {
            command_dispatch::m0_lead5m::dispatch_oos(command).await?
        }
        _ => unreachable!("non-M0 command routed to M0 dispatcher"),
    }
    Ok(())
}

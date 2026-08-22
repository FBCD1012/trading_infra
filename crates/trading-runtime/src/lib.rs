pub mod alert;
pub mod alpha;
pub mod app;
pub mod archive;
pub mod backtest;
pub mod config;
pub mod crowd_entry;
pub mod error;
pub mod features;
pub mod liquidity_bootstrap;
pub mod liquidity_depth_delta;
pub mod liquidity_display;
pub mod liquidity_driver;
pub mod liquidity_driver_policy;
pub mod liquidity_engine_snapshot;
pub mod liquidity_engine_state;
pub mod liquidity_http;
pub mod liquidity_ingest;
pub mod liquidity_levels;
pub mod liquidity_monitor;
pub mod liquidity_signals;
pub mod liquidity_wall_state;
pub mod liquidity_watch;
pub mod market_stream;
pub mod market_structure;
pub mod open_interest;
pub mod open_interest_policy;
pub mod replay;
pub mod risk_report;
pub mod shutdown;
pub mod state;
pub mod strategy;
pub mod ten_minute_m0_monitor;
pub mod types;

pub mod event_contract {
    pub use trading_core::event_contract::*;
}

pub mod buffer {
    pub mod rolling {
        pub use trading_core::rolling_buffer::*;
    }
}

pub mod exchange {
    pub use trading_infra::binance_depth;
    pub use trading_infra::binance_rest;
    pub use trading_infra::binance_ws;
    pub use trading_infra::polymarket_ws;
    pub use trading_infra::websocket_transport as binance_transport;
}

pub mod liquidation_map {
    pub use trading_core::liquidation_map::*;
}

pub mod observation {
    pub mod retail_crowding {
        pub use trading_core::retail_crowding::*;
    }
}

pub mod slo {
    pub use trading_infra::feed_slo::*;
}

pub mod storage {
    pub use trading_infra::storage_maintenance::*;
}

pub mod liquidity {
    pub mod domain {
        pub mod types {
            pub use trading_core::liquidity_domain::*;
        }
    }

    pub mod microstructure {
        pub use trading_core::liquidity_microstructure::*;
        pub use trading_core::shadow_queue::{ShadowOrderMode, ShadowOrderSide, ShadowQueueOrder};
    }

    pub mod service {
        pub use trading_core::liquidity_engine::LiquidityServiceHealthV1;
        pub use trading_core::liquidity_service::*;

        pub mod contracts {
            pub use trading_core::liquidity_service::*;
        }
    }

    pub mod volatility {
        pub use trading_core::realized_volatility::*;
    }
}

pub mod settlement {
    pub use trading_infra::settlement::*;
}

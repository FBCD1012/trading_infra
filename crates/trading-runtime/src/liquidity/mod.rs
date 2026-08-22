//! Runtime-owned liquidity service assembly and compatibility namespace.

pub mod engine;
pub mod levels;
pub mod monitor;
pub mod runtime;
pub mod service;
pub mod tape_recorder;
pub mod wall_state;

pub mod display {
    pub use crate::liquidity_display::*;
}

pub mod domain {
    pub mod types {
        pub use trading_core::liquidity_domain::*;
    }
}

pub mod microstructure {
    pub use trading_core::liquidity_microstructure::*;
    pub use trading_core::shadow_queue::{ShadowOrderMode, ShadowOrderSide, ShadowQueueOrder};
}

pub mod orderbook {
    pub use trading_infra::orderbook::*;
}

pub mod volatility {
    pub use trading_core::realized_volatility::*;
}

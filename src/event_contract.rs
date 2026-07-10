#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventOutcome {
    Win,
    Loss,
    Flat,
}

impl EventOutcome {
    pub fn from_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_uppercase().as_str() {
            "WIN" => Some(Self::Win),
            "LOSS" => Some(Self::Loss),
            "FLAT" => Some(Self::Flat),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EventContractPayoff {
    pub win_r: f64,
    pub loss_r: f64,
}

impl EventContractPayoff {
    pub const fn new(win_r: f64, loss_r: f64) -> Self {
        Self { win_r, loss_r }
    }

    pub const fn standard() -> Self {
        Self::new(0.8, -1.0)
    }

    pub fn realized_r(self, outcome: EventOutcome) -> f64 {
        match outcome {
            EventOutcome::Win => self.win_r,
            EventOutcome::Loss | EventOutcome::Flat => self.loss_r,
        }
    }

    pub fn expectancy_r(self, win_rate: f64) -> f64 {
        let win_rate = win_rate.clamp(0.0, 1.0);
        win_rate * self.win_r + (1.0 - win_rate) * self.loss_r
    }
}

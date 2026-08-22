use super::*;

impl ProbabilityTape {
    #[cfg(test)]
    pub(super) fn new(labels: HashMap<String, String>, record_depth_levels: bool) -> Self {
        Self::new_with_snapshot_interval(labels, record_depth_levels, 0)
    }

    pub(super) fn new_with_snapshot_interval(
        labels: HashMap<String, String>,
        record_depth_levels: bool,
        snapshot_quote_interval_ms: u64,
    ) -> Self {
        Self {
            labels,
            quotes: HashMap::new(),
            quote_history: HashMap::new(),
            record_depth_levels,
            snapshot_quote_interval_ms: i64::try_from(snapshot_quote_interval_ms)
                .unwrap_or(i64::MAX),
        }
    }

    pub(super) fn replace_assets(&mut self, assets: &[PolymarketAssetConfig]) {
        self.labels = asset_labels(assets);
        self.quotes
            .retain(|asset_id, _| self.labels.contains_key(asset_id));
        self.quote_history
            .retain(|asset_id, _| self.labels.contains_key(asset_id));
    }

    pub(super) fn observe(
        &mut self,
        event: MarketEvent,
        received_at_ms: i64,
    ) -> Vec<ProbabilityTapeRow> {
        match event {
            MarketEvent::Book(book) if self.labels.contains_key(&book.asset_id) => {
                self.observe_book(book, received_at_ms)
            }
            MarketEvent::PriceChange(mut change) => {
                change
                    .changes
                    .retain(|level| self.labels.contains_key(&level.asset_id));
                self.observe_price_change(change, received_at_ms)
            }
            MarketEvent::BestBidAsk(quote) if self.labels.contains_key(&quote.asset_id) => {
                self.observe_quote(quote, received_at_ms)
            }
            MarketEvent::LastTrade(trade) if self.labels.contains_key(&trade.asset_id) => {
                self.observe_trade(trade, received_at_ms)
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn observe_rest_midpoints(
        &mut self,
        midpoints: Vec<RestMidpointQuote>,
        request_started_at_ms: i64,
        received_at_ms: i64,
    ) -> Vec<ProbabilityTapeRow> {
        let mut rows = Vec::new();
        for midpoint in midpoints {
            if !self.labels.contains_key(&midpoint.asset_id) {
                continue;
            }
            if self
                .quotes
                .get(&midpoint.asset_id)
                .is_some_and(|quote| quote.received_at_ms >= request_started_at_ms)
            {
                continue;
            }
            let market = self
                .quotes
                .get(&midpoint.asset_id)
                .map(|quote| quote.market.clone())
                .unwrap_or_default();
            let quote = ProbabilityQuote {
                market: market.clone(),
                event_at_ms: received_at_ms,
                received_at_ms,
                best_bid: None,
                best_ask: None,
                mid_probability: Some(midpoint.mid_probability),
                source: "rest_midpoint".into(),
            };
            self.quotes.insert(midpoint.asset_id.clone(), quote.clone());
            self.record_quote_history(&midpoint.asset_id, &quote);
            rows.push(ProbabilityTapeRow {
                received_at_ms,
                event_at_ms: received_at_ms,
                lag_ms: 0,
                kind: TapeRowKind::RestMidpoint,
                market,
                asset_id: midpoint.asset_id.clone(),
                label: self.label_for(&midpoint.asset_id),
                side: String::new(),
                probability: Some(midpoint.mid_probability),
                size: None,
                best_bid: None,
                best_ask: None,
                mid_probability: Some(midpoint.mid_probability),
                spread: None,
                trade_side: String::new(),
                fee_rate_bps: None,
                book_hash: String::new(),
            });
        }
        rows
    }

    pub(super) fn observe_book(
        &mut self,
        book: BookEvent,
        received_at_ms: i64,
    ) -> Vec<ProbabilityTapeRow> {
        let quote = ProbabilityQuote {
            market: book.market.clone(),
            event_at_ms: book.timestamp_ms,
            received_at_ms,
            best_bid: book.bids.iter().map(|level| level.price).reduce(f64::max),
            best_ask: book.asks.iter().map(|level| level.price).reduce(f64::min),
            mid_probability: None,
            source: "websocket".into(),
        };
        self.quotes.insert(book.asset_id.clone(), quote.clone());
        self.record_quote_history(&book.asset_id, &quote);
        if !self.record_depth_levels {
            return vec![ProbabilityTapeRow {
                received_at_ms,
                event_at_ms: book.timestamp_ms,
                lag_ms: received_at_ms.saturating_sub(book.timestamp_ms),
                kind: TapeRowKind::Quote,
                market: book.market,
                asset_id: book.asset_id.clone(),
                label: self.label_for(&book.asset_id),
                side: String::new(),
                probability: mid_probability(&quote),
                size: None,
                best_bid: quote.best_bid,
                best_ask: quote.best_ask,
                mid_probability: mid_probability(&quote),
                spread: spread(&quote),
                trade_side: String::new(),
                fee_rate_bps: None,
                book_hash: book.hash,
            }];
        }
        let mut rows = Vec::with_capacity(book.bids.len() + book.asks.len());
        for (kind, side, levels) in [
            (TapeRowKind::BookBid, "BUY", book.bids),
            (TapeRowKind::BookAsk, "SELL", book.asks),
        ] {
            rows.extend(levels.into_iter().map(|level| ProbabilityTapeRow {
                received_at_ms,
                event_at_ms: book.timestamp_ms,
                lag_ms: received_at_ms.saturating_sub(book.timestamp_ms),
                kind,
                market: book.market.clone(),
                asset_id: book.asset_id.clone(),
                label: self.label_for(&book.asset_id),
                side: side.into(),
                probability: Some(level.price),
                size: Some(level.size),
                best_bid: quote.best_bid,
                best_ask: quote.best_ask,
                mid_probability: mid_probability(&quote),
                spread: spread(&quote),
                trade_side: String::new(),
                fee_rate_bps: None,
                book_hash: book.hash.clone(),
            }));
        }
        rows
    }

    pub(super) fn observe_price_change(
        &mut self,
        change: PriceChangeEvent,
        received_at_ms: i64,
    ) -> Vec<ProbabilityTapeRow> {
        let mut rows = Vec::new();
        for level in change.changes {
            let (quote, best_changed) = {
                let quote = self.quotes.entry(level.asset_id.clone()).or_default();
                let previous_quote = quote.clone();
                if level.best_bid.is_some() {
                    quote.best_bid = level.best_bid;
                }
                if level.best_ask.is_some() {
                    quote.best_ask = level.best_ask;
                }
                let best_changed = quote.best_bid != previous_quote.best_bid
                    || quote.best_ask != previous_quote.best_ask;
                if best_changed {
                    quote.market = change.market.clone();
                    quote.event_at_ms = change.timestamp_ms;
                    quote.received_at_ms = received_at_ms;
                    quote.mid_probability = None;
                    quote.source = "websocket".into();
                }
                (quote.clone(), best_changed)
            };
            if best_changed {
                self.record_quote_history(&level.asset_id, &quote);
            }
            if !self.record_depth_levels && !best_changed {
                continue;
            }
            let kind = if level.side.eq_ignore_ascii_case("BUY") {
                TapeRowKind::BidUpdate
            } else {
                TapeRowKind::AskUpdate
            };
            rows.push(ProbabilityTapeRow {
                received_at_ms,
                event_at_ms: change.timestamp_ms,
                lag_ms: received_at_ms.saturating_sub(change.timestamp_ms),
                kind: if self.record_depth_levels {
                    kind
                } else {
                    TapeRowKind::Quote
                },
                market: change.market.clone(),
                asset_id: level.asset_id.clone(),
                label: self.label_for(&level.asset_id),
                side: if self.record_depth_levels {
                    level.side
                } else {
                    String::new()
                },
                probability: if self.record_depth_levels {
                    Some(level.price)
                } else {
                    mid_probability(&quote)
                },
                size: self.record_depth_levels.then_some(level.size),
                best_bid: quote.best_bid,
                best_ask: quote.best_ask,
                mid_probability: mid_probability(&quote),
                spread: spread(&quote),
                trade_side: String::new(),
                fee_rate_bps: None,
                book_hash: level.hash,
            });
        }
        rows
    }

    pub(super) fn observe_quote(
        &mut self,
        event: BestBidAskEvent,
        received_at_ms: i64,
    ) -> Vec<ProbabilityTapeRow> {
        let quote = ProbabilityQuote {
            market: event.market.clone(),
            event_at_ms: event.timestamp_ms,
            received_at_ms,
            best_bid: Some(event.best_bid),
            best_ask: Some(event.best_ask),
            mid_probability: None,
            source: "websocket".into(),
        };
        self.quotes.insert(event.asset_id.clone(), quote.clone());
        self.record_quote_history(&event.asset_id, &quote);
        vec![ProbabilityTapeRow {
            received_at_ms,
            event_at_ms: event.timestamp_ms,
            lag_ms: received_at_ms.saturating_sub(event.timestamp_ms),
            kind: TapeRowKind::Quote,
            market: event.market,
            asset_id: event.asset_id.clone(),
            label: self.label_for(&event.asset_id),
            side: String::new(),
            probability: mid_probability(&quote),
            size: None,
            best_bid: quote.best_bid,
            best_ask: quote.best_ask,
            mid_probability: mid_probability(&quote),
            spread: Some(event.spread),
            trade_side: String::new(),
            fee_rate_bps: None,
            book_hash: String::new(),
        }]
    }

    pub(super) fn observe_trade(
        &self,
        event: LastTradeEvent,
        received_at_ms: i64,
    ) -> Vec<ProbabilityTapeRow> {
        let quote = self
            .quotes
            .get(&event.asset_id)
            .cloned()
            .unwrap_or_default();
        vec![ProbabilityTapeRow {
            received_at_ms,
            event_at_ms: event.timestamp_ms,
            lag_ms: received_at_ms.saturating_sub(event.timestamp_ms),
            kind: TapeRowKind::Trade,
            market: event.market,
            asset_id: event.asset_id.clone(),
            label: self.label_for(&event.asset_id),
            side: String::new(),
            probability: Some(event.price),
            size: Some(event.size),
            best_bid: quote.best_bid,
            best_ask: quote.best_ask,
            mid_probability: mid_probability(&quote),
            spread: spread(&quote),
            trade_side: event.side,
            fee_rate_bps: Some(event.fee_rate_bps),
            book_hash: String::new(),
        }]
    }

    pub(super) fn label_for(&self, asset_id: &str) -> String {
        self.labels.get(asset_id).cloned().unwrap_or_default()
    }

    pub(super) fn record_quote_history(&mut self, asset_id: &str, quote: &ProbabilityQuote) {
        let label = self.label_for(asset_id);
        let history = self.quote_history.entry(asset_id.to_string()).or_default();
        let latest = LatestQuoteV1 {
            asset_id: asset_id.to_string(),
            label,
            market: quote.market.clone(),
            event_at_ms: quote.event_at_ms,
            received_at_ms: quote.received_at_ms,
            best_bid: quote.best_bid,
            best_ask: quote.best_ask,
            mid_probability: mid_probability(quote),
            spread: spread(quote),
            source: quote.source.clone(),
        };
        if let Some(previous) = history.back_mut() {
            if latest.event_at_ms < previous.event_at_ms {
                return;
            }
            let same_bucket = self.snapshot_quote_interval_ms > 0
                && latest
                    .event_at_ms
                    .div_euclid(self.snapshot_quote_interval_ms)
                    == previous
                        .event_at_ms
                        .div_euclid(self.snapshot_quote_interval_ms);
            if same_bucket {
                *previous = latest;
            } else {
                history.push_back(latest);
            }
        } else {
            history.push_back(latest);
        }
        let cutoff = quote.event_at_ms.saturating_sub(AS_OF_QUOTE_HISTORY_MS);
        history.retain(|entry| entry.event_at_ms >= cutoff);
        while history.len() > AS_OF_QUOTE_HISTORY_MAX_ENTRIES {
            history.pop_front();
        }
    }

    pub(super) fn latest_snapshot(&self, generated_at_ms: i64) -> LatestQuoteSnapshotV1 {
        let mut quotes = self
            .quote_history
            .values()
            .flat_map(|history| history.iter().cloned())
            .collect::<Vec<_>>();
        quotes.sort_by(|left, right| {
            left.asset_id
                .cmp(&right.asset_id)
                .then(left.event_at_ms.cmp(&right.event_at_ms))
                .then(left.received_at_ms.cmp(&right.received_at_ms))
        });
        LatestQuoteSnapshotV1 {
            schema_version: "polymarket.latest.v2".into(),
            generated_at_ms,
            quotes,
        }
    }
}

//! Core data types for the arbitrage monitor

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Unique identifier for a market's token
#[derive(Debug, Clone, Hash, Eq, PartialEq, Serialize, Deserialize)]
pub struct TokenId(pub String);

impl fmt::Display for TokenId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Market information from Gamma API
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Market {
    pub condition_id: String,
    pub slug: String,
    pub question: String,
    pub yes_token_id: TokenId,
    pub no_token_id: TokenId,
    pub end_time: DateTime<Utc>,
    pub active: bool,
}

impl Market {
    /// Check if market is still active (not expired)
    pub fn is_active(&self) -> bool {
        self.active && Utc::now() < self.end_time
    }
}

/// Single price level in the order book
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PriceLevel {
    pub price: Decimal,
    pub size: Decimal,
}

/// Order book for one side (YES or NO)
#[derive(Debug, Default, Clone)]
pub struct OrderBookSide {
    pub bids: Vec<PriceLevel>,  // Sorted descending by price
    pub asks: Vec<PriceLevel>,  // Sorted ascending by price
}

impl OrderBookSide {
    #[inline(always)]
    pub fn best_ask(&self) -> Option<&PriceLevel> {
        self.asks.first()
    }
    
    #[inline(always)]
    pub fn best_bid(&self) -> Option<&PriceLevel> {
        self.bids.first()
    }
    
    /// Clear the order book
    pub fn clear(&mut self) {
        self.bids.clear();
        self.asks.clear();
    }
    
    /// Update from raw price/size arrays (as strings from API)
    pub fn update_from_raw(&mut self, bids: &[[String; 2]], asks: &[[String; 2]]) {
        self.bids.clear();
        self.asks.clear();
        
        for [price, size] in bids {
            if let (Ok(p), Ok(s)) = (price.parse(), size.parse()) {
                self.bids.push(PriceLevel { price: p, size: s });
            }
        }
        
        for [price, size] in asks {
            if let (Ok(p), Ok(s)) = (price.parse(), size.parse()) {
                self.asks.push(PriceLevel { price: p, size: s });
            }
        }
        
        // Ensure correct sorting
        self.bids.sort_by(|a, b| b.price.cmp(&a.price)); // Descending
        self.asks.sort_by(|a, b| a.price.cmp(&b.price)); // Ascending
    }
}

/// Complete market order book (both YES and NO sides)
#[derive(Debug, Default, Clone)]
pub struct MarketOrderBook {
    pub yes: OrderBookSide,
    pub no: OrderBookSide,
    pub last_update: Option<DateTime<Utc>>,
}

impl MarketOrderBook {
    /// Calculate the total ask price (YES ask + NO ask)
    /// Returns None if either side has no liquidity
    pub fn total_ask(&self) -> Option<(Decimal, Decimal, Decimal)> {
        let yes_ask = self.yes.best_ask()?;
        let no_ask = self.no.best_ask()?;
        Some((yes_ask.price, no_ask.price, yes_ask.price + no_ask.price))
    }
    
    /// Check if there's an arbitrage opportunity
    pub fn has_arbitrage(&self) -> bool {
        self.total_ask()
            .map(|(_, _, total)| total < Decimal::ONE)
            .unwrap_or(false)
    }
    
    /// Get the arbitrage edge (profit per share)
    pub fn arbitrage_edge(&self) -> Option<Decimal> {
        self.total_ask().map(|(_, _, total)| Decimal::ONE - total)
    }
    
    /// Get the maximum executable size (limited by the smaller side)
    pub fn max_executable_size(&self) -> Option<Decimal> {
        let yes_size = self.yes.best_ask()?.size;
        let no_size = self.no.best_ask()?.size;
        Some(yes_size.min(no_size))
    }
}

/// Detected arbitrage opportunity window
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArbitrageWindow {
    pub market_slug: String,
    pub condition_id: String,
    
    // Window timing
    pub open_time: DateTime<Utc>,
    pub close_time: Option<DateTime<Utc>>,
    
    // Prices when window opened
    pub open_yes_ask: Decimal,
    pub open_no_ask: Decimal,
    pub open_total: Decimal,
    
    // Minimum spread during window (best opportunity)
    pub min_total: Decimal,
    pub min_total_time: DateTime<Utc>,
    
    // Available depth at minimum
    pub yes_depth_at_min: Decimal,
    pub no_depth_at_min: Decimal,
    
    // Prices at close
    pub close_yes_ask: Option<Decimal>,
    pub close_no_ask: Option<Decimal>,
}

impl ArbitrageWindow {
    /// Create a new arbitrage window
    pub fn new(
        market_slug: String,
        condition_id: String,
        yes_ask: Decimal,
        no_ask: Decimal,
        yes_size: Decimal,
        no_size: Decimal,
    ) -> Self {
        let now = Utc::now();
        let total = yes_ask + no_ask;
        
        Self {
            market_slug,
            condition_id,
            open_time: now,
            close_time: None,
            open_yes_ask: yes_ask,
            open_no_ask: no_ask,
            open_total: total,
            min_total: total,
            min_total_time: now,
            yes_depth_at_min: yes_size,
            no_depth_at_min: no_size,
            close_yes_ask: None,
            close_no_ask: None,
        }
    }
    
    /// Update the minimum if current spread is better
    pub fn update_minimum(&mut self, yes_ask: Decimal, no_ask: Decimal, yes_size: Decimal, no_size: Decimal) {
        let total = yes_ask + no_ask;
        if total < self.min_total {
            self.min_total = total;
            self.min_total_time = Utc::now();
            self.yes_depth_at_min = yes_size;
            self.no_depth_at_min = no_size;
        }
    }
    
    /// Close the window
    pub fn close(&mut self, yes_ask: Decimal, no_ask: Decimal) {
        self.close_time = Some(Utc::now());
        self.close_yes_ask = Some(yes_ask);
        self.close_no_ask = Some(no_ask);
    }
    
    /// Get the duration of the window in milliseconds
    pub fn duration_ms(&self) -> Option<i64> {
        self.close_time.map(|ct| (ct - self.open_time).num_milliseconds())
    }
    
    /// Get the maximum profit per share
    pub fn max_profit_per_share(&self) -> Decimal {
        Decimal::ONE - self.min_total
    }
    
    /// Get the edge in basis points
    pub fn edge_bps(&self) -> i32 {
        ((Decimal::ONE - self.min_total) * Decimal::from(10000))
            .to_string()
            .parse()
            .unwrap_or(0)
    }
    
    /// Get the maximum executable size
    pub fn max_executable_size(&self) -> Decimal {
        self.yes_depth_at_min.min(self.no_depth_at_min)
    }
    
    /// Check if the window is still open
    pub fn is_open(&self) -> bool {
        self.close_time.is_none()
    }
}

/// Price update event (internal)
#[derive(Debug, Clone)]
pub struct PriceUpdate {
    pub condition_id: String,
    pub token_id: TokenId,
    pub is_yes: bool,
    pub bids: Vec<PriceLevel>,
    pub asks: Vec<PriceLevel>,
    pub timestamp: DateTime<Utc>,
}

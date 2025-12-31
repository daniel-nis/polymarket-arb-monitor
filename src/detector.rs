//! Arbitrage detection engine

use crate::types::{ArbitrageWindow, Market, MarketOrderBook, TokenId};
use rust_decimal::Decimal;
use rustc_hash::FxHashMap;
use std::sync::mpsc;
use tracing::{debug, info, warn};

/// Arbitrage detection engine
pub struct ArbitrageDetector {
    /// Market metadata
    markets: FxHashMap<String, Market>,
    
    /// Current order books per market (by condition_id)
    order_books: FxHashMap<String, MarketOrderBook>,
    
    /// Token ID to condition ID mapping
    token_to_condition: FxHashMap<String, String>,
    
    /// Currently open arbitrage windows
    open_windows: FxHashMap<String, ArbitrageWindow>,
    
    /// Channel to send completed windows
    window_tx: mpsc::Sender<ArbitrageWindow>,
    
    /// Minimum edge to consider (e.g., 0.005 = $0.005)
    min_edge: Decimal,
    
    /// Statistics
    stats: DetectorStats,
}

/// Detector statistics
#[derive(Debug, Default)]
pub struct DetectorStats {
    pub total_updates: u64,
    pub windows_opened: u64,
    pub windows_closed: u64,
    pub current_open_windows: usize,
    pub best_edge_seen: Decimal,
}

impl ArbitrageDetector {
    /// Create a new detector
    pub fn new(
        min_edge: Decimal,
        window_tx: mpsc::Sender<ArbitrageWindow>,
    ) -> Self {
        Self {
            markets: FxHashMap::default(),
            order_books: FxHashMap::default(),
            token_to_condition: FxHashMap::default(),
            open_windows: FxHashMap::default(),
            window_tx,
            min_edge,
            stats: DetectorStats::default(),
        }
    }
    
    /// Register a market for monitoring
    pub fn register_market(&mut self, market: Market) {
        let condition_id = market.condition_id.clone();
        
        // Map token IDs to condition ID
        self.token_to_condition.insert(
            market.yes_token_id.0.clone(),
            condition_id.clone(),
        );
        self.token_to_condition.insert(
            market.no_token_id.0.clone(),
            condition_id.clone(),
        );
        
        // Initialize empty order book
        self.order_books.insert(condition_id.clone(), MarketOrderBook::default());
        
        // Store market
        self.markets.insert(condition_id, market);
    }
    
    /// Clear all markets
    pub fn clear_markets(&mut self) {
        self.markets.clear();
        self.order_books.clear();
        self.token_to_condition.clear();
        // Don't clear open_windows - they'll close naturally
    }
    
    /// Update order book for a token
    pub fn update_book(&mut self, token_id: &TokenId, is_yes: bool, book: crate::types::OrderBookSide) {
        let condition_id = match self.token_to_condition.get(&token_id.0) {
            Some(id) => id.clone(),
            None => {
                debug!("Unknown token ID: {}", token_id);
                return;
            }
        };
        
        if let Some(market_book) = self.order_books.get_mut(&condition_id) {
            if is_yes {
                market_book.yes = book;
            } else {
                market_book.no = book;
            }
            market_book.last_update = Some(chrono::Utc::now());
            
            // Check for arbitrage
            self.check_arbitrage(&condition_id);
        }
    }
    
    /// Update complete market order book
    pub fn update_market_book(&mut self, condition_id: &str, book: MarketOrderBook) {
        self.order_books.insert(condition_id.to_string(), book);
        self.stats.total_updates += 1;
        
        // Check for arbitrage
        self.check_arbitrage(condition_id);
    }
    
    /// Check for arbitrage opportunity
    fn check_arbitrage(&mut self, condition_id: &str) {
        let book = match self.order_books.get(condition_id) {
            Some(b) => b,
            None => return,
        };
        
        let market = match self.markets.get(condition_id) {
            Some(m) => m,
            None => return,
        };
        
        // Get best asks
        let (yes_ask, yes_size) = match book.yes.best_ask() {
            Some(level) => (level.price, level.size),
            None => return, // No liquidity
        };
        
        let (no_ask, no_size) = match book.no.best_ask() {
            Some(level) => (level.price, level.size),
            None => return, // No liquidity
        };
        
        let total = yes_ask + no_ask;
        let edge = Decimal::ONE - total;
        let is_arb = edge > Decimal::ZERO;

        // Update best edge seen
        if edge > self.stats.best_edge_seen {
            self.stats.best_edge_seen = edge;
            // Log when we see a new best edge (even if negative)
            let edge_bps = (edge * Decimal::from(10000)).round();
            debug!(
                slug = %market.slug,
                total = %total,
                edge_bps = %edge_bps,
                "New best edge detected"
            );
        }

        // Log near-arbitrage opportunities (total < 1.02)
        let near_arb_threshold = Decimal::new(102, 2); // 1.02
        if total < near_arb_threshold {
            let edge_bps = (edge * Decimal::from(10000)).round();
            info!(
                slug = %market.slug,
                yes_ask = %yes_ask,
                no_ask = %no_ask,
                total = %total,
                edge_bps = %edge_bps,
                "⚡ Near-arbitrage opportunity"
            );
        }
        
        // Check if we have an open window
        if let Some(window) = self.open_windows.get_mut(condition_id) {
            if is_arb {
                // Update minimum if better
                window.update_minimum(yes_ask, no_ask, yes_size, no_size);
            } else {
                // Window closed
                window.close(yes_ask, no_ask);
                
                let completed = self.open_windows.remove(condition_id).unwrap();
                
                info!(
                    slug = %completed.market_slug,
                    duration_ms = ?completed.duration_ms(),
                    edge_bps = completed.edge_bps(),
                    max_size = %completed.max_executable_size(),
                    "📊 Arbitrage window CLOSED"
                );
                
                self.stats.windows_closed += 1;
                self.stats.current_open_windows = self.open_windows.len();
                
                // Send to recorder
                if let Err(e) = self.window_tx.send(completed) {
                    warn!("Failed to send completed window: {}", e);
                }
            }
        } else if is_arb && edge >= self.min_edge {
            // New arbitrage window!
            let window = ArbitrageWindow::new(
                market.slug.clone(),
                condition_id.to_string(),
                yes_ask,
                no_ask,
                yes_size,
                no_size,
            );
            
            info!(
                slug = %market.slug,
                total = %total,
                edge = %edge,
                edge_bps = window.edge_bps(),
                yes_depth = %yes_size,
                no_depth = %no_size,
                "🚨 Arbitrage window OPENED"
            );
            
            self.open_windows.insert(condition_id.to_string(), window);
            self.stats.windows_opened += 1;
            self.stats.current_open_windows = self.open_windows.len();
        }
    }
    
    /// Get current statistics
    pub fn stats(&self) -> &DetectorStats {
        &self.stats
    }
    
    /// Get number of registered markets
    pub fn market_count(&self) -> usize {
        self.markets.len()
    }
    
    /// Get all registered token IDs
    pub fn token_ids(&self) -> Vec<TokenId> {
        self.markets
            .values()
            .flat_map(|m| vec![m.yes_token_id.clone(), m.no_token_id.clone()])
            .collect()
    }
    
    /// Get token pairs (yes, no) for all markets
    pub fn token_pairs(&self) -> Vec<(TokenId, TokenId)> {
        self.markets
            .values()
            .map(|m| (m.yes_token_id.clone(), m.no_token_id.clone()))
            .collect()
    }
    
    /// Get market by condition ID
    pub fn get_market(&self, condition_id: &str) -> Option<&Market> {
        self.markets.get(condition_id)
    }
    
    /// Check if any windows are currently open
    pub fn has_open_windows(&self) -> bool {
        !self.open_windows.is_empty()
    }
    
    /// Get all open windows
    pub fn open_windows(&self) -> Vec<&ArbitrageWindow> {
        self.open_windows.values().collect()
    }
    
    /// Force close all open windows (e.g., on shutdown)
    pub fn close_all_windows(&mut self) {
        for (_, mut window) in self.open_windows.drain() {
            // Close with last known prices
            if let Some(book) = self.order_books.get(&window.condition_id) {
                if let (Some(yes), Some(no)) = (book.yes.best_ask(), book.no.best_ask()) {
                    window.close(yes.price, no.price);
                }
            }
            
            if let Err(e) = self.window_tx.send(window) {
                warn!("Failed to send window on close: {}", e);
            }
        }
    }
    
    /// Get a summary of current state
    pub fn summary(&self) -> String {
        format!(
            "Markets: {}, Updates: {}, Windows opened: {}, closed: {}, current open: {}, best edge: {}bps",
            self.markets.len(),
            self.stats.total_updates,
            self.stats.windows_opened,
            self.stats.windows_closed,
            self.stats.current_open_windows,
            (self.stats.best_edge_seen * Decimal::from(10000)).round()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;
    use crate::types::{OrderBookSide, PriceLevel};
    
    fn make_book(yes_ask: Decimal, no_ask: Decimal) -> MarketOrderBook {
        MarketOrderBook {
            yes: OrderBookSide {
                asks: vec![PriceLevel { price: yes_ask, size: dec!(100) }],
                bids: vec![],
            },
            no: OrderBookSide {
                asks: vec![PriceLevel { price: no_ask, size: dec!(100) }],
                bids: vec![],
            },
            last_update: Some(chrono::Utc::now()),
        }
    }
    
    #[test]
    fn test_arbitrage_detection() {
        let (tx, rx) = mpsc::channel();
        let mut detector = ArbitrageDetector::new(dec!(0.005), tx);
        
        let market = Market {
            condition_id: "test123".to_string(),
            slug: "test-market".to_string(),
            question: "Test?".to_string(),
            yes_token_id: TokenId("yes_token".to_string()),
            no_token_id: TokenId("no_token".to_string()),
            end_time: chrono::Utc::now() + chrono::Duration::hours(1),
            active: true,
        };
        
        detector.register_market(market);
        
        // No arbitrage: 0.55 + 0.46 = 1.01
        detector.update_market_book("test123", make_book(dec!(0.55), dec!(0.46)));
        assert!(!detector.has_open_windows());
        
        // Arbitrage: 0.50 + 0.48 = 0.98 (2% edge)
        detector.update_market_book("test123", make_book(dec!(0.50), dec!(0.48)));
        assert!(detector.has_open_windows());
        
        // Still arbitrage but worse: 0.51 + 0.48 = 0.99
        detector.update_market_book("test123", make_book(dec!(0.51), dec!(0.48)));
        assert!(detector.has_open_windows());
        
        // Arbitrage closed: 0.52 + 0.49 = 1.01
        detector.update_market_book("test123", make_book(dec!(0.52), dec!(0.49)));
        assert!(!detector.has_open_windows());
        
        // Should have received one completed window
        let window = rx.try_recv().unwrap();
        assert_eq!(window.market_slug, "test-market");
        assert_eq!(window.min_total, dec!(0.98)); // Best spread was 0.98
    }
}

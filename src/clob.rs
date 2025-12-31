//! CLOB API client for fetching order book data

use crate::types::{MarketOrderBook, OrderBookSide, PriceLevel, TokenId};
use anyhow::{anyhow, Result};
use reqwest::Client;
use rust_decimal::Decimal;
use serde::Deserialize;
use std::str::FromStr;
use tracing::{debug, warn};

const CLOB_API_BASE: &str = "https://clob.polymarket.com";

/// Response from CLOB order book endpoint
#[derive(Debug, Deserialize)]
struct OrderBookResponse {
    market: String,
    asset_id: String,
    bids: Vec<OrderBookLevel>,
    asks: Vec<OrderBookLevel>,
    hash: Option<String>,
    timestamp: Option<String>,
}

/// Single level from CLOB API
#[derive(Debug, Deserialize)]
struct OrderBookLevel {
    price: String,
    size: String,
}

/// Response from CLOB price endpoint
#[derive(Debug, Deserialize)]
struct PriceResponse {
    price: String,
}

/// Response from CLOB midpoint endpoint  
#[derive(Debug, Deserialize)]
struct MidpointResponse {
    mid: String,
}

/// Response from CLOB spread endpoint
#[derive(Debug, Deserialize)]
struct SpreadResponse {
    spread: String,
}

/// Client for the CLOB API
pub struct ClobClient {
    client: Client,
    base_url: String,
}

impl ClobClient {
    /// Create a new CLOB API client
    pub fn new() -> Result<Self> {
        let client = Client::builder()
            .tcp_nodelay(true)
            .pool_max_idle_per_host(10)
            .timeout(std::time::Duration::from_secs(10))
            .build()?;
        
        Ok(Self {
            client,
            base_url: CLOB_API_BASE.to_string(),
        })
    }
    
    /// Fetch order book for a single token
    pub async fn fetch_order_book(&self, token_id: &TokenId) -> Result<OrderBookSide> {
        let url = format!("{}/book?token_id={}", self.base_url, token_id.0);
        
        debug!("Fetching order book for token {}", token_id);
        
        let response = self.client
            .get(&url)
            .send()
            .await?;
        
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!("CLOB API error: {} - {}", status, body));
        }
        
        let book: OrderBookResponse = response.json().await?;
        
        let mut side = OrderBookSide::default();
        
        for level in book.bids {
            if let (Ok(price), Ok(size)) = (
                Decimal::from_str(&level.price),
                Decimal::from_str(&level.size)
            ) {
                side.bids.push(PriceLevel { price, size });
            }
        }
        
        for level in book.asks {
            if let (Ok(price), Ok(size)) = (
                Decimal::from_str(&level.price),
                Decimal::from_str(&level.size)
            ) {
                side.asks.push(PriceLevel { price, size });
            }
        }
        
        // Ensure correct sorting
        side.bids.sort_by(|a, b| b.price.cmp(&a.price)); // Descending
        side.asks.sort_by(|a, b| a.price.cmp(&b.price)); // Ascending
        
        Ok(side)
    }
    
    /// Fetch complete order book for a market (both YES and NO)
    pub async fn fetch_market_order_book(
        &self, 
        yes_token_id: &TokenId, 
        no_token_id: &TokenId
    ) -> Result<MarketOrderBook> {
        // Fetch both sides in parallel
        let (yes_result, no_result) = tokio::join!(
            self.fetch_order_book(yes_token_id),
            self.fetch_order_book(no_token_id)
        );
        
        let yes = yes_result?;
        let no = no_result?;
        
        Ok(MarketOrderBook {
            yes,
            no,
            last_update: Some(chrono::Utc::now()),
        })
    }
    
    /// Fetch best price for a token (BUY side)
    pub async fn fetch_price(&self, token_id: &TokenId, side: &str) -> Result<Decimal> {
        let url = format!(
            "{}/price?token_id={}&side={}", 
            self.base_url, 
            token_id.0,
            side.to_uppercase()
        );
        
        let response = self.client
            .get(&url)
            .send()
            .await?;
        
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!("CLOB API error: {} - {}", status, body));
        }
        
        let price_resp: PriceResponse = response.json().await?;
        Decimal::from_str(&price_resp.price)
            .map_err(|e| anyhow!("Failed to parse price: {}", e))
    }
    
    /// Fetch midpoint for a token
    pub async fn fetch_midpoint(&self, token_id: &TokenId) -> Result<Decimal> {
        let url = format!("{}/midpoint?token_id={}", self.base_url, token_id.0);
        
        let response = self.client
            .get(&url)
            .send()
            .await?;
        
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!("CLOB API error: {} - {}", status, body));
        }
        
        let mid_resp: MidpointResponse = response.json().await?;
        Decimal::from_str(&mid_resp.mid)
            .map_err(|e| anyhow!("Failed to parse midpoint: {}", e))
    }
    
    /// Fetch spread for a token
    pub async fn fetch_spread(&self, token_id: &TokenId) -> Result<Decimal> {
        let url = format!("{}/spread?token_id={}", self.base_url, token_id.0);
        
        let response = self.client
            .get(&url)
            .send()
            .await?;
        
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!("CLOB API error: {} - {}", status, body));
        }
        
        let spread_resp: SpreadResponse = response.json().await?;
        Decimal::from_str(&spread_resp.spread)
            .map_err(|e| anyhow!("Failed to parse spread: {}", e))
    }
    
    /// Check if the CLOB API is healthy
    pub async fn health_check(&self) -> Result<bool> {
        let url = format!("{}/", self.base_url);
        
        let response = self.client
            .get(&url)
            .send()
            .await?;
        
        Ok(response.status().is_success())
    }
    
    /// Fetch order books for multiple markets in parallel
    pub async fn fetch_multiple_order_books(
        &self,
        markets: &[(TokenId, TokenId)], // (yes_token, no_token) pairs
    ) -> Vec<Result<MarketOrderBook>> {
        let futures: Vec<_> = markets
            .iter()
            .map(|(yes, no)| self.fetch_market_order_book(yes, no))
            .collect();
        
        futures_util::future::join_all(futures).await
    }
}

impl Default for ClobClient {
    fn default() -> Self {
        Self::new().expect("Failed to create CLOB client")
    }
}

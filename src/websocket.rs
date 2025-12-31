//! WebSocket client for real-time price updates

use crate::types::{OrderBookSide, PriceLevel, TokenId};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use futures_util::{SinkExt, StreamExt};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tracing::{debug, error, info, warn};

const WS_URL: &str = "wss://ws-subscriptions-clob.polymarket.com/ws/market";

/// Message to subscribe to market updates
#[derive(Debug, Serialize)]
struct SubscribeMessage {
    #[serde(rename = "type")]
    msg_type: String,
    market: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    channel: Option<String>,
}

/// Incoming WebSocket message types
#[derive(Debug, Deserialize)]
#[serde(tag = "event_type")]
enum WsEvent {
    #[serde(rename = "book")]
    Book {
        market: String,
        asset_id: String,
        bids: Vec<WsLevel>,
        asks: Vec<WsLevel>,
        timestamp: Option<String>,
        hash: Option<String>,
    },
    
    #[serde(rename = "price_change")]
    PriceChange {
        market: String,
        asset_id: String,
        changes: Option<Vec<WsChange>>,
        price: Option<String>,
        side: Option<String>,
        size: Option<String>,
        timestamp: Option<String>,
    },
    
    #[serde(rename = "last_trade_price")]
    LastTradePrice {
        market: String,
        asset_id: String,
        price: String,
        timestamp: Option<String>,
    },
    
    #[serde(rename = "tick_size_change")]
    TickSizeChange {
        market: String,
        asset_id: String,
        old_tick_size: String,
        new_tick_size: String,
    },
}

/// Price level from WebSocket
#[derive(Debug, Deserialize)]
struct WsLevel {
    price: String,
    size: String,
}

/// Price change from WebSocket
#[derive(Debug, Deserialize)]
struct WsChange {
    price: String,
    size: String,
    side: String,
}

/// Processed order book update
#[derive(Debug, Clone)]
pub struct BookUpdate {
    pub token_id: TokenId,
    pub book: OrderBookSide,
    pub timestamp: DateTime<Utc>,
}

/// WebSocket client for streaming market data
pub struct MarketWebSocket {
    /// Channel to receive book updates
    update_rx: mpsc::Receiver<BookUpdate>,
    /// Handle to the WebSocket task
    _handle: tokio::task::JoinHandle<()>,
}

impl MarketWebSocket {
    /// Connect and subscribe to markets
    pub async fn connect(token_ids: Vec<TokenId>) -> Result<Self> {
        let (update_tx, update_rx) = mpsc::channel(1000);
        
        let handle = tokio::spawn(async move {
            if let Err(e) = run_websocket(token_ids, update_tx).await {
                error!("WebSocket error: {}", e);
            }
        });
        
        Ok(Self {
            update_rx,
            _handle: handle,
        })
    }
    
    /// Receive the next book update
    pub async fn recv(&mut self) -> Option<BookUpdate> {
        self.update_rx.recv().await
    }
}

/// Run the WebSocket connection
async fn run_websocket(
    token_ids: Vec<TokenId>,
    update_tx: mpsc::Sender<BookUpdate>,
) -> Result<()> {
    loop {
        info!("Connecting to WebSocket at {}", WS_URL);
        
        match connect_and_stream(&token_ids, &update_tx).await {
            Ok(_) => {
                warn!("WebSocket connection closed, reconnecting...");
            }
            Err(e) => {
                error!("WebSocket error: {}, reconnecting in 5s...", e);
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        }
    }
}

/// Connect and stream data
async fn connect_and_stream(
    token_ids: &[TokenId],
    update_tx: &mpsc::Sender<BookUpdate>,
) -> Result<()> {
    let (ws_stream, _) = connect_async(WS_URL).await?;
    let (mut write, mut read) = ws_stream.split();
    
    info!("WebSocket connected, subscribing to {} tokens", token_ids.len());
    
    // Subscribe to each token
    for token_id in token_ids {
        let subscribe_msg = SubscribeMessage {
            msg_type: "subscribe".to_string(),
            market: token_id.0.clone(),
            channel: None,
        };
        
        let msg_text = serde_json::to_string(&subscribe_msg)?;
        write.send(Message::Text(msg_text)).await?;
        debug!("Subscribed to token {}", token_id);
    }
    
    // Process incoming messages
    while let Some(msg) = read.next().await {
        match msg {
            Ok(Message::Text(text)) => {
                if let Err(e) = process_message(&text, update_tx).await {
                    warn!("Failed to process message: {}", e);
                }
            }
            Ok(Message::Ping(data)) => {
                write.send(Message::Pong(data)).await?;
            }
            Ok(Message::Close(_)) => {
                info!("WebSocket closed by server");
                break;
            }
            Err(e) => {
                error!("WebSocket error: {}", e);
                break;
            }
            _ => {}
        }
    }
    
    Ok(())
}

/// Process a WebSocket message
async fn process_message(
    text: &str,
    update_tx: &mpsc::Sender<BookUpdate>,
) -> Result<()> {
    // Try to parse as an event
    let event: WsEvent = serde_json::from_str(text)?;
    
    match event {
        WsEvent::Book { asset_id, bids, asks, timestamp, .. } => {
            let mut book = OrderBookSide::default();
            
            for level in bids {
                if let (Ok(price), Ok(size)) = (
                    Decimal::from_str(&level.price),
                    Decimal::from_str(&level.size)
                ) {
                    book.bids.push(PriceLevel { price, size });
                }
            }
            
            for level in asks {
                if let (Ok(price), Ok(size)) = (
                    Decimal::from_str(&level.price),
                    Decimal::from_str(&level.size)
                ) {
                    book.asks.push(PriceLevel { price, size });
                }
            }
            
            // Sort
            book.bids.sort_by(|a, b| b.price.cmp(&a.price));
            book.asks.sort_by(|a, b| a.price.cmp(&b.price));
            
            let ts = timestamp
                .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                .map(|dt| dt.with_timezone(&Utc))
                .unwrap_or_else(Utc::now);
            
            let update = BookUpdate {
                token_id: TokenId(asset_id),
                book,
                timestamp: ts,
            };
            
            update_tx.send(update).await?;
        }
        
        WsEvent::PriceChange { asset_id, changes, price, side, size, .. } => {
            // For now, we'll request a full book refresh on price changes
            // A more sophisticated implementation would apply deltas
            debug!("Price change for {}: {:?}", asset_id, changes.or_else(|| {
                Some(vec![WsChange {
                    price: price.unwrap_or_default(),
                    size: size.unwrap_or_default(),
                    side: side.unwrap_or_default(),
                }])
            }));
        }
        
        WsEvent::LastTradePrice { asset_id, price, .. } => {
            debug!("Last trade price for {}: {}", asset_id, price);
        }
        
        WsEvent::TickSizeChange { asset_id, old_tick_size, new_tick_size, .. } => {
            info!("Tick size changed for {}: {} -> {}", asset_id, old_tick_size, new_tick_size);
        }
    }
    
    Ok(())
}

/// Alternative polling-based price monitor (more reliable, slightly higher latency)
pub struct PollingMonitor {
    client: crate::clob::ClobClient,
    token_pairs: Vec<(TokenId, TokenId)>, // (yes, no) pairs
    poll_interval_ms: u64,
}

impl PollingMonitor {
    pub fn new(
        token_pairs: Vec<(TokenId, TokenId)>,
        poll_interval_ms: u64,
    ) -> Result<Self> {
        Ok(Self {
            client: crate::clob::ClobClient::new()?,
            token_pairs,
            poll_interval_ms,
        })
    }
    
    /// Run the polling loop
    pub async fn run<F>(&self, mut callback: F) -> Result<()>
    where
        F: FnMut(&TokenId, &TokenId, &crate::types::MarketOrderBook),
    {
        let interval = std::time::Duration::from_millis(self.poll_interval_ms);
        
        loop {
            let start = std::time::Instant::now();
            
            for (yes_token, no_token) in &self.token_pairs {
                match self.client.fetch_market_order_book(yes_token, no_token).await {
                    Ok(book) => {
                        callback(yes_token, no_token, &book);
                    }
                    Err(e) => {
                        warn!("Failed to fetch order book: {}", e);
                    }
                }
            }
            
            let elapsed = start.elapsed();
            if elapsed < interval {
                tokio::time::sleep(interval - elapsed).await;
            }
        }
    }
}

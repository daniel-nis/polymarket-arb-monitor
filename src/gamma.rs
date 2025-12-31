//! Gamma API client for discovering Polymarket binary markets

use crate::types::{Market, TokenId};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use reqwest::Client;
use serde::Deserialize;
use tracing::{debug, info, warn};

const GAMMA_API_BASE: &str = "https://gamma-api.polymarket.com";

/// Market data from Gamma API (matches actual API response format)
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GammaMarket {
    condition_id: String,
    slug: Option<String>,
    question: Option<String>,
    /// End date in ISO format (e.g., "2025-12-31T12:00:00Z")
    end_date: Option<String>,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    closed: bool,
    /// JSON string containing array of token IDs
    /// e.g., "[\"token1\", \"token2\"]"
    clob_token_ids: Option<String>,
    /// JSON string containing array of outcomes
    /// e.g., "[\"Yes\", \"No\"]"
    outcomes: Option<String>,
    /// Whether order book is enabled
    #[serde(default)]
    enable_order_book: bool,
    /// Liquidity in the market
    liquidity: Option<String>,
}

/// Client for the Gamma API
pub struct GammaClient {
    client: Client,
    base_url: String,
    /// Filter mode: "15min", "crypto", or "all"
    filter_mode: String,
}

impl GammaClient {
    /// Create a new Gamma API client
    pub fn new() -> Result<Self> {
        Self::with_filter("all")
    }

    /// Create a new Gamma API client with specific filter mode
    /// - "15min": Only 15-minute markets (slug/question matching)
    /// - "crypto": Crypto-related markets
    /// - "all": All active binary markets
    pub fn with_filter(filter_mode: &str) -> Result<Self> {
        let client = Client::builder()
            .tcp_nodelay(true)
            .pool_max_idle_per_host(10)
            .timeout(std::time::Duration::from_secs(30))
            .build()?;

        Ok(Self {
            client,
            base_url: GAMMA_API_BASE.to_string(),
            filter_mode: filter_mode.to_string(),
        })
    }

    /// Fetch all active binary markets based on filter mode
    pub async fn fetch_15min_crypto_markets(&self) -> Result<Vec<Market>> {
        let mut all_markets = Vec::new();
        let mut offset = 0;
        let limit = 100;
        let mut page = 0;

        loop {
            page += 1;
            debug!("Fetching markets page {} (offset {})", page, offset);

            let url = format!(
                "{}/markets?active=true&closed=false&limit={}&offset={}",
                self.base_url, limit, offset
            );

            let response = self.client
                .get(&url)
                .send()
                .await?;

            if !response.status().is_success() {
                let status = response.status();
                let body = response.text().await.unwrap_or_default();
                return Err(anyhow!("Gamma API error: {} - {}", status, body));
            }

            // API returns a raw JSON array, not wrapped in an object
            let markets: Vec<GammaMarket> = response.json().await?;
            let market_count = markets.len();

            if market_count == 0 {
                break;
            }

            // Filter and convert markets
            for m in markets {
                if self.matches_filter(&m) {
                    if let Some(market) = self.convert_market(m) {
                        all_markets.push(market);
                    }
                }
            }

            debug!("Page {} had {} markets, total matching: {}", page, market_count, all_markets.len());

            // Check if we've reached the end
            if market_count < limit {
                break;
            }

            offset += limit;

            // Safety limit - don't fetch more than 5000 markets
            if page > 50 {
                warn!("Reached page limit, stopping pagination");
                break;
            }
        }

        info!("Found {} active markets matching filter '{}'", all_markets.len(), self.filter_mode);
        Ok(all_markets)
    }

    /// Check if a market matches the configured filter
    fn matches_filter(&self, market: &GammaMarket) -> bool {
        // Must be active, not closed, and have order book enabled
        if !market.active || market.closed || !market.enable_order_book {
            return false;
        }

        // Must have exactly 2 token IDs (binary market)
        let token_ids = self.parse_token_ids(&market.clob_token_ids);
        if token_ids.len() != 2 {
            return false;
        }

        // Must have Yes/No outcomes
        let outcomes = self.parse_outcomes(&market.outcomes);
        let has_binary_outcomes = outcomes.len() == 2 &&
            outcomes.iter().any(|o| o.to_lowercase() == "yes") &&
            outcomes.iter().any(|o| o.to_lowercase() == "no");

        if !has_binary_outcomes {
            return false;
        }

        match self.filter_mode.as_str() {
            "15min" => self.is_15min_market(market),
            "crypto" => self.is_crypto_market(market),
            "all" | _ => true,
        }
    }

    /// Check if a market is a 15-minute market
    fn is_15min_market(&self, market: &GammaMarket) -> bool {
        let slug = market.slug.as_deref().unwrap_or("").to_lowercase();
        let question = market.question.as_deref().unwrap_or("").to_lowercase();

        // Check for 15-minute patterns
        let patterns = ["15min", "15-min", "15 min", "15m-", "-15m"];

        patterns.iter().any(|p| slug.contains(p) || question.contains(p))
    }

    /// Check if a market is crypto-related
    fn is_crypto_market(&self, market: &GammaMarket) -> bool {
        let slug = market.slug.as_deref().unwrap_or("").to_lowercase();
        let question = market.question.as_deref().unwrap_or("").to_lowercase();

        let crypto_keywords = [
            "bitcoin", "btc", "ethereum", "eth", "crypto", "solana", "sol",
            "dogecoin", "doge", "xrp", "ripple", "cardano", "ada",
        ];

        crypto_keywords.iter().any(|kw| slug.contains(kw) || question.contains(kw))
    }

    /// Parse token IDs from JSON string
    fn parse_token_ids(&self, clob_token_ids: &Option<String>) -> Vec<String> {
        clob_token_ids
            .as_ref()
            .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
            .unwrap_or_default()
    }

    /// Parse outcomes from JSON string
    fn parse_outcomes(&self, outcomes: &Option<String>) -> Vec<String> {
        outcomes
            .as_ref()
            .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
            .unwrap_or_default()
    }

    /// Convert Gamma market to our internal Market type
    fn convert_market(&self, m: GammaMarket) -> Option<Market> {
        let slug = m.slug.clone()?;
        let question = m.question.clone().unwrap_or_else(|| slug.clone());

        // Parse token IDs from JSON string
        let token_ids = self.parse_token_ids(&m.clob_token_ids);
        if token_ids.len() != 2 {
            debug!("Skipping market {} - expected 2 token IDs, got {}", slug, token_ids.len());
            return None;
        }

        // Parse outcomes to determine which token is YES/NO
        let outcomes = self.parse_outcomes(&m.outcomes);
        if outcomes.len() != 2 {
            debug!("Skipping market {} - expected 2 outcomes, got {}", slug, outcomes.len());
            return None;
        }

        // Find YES and NO token indices
        let yes_idx = outcomes.iter().position(|o| o.to_lowercase() == "yes")?;
        let no_idx = outcomes.iter().position(|o| o.to_lowercase() == "no")?;

        let yes_token_id = TokenId(token_ids[yes_idx].clone());
        let no_token_id = TokenId(token_ids[no_idx].clone());

        // Parse end time
        let end_time = m.end_date
            .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|| Utc::now() + chrono::Duration::hours(1));

        Some(Market {
            condition_id: m.condition_id,
            slug,
            question,
            yes_token_id,
            no_token_id,
            end_time,
            active: m.active,
        })
    }

    /// Fetch a single market by condition ID
    pub async fn fetch_market(&self, condition_id: &str) -> Result<Option<Market>> {
        let url = format!("{}/markets/{}", self.base_url, condition_id);

        let response = self.client
            .get(&url)
            .send()
            .await?;

        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!("Gamma API error: {} - {}", status, body));
        }

        let market: GammaMarket = response.json().await?;
        Ok(self.convert_market(market))
    }
}

impl Default for GammaClient {
    fn default() -> Self {
        Self::new().expect("Failed to create Gamma client")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_token_ids() {
        let client = GammaClient::new().unwrap();

        let json = Some(r#"["token1", "token2"]"#.to_string());
        let tokens = client.parse_token_ids(&json);
        assert_eq!(tokens.len(), 2);
        assert_eq!(tokens[0], "token1");
        assert_eq!(tokens[1], "token2");
    }

    #[test]
    fn test_parse_outcomes() {
        let client = GammaClient::new().unwrap();

        let json = Some(r#"["Yes", "No"]"#.to_string());
        let outcomes = client.parse_outcomes(&json);
        assert_eq!(outcomes.len(), 2);
        assert_eq!(outcomes[0], "Yes");
        assert_eq!(outcomes[1], "No");
    }
}

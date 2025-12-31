//! Polymarket 15-Minute Crypto Arbitrage Monitor
//! 
//! This bot monitors Polymarket's 15-minute cryptocurrency prediction markets
//! for arbitrage opportunities where YES + NO < $1.00, and records the duration
//! and characteristics of these windows.

mod types;
mod gamma;
mod clob;
mod websocket;
mod detector;
mod recorder;

use anyhow::Result;
use clap::Parser;
use rust_decimal::Decimal;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tracing::{error, info, warn};

/// Polymarket Arbitrage Monitor
#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    /// Database file path
    #[arg(short, long, default_value = "arb_windows.db")]
    database: String,

    /// Minimum edge in basis points (e.g., 50 = 0.5%)
    #[arg(short, long, default_value = "10")]
    min_edge_bps: u32,

    /// Polling interval in milliseconds
    #[arg(short, long, default_value = "500")]
    poll_interval: u64,

    /// Market refresh interval in seconds
    #[arg(short = 'r', long, default_value = "60")]
    refresh_interval: u64,

    /// Export CSV on exit
    #[arg(long, default_value = "arb_windows.csv")]
    export_csv: String,

    /// Run duration in seconds (0 = forever)
    #[arg(long, default_value = "0")]
    duration: u64,

    /// Market filter: "15min", "crypto", or "all"
    #[arg(short = 'f', long, default_value = "crypto")]
    filter: String,

    /// Maximum number of markets to monitor (0 = unlimited)
    #[arg(long, default_value = "20")]
    max_markets: usize,

    /// Verbose output
    #[arg(short, long)]
    verbose: bool,

    /// Simulate arbitrage opportunities for testing
    #[arg(long)]
    simulate: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    // Parse arguments
    let args = Args::parse();
    
    // Initialize logging
    let log_level = if args.verbose { "debug" } else { "info" };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| format!("arb_monitor={},warn", log_level).into())
        )
        .with_target(false)
        .with_thread_ids(false)
        .init();
    
    info!("🚀 Polymarket Arbitrage Monitor starting...");
    info!("Database: {}", args.database);
    info!("Min edge: {} bps ({:.2}%)", args.min_edge_bps, args.min_edge_bps as f64 / 100.0);
    info!("Poll interval: {}ms", args.poll_interval);
    info!("Market filter: {}", args.filter);
    info!("Max markets: {}", if args.max_markets == 0 { "unlimited".to_string() } else { args.max_markets.to_string() });
    
    // Convert min_edge from bps to decimal
    let min_edge = Decimal::from(args.min_edge_bps) / Decimal::from(10000);
    
    // Create channels
    let (window_tx, window_rx) = mpsc::channel();
    
    // Create detector
    let mut detector = detector::ArbitrageDetector::new(min_edge, window_tx);
    
    // Create recorder in a separate thread
    let db_path = args.database.clone();
    let csv_path = args.export_csv.clone();
    let recorder_handle = std::thread::spawn(move || {
        match recorder::Recorder::new(&db_path, window_rx) {
            Ok(mut rec) => {
                rec.run();
                // Export CSV on exit
                if let Err(e) = rec.export_to_csv(&csv_path) {
                    error!("Failed to export CSV: {}", e);
                }
                if let Ok(summary) = rec.get_summary() {
                    info!("\n{}", summary);
                }
            }
            Err(e) => {
                error!("Failed to create recorder: {}", e);
            }
        }
    });
    
    // Create API clients
    let gamma_client = gamma::GammaClient::with_filter(&args.filter)?;
    let clob_client = clob::ClobClient::new()?;
    let max_markets = args.max_markets;
    
    // Main monitoring loop
    let start_time = Instant::now();
    let mut last_market_refresh = Instant::now() - Duration::from_secs(args.refresh_interval + 1);
    let mut last_status_print = Instant::now();
    let poll_duration = Duration::from_millis(args.poll_interval);
    let refresh_duration = Duration::from_secs(args.refresh_interval);
    let run_duration = if args.duration > 0 {
        Some(Duration::from_secs(args.duration))
    } else {
        None
    };
    
    // Setup ctrl-c handler
    let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let r = running.clone();
    ctrlc::set_handler(move || {
        info!("\n🛑 Shutting down...");
        r.store(false, std::sync::atomic::Ordering::SeqCst);
    }).ok();
    
    info!("Starting monitoring loop (Ctrl+C to stop)...\n");
    
    // Track markets with their condition IDs
    let mut market_info: std::collections::HashMap<String, (types::TokenId, types::TokenId, String)> = 
        std::collections::HashMap::new();
    
    while running.load(std::sync::atomic::Ordering::SeqCst) {
        // Check run duration
        if let Some(dur) = run_duration {
            if start_time.elapsed() >= dur {
                info!("Run duration reached, stopping...");
                break;
            }
        }
        
        // Refresh markets periodically
        if last_market_refresh.elapsed() >= refresh_duration {
            info!("Refreshing market list...");
            
            match gamma_client.fetch_15min_crypto_markets().await {
                Ok(markets) => {
                    detector.clear_markets();
                    market_info.clear();

                    // Limit markets if max_markets is set
                    let markets_to_use: Vec<_> = if max_markets > 0 {
                        markets.into_iter().take(max_markets).collect()
                    } else {
                        markets
                    };

                    for market in markets_to_use {
                        info!(
                            "  📈 {} (ends {})",
                            market.slug,
                            market.end_time.format("%H:%M:%S")
                        );

                        // Store mapping
                        market_info.insert(
                            market.condition_id.clone(),
                            (
                                market.yes_token_id.clone(),
                                market.no_token_id.clone(),
                                market.slug.clone(),
                            ),
                        );

                        detector.register_market(market);
                    }
                    info!("Monitoring {} markets", detector.market_count());
                }
                Err(e) => {
                    error!("Failed to fetch markets: {}", e);
                }
            }

            last_market_refresh = Instant::now();

            if detector.market_count() == 0 {
                warn!("No active markets found for filter '{}'. Waiting for next refresh...", args.filter);
                tokio::time::sleep(refresh_duration).await;
                continue;
            }
        }
        
        // Poll order books
        let poll_start = Instant::now();

        for (condition_id, (yes_token, no_token, slug)) in &market_info {
            match clob_client.fetch_market_order_book(yes_token, no_token).await {
                Ok(mut book) => {
                    // Simulation mode: randomly inject arbitrage opportunities
                    if args.simulate {
                        use rand::Rng;
                        let mut rng = rand::thread_rng();
                        // 10% chance of arbitrage on each poll
                        if rng.gen_bool(0.10) {
                            // Create fake arb: YES=0.48, NO=0.50 = 0.98 total (2% edge)
                            let yes_ask = Decimal::new(48, 2) + Decimal::new(rng.gen_range(0..5) as i64, 2);
                            let no_ask = Decimal::new(50, 2) - Decimal::new(rng.gen_range(0..3) as i64, 2);
                            book.yes.asks = vec![types::PriceLevel { price: yes_ask, size: Decimal::new(100, 0) }];
                            book.no.asks = vec![types::PriceLevel { price: no_ask, size: Decimal::new(150, 0) }];
                            info!(
                                slug = %slug,
                                yes_ask = %yes_ask,
                                no_ask = %no_ask,
                                "🧪 SIMULATED arbitrage injected"
                            );
                        }
                    }

                    // Log current state if verbose
                    if args.verbose {
                        if let Some((yes_ask, no_ask, total)) = book.total_ask() {
                            tracing::debug!(
                                slug = %slug,
                                yes_ask = %yes_ask,
                                no_ask = %no_ask,
                                total = %total,
                                edge = %(Decimal::ONE - total),
                                "Price update"
                            );
                        }
                    }

                    // Update detector with full book
                    detector.update_market_book(condition_id, book);
                }
                Err(e) => {
                    warn!("Failed to fetch order book for {}: {}", slug, e);
                }
            }
        }
        
        // Print periodic status
        if last_status_print.elapsed() >= Duration::from_secs(30) {
            info!("{}", detector.summary());
            if detector.has_open_windows() {
                for window in detector.open_windows() {
                    let open_duration = chrono::Utc::now() - window.open_time;
                    info!(
                        "  🔓 OPEN: {} (edge: {}bps, open for {}ms)",
                        window.market_slug,
                        window.edge_bps(),
                        open_duration.num_milliseconds()
                    );
                }
            }
            last_status_print = Instant::now();
        }
        
        // Wait for next poll
        let elapsed = poll_start.elapsed();
        if elapsed < poll_duration {
            tokio::time::sleep(poll_duration - elapsed).await;
        }
    }
    
    // Cleanup
    info!("Closing open windows...");
    detector.close_all_windows();
    
    // Drop detector to close channel
    drop(detector);
    
    // Wait for recorder to finish
    info!("Waiting for recorder to finish...");
    recorder_handle.join().ok();
    
    info!("✅ Monitor stopped. Data saved to {} and {}", args.database, args.export_csv);
    
    Ok(())
}

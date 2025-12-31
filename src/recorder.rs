//! SQLite data recorder for arbitrage windows

use crate::types::ArbitrageWindow;
use anyhow::Result;
use rusqlite::{Connection, params};
use std::path::Path;
use std::sync::mpsc;
use tracing::{debug, error, info, warn};

/// Database recorder for arbitrage windows
pub struct Recorder {
    conn: Connection,
    window_rx: mpsc::Receiver<ArbitrageWindow>,
    windows_recorded: u64,
}

impl Recorder {
    /// Create a new recorder with SQLite database
    pub fn new<P: AsRef<Path>>(
        db_path: P,
        window_rx: mpsc::Receiver<ArbitrageWindow>,
    ) -> Result<Self> {
        let conn = Connection::open(db_path)?;
        
        // Enable WAL mode for better concurrency
        conn.execute_batch("
            PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            PRAGMA temp_store=MEMORY;
            PRAGMA mmap_size=268435456;
        ")?;
        
        // Create tables
        conn.execute_batch("
            CREATE TABLE IF NOT EXISTS arb_windows (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                
                -- Market identification
                market_slug TEXT NOT NULL,
                condition_id TEXT NOT NULL,
                
                -- Window timing
                open_time TEXT NOT NULL,
                close_time TEXT,
                duration_ms INTEGER,
                
                -- Prices at open
                open_yes_ask TEXT NOT NULL,
                open_no_ask TEXT NOT NULL,
                open_total TEXT NOT NULL,
                
                -- Minimum spread (best opportunity)
                min_total TEXT NOT NULL,
                min_total_time TEXT NOT NULL,
                edge_bps INTEGER,
                
                -- Available liquidity at minimum
                yes_depth TEXT NOT NULL,
                no_depth TEXT NOT NULL,
                max_executable TEXT NOT NULL,
                
                -- Prices at close
                close_yes_ask TEXT,
                close_no_ask TEXT,
                
                -- Metadata
                created_at TEXT DEFAULT CURRENT_TIMESTAMP
            );

            CREATE INDEX IF NOT EXISTS idx_arb_windows_open_time 
                ON arb_windows(open_time);
            CREATE INDEX IF NOT EXISTS idx_arb_windows_edge 
                ON arb_windows(edge_bps);
            CREATE INDEX IF NOT EXISTS idx_arb_windows_duration 
                ON arb_windows(duration_ms);
            CREATE INDEX IF NOT EXISTS idx_arb_windows_slug 
                ON arb_windows(market_slug);

            -- Summary statistics table
            CREATE TABLE IF NOT EXISTS monitor_stats (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                timestamp TEXT NOT NULL,
                total_markets INTEGER,
                total_updates INTEGER,
                windows_opened INTEGER,
                windows_closed INTEGER,
                best_edge_bps INTEGER,
                session_duration_secs INTEGER
            );
        ")?;
        
        info!("Database initialized");
        
        Ok(Self {
            conn,
            window_rx,
            windows_recorded: 0,
        })
    }
    
    /// Run the recorder loop (blocking)
    pub fn run(&mut self) {
        info!("Recorder started");
        
        loop {
            match self.window_rx.recv_timeout(std::time::Duration::from_secs(1)) {
                Ok(window) => {
                    if let Err(e) = self.record_window(&window) {
                        error!("Failed to record window: {}", e);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    // Normal timeout, continue
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    info!("Window channel disconnected, stopping recorder");
                    break;
                }
            }
        }
    }
    
    /// Record a single arbitrage window
    pub fn record_window(&mut self, window: &ArbitrageWindow) -> Result<()> {
        let duration_ms = window.duration_ms();
        let edge_bps = window.edge_bps();
        let max_executable = window.max_executable_size();
        
        self.conn.execute(
            "INSERT INTO arb_windows (
                market_slug, condition_id,
                open_time, close_time, duration_ms,
                open_yes_ask, open_no_ask, open_total,
                min_total, min_total_time, edge_bps,
                yes_depth, no_depth, max_executable,
                close_yes_ask, close_no_ask
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                window.market_slug,
                window.condition_id,
                window.open_time.to_rfc3339(),
                window.close_time.map(|t| t.to_rfc3339()),
                duration_ms,
                window.open_yes_ask.to_string(),
                window.open_no_ask.to_string(),
                window.open_total.to_string(),
                window.min_total.to_string(),
                window.min_total_time.to_rfc3339(),
                edge_bps,
                window.yes_depth_at_min.to_string(),
                window.no_depth_at_min.to_string(),
                max_executable.to_string(),
                window.close_yes_ask.map(|p| p.to_string()),
                window.close_no_ask.map(|p| p.to_string()),
            ],
        )?;
        
        self.windows_recorded += 1;
        
        debug!(
            slug = %window.market_slug,
            duration_ms = ?duration_ms,
            edge_bps = edge_bps,
            "Recorded window #{}", self.windows_recorded
        );
        
        Ok(())
    }
    
    /// Record session statistics
    pub fn record_stats(
        &mut self,
        total_markets: i64,
        total_updates: i64,
        windows_opened: i64,
        windows_closed: i64,
        best_edge_bps: i32,
        session_duration_secs: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO monitor_stats (
                timestamp, total_markets, total_updates,
                windows_opened, windows_closed, best_edge_bps,
                session_duration_secs
            ) VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![
                chrono::Utc::now().to_rfc3339(),
                total_markets,
                total_updates,
                windows_opened,
                windows_closed,
                best_edge_bps,
                session_duration_secs,
            ],
        )?;
        
        Ok(())
    }
    
    /// Get total windows recorded
    pub fn windows_recorded(&self) -> u64 {
        self.windows_recorded
    }
    
    /// Export all data to CSV
    pub fn export_to_csv<P: AsRef<Path>>(&self, path: P) -> Result<()> {
        use std::io::Write;
        
        let mut file = std::fs::File::create(path)?;
        
        // Write header
        writeln!(file, "market_slug,condition_id,open_time,close_time,duration_ms,open_yes_ask,open_no_ask,open_total,min_total,min_total_time,edge_bps,yes_depth,no_depth,max_executable,close_yes_ask,close_no_ask")?;
        
        let mut stmt = self.conn.prepare(
            "SELECT market_slug, condition_id, open_time, close_time, duration_ms,
                    open_yes_ask, open_no_ask, open_total, min_total, min_total_time,
                    edge_bps, yes_depth, no_depth, max_executable, close_yes_ask, close_no_ask
             FROM arb_windows ORDER BY open_time"
        )?;
        
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, String>(9)?,
                row.get::<_, Option<i32>>(10)?,
                row.get::<_, String>(11)?,
                row.get::<_, String>(12)?,
                row.get::<_, String>(13)?,
                row.get::<_, Option<String>>(14)?,
                row.get::<_, Option<String>>(15)?,
            ))
        })?;
        
        for row in rows {
            let (slug, cid, open_t, close_t, dur, open_yes, open_no, open_tot,
                 min_tot, min_t, edge, yes_d, no_d, max_exec, close_yes, close_no) = row?;
            
            writeln!(
                file,
                "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                slug, cid, open_t,
                close_t.unwrap_or_default(),
                dur.map(|d| d.to_string()).unwrap_or_default(),
                open_yes, open_no, open_tot, min_tot, min_t,
                edge.map(|e| e.to_string()).unwrap_or_default(),
                yes_d, no_d, max_exec,
                close_yes.unwrap_or_default(),
                close_no.unwrap_or_default(),
            )?;
        }
        
        info!("Exported data to CSV");
        Ok(())
    }
    
    /// Get summary statistics
    pub fn get_summary(&self) -> Result<RecorderSummary> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM arb_windows",
            [],
            |row| row.get(0),
        )?;
        
        let avg_duration: Option<f64> = self.conn.query_row(
            "SELECT AVG(duration_ms) FROM arb_windows WHERE duration_ms IS NOT NULL",
            [],
            |row| row.get(0),
        ).ok();
        
        let avg_edge: Option<f64> = self.conn.query_row(
            "SELECT AVG(edge_bps) FROM arb_windows WHERE edge_bps IS NOT NULL",
            [],
            |row| row.get(0),
        ).ok();
        
        let max_edge: Option<i32> = self.conn.query_row(
            "SELECT MAX(edge_bps) FROM arb_windows",
            [],
            |row| row.get(0),
        ).ok();
        
        let min_duration: Option<i64> = self.conn.query_row(
            "SELECT MIN(duration_ms) FROM arb_windows WHERE duration_ms IS NOT NULL",
            [],
            |row| row.get(0),
        ).ok();
        
        Ok(RecorderSummary {
            total_windows: count,
            avg_duration_ms: avg_duration,
            avg_edge_bps: avg_edge,
            max_edge_bps: max_edge,
            min_duration_ms: min_duration,
        })
    }
}

/// Summary statistics from the database
#[derive(Debug)]
pub struct RecorderSummary {
    pub total_windows: i64,
    pub avg_duration_ms: Option<f64>,
    pub avg_edge_bps: Option<f64>,
    pub max_edge_bps: Option<i32>,
    pub min_duration_ms: Option<i64>,
}

impl std::fmt::Display for RecorderSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "=== Arbitrage Window Summary ===")?;
        writeln!(f, "Total windows: {}", self.total_windows)?;
        if let Some(avg) = self.avg_duration_ms {
            writeln!(f, "Avg duration: {:.2}ms", avg)?;
        }
        if let Some(min) = self.min_duration_ms {
            writeln!(f, "Min duration: {}ms", min)?;
        }
        if let Some(avg) = self.avg_edge_bps {
            writeln!(f, "Avg edge: {:.2}bps ({:.4}%)", avg, avg / 100.0)?;
        }
        if let Some(max) = self.max_edge_bps {
            writeln!(f, "Max edge: {}bps ({:.2}%)", max, max as f64 / 100.0)?;
        }
        Ok(())
    }
}

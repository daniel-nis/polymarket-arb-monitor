# Polymarket 15-Minute Crypto Arbitrage Monitor

A low-latency Rust-based tool that monitors Polymarket's 15-minute cryptocurrency binary prediction markets for arbitrage opportunities where buying both YES and NO tokens costs less than $1.00 (guaranteeing profit regardless of outcome).

## How It Works

In Polymarket binary markets, YES + NO tokens always redeem for exactly $1.00. An arbitrage opportunity exists when:

```
Best_YES_Ask + Best_NO_Ask < $1.00
```

For example, if you can buy YES at $0.48 and NO at $0.50, you pay $0.98 total and are guaranteed to receive $1.00 when the market resolves — a risk-free $0.02 profit per share.

This tool:
1. Discovers active 15-minute crypto markets via Polymarket's Gamma API
2. Polls order books via the CLOB API
3. Detects arbitrage windows and tracks their duration, depth, and edge
4. Records all data to SQLite for analysis

## Installation

### Prerequisites
- Rust 1.70+ (install via [rustup](https://rustup.rs/))
- OpenSSL development libraries

**Ubuntu/Debian:**
```bash
sudo apt-get install libssl-dev pkg-config
```

**macOS:**
```bash
brew install openssl
```

### Build

```bash
git clone <this-repo>
cd polymarket-arb-monitor
cargo build --release
```

The binary will be at `./target/release/arb-monitor`

## Usage

```bash
# Basic usage - monitor with default settings
./target/release/arb-monitor

# Custom settings
./target/release/arb-monitor \
  --min-edge-bps 50 \        # Minimum 0.5% edge to log
  --poll-interval 250 \      # Poll every 250ms
  --database my_data.db \    # Custom database path
  --verbose                  # Debug logging

# Run for a specific duration
./target/release/arb-monitor --duration 3600  # Run for 1 hour
```

### Command Line Options

| Option | Default | Description |
|--------|---------|-------------|
| `-d, --database` | `arb_windows.db` | SQLite database path |
| `-m, --min-edge-bps` | `10` | Minimum edge in basis points (10 = 0.1%) |
| `-p, --poll-interval` | `500` | Polling interval in milliseconds |
| `-r, --refresh-interval` | `60` | Market list refresh interval in seconds |
| `--export-csv` | `arb_windows.csv` | CSV export path on exit |
| `--duration` | `0` | Run duration in seconds (0 = forever) |
| `-v, --verbose` | false | Enable debug logging |

## Output

The tool logs arbitrage windows in real-time:

```
🚨 Arbitrage window OPENED: btc-up-15min-1234 (total: 0.98, edge: 200bps)
📊 Arbitrage window CLOSED: btc-up-15min-1234 (duration: 1250ms, edge: 200bps, max_size: $150)
```

Data is saved to SQLite with the following schema:

```sql
CREATE TABLE arb_windows (
    market_slug TEXT,
    condition_id TEXT,
    open_time TEXT,
    close_time TEXT,
    duration_ms INTEGER,
    open_yes_ask TEXT,
    open_no_ask TEXT,
    open_total TEXT,
    min_total TEXT,          -- Best spread during window
    min_total_time TEXT,
    edge_bps INTEGER,        -- Profit in basis points
    yes_depth TEXT,          -- Available liquidity
    no_depth TEXT,
    max_executable TEXT      -- Max profitable trade size
);
```

## Analysis Queries

After collecting data, analyze with SQL:

```sql
-- Average window duration by edge size
SELECT 
    CASE 
        WHEN edge_bps < 50 THEN '<0.5%'
        WHEN edge_bps < 100 THEN '0.5-1%'
        ELSE '>1%'
    END as edge_bucket,
    AVG(duration_ms) as avg_duration_ms,
    COUNT(*) as count
FROM arb_windows
GROUP BY edge_bucket;

-- Windows per hour
SELECT 
    strftime('%Y-%m-%d %H:00', open_time) as hour,
    COUNT(*) as windows,
    AVG(edge_bps) as avg_edge
FROM arb_windows
GROUP BY hour
ORDER BY hour;

-- Best opportunities
SELECT market_slug, edge_bps, duration_ms, max_executable
FROM arb_windows
ORDER BY edge_bps DESC
LIMIT 20;
```

## Architecture

```
┌─────────────────┐     ┌─────────────────┐     ┌─────────────────┐
│   Gamma API     │────▶│  Market Scanner │────▶│   Detector      │
│  (Discovery)    │     │  (15-min filter)│     │  (Arb Logic)    │
└─────────────────┘     └─────────────────┘     └────────┬────────┘
                                                         │
┌─────────────────┐     ┌─────────────────┐              │
│   CLOB API      │────▶│  Price Engine   │──────────────┘
│  (Order Books)  │     │  (Polling)      │              │
└─────────────────┘     └─────────────────┘              ▼
                                                ┌─────────────────┐
                                                │    Recorder     │
                                                │   (SQLite)      │
                                                └─────────────────┘
```

## Limitations

- **Monitoring only**: This tool does not execute trades
- **Latency**: HTTP polling adds ~50-200ms latency; WebSocket would be faster
- **No authentication**: Read-only public API access
- **Rate limits**: Respects Polymarket API rate limits

## Future Improvements

- [ ] WebSocket price streaming for lower latency
- [ ] Trade execution via CLOB API (requires API key)
- [ ] Prometheus metrics endpoint
- [ ] Docker deployment
- [ ] Multi-market correlation analysis

## Disclaimer

This tool is for educational and research purposes. Trading on prediction markets involves risk. Always do your own research and understand the risks before trading.

## License

MIT

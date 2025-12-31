#!/usr/bin/env python3
"""
Polymarket Arbitrage Monitor Dashboard
Real-time visualization of market monitoring and arbitrage opportunities
"""

import sqlite3
import subprocess
import re
import json
from datetime import datetime
from flask import Flask, render_template_string, jsonify
from pathlib import Path

app = Flask(__name__)

# Configuration
DB_PATH = "arb_monitor_live.db"
LOG_PATH = "arb_monitor.log"
PID_PATH = "arb_monitor.pid"

DASHBOARD_HTML = """
<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>Polymarket Arbitrage Monitor</title>
    <style>
        * {
            margin: 0;
            padding: 0;
            box-sizing: border-box;
        }

        body {
            font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Oxygen, Ubuntu, sans-serif;
            background: linear-gradient(135deg, #1a1a2e 0%, #16213e 100%);
            color: #eee;
            min-height: 100vh;
            padding: 20px;
        }

        .container {
            max-width: 1400px;
            margin: 0 auto;
        }

        header {
            display: flex;
            justify-content: space-between;
            align-items: center;
            margin-bottom: 30px;
            padding-bottom: 20px;
            border-bottom: 1px solid #333;
        }

        h1 {
            font-size: 28px;
            background: linear-gradient(90deg, #00d4ff, #7b2cbf);
            -webkit-background-clip: text;
            -webkit-text-fill-color: transparent;
        }

        .status-badge {
            display: flex;
            align-items: center;
            gap: 10px;
            padding: 10px 20px;
            border-radius: 25px;
            font-weight: 600;
        }

        .status-badge.running {
            background: rgba(0, 255, 136, 0.2);
            color: #00ff88;
        }

        .status-badge.stopped {
            background: rgba(255, 68, 68, 0.2);
            color: #ff4444;
        }

        .status-dot {
            width: 12px;
            height: 12px;
            border-radius: 50%;
            animation: pulse 2s infinite;
        }

        .status-dot.running {
            background: #00ff88;
        }

        .status-dot.stopped {
            background: #ff4444;
        }

        @keyframes pulse {
            0%, 100% { opacity: 1; }
            50% { opacity: 0.5; }
        }

        .grid {
            display: grid;
            grid-template-columns: repeat(auto-fit, minmax(300px, 1fr));
            gap: 20px;
            margin-bottom: 30px;
        }

        .card {
            background: rgba(255, 255, 255, 0.05);
            border-radius: 16px;
            padding: 24px;
            border: 1px solid rgba(255, 255, 255, 0.1);
        }

        .card h2 {
            font-size: 14px;
            text-transform: uppercase;
            letter-spacing: 1px;
            color: #888;
            margin-bottom: 12px;
        }

        .card .value {
            font-size: 36px;
            font-weight: 700;
        }

        .card .value.green { color: #00ff88; }
        .card .value.blue { color: #00d4ff; }
        .card .value.purple { color: #7b2cbf; }
        .card .value.orange { color: #ff9500; }

        .card .subtitle {
            font-size: 14px;
            color: #666;
            margin-top: 8px;
        }

        .section {
            background: rgba(255, 255, 255, 0.05);
            border-radius: 16px;
            padding: 24px;
            margin-bottom: 20px;
            border: 1px solid rgba(255, 255, 255, 0.1);
        }

        .section h2 {
            font-size: 18px;
            margin-bottom: 20px;
            display: flex;
            align-items: center;
            gap: 10px;
        }

        table {
            width: 100%;
            border-collapse: collapse;
        }

        th, td {
            padding: 12px;
            text-align: left;
            border-bottom: 1px solid rgba(255, 255, 255, 0.1);
        }

        th {
            color: #888;
            font-weight: 500;
            font-size: 12px;
            text-transform: uppercase;
            letter-spacing: 1px;
        }

        tr:hover {
            background: rgba(255, 255, 255, 0.05);
        }

        .edge-positive {
            color: #00ff88;
            font-weight: 600;
        }

        .edge-negative {
            color: #ff6b6b;
        }

        .edge-neutral {
            color: #ffd93d;
        }

        .live-feed {
            max-height: 400px;
            overflow-y: auto;
            font-family: 'Monaco', 'Menlo', monospace;
            font-size: 12px;
            background: rgba(0, 0, 0, 0.3);
            border-radius: 8px;
            padding: 16px;
        }

        .live-feed .entry {
            padding: 6px 0;
            border-bottom: 1px solid rgba(255, 255, 255, 0.05);
            display: flex;
            gap: 12px;
        }

        .live-feed .time {
            color: #666;
            flex-shrink: 0;
        }

        .live-feed .market {
            color: #00d4ff;
            flex: 1;
            overflow: hidden;
            text-overflow: ellipsis;
            white-space: nowrap;
        }

        .live-feed .total {
            flex-shrink: 0;
            font-weight: 600;
        }

        .arb-alert {
            background: linear-gradient(90deg, rgba(0, 255, 136, 0.2), rgba(0, 212, 255, 0.1));
            border: 1px solid #00ff88;
            border-radius: 12px;
            padding: 20px;
            margin-bottom: 20px;
            display: none;
        }

        .arb-alert.active {
            display: block;
            animation: glow 1.5s ease-in-out infinite;
        }

        @keyframes glow {
            0%, 100% { box-shadow: 0 0 20px rgba(0, 255, 136, 0.3); }
            50% { box-shadow: 0 0 40px rgba(0, 255, 136, 0.5); }
        }

        .arb-alert h3 {
            color: #00ff88;
            margin-bottom: 10px;
        }

        .refresh-time {
            font-size: 12px;
            color: #666;
        }

        .no-data {
            text-align: center;
            padding: 40px;
            color: #666;
        }

        .progress-bar {
            height: 4px;
            background: rgba(255, 255, 255, 0.1);
            border-radius: 2px;
            overflow: hidden;
            margin-top: 8px;
        }

        .progress-bar .fill {
            height: 100%;
            background: linear-gradient(90deg, #00d4ff, #7b2cbf);
            transition: width 0.3s;
        }
    </style>
</head>
<body>
    <div class="container">
        <header>
            <h1>📊 Polymarket Arbitrage Monitor</h1>
            <div id="status" class="status-badge stopped">
                <span class="status-dot stopped"></span>
                <span>Checking...</span>
            </div>
        </header>

        <div id="arb-alert" class="arb-alert">
            <h3>🚨 Active Arbitrage Window!</h3>
            <p id="arb-alert-text"></p>
        </div>

        <div class="grid">
            <div class="card">
                <h2>Windows Recorded</h2>
                <div class="value blue" id="total-windows">-</div>
                <div class="subtitle">Total arbitrage opportunities detected</div>
            </div>
            <div class="card">
                <h2>Best Edge Seen</h2>
                <div class="value green" id="best-edge">-</div>
                <div class="subtitle">Maximum profit opportunity (bps)</div>
            </div>
            <div class="card">
                <h2>Markets Monitored</h2>
                <div class="value purple" id="market-count">-</div>
                <div class="subtitle">Active binary markets</div>
            </div>
            <div class="card">
                <h2>Uptime</h2>
                <div class="value orange" id="uptime">-</div>
                <div class="subtitle">Monitor running time</div>
            </div>
        </div>

        <div class="section">
            <h2>📈 Recorded Arbitrage Windows</h2>
            <div id="windows-table">
                <div class="no-data">No arbitrage windows recorded yet</div>
            </div>
        </div>

        <div class="section">
            <h2>⚡ Live Near-Arbitrage Feed <span class="refresh-time" id="last-refresh"></span></h2>
            <div class="live-feed" id="live-feed">
                <div class="no-data">Loading...</div>
            </div>
        </div>
    </div>

    <script>
        function updateDashboard() {
            fetch('/api/status')
                .then(r => r.json())
                .then(data => {
                    // Update status badge
                    const statusEl = document.getElementById('status');
                    const dotEl = statusEl.querySelector('.status-dot');
                    if (data.running) {
                        statusEl.className = 'status-badge running';
                        dotEl.className = 'status-dot running';
                        statusEl.querySelector('span:last-child').textContent = 'Running (PID ' + data.pid + ')';
                    } else {
                        statusEl.className = 'status-badge stopped';
                        dotEl.className = 'status-dot stopped';
                        statusEl.querySelector('span:last-child').textContent = 'Stopped';
                    }

                    // Update stats
                    document.getElementById('total-windows').textContent = data.total_windows;
                    document.getElementById('best-edge').textContent = data.best_edge + ' bps';
                    document.getElementById('market-count').textContent = data.market_count;
                    document.getElementById('uptime').textContent = data.uptime;

                    // Update windows table
                    const tableContainer = document.getElementById('windows-table');
                    if (data.windows && data.windows.length > 0) {
                        let html = '<table><thead><tr><th>Market</th><th>Duration</th><th>Entry Total</th><th>Best Total</th><th>Edge</th><th>Time</th></tr></thead><tbody>';
                        data.windows.forEach(w => {
                            const edgeClass = w.edge_bps > 0 ? 'edge-positive' : 'edge-neutral';
                            html += '<tr>';
                            html += '<td>' + w.slug + '</td>';
                            html += '<td>' + (w.duration_ms ? w.duration_ms + 'ms' : 'Open') + '</td>';
                            html += '<td>$' + w.open_total + '</td>';
                            html += '<td>$' + w.min_total + '</td>';
                            html += '<td class="' + edgeClass + '">' + w.edge_bps + ' bps</td>';
                            html += '<td>' + w.open_time + '</td>';
                            html += '</tr>';
                        });
                        html += '</tbody></table>';
                        tableContainer.innerHTML = html;
                    } else {
                        tableContainer.innerHTML = '<div class="no-data">No arbitrage windows recorded yet. Waiting for opportunities...</div>';
                    }

                    // Update live feed
                    const feedEl = document.getElementById('live-feed');
                    if (data.recent_prices && data.recent_prices.length > 0) {
                        let html = '';
                        data.recent_prices.forEach(p => {
                            const totalClass = p.total < 1.0 ? 'edge-positive' : (p.total < 1.005 ? 'edge-neutral' : 'edge-negative');
                            html += '<div class="entry">';
                            html += '<span class="time">' + p.time + '</span>';
                            html += '<span class="market">' + p.slug + '</span>';
                            html += '<span class="total ' + totalClass + '">$' + p.total.toFixed(4) + '</span>';
                            html += '</div>';
                        });
                        feedEl.innerHTML = html;
                    }

                    // Check for active arb
                    const alertEl = document.getElementById('arb-alert');
                    if (data.open_windows > 0) {
                        alertEl.className = 'arb-alert active';
                        document.getElementById('arb-alert-text').textContent =
                            data.open_windows + ' window(s) currently open!';
                    } else {
                        alertEl.className = 'arb-alert';
                    }

                    document.getElementById('last-refresh').textContent =
                        'Last updated: ' + new Date().toLocaleTimeString();
                })
                .catch(err => console.error('Error:', err));
        }

        // Initial load and auto-refresh every 2 seconds
        updateDashboard();
        setInterval(updateDashboard, 2000);
    </script>
</body>
</html>
"""

def get_bot_status():
    """Check if the bot is running"""
    try:
        pid_file = Path(PID_PATH)
        if not pid_file.exists():
            return False, None

        pid = int(pid_file.read_text().strip())
        # Check if process is running
        result = subprocess.run(['ps', '-p', str(pid)], capture_output=True)
        return result.returncode == 0, pid
    except:
        return False, None

def get_db_stats():
    """Get statistics from the database"""
    try:
        conn = sqlite3.connect(DB_PATH)
        cursor = conn.cursor()

        # Total windows
        cursor.execute("SELECT COUNT(*) FROM arb_windows")
        total_windows = cursor.fetchone()[0]

        # Get recent windows
        cursor.execute("""
            SELECT market_slug, duration_ms, open_total, min_total, edge_bps,
                   datetime(open_time) as open_time
            FROM arb_windows
            ORDER BY open_time DESC
            LIMIT 20
        """)
        windows = []
        for row in cursor.fetchall():
            windows.append({
                'slug': row[0][:40] + ('...' if len(row[0]) > 40 else ''),
                'duration_ms': row[1],
                'open_total': row[2],
                'min_total': row[3],
                'edge_bps': row[4] or 0,
                'open_time': row[5][:19] if row[5] else ''
            })

        conn.close()
        return total_windows, windows
    except Exception as e:
        print(f"DB Error: {e}")
        return 0, []

def parse_log_entries():
    """Parse recent log entries for live feed"""
    try:
        # Get last 100 lines of log
        result = subprocess.run(
            ['tail', '-100', LOG_PATH],
            capture_output=True, text=True
        )

        entries = []
        best_edge = -10000
        market_count = 0
        open_windows = 0
        start_time = None

        for line in result.stdout.split('\n'):
            # Parse near-arbitrage entries
            if 'Near-arbitrage' in line or 'OPENED' in line or 'CLOSED' in line:
                # Extract slug
                slug_match = re.search(r'slug[^\w]+([\w-]+)', line)
                total_match = re.search(r'total[^\d]+([\d.]+)', line)
                time_match = re.search(r'(\d{2}:\d{2}:\d{2})', line)

                if slug_match and total_match:
                    total = float(total_match.group(1))
                    edge = int((1.0 - total) * 10000)
                    if edge > best_edge:
                        best_edge = edge

                    entries.append({
                        'time': time_match.group(1) if time_match else '',
                        'slug': slug_match.group(1)[:35],
                        'total': total
                    })

            # Parse market count
            if 'Monitoring' in line and 'markets' in line:
                count_match = re.search(r'Monitoring (\d+) markets', line)
                if count_match:
                    market_count = int(count_match.group(1))

            # Parse open windows
            if 'current open:' in line:
                open_match = re.search(r'current open: (\d+)', line)
                if open_match:
                    open_windows = int(open_match.group(1))

            # Get start time
            if 'Polymarket Arbitrage Monitor starting' in line:
                time_match = re.search(r'(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})', line)
                if time_match:
                    start_time = time_match.group(1)

        # Calculate uptime
        uptime = "Unknown"
        if start_time:
            try:
                start = datetime.fromisoformat(start_time.replace('Z', '+00:00'))
                delta = datetime.now(start.tzinfo) - start
                hours = int(delta.total_seconds() // 3600)
                minutes = int((delta.total_seconds() % 3600) // 60)
                uptime = f"{hours}h {minutes}m"
            except:
                pass

        return entries[-30:], best_edge, market_count, open_windows, uptime
    except Exception as e:
        print(f"Log Error: {e}")
        return [], 0, 0, 0, "Unknown"

@app.route('/')
def dashboard():
    return render_template_string(DASHBOARD_HTML)

@app.route('/api/status')
def api_status():
    running, pid = get_bot_status()
    total_windows, windows = get_db_stats()
    recent_prices, best_edge, market_count, open_windows, uptime = parse_log_entries()

    return jsonify({
        'running': running,
        'pid': pid,
        'total_windows': total_windows,
        'windows': windows,
        'recent_prices': recent_prices,
        'best_edge': best_edge,
        'market_count': market_count,
        'open_windows': open_windows,
        'uptime': uptime
    })

if __name__ == '__main__':
    print("\n" + "="*50)
    print("  Polymarket Arbitrage Monitor Dashboard")
    print("="*50)
    print("\n  Open in browser: http://localhost:5050\n")
    print("="*50 + "\n")
    app.run(host='0.0.0.0', port=5050, debug=False)

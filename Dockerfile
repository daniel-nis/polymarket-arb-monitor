# Build stage
FROM rust:1.75-bookworm AS builder

WORKDIR /app

# Install build dependencies for SQLite bundled
RUN apt-get update && apt-get install -y \
    pkg-config \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*

# Copy manifests first for dependency caching
COPY Cargo.toml Cargo.lock ./

# Create dummy src to build dependencies
RUN mkdir src && echo "fn main() {}" > src/main.rs

# Build dependencies only (this layer gets cached)
RUN cargo build --release && rm -rf src target/release/deps/arb_monitor*

# Copy actual source code
COPY src ./src

# Build the real application
RUN cargo build --release

# Runtime stage
FROM debian:bookworm-slim

WORKDIR /app

# Install runtime dependencies
RUN apt-get update && apt-get install -y \
    ca-certificates \
    libssl3 \
    && rm -rf /var/lib/apt/lists/*

# Copy the binary from builder
COPY --from=builder /app/target/release/arb-monitor /usr/local/bin/arb-monitor

# Create data directory for SQLite
RUN mkdir -p /app/data

ENTRYPOINT ["arb-monitor"]

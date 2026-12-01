#!/usr/bin/env bash
# Simple profile benchmark runner — no temp files
set -euo pipefail

PRSYNC=/tmp/prsync-target/debug/prsync
DATA_SIZE=64M
PORT_BASE=19331

run_pair() {
    local label="$1" port="$2" server_args="$3" client_args="$4"
    echo "── [$label] ────"

    # Start server in background
    timeout 60 $PRSYNC --bench-server --port "$port" --bench-size "$DATA_SIZE" \
        $server_args /dev/null /dev/null 2>&1 &
    local pid=$!

    # Wait for server to be ready
    sleep 3

    # Run client
    timeout 30 $PRSYNC --bench-client 127.0.0.1 --port "$port" \
        $client_args /dev/null /dev/null 2>&1 || echo "  ❌ CLIENT FAILED"

    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    echo ""
}

echo "═══════════════════════════════════════════════════"
echo "  prsync benchmarks — $(date -u '+%Y-%m-%d %H:%M UTC')"
echo "  Data: $DATA_SIZE"
echo "═══════════════════════════════════════════════════"
echo ""

# Section 1: QUIC presets
echo "=== 1. QUIC PRESETS ==="
run_pair "QUIC fast"     $((PORT_BASE+0)) "--quic --quic-preset fast"     "--quic --quic-preset fast"
run_pair "QUIC gigabit"  $((PORT_BASE+1)) "--quic --quic-preset gigabit" "--quic --quic-preset gigabit"
run_pair "QUIC internet" $((PORT_BASE+2)) "--quic --quic-preset internet" "--quic --quic-preset internet"

# Section 2: Global profiles
echo "=== 2. GLOBAL PROFILES ==="
run_pair "Profile lan"       $((PORT_BASE+10)) "--profile lan"       "--profile lan"
run_pair "Profile internet"  $((PORT_BASE+11)) "--profile internet"  "--profile internet"
run_pair "Profile lossy"     $((PORT_BASE+12)) "--profile lossy"     "--profile lossy"

# Section 3: Transport comparison
echo "=== 3. TRANSPORT ==="
run_pair "Plain TCP"  $((PORT_BASE+20)) "" ""
run_pair "TLS"        $((PORT_BASE+21)) "--tls" "--tls"
run_pair "QUIC fast"  $((PORT_BASE+22)) "--quic" "--quic"

echo "=== done ==="

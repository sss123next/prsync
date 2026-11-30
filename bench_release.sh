#!/usr/bin/env bash
# Release-mode benchmark: all profiles, all transports
# Run: nix develop --command bash bench_release.sh
# IMPORTANT: --bench-client HOST must come BEFORE other flags due to clap parsing

set -eu

PRSYNC="/tmp/prsync-target/release/prsync"
SIZE="64M"
PORT_BASE=8800
TMPDIR="${TMPDIR:-/tmp}"
export TMPDIR

if [ ! -f "$PRSYNC" ]; then
    echo "Build release first: cargo build --release"
    exit 1
fi

echo "══════════════════════════════════════════════"
echo "  prsync release benchmarks ($SIZE loopback)"
echo "══════════════════════════════════════════════"
echo ""

run_pair() {
    local label="$1"
    local server_flags="$2"
    local client_flags="$3"
    local port=$PORT_BASE
    PORT_BASE=$((PORT_BASE + 1))

    # Start server
    $PRSYNC $server_flags --bench-server --port $port --bench-size $SIZE /tmp/_s /tmp/_d > /tmp/bench_server_${port}.log 2>&1 &
    local srv_pid=$!
    sleep 0.3

    # Run client - note: --bench-client HOST must come before other flags
    echo "--- $label ---"
    $PRSYNC $client_flags --port $port --bench-client 127.0.0.1 /tmp/_c /tmp/_x 2>&1 | \
        grep -E "Throughput|Transfer time|File size|Chunks|Data (sent|received)"

    kill $srv_pid 2>/dev/null
    wait $srv_pid 2>/dev/null || true
    sleep 0.2
}

# ── Global profiles ─────────────────────────────
run_pair "LAN (TCP, no compress)"   "--profile lan"   "--profile lan"
run_pair "Internet (TCP, lz4)"      "--profile internet" "--profile internet"
run_pair "Lossy (QUIC, lz4)"        "--profile lossy"  "--profile lossy"

# ── Transport comparison (no profile override) ──
run_pair "Plain TCP"    ""   ""
run_pair "TLS"          "--tls"   "--tls"

# QUIC needs careful handling
echo "--- QUIC fast ---"
$PRSYNC --quic --quic-preset fast --bench-server --port 8810 --bench-size $SIZE /tmp/_s /tmp/_d > /tmp/bench_server_8810.log 2>&1 &
SRV=$!; sleep 0.3
$PRSYNC --quic --quic-preset fast --port 8810 --bench-client 127.0.0.1 /tmp/_c /tmp/_x 2>&1 | grep -E "Throughput|Transfer time|File size|Chunks|Data"
kill $SRV 2>/dev/null; wait $SRV 2>/dev/null || true; sleep 0.2

echo "--- QUIC gigabit ---"
$PRSYNC --quic --quic-preset gigabit --bench-server --port 8811 --bench-size $SIZE /tmp/_s /tmp/_d > /tmp/bench_server_8811.log 2>&1 &
SRV=$!; sleep 0.3
$PRSYNC --quic --quic-preset gigabit --port 8811 --bench-client 127.0.0.1 /tmp/_c /tmp/_x 2>&1 | grep -E "Throughput|Transfer time|File size|Chunks|Data"
kill $SRV 2>/dev/null; wait $SRV 2>/dev/null || true; sleep 0.2

echo "--- QUIC internet ---"
$PRSYNC --quic --quic-preset internet --bench-server --port 8812 --bench-size $SIZE /tmp/_s /tmp/_d > /tmp/bench_server_8812.log 2>&1 &
SRV=$!; sleep 0.3
$PRSYNC --quic --quic-preset internet --port 8812 --bench-client 127.0.0.1 /tmp/_c /tmp/_x 2>&1 | grep -E "Throughput|Transfer time|File size|Chunks|Data"
kill $SRV 2>/dev/null; wait $SRV 2>/dev/null || true; sleep 0.2

echo ""
echo "══════════════════════════════════════════════"
echo "  Done."

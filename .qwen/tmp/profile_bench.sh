#!/usr/bin/env bash
# Profile benchmark runner — measures throughput for all QUIC presets and global profiles
set -euo pipefail

PRSYNC=/tmp/prsync-target/debug/prsync
DATA_SIZE=256M   # 256 MiB per transfer
WARMUP_SEC=2     # wait for server to be ready
PORT_BASE=18931

echo "═══════════════════════════════════════════════════════════════"
echo "  prsync Profile Benchmarks — $(date -u '+%Y-%m-%d %H:%M UTC')"
echo "  Binary: $PRSYNC"
echo "  Data:   $DATA_SIZE per transfer"
echo "═══════════════════════════════════════════════════════════════"
echo ""

run_pair() {
    local label="$1" port="$2" server_args="$3" client_args="$4"
    echo "── [$label] ──────────────────────────────────────"

    # Start server in background, capture both stdout and stderr
    timeout 30 $PRSYNC --bench-server --port "$port" --bench-size "$DATA_SIZE" \
        $server_args /dev/null /dev/null 2>&1 &
    local server_pid=$!
    sleep "$WARMUP_SEC"

    # Run client, capture output
    local client_out
    client_out=$(timeout 30 $PRSYNC --bench-client 127.0.0.1 --port "$port" \
        $client_args /dev/null /dev/null 2>&1) || {
        local ec=$?
        echo "  ❌ FAILED (exit code $ec)"
        echo "$client_out" | head -5
        kill "$server_pid" 2>/dev/null || true
        wait "$server_pid" 2>/dev/null || true
        return
    }

    # Kill server
    kill "$server_pid" 2>/dev/null || true
    wait "$server_pid" 2>/dev/null || true

    # Extract throughput from client output
    echo "$client_out" | grep -E "Throughput|File size|Transfer time|Chunks|Data sent|Compression" | sed 's/^/  /'
    echo ""
}

# ═══════════════════════════════════════════════════════════════
# 1. QUIC PRESETS — all with --quic, varying --quic-preset
# ═══════════════════════════════════════════════════════════════
echo "═══════════════ 1. QUIC PRESETS ═══════════════════"
echo ""

run_pair "QUIC fast    (default)"   $((PORT_BASE + 0)) \
    "--quic --quic-preset fast" \
    "--quic --quic-preset fast"

run_pair "QUIC gigabit"             $((PORT_BASE + 1)) \
    "--quic --quic-preset gigabit" \
    "--quic --quic-preset gigabit"

run_pair "QUIC internet"            $((PORT_BASE + 2)) \
    "--quic --quic-preset internet" \
    "--quic --quic-preset internet"

# ═══════════════════════════════════════════════════════════════
# 2. QUIC — individual overrides
# ═══════════════════════════════════════════════════════════════
echo "═══════════ 2. QUIC — individual overrides ═══════════"
echo ""

run_pair "QUIC jumbo MTU (custom)"  $((PORT_BASE + 3)) \
    "--quic --quic-mtu 65535 --quic-stream-window 64M --quic-conn-window 256M" \
    "--quic --quic-mtu 65535 --quic-stream-window 64M --quic-conn-window 256M"

# ═══════════════════════════════════════════════════════════════
# 3. GLOBAL PROFILES
# ═══════════════════════════════════════════════════════════════
echo "═══════════════ 3. GLOBAL PROFILES ═════════════════"
echo ""

run_pair "Profile: lan    (TCP)"    $((PORT_BASE + 10)) \
    "--profile lan" \
    "--profile lan"

run_pair "Profile: internet (TCP+Zstd)" $((PORT_BASE + 11)) \
    "--profile internet" \
    "--profile internet"

run_pair "Profile: lossy  (QUIC+Zstd)" $((PORT_BASE + 12)) \
    "--profile lossy" \
    "--profile lossy"

# ═══════════════════════════════════════════════════════════════
# 4. TRANSPORT COMPARISON (baseline — TCP vs TLS vs QUIC)
# ═══════════════════════════════════════════════════════════════
echo "═══════════ 4. TRANSPORT COMPARISON ════════════════"
echo ""

run_pair "Plain TCP (default)"      $((PORT_BASE + 20)) \
    "" \
    ""

run_pair "TLS over TCP"             $((PORT_BASE + 21)) \
    "--tls" \
    "--tls"

run_pair "QUIC (fast preset)"       $((PORT_BASE + 22)) \
    "--quic" \
    "--quic"

# ═══════════════════════════════════════════════════════════════
# 5. PROFILE × TRANSPORT
# ═══════════════════════════════════════════════════════════════
echo "═══════════ 5. PROFILE × TRANSPORT ════════════════"
echo ""

run_pair "lan+QUIC (fast)"          $((PORT_BASE + 30)) \
    "--profile lan --quic --quic-preset fast" \
    "--profile lan --quic --quic-preset fast"

run_pair "internet+QUIC (internet)" $((PORT_BASE + 31)) \
    "--profile internet --quic --quic-preset internet" \
    "--profile internet --quic --quic-preset internet"

echo "═══════════════════════════════════════════════════════════════"
echo "  Benchmarks complete."
echo "═══════════════════════════════════════════════════════════════"

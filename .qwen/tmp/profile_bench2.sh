#!/usr/bin/env bash
# Profile benchmark runner v2 — measures throughput for all QUIC presets and global profiles
set -euo pipefail

PRSYNC=/tmp/prsync-target/debug/prsync
DATA_SIZE=64M     # 64 MiB per transfer
PORT_BASE=19131

echo "═══════════════════════════════════════════════════════════════"
echo "  prsync Profile Benchmarks — $(date -u '+%Y-%m-%d %H:%M UTC')"
echo "  Binary: $PRSYNC"
echo "  Data:   $DATA_SIZE per transfer"
echo "═══════════════════════════════════════════════════════════════"
echo ""

run_pair() {
    local label="$1" port="$2" server_args="$3" client_args="$4"
    echo "── [$label] ──────────────────────────────────────"

    # Temp files for output
    local srv_out=$(mktemp /tmp/prsync_bench_srv.XXXXXX)
    local cli_out=$(mktemp /tmp/prsync_bench_cli.XXXXXX)

    # Start server in background
    timeout 60 $PRSYNC --bench-server --port "$port" --bench-size "$DATA_SIZE" \
        $server_args /dev/null /dev/null >"$srv_out" 2>&1 &
    local server_pid=$!

    # Wait for server to be ready (poll for "waiting for client")
    local waited=0
    while [ $waited -lt 15 ]; do
        if grep -q "waiting for client" "$srv_out" 2>/dev/null; then
            break
        fi
        sleep 0.5
        waited=$((waited + 1))
    done

    if [ $waited -ge 15 ]; then
        echo "  ❌ Server didn't become ready within 7.5s"
        kill "$server_pid" 2>/dev/null || true
        wait "$server_pid" 2>/dev/null || true
        cat "$srv_out" | tail -5
        rm -f "$srv_out" "$cli_out"
        echo ""
        return
    fi

    # Run client
    timeout 30 $PRSYNC --bench-client 127.0.0.1 --port "$port" \
        $client_args /dev/null /dev/null >"$cli_out" 2>&1 || {
        local ec=$?
        echo "  ❌ Client failed (exit code $ec)"
        cat "$cli_out" | tail -5
        kill "$server_pid" 2>/dev/null || true
        wait "$server_pid" 2>/dev/null || true
        rm -f "$srv_out" "$cli_out"
        echo ""
        return
    }

    # Kill server
    kill "$server_pid" 2>/dev/null || true
    wait "$server_pid" 2>/dev/null || true

    # Extract metrics from client output
    echo "$cli_out" | grep -E "Throughput|File size|Transfer time|Chunks|Data sent|Compression|transport" | sed 's/^/  /'

    rm -f "$srv_out" "$cli_out"
    echo ""
}

# ═══════════════════════════════════════════════════════════════
# 1. QUIC PRESETS
# ═══════════════════════════════════════════════════════════════
echo "═══════════════ 1. QUIC PRESETS ═══════════════════"
echo ""

run_pair "QUIC fast (default)"      $((PORT_BASE + 0)) \
    "--quic --quic-preset fast" \
    "--quic --quic-preset fast"

run_pair "QUIC gigabit"             $((PORT_BASE + 1)) \
    "--quic --quic-preset gigabit" \
    "--quic --quic-preset gigabit"

run_pair "QUIC internet"            $((PORT_BASE + 2)) \
    "--quic --quic-preset internet" \
    "--quic --quic-preset internet"

# ═══════════════════════════════════════════════════════════════
# 2. GLOBAL PROFILES
# ═══════════════════════════════════════════════════════════════
echo "═══════════════ 2. GLOBAL PROFILES ═════════════════"
echo ""

run_pair "Profile: lan (TCP)"       $((PORT_BASE + 10)) \
    "--profile lan" \
    "--profile lan"

run_pair "Profile: internet (TCP+Zstd)" $((PORT_BASE + 11)) \
    "--profile internet" \
    "--profile internet"

run_pair "Profile: lossy (QUIC+Zstd)" $((PORT_BASE + 12)) \
    "--profile lossy" \
    "--profile lossy"

# ═══════════════════════════════════════════════════════════════
# 3. TRANSPORT COMPARISON
# ═══════════════════════════════════════════════════════════════
echo "═══════════════ 3. TRANSPORT COMPARISON ═════════════"
echo ""

run_pair "Plain TCP"                $((PORT_BASE + 20)) \
    "" \
    ""

run_pair "TLS over TCP"             $((PORT_BASE + 21)) \
    "--tls" \
    "--tls"

run_pair "QUIC (fast preset)"       $((PORT_BASE + 22)) \
    "--quic" \
    "--quic"

# ═══════════════════════════════════════════════════════════════
# 4. INDIVIDUAL OVERRIDES
# ═══════════════════════════════════════════════════════════════
echo "═══════════ 4. INDIVIDUAL OVERRIDES ═══════════════"
echo ""

run_pair "QUIC jumbo MTU (custom windows)" $((PORT_BASE + 30)) \
    "--quic --quic-mtu 65535 --quic-stream-window 64M --quic-conn-window 256M" \
    "--quic --quic-mtu 65535 --quic-stream-window 64M --quic-conn-window 256M"

echo "═══════════════════════════════════════════════════════════════"
echo "  Benchmarks complete."
echo "═══════════════════════════════════════════════════════════════"

# Prsync — Nix flake: Rust nightly + dev tools + system libs for 10G+ file sync
{
  description = "prsync — high-performance rsync-compatible file synchronizer";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    { self, nixpkgs, flake-utils, rust-overlay }:
    flake-utils.lib.eachDefaultSystem (system:
    let
      pkgs = import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
      };

      # ── Rust toolchain ──────────────────────────────────────────
      # Nightly for maximum SIMD (portable_simd, std::simd),
      # AVX2/SSE4.2 codegen, and cutting-edge LLVM passes.
      rustNightly = pkgs.rust-bin.selectLatestNightlyWith (t:
        t.default.override {
          targets = [ "x86_64-unknown-linux-gnu" ];
          extensions = [
            "rust-src"
            "rust-analyzer"
            "clippy"
            "rustfmt"
            "llvm-tools"
          ];
        }
      );

      # Stable toolchain for CI / minimal rebuilds
      rustStable = pkgs.rust-bin.stable.latest.default.override {
        targets = [ "x86_64-unknown-linux-gnu" ];
        extensions = [ "rust-src" "clippy" "rustfmt" ];
      };

      # ── System libraries ───────────────────────────────────────
      buildDeps = with pkgs; [
        openssl           # ring / rustls
        aws-lc            # system AWS-LC for aws-lc-sys (nixpkgs sets AWS_LC_SYS_USE_SYSTEM=1)
        pkg-config        # probe system libs
        zstd              # libzstd (for cargo build if linking dynamically)
        lz4               # liblz4
        zlib              # flate2 / compat
        liburing          # io_uring headers (tokio-uring build)
        stdenv.cc.cc.lib  # libstdc++ (some -sys crates need it)
      ];

      # ── Development tools ──────────────────────────────────────
      devTools = with pkgs; [
        rustNightly
        cargo-audit
        cargo-llvm-cov
        cargo-fuzz
        cargo-flamegraph
        cargo-deny
        hyperfine
        flamegraph
        linuxPackages.perf
        valgrind
        heaptrack
        iperf3
        ethtool
        bandwhich
        nil
        nixpkgs-fmt
      ];

      # Minimal toolset for CI
      ciTools = with pkgs; [ rustStable cargo-audit cargo-deny ];

      # ── Shell hook (common) ────────────────────────────────────
      setupHook = ''
        echo ""
        echo "╔══════════════════════════════════════════════╗"
        echo "║  prsync — dev environment                    ║"
        echo "║  Rust: $(rustc --version 2>/dev/null)        ║"
        echo "╚══════════════════════════════════════════════╝"
        echo ""
        export RUSTFLAGS="-C target-cpu=native"
        export CARGO_INCREMENTAL=1
        echo "✓ RUSTFLAGS = $RUSTFLAGS"
        echo "✓ CARGO_INCREMENTAL = 1"
        echo ""
      '';

    in {
      # ── Installable package (nix profile add .) ───────────────
      packages.default = let
        # Rust platform backed by the nightly toolchain
        rustPlatform = pkgs.makeRustPlatform {
          rustc = rustNightly;
          cargo = rustNightly;
        };
      in
      rustPlatform.buildRustPackage {
        pname = "prsync";
        version = "0.1.0";
        src = ./.;
        cargoLock.lockFile = ./Cargo.lock;

        buildInputs = buildDeps;
        nativeBuildInputs = [ pkgs.pkg-config ];

        # Several crates (ring, zstd-sys, aws-lc-sys) need libstdc++
        NIX_CFLAGS_LINK = "-L${pkgs.stdenv.cc.cc.lib}/lib";

        meta = with pkgs.lib; {
          description = "High-performance rsync-compatible file synchronizer";
          homepage = "https://github.com/russellromney/prsync";
          license = licenses.gpl3Only;
          mainProgram = "prsync";
          platforms = platforms.linux;
        };
      };

      devShells.default = pkgs.mkShell {
        name = "prsync-dev";
        buildInputs = buildDeps;
        nativeBuildInputs = devTools;
        RUST_BACKTRACE = 1;
        shellHook = setupHook + ''
          alias prsync-debug="cargo build && time ./target/debug/prsync"
          alias prsync-release="cargo build --release && time ./target/release/prsync"
          echo "✓ Aliases: prsync-debug, prsync-release"
          echo "→ cargo build"
        '';
      };

      devShells.ci = pkgs.mkShell {
        name = "prsync-ci";
        buildInputs = buildDeps;
        nativeBuildInputs = ciTools;
        shellHook = setupHook + ''
          echo "CI mode: stable Rust toolchain"
        '';
      };

      devShells.minimal = pkgs.mkShell {
        name = "prsync-minimal";
        buildInputs = buildDeps;
        nativeBuildInputs = [ rustNightly ];
        shellHook = "echo 'minimal: ${pkgs.lib.getName rustNightly}'";
      };

      formatter = pkgs.nixpkgs-fmt;
    });
}

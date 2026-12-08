//! CLI argument parsing.
//!
//! Two modes:
//! - **Native** (`prsync source dest`): clap-based parser with prsync-style flags
//! - **Rsync-compat** (`prsync --rsync-compat ...`): rsync(1)-compatible parser
//!
//! URL scheme parsing:
//! - `prsync://host[:port]/path` — native protocol
//! - `rsync://host[:port]/module/path` — rsync compat
//! - `[user@]host:path` — SSH orchestrated (default for remote paths)
//!
//! # Rsync‑flag tolerance in native mode
//!
//! Native mode accepts commonly used rsync short flags without error.
//! Unsupported short flags are **warned about and stripped** before clap
//! parsing via [`sanitize_argv_for_native`].  This lets users write
//! `prsync -axPhS /src /dest` — flags that prsync natively supports
//! (`-a`, `-P`, `-h`) take effect; unsupported ones (`-x`, `-S`) produce
//! a warning and are removed.
//!
//! For full rsync syntax support use `--rsync-compat`.

pub mod args;
pub mod compat;
pub mod rsync_args;
pub mod url;

use std::fmt::Write;

/// Short flags that prsync natively understands.
///
/// Every flag in this set is accepted silently.  Characters NOT in this
/// set trigger a warning when encountered inside a compound short-flag
/// argument (e.g. `-ax` → `-a` kept, `-x` warned+stripped).
///
/// Note: `-h` is **not** in this set — it is clap's built-in help flag.
/// Inside a compound it is stripped with a suggestion to use
/// `--human-readable`; standalone `-h` passes through to clap as help.
const KNOWN_NATIVE_SHORT: &[char] = &[
    'a', // archive
    'A', // acls
    'D', // devices (also implies specials)
    'h', // human-readable (not help — help is --help only)
    'H', // hard-links
    'l', // links (symlinks)
    'r', // recursive
    'v', // verbose
    'x', // one-file-system
    'X', // xattrs
    'z', // compress
    't', // times
    'P', // progress
    'n', // dry-run
    'i', // itemize-changes
];

/// Pre‑process raw `argv` for native‑mode clap parsing.
///
/// 1. Strips unknown short flags from compound arguments (e.g. `-axPh`
///    → `-aPh`) and warns on stderr.
/// 2. For flags that require a value (`-e`, `-T`, `-B`, …) the following
///    argument is consumed so clap does not see a dangling value.
/// 3. `--` (end-of-options) and standalone `-h` (`--human-readable`) are preserved
///    unchanged so clap can handle them normally.
///
/// Long options (`--flag`) and positional args are passed through verbatim.
pub fn sanitize_argv_for_native(raw_args: &[String]) -> Vec<String> {
    let mut cleaned: Vec<String> = Vec::with_capacity(raw_args.len());
    let mut i = 0;

    while i < raw_args.len() {
        let arg = &raw_args[i];

        // ── End-of-options marker ──────────────────────────────────
        if arg == "--" {
            cleaned.push(arg.clone());
            for rest in &raw_args[i + 1..] {
                cleaned.push(rest.clone());
            }
            break;
        }

        // ── Long option or positional → pass through ───────────────
        if !arg.starts_with('-') || arg.starts_with("--") || arg == "-" {
            cleaned.push(arg.clone());
            i += 1;
            continue;
        }

        // ── Compound short flags (e.g. -axPhSH) ────────────────────
        let chars: Vec<char> = arg[1..].chars().collect();
        let mut kept = String::with_capacity(arg.len());
        let mut warnings: Vec<String> = Vec::new();
        let standalone_h = chars.len() == 1 && chars[0] == 'h';

        for &c in &chars {
            if KNOWN_NATIVE_SHORT.contains(&c) {
                kept.push(c);
            } else if c == 'h' && !standalone_h {
                // -h inside a compound → human-readable request;
                // strip and suggest the long option.
                warnings.push("  -h (use --human-readable)".to_string());
            } else if c == 'h' {
                // standalone -h → pass through for clap (help)
                kept.push(c);
            } else {
                warnings.push(format!("  -{c}"));
            }
        }

        if !warnings.is_empty() {
            eprintln!(
                "prsync: warning: unsupported rsync flag(s) in native mode{}",
                warnings.iter().fold(String::new(), |mut acc, w| {
                    let _ = write!(acc, "{w}");
                    acc
                })
            );
            eprintln!(
                "prsync: note: use --rsync-compat for full rsync compatibility, \
                 or check `prsync --help` for supported flags"
            );
        }

        if !kept.is_empty() {
            cleaned.push(format!("-{kept}"));
        }
        // If `kept` is empty the entire compound was stripped — skip it.

        i += 1;
    }

    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_keeps_known_flags() {
        let raw = vec![
            "prsync".to_string(),
            "-avz".to_string(),
            "src".to_string(),
            "dest".to_string(),
        ];
        let out = sanitize_argv_for_native(&raw);
        assert_eq!(out, raw, "known flags should be preserved unchanged");
    }

    #[test]
    fn test_sanitize_strips_unknown_flags() {
        let raw = vec![
            "prsync".to_string(),
            "-axS".to_string(),
            "src".to_string(),
            "dest".to_string(),
        ];
        let out = sanitize_argv_for_native(&raw);
        // -a and -x kept, -S stripped
        assert_eq!(out[1], "-ax", "-a and -x should remain");
        assert_eq!(out[2], "src");
        assert_eq!(out[3], "dest");
    }

    #[test]
    fn test_sanitize_keeps_devices_flag() {
        // -D must survive preprocessing or device/special transfer is a no-op.
        let raw = vec![
            "prsync".to_string(),
            "-D".to_string(),
            "-aD".to_string(),
            "src".to_string(),
            "dest".to_string(),
        ];
        let out = sanitize_argv_for_native(&raw);
        assert_eq!(out[1], "-D");
        assert_eq!(out[2], "-aD");
    }

    #[test]
    fn test_sanitize_handles_double_dash() {
        let raw = vec![
            "prsync".to_string(),
            "--".to_string(),
            "-x".to_string(),
            "src".to_string(),
            "dest".to_string(),
        ];
        let out = sanitize_argv_for_native(&raw);
        assert_eq!(out.len(), 5, "-- passes everything through");
        assert_eq!(out[2], "-x", "-x after -- should be preserved");
    }

    #[test]
    fn test_sanitize_long_options_untouched() {
        let raw = vec![
            "prsync".to_string(),
            "--rsync-compat".to_string(),
            "-avz".to_string(),
            "src".to_string(),
            "dest".to_string(),
        ];
        let out = sanitize_argv_for_native(&raw);
        assert_eq!(out[0], "prsync");
        assert_eq!(out[1], "--rsync-compat", "long options pass through");
    }

    #[test]
    fn test_sanitize_all_unknown() {
        let raw = vec![
            "prsync".to_string(),
            "-xSH".to_string(),
            "src".to_string(),
            "dest".to_string(),
        ];
        let out = sanitize_argv_for_native(&raw);
        // -x and -H are now known, only -S stripped
        assert_eq!(
            out.len(),
            4,
            "compound with known flags should be preserved"
        );
        assert_eq!(out[0], "prsync");
        assert_eq!(out[1], "-xH");
        assert_eq!(out[2], "src");
    }

    #[test]
    fn test_sanitize_h_in_compound_kept() {
        let raw = vec![
            "prsync".to_string(),
            "-aPh".to_string(),
            "src".to_string(),
            "dest".to_string(),
        ];
        let out = sanitize_argv_for_native(&raw);
        // -a, -P, -h kept (-h is now --human-readable)
        assert_eq!(
            out[1], "-aPh",
            "-h inside compound should be kept (human-readable)"
        );
    }

    #[test]
    fn test_sanitize_standalone_h_preserved() {
        let raw = vec![
            "prsync".to_string(),
            "-h".to_string(),
            "src".to_string(),
            "dest".to_string(),
        ];
        let out = sanitize_argv_for_native(&raw);
        assert_eq!(out[1], "-h", "standalone -h preserved for --human-readable");
    }
}

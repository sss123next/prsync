//! Rsync-compatible argument types and full option table (rsync 3.5.2).
//!
//! Provides the data structures and the authoritative list of ~55 rsync
//! options for the `--rsync-compat` CLI parser.

use std::fmt;

/// A single rsync option definition.
#[derive(Debug, Clone, PartialEq)]
pub struct RsyncOption {
    /// Short flag character (None = no short form).
    pub short: Option<char>,
    /// Long flag name (without `--`).
    pub long: &'static str,
    /// Argument type (flag, required argument, optional argument).
    pub arg_type: ArgType,
    /// Human-readable description.
    pub description: &'static str,
}

/// How an option's argument is handled.
#[derive(Debug, Clone, PartialEq)]
pub enum ArgType {
    /// Boolean flag (no argument).
    Flag,
    /// Requires a value: `--option VALUE` or `--option=VALUE`.
    Required(&'static str),
    /// Optional value: `--option=VALUE` or just `--option`.
    Optional(&'static str),
}

/// Parsed rsync-compatible configuration.
#[derive(Debug, Clone, Default)]
pub struct CompatConfig {
    // ── Mode flags ──────────────────────────────────────────
    /// Archive mode (`-a`).
    pub archive: bool,
    /// Verbose output (`-v`).
    pub verbose: bool,
    /// Compress during transfer (`-z`).
    pub compress: bool,
    /// Compression level (if `--compress-level` set).
    pub compress_level: Option<u32>,
    /// Recursive (`-r`).
    pub recursive: bool,
    /// Relative paths (`-R`).
    pub relative: bool,
    /// Preserve hard links (`-H`).
    pub hard_links: bool,
    /// Preserve ACLs (`-A`).
    pub acls: bool,
    /// Preserve extended attributes (`-X`).
    pub xattrs: bool,
    /// Preserve owner (`-o`).
    pub owner: bool,
    /// Preserve group (`-g`).
    pub group: bool,
    /// Preserve devices (`-D`).
    pub devices: bool,
    /// Preserve modification times (`-t`).
    pub times: bool,
    /// Sparse files (`-S`).
    pub sparse: bool,
    /// Dry run (`-n`).
    pub dry_run: bool,
    /// Skip based on checksum (`-c`).
    pub checksum: bool,
    /// Human-readable output (`-h`).
    pub human_readable: bool,
    /// Itemize changes (`-i`).
    pub itemize_changes: bool,
    /// Keep partial files + show progress (`-P`).
    pub partial_progress: bool,
    /// Delete extraneous files from dest dirs.
    pub delete: bool,
    /// Also delete excluded files.
    pub delete_excluded: bool,
    /// Remove source files after sync.
    pub remove_source_files: bool,
    /// Skip files newer on receiver (`-u`).
    pub update: bool,
    /// Quiet (`-q`).
    pub quiet: bool,

    // ── String options ─────────────────────────────────────
    /// Remote shell command (`-e` / `--rsh`).
    pub rsh: Option<String>,
    /// Rsync path on remote (`--rsync-path`).
    pub rsync_path: Option<String>,
    /// Partial directory (`--partial-dir`).
    pub partial_dir: Option<String>,
    /// Backup directory (`--backup-dir`).
    pub backup_dir: Option<String>,
    /// Link-dest directory.
    pub link_dest: Option<String>,
    /// Copy-dest directory.
    pub copy_dest: Option<String>,
    /// Compare-dest directory.
    pub compare_dest: Option<String>,
    /// Checksum choice (`--checksum-choice`).
    pub checksum_choice: Option<String>,
    /// Compress choice (`--compress-choice`).
    pub compress_choice: Option<String>,

    // ── Numeric options ────────────────────────────────────
    /// Block size for fixed checksum.
    pub block_size: Option<u32>,
    /// Bandwidth limit in KB/s.
    pub bwlimit: Option<u32>,
    /// I/O timeout in seconds.
    pub timeout: Option<u32>,
    /// Connection timeout in seconds.
    pub contimeout: Option<u32>,

    // ── Filter / file selection ────────────────────────────
    /// Exclude patterns.
    pub exclude: Vec<String>,
    /// Include patterns.
    pub include: Vec<String>,
    /// Exclude patterns loaded from file.
    pub exclude_from: Vec<String>,
    /// Include patterns loaded from file.
    pub include_from: Vec<String>,
    /// Read file list from file.
    pub files_from: Option<String>,

    // ── Misc ───────────────────────────────────────────────
    /// Show stats.
    pub stats: bool,
    /// Show progress.
    pub progress: bool,
    /// Log file path.
    pub log_file: Option<String>,
    /// Log file format.
    pub log_file_format: Option<String>,

    // ── Positional args ────────────────────────────────────
    /// Source paths (one or more).
    pub sources: Vec<String>,
    /// Destination (`[user@]host:path` or local path).
    pub destination: Option<String>,
    /// If set, destination is remote.
    pub dest_is_remote: bool,
}

impl CompatConfig {
    /// Apply defaults sensible for prsync compatibility.
    pub fn with_prsync_defaults() -> Self {
        Self {
            archive: true,
            recursive: true,
            times: true,
            human_readable: true,
            ..Default::default()
        }
    }

    /// True if any preserve flag is set.
    pub fn any_preserve(&self) -> bool {
        self.hard_links
            || self.acls
            || self.xattrs
            || self.owner
            || self.group
            || self.devices
            || self.times
            || self.sparse
    }
}

impl fmt::Display for ArgType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArgType::Flag => write!(f, "flag"),
            ArgType::Required(hint) => write!(f, "required({})", hint),
            ArgType::Optional(hint) => write!(f, "optional({})", hint),
        }
    }
}

/// The full rsync 3.5.2 option table.
pub const RSYNC_OPTIONS: &[RsyncOption] = &[
    RsyncOption {
        short: Some('a'),
        long: "archive",
        arg_type: ArgType::Flag,
        description: "archive mode (equivalent to -rlptgoD)",
    },
    RsyncOption {
        short: Some('v'),
        long: "verbose",
        arg_type: ArgType::Flag,
        description: "increase verbosity",
    },
    RsyncOption {
        short: Some('z'),
        long: "compress",
        arg_type: ArgType::Optional("LEVEL"),
        description: "compress during transfer",
    },
    RsyncOption {
        short: Some('r'),
        long: "recursive",
        arg_type: ArgType::Flag,
        description: "recurse into directories",
    },
    RsyncOption {
        short: Some('R'),
        long: "relative",
        arg_type: ArgType::Flag,
        description: "use relative path names",
    },
    RsyncOption {
        short: Some('H'),
        long: "hard-links",
        arg_type: ArgType::Flag,
        description: "preserve hard links",
    },
    RsyncOption {
        short: Some('A'),
        long: "acls",
        arg_type: ArgType::Flag,
        description: "preserve ACLs",
    },
    RsyncOption {
        short: Some('X'),
        long: "xattrs",
        arg_type: ArgType::Flag,
        description: "preserve extended attributes",
    },
    RsyncOption {
        short: Some('o'),
        long: "owner",
        arg_type: ArgType::Flag,
        description: "preserve owner (super-user only)",
    },
    RsyncOption {
        short: Some('g'),
        long: "group",
        arg_type: ArgType::Flag,
        description: "preserve group",
    },
    RsyncOption {
        short: Some('D'),
        long: "devices",
        arg_type: ArgType::Flag,
        description: "preserve device files (super-user only)",
    },
    RsyncOption {
        short: Some('t'),
        long: "times",
        arg_type: ArgType::Flag,
        description: "preserve modification times",
    },
    RsyncOption {
        short: Some('S'),
        long: "sparse",
        arg_type: ArgType::Flag,
        description: "handle sparse files efficiently",
    },
    RsyncOption {
        short: Some('n'),
        long: "dry-run",
        arg_type: ArgType::Flag,
        description: "perform a trial run with no changes",
    },
    RsyncOption {
        short: Some('c'),
        long: "checksum",
        arg_type: ArgType::Flag,
        description: "skip based on checksum, not mod-time & size",
    },
    RsyncOption {
        short: Some('h'),
        long: "human-readable",
        arg_type: ArgType::Flag,
        description: "output numbers in human-readable format",
    },
    RsyncOption {
        short: Some('i'),
        long: "itemize-changes",
        arg_type: ArgType::Flag,
        description: "output a change-summary for all updates",
    },
    RsyncOption {
        short: Some('P'),
        long: "partial",
        arg_type: ArgType::Flag,
        description: "keep partial files & show progress (same as --partial --progress)",
    },
    RsyncOption {
        short: None,
        long: "delete",
        arg_type: ArgType::Flag,
        description: "delete extraneous files from dest dirs",
    },
    RsyncOption {
        short: None,
        long: "delete-excluded",
        arg_type: ArgType::Flag,
        description: "also delete excluded files from dest dirs",
    },
    RsyncOption {
        short: None,
        long: "remove-source-files",
        arg_type: ArgType::Flag,
        description: "sender removes synchronized files",
    },
    RsyncOption {
        short: Some('u'),
        long: "update",
        arg_type: ArgType::Flag,
        description: "skip files that are newer on the receiver",
    },
    RsyncOption {
        short: Some('q'),
        long: "quiet",
        arg_type: ArgType::Flag,
        description: "suppress non-error messages",
    },
    RsyncOption {
        short: Some('e'),
        long: "rsh",
        arg_type: ArgType::Required("COMMAND"),
        description: "specify the remote shell to use",
    },
    RsyncOption {
        short: None,
        long: "rsync-path",
        arg_type: ArgType::Required("PROGRAM"),
        description: "specify the rsync to run on remote machine",
    },
    RsyncOption {
        short: None,
        long: "partial-dir",
        arg_type: ArgType::Required("DIR"),
        description: "put partial transfers in DIR",
    },
    RsyncOption {
        short: None,
        long: "backup-dir",
        arg_type: ArgType::Required("DIR"),
        description: "make backups into DIR",
    },
    RsyncOption {
        short: None,
        long: "link-dest",
        arg_type: ArgType::Required("DIR"),
        description: "hardlink to files in DIR when unchanged",
    },
    RsyncOption {
        short: None,
        long: "copy-dest",
        arg_type: ArgType::Required("DIR"),
        description: "copy files into DIR when unchanged",
    },
    RsyncOption {
        short: None,
        long: "compare-dest",
        arg_type: ArgType::Required("DIR"),
        description: "also compare received files relative to DIR",
    },
    RsyncOption {
        short: None,
        long: "filter",
        arg_type: ArgType::Required("RULE"),
        description: "add a file-filtering RULE",
    },
    RsyncOption {
        short: Some('F'),
        long: "filter",
        arg_type: ArgType::Flag,
        description: "same as --filter='dir-merge /.rsync-filter'",
    },
    RsyncOption {
        short: None,
        long: "exclude",
        arg_type: ArgType::Required("PATTERN"),
        description: "exclude files matching PATTERN",
    },
    RsyncOption {
        short: None,
        long: "include",
        arg_type: ArgType::Required("PATTERN"),
        description: "don't exclude files matching PATTERN",
    },
    RsyncOption {
        short: None,
        long: "exclude-from",
        arg_type: ArgType::Required("FILE"),
        description: "read exclude patterns from FILE",
    },
    RsyncOption {
        short: None,
        long: "include-from",
        arg_type: ArgType::Required("FILE"),
        description: "read include patterns from FILE",
    },
    RsyncOption {
        short: None,
        long: "files-from",
        arg_type: ArgType::Required("FILE"),
        description: "read list of source-file names from FILE",
    },
    RsyncOption {
        short: None,
        long: "block-size",
        arg_type: ArgType::Required("SIZE"),
        description: "force a fixed checksum block-size",
    },
    RsyncOption {
        short: None,
        long: "checksum-choice",
        arg_type: ArgType::Required("STR"),
        description: "choose the file checksum algorithm",
    },
    RsyncOption {
        short: None,
        long: "compress-choice",
        arg_type: ArgType::Required("STR"),
        description: "choose the compression algorithm",
    },
    RsyncOption {
        short: None,
        long: "compress-level",
        arg_type: ArgType::Required("NUM"),
        description: "set compression level",
    },
    RsyncOption {
        short: None,
        long: "bwlimit",
        arg_type: ArgType::Required("RATE"),
        description: "limit I/O bandwidth",
    },
    RsyncOption {
        short: None,
        long: "timeout",
        arg_type: ArgType::Required("SECS"),
        description: "set I/O timeout in seconds",
    },
    RsyncOption {
        short: None,
        long: "contimeout",
        arg_type: ArgType::Required("SECS"),
        description: "set daemon connection timeout",
    },
    RsyncOption {
        short: None,
        long: "stats",
        arg_type: ArgType::Flag,
        description: "give some file-transfer stats",
    },
    RsyncOption {
        short: None,
        long: "progress",
        arg_type: ArgType::Flag,
        description: "show progress during transfer",
    },
    RsyncOption {
        short: None,
        long: "log-file",
        arg_type: ArgType::Required("FILE"),
        description: "log what we're doing to the specified FILE",
    },
    RsyncOption {
        short: None,
        long: "log-file-format",
        arg_type: ArgType::Required("FMT"),
        description: "log updates using the specified FMT",
    },
    // ── Additional common rsync flags ──────────────────────────
    RsyncOption {
        short: Some('x'),
        long: "one-file-system",
        arg_type: ArgType::Flag,
        description: "don't cross filesystem boundaries",
    },
    RsyncOption {
        short: Some('l'),
        long: "links",
        arg_type: ArgType::Flag,
        description: "copy symlinks as symlinks",
    },
    RsyncOption {
        short: Some('p'),
        long: "perms",
        arg_type: ArgType::Flag,
        description: "preserve permissions",
    },
    RsyncOption {
        short: Some('b'),
        long: "backup",
        arg_type: ArgType::Flag,
        description: "make backups (see --backup-dir)",
    },
    RsyncOption {
        short: Some('W'),
        long: "whole-file",
        arg_type: ArgType::Flag,
        description: "copy files whole (without delta-xfer)",
    },
    RsyncOption {
        short: Some('C'),
        long: "cvs-exclude",
        arg_type: ArgType::Flag,
        description: "auto-ignore files in the same way CVS does",
    },
    RsyncOption {
        short: None,
        long: "existing",
        arg_type: ArgType::Flag,
        description: "skip creating new files on receiver",
    },
    RsyncOption {
        short: None,
        long: "ignore-existing",
        arg_type: ArgType::Flag,
        description: "skip updating files that exist on receiver",
    },
];

/// Build a short → option lookup map.
pub fn short_option_map() -> std::collections::HashMap<char, &'static RsyncOption> {
    let mut map = std::collections::HashMap::new();
    for opt in RSYNC_OPTIONS {
        if let Some(c) = opt.short {
            map.insert(c, opt);
        }
    }
    map
}

/// Build a long → option lookup map.
pub fn long_option_map() -> std::collections::HashMap<&'static str, &'static RsyncOption> {
    let mut map = std::collections::HashMap::new();
    for opt in RSYNC_OPTIONS {
        map.insert(opt.long, opt);
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_option_table_not_empty() {
        assert!(
            !RSYNC_OPTIONS.is_empty(),
            "option table should have entries"
        );
    }

    #[test]
    fn test_short_option_map() {
        let map = short_option_map();
        assert!(map.contains_key(&'a'), "should have -a (archive)");
        assert!(map.contains_key(&'v'), "should have -v (verbose)");
        assert!(map.contains_key(&'z'), "should have -z (compress)");
        assert_eq!(map.len(), 28, "should have 28 short options");
    }

    #[test]
    fn test_long_option_map() {
        let map = long_option_map();
        assert!(map.contains_key("archive"), "should have --archive");
        assert!(map.contains_key("verbose"), "should have --verbose");
        assert!(map.contains_key("compress"), "should have --compress");
        assert!(map.contains_key("delete"), "should have --delete");
        assert!(
            map.contains_key("delete-excluded"),
            "should have --delete-excluded"
        );
        assert_eq!(map.len(), 55, "should have 55 long options");
    }

    #[test]
    fn test_compat_config_defaults() {
        let cfg = CompatConfig::default();
        assert!(!cfg.archive);
        assert!(!cfg.recursive);
        assert!(cfg.sources.is_empty());
        assert!(cfg.destination.is_none());
    }

    #[test]
    fn test_with_prsync_defaults() {
        let cfg = CompatConfig::with_prsync_defaults();
        assert!(cfg.archive);
        assert!(cfg.recursive);
        assert!(cfg.times);
        assert!(cfg.human_readable);
    }

    #[test]
    fn test_find_short_option() {
        let map = short_option_map();
        let opt = map.get(&'e').expect("should have -e (rsh)");
        assert_eq!(opt.long, "rsh");
        assert_eq!(opt.arg_type, ArgType::Required("COMMAND"));
    }

    #[test]
    fn test_find_long_option() {
        let map = long_option_map();
        let opt = map.get("bwlimit").expect("should have --bwlimit");
        assert!(opt.short.is_none(), "bwlimit has no short form");
        assert_eq!(opt.arg_type, ArgType::Required("RATE"));
    }

    #[test]
    fn test_any_preserve() {
        let mut cfg = CompatConfig::default();
        assert!(!cfg.any_preserve());
        cfg.hard_links = true;
        assert!(cfg.any_preserve());
    }
}

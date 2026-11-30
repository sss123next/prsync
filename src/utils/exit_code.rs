//! Rsync-compatible exit codes.
//!
//! Mirrors the exit codes defined by rsync(1) so that scripts using
//! `prsync --rsync-compat` can rely on standard rsync exit semantics.

use std::process;

/// Rsync-compatible exit codes.
///
/// | Code | Meaning |
/// |------|---------|
/// | 0    | Success |
/// | 1    | Syntax or usage error |
/// | 2    | Protocol incompatibility |
/// | 3    | Errors selecting input/output files, dirs |
/// | 4    | Requested action not supported |
/// | 5    | Error starting client-server protocol |
/// | 6    | Daemon unable to append to log-file |
/// | 10   | Error in socket I/O |
/// | 11   | Error in file I/O |
/// | 12   | Error in rsync protocol data stream |
/// | 13   | Errors with program diagnostics |
/// | 14   | Error in IPC code |
/// | 20   | Received SIGUSR1 |
/// | 21   | Received SIGUSR2 |
/// | 22   | Received SIGINT / SIGTERM / SIGHUP |
/// | 23   | Waitpid failed |
/// | 24   | Protocol version mismatch |
/// | 25   | Error in rsync filter rules |
/// | 30   | Timeout in data transfer |
/// | 35   | Timeout waiting for daemon connection |
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitCode {
    Success = 0,
    SyntaxError = 1,
    ProtocolIncompatibility = 2,
    InputOutputError = 3,
    ActionNotSupported = 4,
    ProtocolStartError = 5,
    DaemonLogError = 6,
    SocketIOError = 10,
    FileIOError = 11,
    ProtocolDataError = 12,
    DiagnosticsError = 13,
    IPCError = 14,
    SigUsr1 = 20,
    SigUsr2 = 21,
    SignalInterrupt = 22,
    WaitPidFailed = 23,
    ProtocolVersionMismatch = 24,
    FilterRuleError = 25,
    TransferTimeout = 30,
    DaemonConnectTimeout = 35,
}

impl ExitCode {
    /// Convert to the numeric exit code.
    #[must_use]
    pub const fn code(&self) -> i32 {
        *self as i32
    }

    /// Convert to `std::process::ExitCode`.
    #[must_use]
    pub fn into_process(self) -> process::ExitCode {
        process::ExitCode::from(self.code() as u8)
    }

    /// Convert a numeric exit code to an `ExitCode` variant.
    /// Returns `Some(ExitCode::Success)` for 0, `None` for unknown codes.
    #[must_use]
    pub fn from_code(code: i32) -> Option<Self> {
        match code {
            0 => Some(Self::Success),
            1 => Some(Self::SyntaxError),
            2 => Some(Self::ProtocolIncompatibility),
            3 => Some(Self::InputOutputError),
            4 => Some(Self::ActionNotSupported),
            5 => Some(Self::ProtocolStartError),
            6 => Some(Self::DaemonLogError),
            10 => Some(Self::SocketIOError),
            11 => Some(Self::FileIOError),
            12 => Some(Self::ProtocolDataError),
            13 => Some(Self::DiagnosticsError),
            14 => Some(Self::IPCError),
            20 => Some(Self::SigUsr1),
            21 => Some(Self::SigUsr2),
            22 => Some(Self::SignalInterrupt),
            23 => Some(Self::WaitPidFailed),
            24 => Some(Self::ProtocolVersionMismatch),
            25 => Some(Self::FilterRuleError),
            30 => Some(Self::TransferTimeout),
            35 => Some(Self::DaemonConnectTimeout),
            _ => None,
        }
    }
}

impl std::fmt::Display for ExitCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Success => write!(f, "success"),
            Self::SyntaxError => write!(f, "syntax or usage error"),
            Self::ProtocolIncompatibility => write!(f, "protocol incompatibility"),
            Self::InputOutputError => write!(f, "errors selecting input/output files/dirs"),
            Self::ActionNotSupported => write!(f, "requested action not supported"),
            Self::ProtocolStartError => write!(f, "error starting client-server protocol"),
            Self::DaemonLogError => write!(f, "daemon unable to append to log-file"),
            Self::SocketIOError => write!(f, "error in socket I/O"),
            Self::FileIOError => write!(f, "error in file I/O"),
            Self::ProtocolDataError => write!(f, "error in rsync protocol data stream"),
            Self::DiagnosticsError => write!(f, "errors with program diagnostics"),
            Self::IPCError => write!(f, "error in IPC code"),
            Self::SigUsr1 => write!(f, "received SIGUSR1"),
            Self::SigUsr2 => write!(f, "received SIGUSR2"),
            Self::SignalInterrupt => write!(f, "received SIGINT/SIGTERM/SIGHUP"),
            Self::WaitPidFailed => write!(f, "waitpid failed"),
            Self::ProtocolVersionMismatch => write!(f, "protocol version mismatch"),
            Self::FilterRuleError => write!(f, "error in rsync filter rules"),
            Self::TransferTimeout => write!(f, "timeout in data transfer"),
            Self::DaemonConnectTimeout => write!(f, "timeout waiting for daemon connection"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_exit_code_values() {
        assert_eq!(ExitCode::Success.code(), 0);
        assert_eq!(ExitCode::SyntaxError.code(), 1);
        assert_eq!(ExitCode::ProtocolIncompatibility.code(), 2);
        assert_eq!(ExitCode::SignalInterrupt.code(), 22);
        assert_eq!(ExitCode::DaemonConnectTimeout.code(), 35);
    }

    #[test]
    fn test_exit_code_roundtrip() {
        for code in 0..=35 {
            if let Some(ec) = ExitCode::from_code(code) {
                assert_eq!(ec.code(), code);
            }
        }
    }

    #[test]
    fn test_exit_code_from_code_unknown() {
        assert!(ExitCode::from_code(99).is_none());
        assert!(ExitCode::from_code(-1).is_none());
    }

    #[test]
    fn test_exit_code_display() {
        assert_eq!(ExitCode::Success.to_string(), "success");
        assert_eq!(ExitCode::SyntaxError.to_string(), "syntax or usage error");
    }
}

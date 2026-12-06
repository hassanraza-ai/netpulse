//! Resolve the GUI socket path independently of the window and IPC client.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

const DEFAULT_SOCKET: &str = "/run/netpulse/daemon.sock";

pub fn socket_path(
    args: impl IntoIterator<Item = OsString>,
    env_socket: Option<OsString>,
) -> Result<PathBuf, &'static str> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let path = if arg == "--socket" {
            let value = args.next().ok_or("--socket requires a path")?;
            if value.as_bytes().starts_with(b"--") {
                return Err("--socket requires a path");
            }
            value
        } else if let Some(value) = arg.as_bytes().strip_prefix(b"--socket=") {
            OsString::from_vec(value.to_vec())
        } else {
            continue;
        };

        return if path.is_empty() {
            Err("--socket requires a path")
        } else {
            Ok(PathBuf::from(path))
        };
    }

    Ok(env_socket
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_SOCKET)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(|value| OsString::from(*value)).collect()
    }

    #[test]
    fn command_line_overrides_environment_in_either_form() {
        for cli in [
            args(&["--socket", "/tmp/example.sock"]),
            args(&["--socket=/tmp/example.sock"]),
        ] {
            assert_eq!(
                socket_path(cli, Some("/tmp/ignored.sock".into())),
                Ok(PathBuf::from("/tmp/example.sock"))
            );
        }
    }

    #[test]
    fn uses_environment_then_default_when_no_path_is_supplied() {
        assert_eq!(
            socket_path([], Some("/tmp/from-env.sock".into())),
            Ok(PathBuf::from("/tmp/from-env.sock"))
        );
        assert_eq!(
            socket_path([], Some(OsString::new())),
            Ok(PathBuf::from(DEFAULT_SOCKET))
        );
        assert_eq!(socket_path([], None), Ok(PathBuf::from(DEFAULT_SOCKET)));
    }

    #[test]
    fn rejects_incomplete_explicit_options() {
        for cli in [
            args(&["--socket"]),
            args(&["--socket="]),
            args(&["--socket", "--other"]),
        ] {
            assert_eq!(
                socket_path(cli, Some("/tmp/ignored.sock".into())),
                Err("--socket requires a path")
            );
        }
    }

    #[test]
    fn preserves_non_unicode_linux_paths() {
        let path = OsString::from_vec(b"/tmp/netpulse-\xff.sock".to_vec());
        let mut arg = b"--socket=".to_vec();
        arg.extend_from_slice(path.as_bytes());

        assert_eq!(
            socket_path([OsString::from_vec(arg)], None),
            Ok(PathBuf::from(path))
        );
    }
}

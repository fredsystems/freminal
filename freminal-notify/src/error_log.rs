// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Notification errors, as they may be logged.
//!
//! A notification daemon chooses both the name and the description of the
//! error it answers with, and a D-Bus library's `Display` prints them, so a
//! daemon that echoes the notification into its error would put the
//! notification's text in freminal's log. Logs are payload-free, so every error
//! from the notification libraries (zbus, `notify-rust`,
//! `tauri-winrt-notification`) is logged through [`LoggedError`], which is made
//! only of fixed text and numbers: the error's kind, a well-known D-Bus error name
//! (or a fixed fallback), a length in bytes, an I/O error kind with its OS
//! error code, or an HRESULT. Nothing a peer or the OS wrote reaches it.
//!
//! Errors whose text cannot carry a peer's words (OS errors from spawning a
//! thread or handling freminal's own temp files) are logged as they are.

use std::fmt;

/// An error reduced to what is safe to log. See the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoggedError {
    /// The kind of error: fixed text chosen by this crate.
    kind: &'static str,
    /// What more is known about it, as numbers and fixed names.
    detail: Detail,
}

/// What a [`LoggedError`] says beyond its kind. Each variant exists only where
/// something builds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Detail {
    /// Nothing beyond the kind.
    #[cfg(any(not(target_os = "windows"), test))]
    None,
    /// An I/O error: its kind and, if the OS reported one, its error code. The
    /// error's text is not kept.
    #[cfg(any(not(target_os = "macos"), test))]
    Io {
        io_kind: std::io::ErrorKind,
        os_code: Option<i32>,
    },
    /// A Windows `HRESULT`.
    #[cfg(any(target_os = "windows", test))]
    Hresult(i32),
    /// A D-Bus error reply: its name, and the length of its description (the
    /// description's text is never kept).
    #[cfg(all(unix, not(target_os = "macos")))]
    DBus {
        name: DBusErrorName,
        description_len: Option<usize>,
    },
    /// An error that carries only free text: that text's length.
    #[cfg(all(unix, not(target_os = "macos")))]
    Message { len: usize },
}

/// The name of a D-Bus error, as far as it may be logged.
#[cfg(all(unix, not(target_os = "macos")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DBusErrorName {
    /// A name from [`WELL_KNOWN_DBUS_ERROR_NAMES`] (the list's own string).
    WellKnown(&'static str),
    /// Any other name.
    Unlisted,
}

/// Logged in place of a D-Bus error name that is not well known.
#[cfg(all(unix, not(target_os = "macos")))]
const UNLISTED_DBUS_ERROR_NAME: &str = "unlisted error name";

/// The error names the D-Bus specification defines, which zbus maps to
/// `zbus::fdo::Error`. The Desktop Notifications Specification 1.3 defines
/// none, so a notification daemon's own names are not here.
///
/// A name is matched exactly and never by prefix: the daemon chooses the name,
/// and a prefix match would let it choose the suffix, which is free text.
#[cfg(all(unix, not(target_os = "macos")))]
const WELL_KNOWN_DBUS_ERROR_NAMES: [&str; 48] = [
    "org.freedesktop.DBus.Error.Failed",
    "org.freedesktop.DBus.Error.NoMemory",
    "org.freedesktop.DBus.Error.ServiceUnknown",
    "org.freedesktop.DBus.Error.NameHasNoOwner",
    "org.freedesktop.DBus.Error.NoReply",
    "org.freedesktop.DBus.Error.IOError",
    "org.freedesktop.DBus.Error.BadAddress",
    "org.freedesktop.DBus.Error.NotSupported",
    "org.freedesktop.DBus.Error.LimitsExceeded",
    "org.freedesktop.DBus.Error.AccessDenied",
    "org.freedesktop.DBus.Error.AuthFailed",
    "org.freedesktop.DBus.Error.NoServer",
    "org.freedesktop.DBus.Error.Timeout",
    "org.freedesktop.DBus.Error.NoNetwork",
    "org.freedesktop.DBus.Error.AddressInUse",
    "org.freedesktop.DBus.Error.Disconnected",
    "org.freedesktop.DBus.Error.InvalidArgs",
    "org.freedesktop.DBus.Error.FileNotFound",
    "org.freedesktop.DBus.Error.FileExists",
    "org.freedesktop.DBus.Error.UnknownMethod",
    "org.freedesktop.DBus.Error.UnknownObject",
    "org.freedesktop.DBus.Error.UnknownInterface",
    "org.freedesktop.DBus.Error.UnknownProperty",
    "org.freedesktop.DBus.Error.PropertyReadOnly",
    "org.freedesktop.DBus.Error.TimedOut",
    "org.freedesktop.DBus.Error.MatchRuleNotFound",
    "org.freedesktop.DBus.Error.MatchRuleInvalid",
    "org.freedesktop.DBus.Error.Spawn.ExecFailed",
    "org.freedesktop.DBus.Error.Spawn.ForkFailed",
    "org.freedesktop.DBus.Error.Spawn.ChildExited",
    "org.freedesktop.DBus.Error.Spawn.ChildSignaled",
    "org.freedesktop.DBus.Error.Spawn.Failed",
    "org.freedesktop.DBus.Error.Spawn.FailedToSetup",
    "org.freedesktop.DBus.Error.Spawn.ConfigInvalid",
    "org.freedesktop.DBus.Error.Spawn.ServiceNotValid",
    "org.freedesktop.DBus.Error.Spawn.ServiceNotFound",
    "org.freedesktop.DBus.Error.Spawn.PermissionsInvalid",
    "org.freedesktop.DBus.Error.Spawn.FileInvalid",
    "org.freedesktop.DBus.Error.Spawn.NoMemory",
    "org.freedesktop.DBus.Error.UnixProcessIdUnknown",
    "org.freedesktop.DBus.Error.InvalidSignature",
    "org.freedesktop.DBus.Error.InvalidFileContent",
    "org.freedesktop.DBus.Error.SELinuxSecurityContextUnknown",
    "org.freedesktop.DBus.Error.AdtAuditDataUnknown",
    "org.freedesktop.DBus.Error.ObjectPathInUse",
    "org.freedesktop.DBus.Error.InconsistentMessage",
    "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired",
    "org.freedesktop.DBus.Error.NotContainer",
];

#[cfg(all(unix, not(target_os = "macos")))]
impl DBusErrorName {
    /// `name` if it is on the list, otherwise [`Self::Unlisted`].
    fn of(name: &str) -> Self {
        WELL_KNOWN_DBUS_ERROR_NAMES
            .iter()
            .find(|known| **known == name)
            .map_or(Self::Unlisted, |known| Self::WellKnown(known))
    }

    /// The text that is logged for this name.
    const fn as_log_text(self) -> &'static str {
        match self {
            Self::WellKnown(name) => name,
            Self::Unlisted => UNLISTED_DBUS_ERROR_NAME,
        }
    }
}

impl LoggedError {
    /// A zbus error, with the names and texts a peer chose reduced as the
    /// module docs say. A `zbus::fdo::Error::ZBus` is logged as the error it
    /// wraps.
    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn dbus(error: &zbus::Error) -> Self {
        use zbus::DBusError;

        // The kinds are fixed text; only names, lengths and codes vary.
        let named = |kind, name: &str, description: Option<&str>| Self {
            kind,
            detail: Detail::DBus {
                name: DBusErrorName::of(name),
                description_len: description.map(str::len),
            },
        };
        let message = |kind, text: &str| Self {
            kind,
            detail: Detail::Message { len: text.len() },
        };
        let kind_only = |kind| Self {
            kind,
            detail: Detail::None,
        };

        match error {
            zbus::Error::FDO(fdo) => match fdo.as_ref() {
                zbus::fdo::Error::ZBus(inner) => Self::dbus(inner),
                other => named("FDO", other.name().as_str(), DBusError::description(other)),
            },
            zbus::Error::MethodError(name, description, _) => {
                named("MethodError", name.as_str(), description.as_deref())
            }
            zbus::Error::DBus(inner) => named("DBus", inner.name().as_str(), inner.description()),
            zbus::Error::InputOutput(source) => Self::io("InputOutput", source),
            // The address is not logged: it can be a path or a host.
            zbus::Error::Connection(source, _address) => Self::io("Connection", source),
            zbus::Error::Failure(text) => message("Failure", text),
            zbus::Error::Address(text) => message("Address", text),
            zbus::Error::Handshake(text) => message("Handshake", text),
            zbus::Error::IncorrectType => kind_only("IncorrectType"),
            zbus::Error::Utf8(_) => kind_only("Utf8"),
            zbus::Error::PaddingNot0(_) => kind_only("PaddingNot0"),
            zbus::Error::UnknownFd => kind_only("UnknownFd"),
            zbus::Error::SignatureMismatch(..) => kind_only("SignatureMismatch"),
            zbus::Error::OutOfBounds => kind_only("OutOfBounds"),
            zbus::Error::MaxDepthExceeded(_) => kind_only("MaxDepthExceeded"),
            zbus::Error::SignatureParse(_) => kind_only("SignatureParse"),
            zbus::Error::EmptyStructure => kind_only("EmptyStructure"),
            zbus::Error::InvalidObjectPath => kind_only("InvalidObjectPath"),
            zbus::Error::InvalidName(_) => kind_only("InvalidName"),
            zbus::Error::InvalidNameConversion { .. } => kind_only("InvalidNameConversion"),
            zbus::Error::InterfaceNotFound => kind_only("InterfaceNotFound"),
            zbus::Error::InvalidField => kind_only("InvalidField"),
            zbus::Error::ExcessData => kind_only("ExcessData"),
            zbus::Error::IncorrectEndian => kind_only("IncorrectEndian"),
            zbus::Error::InvalidReply => kind_only("InvalidReply"),
            zbus::Error::MissingField => kind_only("MissingField"),
            zbus::Error::InvalidGUID => kind_only("InvalidGUID"),
            zbus::Error::Unsupported => kind_only("Unsupported"),
            zbus::Error::NameTaken => kind_only("NameTaken"),
            zbus::Error::InvalidMatchRule => kind_only("InvalidMatchRule"),
            zbus::Error::MissingParameter(_) => kind_only("MissingParameter"),
            zbus::Error::InvalidSerial => kind_only("InvalidSerial"),
            zbus::Error::InterfaceExists(..) => kind_only("InterfaceExists"),
            // zbus's error type is non-exhaustive.
            _ => kind_only("other zbus error"),
        }
    }

    /// An I/O error named `kind`: its kind and OS error code, never its text
    /// (which can carry a path or a peer's words).
    #[cfg(any(not(target_os = "macos"), test))]
    pub fn io(kind: &'static str, error: &std::io::Error) -> Self {
        Self {
            kind,
            detail: Detail::Io {
                io_kind: error.kind(),
                os_code: error.raw_os_error(),
            },
        }
    }

    /// A failure that has an `HRESULT` and nothing else worth logging.
    #[cfg(any(target_os = "windows", test))]
    pub const fn hresult(kind: &'static str, code: i32) -> Self {
        Self {
            kind,
            detail: Detail::Hresult(code),
        }
    }

    /// A failure logged as its fixed `kind` alone.
    #[cfg(any(target_os = "macos", test))]
    pub const fn fixed(kind: &'static str) -> Self {
        Self {
            kind,
            detail: Detail::None,
        }
    }

    /// A Windows toast error: the `HRESULT` of an OS error, or the kind and
    /// code of an I/O error.
    #[cfg(target_os = "windows")]
    pub fn winrt(error: &tauri_winrt_notification::Error) -> Self {
        match error {
            tauri_winrt_notification::Error::Os(os) => Self::hresult("Os", os.code().0),
            tauri_winrt_notification::Error::Io(io) => Self::io("Io", io),
        }
    }
}

/// An error from `notify-rust`, which keeps its own kinds private and whose
/// text can carry what the OS or the notification said, so only this fixed kind
/// is logged.
#[cfg(target_os = "macos")]
pub const NOTIFY_RUST: LoggedError = LoggedError::fixed("notify-rust error");

impl fmt::Display for LoggedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = self.kind;
        match self.detail {
            #[cfg(any(not(target_os = "windows"), test))]
            Detail::None => write!(f, "{kind}"),
            #[cfg(any(not(target_os = "macos"), test))]
            Detail::Io {
                io_kind,
                os_code: Some(code),
            } => write!(f, "{kind} (io {io_kind:?}, os error {code})"),
            #[cfg(any(not(target_os = "macos"), test))]
            Detail::Io {
                io_kind,
                os_code: None,
            } => write!(f, "{kind} (io {io_kind:?})"),
            #[cfg(any(target_os = "windows", test))]
            Detail::Hresult(code) => write!(f, "{kind} (HRESULT {code:#010X})"),
            #[cfg(all(unix, not(target_os = "macos")))]
            Detail::DBus {
                name,
                description_len: Some(len),
            } => write!(
                f,
                "{kind} ({}, description {len} bytes)",
                name.as_log_text()
            ),
            #[cfg(all(unix, not(target_os = "macos")))]
            Detail::DBus {
                name,
                description_len: None,
            } => write!(f, "{kind} ({}, no description)", name.as_log_text()),
            #[cfg(all(unix, not(target_os = "macos")))]
            Detail::Message { len } => write!(f, "{kind} (message {len} bytes)"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text a peer or the OS might supply, which must never be logged.
    const MARKER: &str = "SECRET-NOTIFICATION-TEXT";

    #[test]
    fn io_logs_the_kind_and_os_code_but_not_the_text() {
        let with_code = std::io::Error::from_raw_os_error(13);
        let logged = LoggedError::io("Spawn", &with_code).to_string();
        assert_eq!(
            logged,
            format!("Spawn (io {:?}, os error 13)", with_code.kind())
        );

        let without_code = std::io::Error::new(std::io::ErrorKind::TimedOut, MARKER);
        let logged = LoggedError::io("Spawn", &without_code).to_string();
        assert_eq!(logged, "Spawn (io TimedOut)");
        assert!(!logged.contains(MARKER));
    }

    #[test]
    fn hresult_logs_the_code_as_unsigned_hex() {
        assert_eq!(
            LoggedError::hresult("Os", -2_147_024_891).to_string(),
            "Os (HRESULT 0x80070005)"
        );
        assert_eq!(
            LoggedError::hresult("Os", 1).to_string(),
            "Os (HRESULT 0x00000001)"
        );
    }

    #[test]
    fn a_fixed_kind_logs_only_the_kind() {
        assert_eq!(
            LoggedError::fixed("notify-rust error").to_string(),
            "notify-rust error"
        );
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    mod dbus {
        use std::collections::HashSet;
        use std::error::Error;
        use std::sync::Arc;

        use zbus::DBusError;
        use zbus::message::Message;

        use super::*;

        type TestResult = Result<(), Box<dyn Error>>;

        /// An error reply named `name` with `description`, as a peer sends it.
        fn reply(name: &str, description: &str) -> Result<zbus::Error, Box<dyn Error>> {
            let call = Message::method_call("/", "Ping").build(&())?;
            let reply = Message::error(&call.header(), name.to_owned()).build(&description)?;
            Ok(zbus::Error::from(reply))
        }

        fn logged(error: &zbus::Error) -> String {
            LoggedError::dbus(error).to_string()
        }

        fn method_error(
            name: &str,
            description: Option<&str>,
        ) -> Result<zbus::Error, Box<dyn Error>> {
            let call = Message::method_call("/", "Ping").build(&())?;
            let carried = Message::error(&call.header(), name.to_owned()).build(&())?;
            Ok(zbus::Error::MethodError(
                zbus::names::OwnedErrorName::try_from(name.to_owned())?,
                description.map(str::to_owned),
                carried,
            ))
        }

        #[test]
        fn an_fdo_reply_logs_its_name_and_the_descriptions_length() -> TestResult {
            let error = reply("org.freedesktop.DBus.Error.Failed", MARKER)?;
            assert!(matches!(error, zbus::Error::FDO(_)));

            let text = logged(&error);
            assert_eq!(
                text,
                format!(
                    "FDO (org.freedesktop.DBus.Error.Failed, description {} bytes)",
                    MARKER.len()
                )
            );
            assert!(!text.contains(MARKER));
            Ok(())
        }

        #[test]
        fn an_fdo_zbus_wrapper_logs_as_the_error_it_wraps() -> TestResult {
            let inner = reply("org.freedesktop.DBus.Error.AccessDenied", MARKER)?;
            let wrapped = zbus::Error::FDO(Box::new(zbus::fdo::Error::ZBus(inner.clone())));

            assert_eq!(logged(&wrapped), logged(&inner));
            assert!(logged(&wrapped).starts_with("FDO (org.freedesktop.DBus.Error.AccessDenied"));
            Ok(())
        }

        #[test]
        fn dunsts_error_name_logs_the_fallback() -> TestResult {
            let error = reply("org.freedesktop.Notifications.Error", MARKER)?;
            assert!(matches!(error, zbus::Error::MethodError(..)));

            let text = logged(&error);
            assert_eq!(
                text,
                format!(
                    "MethodError (unlisted error name, description {} bytes)",
                    MARKER.len()
                )
            );
            assert!(!text.contains("Notifications"));
            assert!(!text.contains(MARKER));
            Ok(())
        }

        #[test]
        fn a_name_that_only_has_a_well_known_prefix_logs_the_fallback() -> TestResult {
            let name = "org.freedesktop.DBus.Error.SecretTitle";
            let error = reply(name, MARKER)?;
            assert!(matches!(error, zbus::Error::MethodError(..)));

            let text = logged(&error);
            assert!(text.contains("unlisted error name"));
            assert!(!text.contains(MARKER));
            assert!(!text.contains("SecretTitle"));
            Ok(())
        }

        #[test]
        fn an_arbitrary_error_name_logs_the_fallback() -> TestResult {
            let error = reply("org.example.Error.Title", MARKER)?;

            let text = logged(&error);
            assert!(text.contains("unlisted error name"));
            assert!(!text.contains("example"));
            assert!(!text.contains(MARKER));
            Ok(())
        }

        #[test]
        fn a_method_error_with_a_well_known_name_logs_that_name() -> TestResult {
            let error = method_error("org.freedesktop.DBus.Error.NoReply", Some(MARKER))?;

            let text = logged(&error);
            assert_eq!(
                text,
                format!(
                    "MethodError (org.freedesktop.DBus.Error.NoReply, description {} bytes)",
                    MARKER.len()
                )
            );
            assert!(!text.contains(MARKER));
            Ok(())
        }

        #[test]
        fn a_method_error_without_a_description_says_so() -> TestResult {
            let error = method_error("org.freedesktop.DBus.Error.NoReply", None)?;

            assert_eq!(
                logged(&error),
                "MethodError (org.freedesktop.DBus.Error.NoReply, no description)"
            );
            Ok(())
        }

        #[test]
        fn a_boxed_dbus_error_logs_its_name_and_the_descriptions_length() {
            let error =
                zbus::Error::DBus(Arc::new(zbus::fdo::Error::AccessDenied(MARKER.to_owned())));

            let text = logged(&error);
            assert_eq!(
                text,
                format!(
                    "DBus (org.freedesktop.DBus.Error.AccessDenied, description {} bytes)",
                    MARKER.len()
                )
            );
            assert!(!text.contains(MARKER));
        }

        #[test]
        fn an_io_error_logs_its_kind_and_os_code_but_not_its_text() {
            let timed_out =
                zbus::Error::from(std::io::Error::new(std::io::ErrorKind::TimedOut, MARKER));
            let text = logged(&timed_out);
            assert_eq!(text, "InputOutput (io TimedOut)");
            assert!(!text.contains(MARKER));

            let os = std::io::Error::from_raw_os_error(2);
            let kind = os.kind();
            let text = logged(&zbus::Error::from(os));
            assert_eq!(text, format!("InputOutput (io {kind:?}, os error 2)"));
        }

        #[test]
        fn a_connection_error_logs_its_io_detail_but_not_the_address() -> TestResult {
            let address: zbus::Address = format!("unix:path=/tmp/{MARKER}").parse()?;
            let error = zbus::Error::Connection(
                Arc::new(std::io::Error::new(std::io::ErrorKind::NotFound, MARKER)),
                Box::new(address),
            );

            let text = logged(&error);
            assert_eq!(text, "Connection (io NotFound)");
            assert!(!text.contains(MARKER));
            Ok(())
        }

        #[test]
        fn free_text_errors_log_only_the_texts_length() {
            let text = MARKER.to_owned();
            for (error, kind) in [
                (zbus::Error::Failure(text.clone()), "Failure"),
                (zbus::Error::Address(text.clone()), "Address"),
                (zbus::Error::Handshake(text), "Handshake"),
            ] {
                let logged = logged(&error);
                assert_eq!(logged, format!("{kind} (message {} bytes)", MARKER.len()));
                assert!(!logged.contains(MARKER));
            }
        }

        #[test]
        fn kind_only_errors_log_only_their_kind() -> TestResult {
            use std::str::FromStr;

            let signature_error = zbus::Signature::from_str("(")
                .err()
                .ok_or("an unclosed structure parsed")?;
            let invalid_bytes = vec![0xff_u8];
            let utf8_error = std::str::from_utf8(&invalid_bytes)
                .err()
                .ok_or("0xff is UTF-8")?;
            let interface = zbus::names::InterfaceName::from_static_str("org.example.Interface")?;
            let path = zbus::ObjectPath::from_static_str("/org/example")?;
            // `Handover` exists only under a zbus feature, so it falls to the
            // catch-all arm and is not listed here.
            let cases = [
                (zbus::Error::IncorrectType, "IncorrectType"),
                (zbus::Error::Utf8(utf8_error), "Utf8"),
                (zbus::Error::PaddingNot0(7), "PaddingNot0"),
                (zbus::Error::UnknownFd, "UnknownFd"),
                (
                    zbus::Error::SignatureMismatch(zbus::Signature::U8, MARKER.to_owned()),
                    "SignatureMismatch",
                ),
                (zbus::Error::OutOfBounds, "OutOfBounds"),
                (
                    zbus::Error::MaxDepthExceeded(zbus::MaxDepthExceeded::Array),
                    "MaxDepthExceeded",
                ),
                (
                    zbus::Error::SignatureParse(signature_error),
                    "SignatureParse",
                ),
                (zbus::Error::EmptyStructure, "EmptyStructure"),
                (zbus::Error::InvalidObjectPath, "InvalidObjectPath"),
                (zbus::Error::InvalidName("name"), "InvalidName"),
                (
                    zbus::Error::InvalidNameConversion {
                        from: "UniqueName",
                        to: "WellKnownName",
                    },
                    "InvalidNameConversion",
                ),
                (zbus::Error::InterfaceNotFound, "InterfaceNotFound"),
                (zbus::Error::InvalidField, "InvalidField"),
                (zbus::Error::ExcessData, "ExcessData"),
                (zbus::Error::IncorrectEndian, "IncorrectEndian"),
                (zbus::Error::InvalidReply, "InvalidReply"),
                (zbus::Error::MissingField, "MissingField"),
                (zbus::Error::InvalidGUID, "InvalidGUID"),
                (zbus::Error::Unsupported, "Unsupported"),
                (zbus::Error::NameTaken, "NameTaken"),
                (zbus::Error::InvalidMatchRule, "InvalidMatchRule"),
                (
                    zbus::Error::MissingParameter("parameter"),
                    "MissingParameter",
                ),
                (zbus::Error::InvalidSerial, "InvalidSerial"),
                (
                    zbus::Error::InterfaceExists(interface, path),
                    "InterfaceExists",
                ),
            ];
            for (error, kind) in cases {
                assert_eq!(logged(&error), kind);
            }
            Ok(())
        }

        #[test]
        fn a_long_description_logs_as_its_length() -> TestResult {
            let description = format!("{MARKER}{}", "x".repeat(10_000 - MARKER.len()));
            assert_eq!(description.len(), 10_000);
            let error = reply("org.freedesktop.DBus.Error.Failed", &description)?;

            let text = logged(&error);
            assert!(text.ends_with("description 10000 bytes)"));
            assert!(!text.contains(MARKER));
            assert!(text.len() < 100);
            Ok(())
        }

        #[test]
        fn every_well_known_name_arrives_from_zbus_as_an_fdo_error() -> TestResult {
            for name in WELL_KNOWN_DBUS_ERROR_NAMES {
                let error = reply(name, MARKER)?;
                assert!(
                    matches!(error, zbus::Error::FDO(_)),
                    "{name} does not arrive as an FDO error"
                );
                assert!(logged(&error).starts_with(&format!("FDO ({name},")));
            }
            Ok(())
        }

        #[test]
        fn the_well_known_names_have_no_duplicates() {
            let unique: HashSet<_> = WELL_KNOWN_DBUS_ERROR_NAMES.iter().collect();
            assert_eq!(unique.len(), WELL_KNOWN_DBUS_ERROR_NAMES.len());
        }

        #[test]
        fn every_fdo_error_variant_has_its_name_on_the_list() {
            use zbus::fdo::Error as E;
            let m = || MARKER.to_owned();
            let variants = [
                E::Failed(m()),
                E::NoMemory(m()),
                E::ServiceUnknown(m()),
                E::NameHasNoOwner(m()),
                E::NoReply(m()),
                E::IOError(m()),
                E::BadAddress(m()),
                E::NotSupported(m()),
                E::LimitsExceeded(m()),
                E::AccessDenied(m()),
                E::AuthFailed(m()),
                E::NoServer(m()),
                E::Timeout(m()),
                E::NoNetwork(m()),
                E::AddressInUse(m()),
                E::Disconnected(m()),
                E::InvalidArgs(m()),
                E::FileNotFound(m()),
                E::FileExists(m()),
                E::UnknownMethod(m()),
                E::UnknownObject(m()),
                E::UnknownInterface(m()),
                E::UnknownProperty(m()),
                E::PropertyReadOnly(m()),
                E::TimedOut(m()),
                E::MatchRuleNotFound(m()),
                E::MatchRuleInvalid(m()),
                E::SpawnExecFailed(m()),
                E::SpawnForkFailed(m()),
                E::SpawnChildExited(m()),
                E::SpawnChildSignaled(m()),
                E::SpawnFailed(m()),
                E::SpawnFailedToSetup(m()),
                E::SpawnConfigInvalid(m()),
                E::SpawnServiceNotValid(m()),
                E::SpawnServiceNotFound(m()),
                E::SpawnPermissionsInvalid(m()),
                E::SpawnFileInvalid(m()),
                E::SpawnNoMemory(m()),
                E::UnixProcessIdUnknown(m()),
                E::InvalidSignature(m()),
                E::InvalidFileContent(m()),
                E::SELinuxSecurityContextUnknown(m()),
                E::AdtAuditDataUnknown(m()),
                E::ObjectPathInUse(m()),
                E::InconsistentMessage(m()),
                E::InteractiveAuthorizationRequired(m()),
                E::NotContainer(m()),
            ];
            assert_eq!(variants.len(), WELL_KNOWN_DBUS_ERROR_NAMES.len());
            for variant in &variants {
                let name = variant.name();
                assert!(
                    WELL_KNOWN_DBUS_ERROR_NAMES.contains(&name.as_str()),
                    "{} is not on the list",
                    name.as_str()
                );
            }
        }
    }

    /// The `Io` arm of a Windows toast error.
    ///
    /// The `Os` arm is not tested here: building one needs
    /// `windows::core::Error`, which this crate does not depend on and
    /// `tauri-winrt-notification` does not re-export. Its formatting is the
    /// `hresult` formatting, which `hresult_logs_the_code_as_unsigned_hex`
    /// pins.
    #[cfg(target_os = "windows")]
    #[test]
    fn a_winrt_io_error_logs_its_kind_but_not_its_text() {
        let error = tauri_winrt_notification::Error::from(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            MARKER,
        ));
        let logged = LoggedError::winrt(&error).to_string();
        assert_eq!(logged, "Io (io NotFound)");
        assert!(!logged.contains(MARKER));
    }
}

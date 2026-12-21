//! `Debug` wrappers for what a program sent: a path built from a name it
//! chose, or bytes it supplied.
//!
//! Terminal output is untrusted input and nothing in it is ever logged, which
//! covers a `{:?}` of a type that holds it. A wrapper prints a length and
//! nothing else, so a type that holds a path or data can show its shape in a
//! diagnostic without showing its content.

use std::ffi::OsStr;
use std::fmt;
use std::path::Path;

/// A path, shown as its length.
pub(super) struct RedactedPath<'a>(pub(super) &'a Path);

impl fmt::Debug for RedactedPath<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>", self.0.as_os_str().len())
    }
}

/// A file or directory name, shown as its length.
pub(super) struct RedactedName<'a>(pub(super) &'a OsStr);

impl fmt::Debug for RedactedName<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>", self.0.len())
    }
}

/// Bytes a program supplied, shown as their count.
pub(super) struct RedactedBytes<'a>(pub(super) &'a [u8]);

impl fmt::Debug for RedactedBytes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>", self.0.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn a_wrapper_prints_a_length_and_never_the_content() {
        let path = PathBuf::from("/home/secret-place/name");
        let text = format!(
            "{:?} {:?} {:?}",
            RedactedPath(&path),
            RedactedName(OsStr::new("secret-name")),
            RedactedBytes(b"secret-data"),
        );
        assert_eq!(text, "<23 bytes> <11 bytes> <11 bytes>");
        assert!(!text.contains("secret"));
    }
}

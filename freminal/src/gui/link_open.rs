// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Deciding whether a hyperlink target may be handed to the OS opener, and
//! opening it.
//!
//! OSC 8 lets terminal output attach an arbitrary URI to text, and a single
//! Ctrl/Cmd-click then passes it to the platform opener. Left unchecked that
//! launches `.desktop` / `.command` files, `ms-msdt:` / `search-ms:` handlers,
//! or `\\host\share` paths. [`classify_link`] is the allow-list that sits in
//! front of the opener. Every terminal-supplied target goes through
//! [`open_link_using`], which applies it before the platform opener is given
//! anything.
//!
//! The allowed schemes are exactly the set auto-detection produces
//! (`freminal-buffer/src/url_detect.rs`), so one rule covers both the
//! auto-detected and the OSC 8 entry points. Confirmation of any other scheme
//! waits for the shared consent prompt; refusing is the strict
//! subset of that behaviour.
//!
//! Two allowed schemes can still launch things, so they are narrowed further:
//! a `file:` target is refused when it names a launcher / executable type (by
//! extension, see [`LAUNCHER_EXTENSIONS`], or on unix by an execute bit at
//! click time), and a `mailto:` target is refused when it asks the mail client
//! to attach a local file (`attach=` / `attachment=`).
//!
//! Some of this is known only on the worker thread that opens the target: what
//! the file is, and whether the system opener accepted it. [`LinkRoute`]
//! brings that answer back to the GUI thread, so that the user can be told.
//! The opener's own failure counts only if it comes soon, see
//! [`OPENER_FAILURE_WINDOW`].

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use tracing::{debug, error, warn};

use freminal_windowing::{RepaintProxy, WindowId};

use super::panes::PaneId;

/// File extensions (ASCII case-insensitive, no leading dot) that mean "this
/// file runs something when opened": desktop-entry and launcher formats
/// (`desktop`, `command`, `tool`, `app`, `lnk`, `url`, `appimage`), Windows
/// executables and scripts (`exe`, `com`, `bat`, `cmd`, `scr`, `pif`, `msi`,
/// `msc`, `cpl`, `ps1`, `psm1`, `vbs`, `vbe`, `js`, `jse`, `wsf`, `wsh`,
/// `hta`), `jar`, unix shell / installer types (`sh`, `bash`, `zsh`,
/// `fish`, `csh`, `run`, `bin`), macOS formats that run a command or redirect
/// on open (`terminal`, `fileloc`, `inetloc`, `webloc`, `workflow`, `scpt`,
/// `applescript`, `pkg`, `mpkg`), and Windows registry, shell, installer and
/// handler formats (`reg`, `scf`, `inf`, `msp`, `application`, `appref-ms`,
/// `settingcontent-ms`, `library-ms`, `search-ms`, `diagcab`, `ps1xml`,
/// `psd1`, `vb`, `ws`, `xbap`). A `file:` link to one of these is refused
/// because the platform opener may execute it instead of displaying it.
const LAUNCHER_EXTENSIONS: &[&str] = &[
    "desktop",
    "command",
    "tool",
    "app",
    "exe",
    "com",
    "bat",
    "cmd",
    "scr",
    "pif",
    "msi",
    "msc",
    "lnk",
    "url",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "cpl",
    "jar",
    "appimage",
    "sh",
    "bash",
    "zsh",
    "fish",
    "csh",
    "run",
    "bin",
    // macOS: run or redirect on open.
    "terminal",
    "fileloc",
    "inetloc",
    "webloc",
    "workflow",
    "scpt",
    "applescript",
    "pkg",
    "mpkg",
    // Windows: registry, shell, installer and handler formats.
    "reg",
    "scf",
    "inf",
    "msp",
    "application",
    "appref-ms",
    "settingcontent-ms",
    "library-ms",
    "search-ms",
    "diagcab",
    "ps1xml",
    "psd1",
    "vb",
    "ws",
    "xbap",
];

/// Outcome of [`classify_link`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkOpenDecision {
    /// The target may be passed to the OS opener.
    Open,
    /// The target must not be opened, for the given reason.
    Refused(LinkRefusal),
}

/// Why a link target was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkRefusal {
    /// The target is not a well-formed absolute URL: no valid RFC 3986
    /// scheme (bare path, drive-letter path, empty string), a scheme that
    /// requires `//` without it, a relative `file:` path, or it contains
    /// whitespace or control characters.
    NotAUrl,
    /// A well-formed URL whose scheme is not on the allow-list.
    SchemeNotAllowed,
    /// A `file:` URL naming a host other than the local machine.
    RemoteFileHost,
    /// A UNC-style target (`\\host\share`, `//host/share`) or a `file:` path
    /// that encodes one.
    UncPath,
    /// A `file:` URL naming a launcher / executable type (see
    /// [`LAUNCHER_EXTENSIONS`]), or on unix an existing regular file with an
    /// execute bit set. Opening it could run it rather than display it.
    ExecutableTarget,
    /// A `mailto:` URL with an `attach` / `attachment` parameter, which asks
    /// the mail client to attach a local file to the draft.
    MailtoAttachment,
}

impl LinkRefusal {
    /// The reason in words, to follow "because" or "Not opened:".
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::NotAUrl => "it is not a well-formed address",
            Self::SchemeNotAllowed => "links of this kind are never opened",
            Self::RemoteFileHost => "it names a file on another machine",
            Self::UncPath => "it names a network share",
            Self::ExecutableTarget => "opening it could run a program",
            Self::MailtoAttachment => "it asks the mail program to attach a file",
        }
    }
}

/// Why a link that was asked for was not opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkFailure {
    /// It is one that is never opened.
    Refused(LinkRefusal),
    /// The system could not be asked, or said that it could not.
    Opener,
}

impl LinkFailure {
    /// The reason in words, as [`LinkRefusal::words`].
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Refused(refusal) => refusal.words(),
            Self::Opener => "the system could not open it",
        }
    }
}

/// How soon after it was asked the platform opener must fail for the user to
/// be told.
///
/// The call waits for the launcher, and a launcher such as `xdg-open` may run
/// the browser in the foreground: it then returns when the browser does, and a
/// browser closed or crashed an hour later comes back as a failure although
/// the link was opened. A launcher that cannot open anything says so within a
/// few seconds.
const OPENER_FAILURE_WINDOW: Duration = Duration::from_secs(5);

/// Whether the user is to be told of `failure`, found `after` the platform
/// opener was asked. A refusal is always news: nothing was opened, however long
/// the file took to be examined.
fn is_worth_reporting(failure: LinkFailure, after: Duration) -> bool {
    match failure {
        LinkFailure::Refused(_) => true,
        LinkFailure::Opener => after <= OPENER_FAILURE_WINDOW,
    }
}

/// Asking a window for a frame, from any thread.
pub trait FrameRequest: Send + Sync + 'static {
    /// Ask for a frame of `window`.
    fn request_frame(&self, window: WindowId);
}

impl FrameRequest for RepaintProxy {
    fn request_frame(&self, window: WindowId) {
        self.request_repaint(window);
    }
}

/// A wake that asks the window `handle` names for a frame. A window that has
/// not had its first frame has no handle yet, and needs no wake.
pub fn frame_wake<F: FrameRequest>(
    handle: Arc<OnceLock<(F, WindowId)>>,
) -> impl FnOnce() + Send + 'static {
    move || {
        if let Some((frames, window)) = handle.get() {
            frames.request_frame(*window);
        }
    }
}

/// Where a worker says why it did not open its target.
pub type LinkReport = Box<dyn FnOnce(LinkFailure) + Send>;

/// What opens a target for a [`LinkRoute`]. A failure known at once is
/// returned; one found by the worker goes to the report.
pub type LinkOpener = Box<dyn Fn(String, LinkReport) -> Result<(), LinkFailure>>;

/// Opening targets and hearing back why one was not opened.
pub struct LinkRoute {
    opener: LinkOpener,
    failed: Sender<(PaneId, LinkFailure)>,
    failures: Receiver<(PaneId, LinkFailure)>,
}

impl Default for LinkRoute {
    fn default() -> Self {
        let (failed, failures) = channel();
        Self {
            opener: Box::new(open_link_reporting),
            failed,
            failures,
        }
    }
}

impl LinkRoute {
    /// Open `target`, which `pane` asked for. `wake` asks for a frame once a
    /// failure that the worker found is waiting in [`Self::take_failures`].
    pub fn open(&self, pane: PaneId, target: String, wake: impl FnOnce() + Send + 'static) {
        let failed = self.failed.clone();
        let report: LinkReport = Box::new(move |failure| {
            // The window, and the route with it, may have gone.
            if failed.send((pane, failure)).is_ok() {
                wake();
            }
        });
        if let Err(failure) = (self.opener)(target, report) {
            // Known at once: the caller's own frame takes it.
            let _ = self.failed.send((pane, failure));
        }
    }

    /// The failures that have arrived since the last call, each with the pane
    /// that asked.
    pub fn take_failures(&self) -> impl Iterator<Item = (PaneId, LinkFailure)> + '_ {
        self.failures.try_iter()
    }

    /// Have `opener` open targets, so that a test opens nothing.
    #[cfg(test)]
    pub fn set_opener(&mut self, opener: LinkOpener) {
        self.opener = opener;
    }
}

/// Classify `target` against the link allow-list.
///
/// Allowed: `http`, `https`, `ftp`, `mailto` (without an attachment
/// parameter), and `file` only when it is local (empty authority or
/// `localhost`, absolute path, not a UNC form, not a launcher extension).
/// Scheme comparison is case-insensitive.
///
/// Pure: it never touches the filesystem. The unix execute-bit check lives in
/// [`decide_open`], which [`open_link_reporting`] uses.
#[must_use]
pub fn classify_link(target: &str) -> LinkOpenDecision {
    use LinkOpenDecision::{Open, Refused};
    use LinkRefusal::{NotAUrl, SchemeNotAllowed};

    if target.is_empty() || target.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Refused(NotAUrl);
    }
    if target.starts_with("\\\\") || target.starts_with("//") {
        return Refused(LinkRefusal::UncPath);
    }

    let Some((scheme, rest)) = split_scheme(target) else {
        return Refused(NotAUrl);
    };

    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" | "ftp" => {
            if rest.starts_with("//") {
                Open
            } else {
                Refused(NotAUrl)
            }
        }
        "mailto" => {
            if mailto_has_attachment(rest) {
                Refused(LinkRefusal::MailtoAttachment)
            } else {
                Open
            }
        }
        "file" => classify_file(rest),
        _ => Refused(SchemeNotAllowed),
    }
}

/// Split `target` into its RFC 3986 §3.1 scheme and the text after the colon.
///
/// Returns `None` when there is no valid scheme. A single-letter "scheme" is
/// treated as a Windows drive letter (`C:\x`), not a URL.
fn split_scheme(target: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = target.split_once(':')?;
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    if scheme.len() == 1 {
        return None;
    }
    Some((scheme, rest))
}

/// Classify the part of a `file:` URI after the colon (RFC 8089).
fn classify_file(rest: &str) -> LinkOpenDecision {
    use LinkOpenDecision::{Open, Refused};
    use LinkRefusal::{NotAUrl, RemoteFileHost, UncPath};

    let (authority, path) = split_file_authority(rest);

    if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
        return Refused(RemoteFileHost);
    }
    if !path.starts_with('/') {
        return Refused(NotAUrl);
    }
    let lowered = path.to_ascii_lowercase();
    // `file:////host/share` is a UNC path in disguise, also when the second
    // slash is percent-encoded (`/%2F...`), which an opener may decode.
    if path.starts_with("//") || lowered.starts_with("/%2f") {
        return Refused(RemoteFileHost);
    }
    // A backslash or encoded separator can re-introduce a UNC form once the
    // platform opener decodes the path.
    if path.contains('\\') || lowered.contains("%5c") {
        return Refused(UncPath);
    }
    if has_launcher_extension(path) {
        return Refused(LinkRefusal::ExecutableTarget);
    }
    Open
}

/// Split the part of a `file:` URI after the colon into `(authority, path)`.
///
/// `file:/path` has no authority (empty authority string); `file:relative`
/// yields a path that is not absolute, which the caller rejects.
fn split_file_authority(rest: &str) -> (&str, &str) {
    rest.strip_prefix("//").map_or(("", rest), |after| {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        after.split_at(end)
    })
}

/// The path of a `file:` URI without any query or fragment.
fn path_without_query(path: &str) -> &str {
    path.find(['?', '#']).map_or(path, |i| &path[..i])
}

/// Decode `%XX` escapes. Malformed escapes pass through verbatim; the result
/// is raw bytes (a path need not be UTF-8).
fn percent_decode(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hi) = bytes.get(i + 1).copied().and_then(hex_value)
            && let Some(lo) = bytes.get(i + 2).copied().and_then(hex_value)
        {
            out.push(hi << 4 | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// Numeric value of an ASCII hex digit.
const fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Whether the final path component of a `file:` path ends in one of
/// [`LAUNCHER_EXTENSIONS`], after percent-decoding.
///
/// Both the full path and the path without its query/fragment are examined,
/// since an opener may treat `?` as part of the file name. Trailing path
/// separators are ignored (a trailing slash does not hide `Foo.app/`), as are
/// trailing dots and spaces and an NTFS `:stream` suffix, which Windows strips
/// before resolving the file.
fn has_launcher_extension(path: &str) -> bool {
    [path, path_without_query(path)]
        .into_iter()
        .any(|candidate| file_name_has_launcher_extension(&percent_decode(candidate)))
}

/// [`has_launcher_extension`] on one decoded path.
fn file_name_has_launcher_extension(decoded: &[u8]) -> bool {
    let is_separator = |b: &u8| matches!(b, b'/' | b'\\');
    let trimmed = decoded.trim_ascii_end();
    // Drop trailing separators, then everything up to the last one.
    let end = trimmed
        .iter()
        .rposition(|b| !is_separator(b))
        .map_or(0, |i| i + 1);
    let trimmed = &trimmed[..end];
    let start = trimmed.iter().rposition(is_separator).map_or(0, |i| i + 1);
    // An NTFS `name:stream` suffix, then trailing dots and spaces, are
    // dropped by Windows before it resolves the file.
    let mut name = trimmed[start..]
        .split(|b| *b == b':')
        .next()
        .unwrap_or_default();
    while let Some(shorter) = name.strip_suffix(b".").or_else(|| name.strip_suffix(b" ")) {
        name = shorter;
    }
    name.iter().rposition(|b| *b == b'.').is_some_and(|dot| {
        let extension = &name[dot + 1..];
        LAUNCHER_EXTENSIONS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known.as_bytes()))
    })
}

/// Whether the part of a `mailto:` URI after the colon carries an `attach` or
/// `attachment` header, which makes common mail clients attach a local file.
///
/// The whole text is percent-decoded first so an encoded key (`%61ttach`) or
/// an encoded `?` separator cannot hide the parameter; the query is then split
/// on `&` and `;`, and each key is compared ASCII case-insensitively.
fn mailto_has_attachment(rest: &str) -> bool {
    let decoded = String::from_utf8_lossy(&percent_decode(rest)).into_owned();
    let Some((_, query)) = decoded.split_once('?') else {
        return false;
    };
    query.split(['&', ';']).any(|pair| {
        let key = pair.split_once('=').map_or(pair, |(key, _)| key).trim();
        key.eq_ignore_ascii_case("attach") || key.eq_ignore_ascii_case("attachment")
    })
}

/// [`classify_link`] plus the one check that needs the filesystem: on unix, a
/// `file:` target naming an existing regular file with any execute bit set is
/// refused as [`LinkRefusal::ExecutableTarget`] (directories are allowed; the
/// opener shows them in the file manager).
///
/// Called once per click, never per frame, so the `stat` is a user action.
#[must_use]
pub fn decide_open(target: &str) -> LinkOpenDecision {
    match classify_link(target) {
        LinkOpenDecision::Open if local_file_is_executable(target) => {
            LinkOpenDecision::Refused(LinkRefusal::ExecutableTarget)
        }
        decision => decision,
    }
}

/// The percent-decoded filesystem path named by a `file:` target, if it is
/// one.
#[cfg(unix)]
fn local_file_path(target: &str) -> Option<Vec<u8>> {
    let (scheme, rest) = split_scheme(target)?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let (_, path) = split_file_authority(rest);
    Some(percent_decode(path_without_query(path)))
}

/// Whether `target` is a `file:` link to an existing regular file with an
/// execute bit set. Always `false` off unix, where the extension list is the
/// only available signal.
#[cfg(unix)]
fn local_file_is_executable(target: &str) -> bool {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

    let Some(path) = local_file_path(target) else {
        return false;
    };
    std::fs::metadata(OsStr::from_bytes(&path))
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
const fn local_file_is_executable(_target: &str) -> bool {
    false
}

/// [`open_link_reporting`] for a caller that only needs the log.
pub fn open_link(target: String) {
    let _ = open_link_reporting(target, |_| {});
}

/// Open `target` with the platform opener if [`decide_open`] allows it.
///
/// A refused target is logged (reason at `warn`, the target's length at
/// `debug`, never the target itself). The opener runs on its own thread so a
/// slow handler cannot stall the GUI; `report` is called there if the target
/// is refused, or the opener fails within [`OPENER_FAILURE_WINDOW`]. A later
/// failure is only logged.
///
/// # Errors
///
/// Why the target was not opened, when that is known without the worker.
pub fn open_link_reporting(
    target: String,
    report: impl FnOnce(LinkFailure) + Send + 'static,
) -> Result<(), LinkFailure> {
    open_link_using(target, report, system_open)
}

/// [`open_link_reporting`] with `system` as the platform opener.
///
/// # Errors
///
/// The same as [`open_link_reporting`].
pub fn open_link_using(
    target: String,
    report: impl FnOnce(LinkFailure) + Send + 'static,
    system: impl FnOnce(&str) -> std::io::Result<()> + Send + 'static,
) -> Result<(), LinkFailure> {
    // The pure checks run here; the `stat` in `decide_open` runs on the worker
    // thread, so a link on a hung network mount cannot stall the GUI.
    let decision = classify_link(&target);
    if let LinkOpenDecision::Refused(reason) = decision {
        refuse_logged(&target, decision);
        return Err(LinkFailure::Refused(reason));
    }

    std::thread::Builder::new()
        .name("freminal-open-url".to_string())
        .spawn(move || {
            if let Some(failure) = failure_to_report(&target, system, Instant::now) {
                report(failure);
            }
        })
        .map(drop)
        .map_err(|e| {
            error!("Failed to spawn URL-open thread: {e}");
            LinkFailure::Opener
        })
}

/// What the worker thread does: open `target`, and give the failure the user
/// is to be told of. `now` is the clock that times the opener.
fn failure_to_report(
    target: &str,
    system: impl FnOnce(&str) -> std::io::Result<()>,
    mut now: impl FnMut() -> Instant,
) -> Option<LinkFailure> {
    let mut asked = None;
    let failure = open_checked(target, |target| {
        asked = Some(now());
        system(target)
    })
    .err()?;
    // A target refused before the opener was asked has taken it no time.
    let after = asked.map_or(Duration::ZERO, |asked| now().duration_since(asked));
    is_worth_reporting(failure, after).then_some(failure)
}

/// Check `target` against the file it names, and hand it to `system`.
fn open_checked(
    target: &str,
    system: impl FnOnce(&str) -> std::io::Result<()>,
) -> Result<(), LinkFailure> {
    let decision = decide_open(target);
    if let LinkOpenDecision::Refused(reason) = decision {
        refuse_logged(target, decision);
        return Err(LinkFailure::Refused(reason));
    }
    system(target).map_err(|e| {
        error!("Failed to open hyperlink: {e}");
        // The target is terminal output, so only its length is logged.
        debug!("Failed hyperlink target: {} bytes", target.len());
        LinkFailure::Opener
    })
}

/// Hand `target` to the platform opener. A test never does.
fn system_open(target: &str) -> std::io::Result<()> {
    if cfg!(test) {
        return Err(std::io::Error::other("tests open nothing"));
    }
    open::that(target)
}

/// Log a refusal (reason at warn, the target's length at debug) and
/// return whether `decision` refused `target`.
fn refuse_logged(target: &str, decision: LinkOpenDecision) -> bool {
    let LinkOpenDecision::Refused(reason) = decision else {
        return false;
    };
    warn!("Refusing to open hyperlink: {reason:?}");
    // The target is terminal output, so only its length is logged.
    debug!("Refused hyperlink target: {} bytes", target.len());
    true
}

#[cfg(test)]
mod tests {
    use super::LinkOpenDecision::{Open, Refused};
    use super::LinkRefusal::{
        ExecutableTarget, MailtoAttachment, NotAUrl, RemoteFileHost, SchemeNotAllowed, UncPath,
    };
    use super::*;

    #[test]
    fn allowed_targets_open() {
        for target in [
            "https://example.com/x",
            "HTTP://EXAMPLE.COM",
            "ftp://h/x",
            "mailto:a@b.c",
            "file:///home/u/x.txt",
            "file://localhost/tmp/x",
            "file:/home/u/x.txt",
            "file:///C:/Users/u/x.txt",
            // Directories and extension-less names are opened in the file
            // manager / default handler.
            "file:///home/u/projects/",
            "file:///home/u/README",
            "file:///home/u/archive.tar.gz",
            // An extension that merely contains a launcher name is not one.
            "file:///home/u/x.shtml",
            "file:///home/u/notes.txt?x=1#frag",
            "mailto:a@b.c?subject=hi&body=attached%20below",
            "mailto:a@b.c?cc=d@e.f",
        ] {
            assert_eq!(classify_link(target), Open, "{target}");
        }
    }

    #[test]
    fn refused_targets_are_refused() {
        let cases: &[(&str, LinkRefusal)] = &[
            ("javascript:alert(1)", SchemeNotAllowed),
            ("ms-msdt:/id", SchemeNotAllowed),
            ("search-ms:query=x", SchemeNotAllowed),
            ("smb://h/s", SchemeNotAllowed),
            ("file://attacker/share/x", RemoteFileHost),
            ("file:////attacker/share/x", RemoteFileHost),
            ("file://localhost//attacker/share", RemoteFileHost),
            ("file:///%2F%2Fattacker/share", RemoteFileHost),
            ("file:///%2fattacker/share", RemoteFileHost),
            ("file:///\\\\attacker\\share", UncPath),
            ("file:///%5C%5Cattacker/share", UncPath),
            ("file:relative.txt", NotAUrl),
            ("file://", NotAUrl),
            ("\\\\attacker\\share\\x", UncPath),
            ("//attacker/share", UncPath),
            ("/home/u/x.desktop", NotAUrl),
            ("C:\\x.exe", NotAUrl),
            ("x.command", NotAUrl),
            ("http:example.com", NotAUrl),
            ("https://exa mple.com", NotAUrl),
            ("https://example.com/\x07", NotAUrl),
            ("", NotAUrl),
            (":nope", NotAUrl),
            ("1http://x", NotAUrl),
            ("file:///home/u/x.desktop", ExecutableTarget),
            ("mailto:a@b.c?attach=/etc/passwd", MailtoAttachment),
        ];
        for (target, reason) in cases {
            assert_eq!(classify_link(target), Refused(*reason), "{target:?}");
        }
    }

    #[test]
    fn every_launcher_extension_is_refused_for_file_targets() {
        for extension in LAUNCHER_EXTENSIONS {
            for target in [
                format!("file:///home/u/x.{extension}"),
                format!("file:///home/u/x.{}", extension.to_ascii_uppercase()),
                format!("file://localhost/tmp/dir.v1/run.{extension}"),
            ] {
                assert_eq!(
                    classify_link(&target),
                    Refused(ExecutableTarget),
                    "{target}"
                );
            }
        }
    }

    #[test]
    fn launcher_extensions_are_found_through_encoding_and_decoration() {
        for target in [
            // Percent-encoded dot, letters and separators.
            "file:///home/u/x%2Edesktop",
            "file:///home/u/x.%64esktop",
            "file:///home/u/x.DeSkToP",
            "file:///home/u/dir%2Fx.command",
            // Query / fragment after the launcher name, or after a decoy.
            "file:///home/u/x.desktop?a=b",
            "file:///home/u/x.desktop#frag",
            "file:///home/u/x.txt?y.desktop",
            // Trailing separators, dots, spaces and NTFS streams.
            "file:///Applications/Foo.app/",
            "file:///home/u/x.exe.",
            "file:///home/u/x.exe%20",
            "file:///home/u/x.exe:Zone.Identifier",
            "file:///C:/Windows/System32/calc.exe",
            // Backslash separator (encoded) before the name.
            "file:///home/u/dir%5Cx.bat",
        ] {
            assert!(
                matches!(classify_link(target), Refused(_)),
                "{target} must be refused"
            );
        }
        // The encoded-backslash and encoded-slash-leading forms are refused
        // as UNC; the rest are refused as executable targets.
        assert_eq!(
            classify_link("file:///home/u/x%2Edesktop"),
            Refused(ExecutableTarget)
        );
        assert_eq!(
            classify_link("file:///Applications/Foo.app/"),
            Refused(ExecutableTarget)
        );
        assert_eq!(
            classify_link("file:///home/u/x.exe:Zone.Identifier"),
            Refused(ExecutableTarget)
        );
    }

    #[test]
    fn mailto_attachment_parameters_are_refused() {
        for target in [
            "mailto:a@b.c?attach=/etc/passwd",
            "mailto:a@b.c?ATTACH=/etc/passwd",
            "mailto:a@b.c?attachment=/etc/passwd",
            "mailto:a@b.c?subject=hi&attach=/etc/passwd",
            "mailto:a@b.c?subject=hi;attachment=/etc/passwd",
            // Percent-encoded key, and an encoded `?` separator.
            "mailto:a@b.c?%61ttach=/etc/passwd",
            "mailto:a@b.c?subject=hi&%41TTACHMENT=/etc/passwd",
            "mailto:a@b.c%3Fattach=/etc/passwd",
        ] {
            assert_eq!(classify_link(target), Refused(MailtoAttachment), "{target}");
        }
    }

    #[test]
    fn mailto_with_attachment_word_only_in_a_value_is_allowed() {
        for target in [
            "mailto:attach@b.c",
            "mailto:a@b.c?subject=attach",
            "mailto:a@b.c?body=please%20attach%20the%20file",
            "mailto:a@b.c?subject=attachment=x",
        ] {
            assert_eq!(classify_link(target), Open, "{target}");
        }
    }

    #[test]
    fn percent_decode_passes_malformed_escapes_through() {
        assert_eq!(percent_decode("a%2Fb"), b"a/b");
        assert_eq!(percent_decode("100%"), b"100%");
        assert_eq!(percent_decode("%zz%4"), b"%zz%4");
        assert_eq!(percent_decode("%e9"), [0xe9]);
    }

    /// Percent-encode everything but unreserved characters and `/`.
    #[cfg(unix)]
    fn file_url(path: &std::path::Path) -> String {
        use std::fmt::Write as _;
        use std::os::unix::ffi::OsStrExt;

        let mut url = String::from("file://");
        for &b in path.as_os_str().as_bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-') {
                url.push(char::from(b));
            } else {
                let _ = write!(url, "%{b:02X}");
            }
        }
        url
    }

    #[cfg(unix)]
    #[test]
    fn unix_execute_bit_makes_a_file_target_refused() {
        use std::os::unix::fs::PermissionsExt;

        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let file = dir.path().join("payload.txt");
        std::fs::write(&file, b"data").expect("write");
        let url = file_url(&file);

        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        assert_eq!(decide_open(&url), Open, "non-executable file opens");

        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert_eq!(
            decide_open(&url),
            Refused(ExecutableTarget),
            "executable file is refused despite a harmless extension"
        );
        // The pure classifier does not stat.
        assert_eq!(classify_link(&url), Open);

        // Any single execute bit counts.
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o601)).expect("chmod");
        assert_eq!(decide_open(&url), Refused(ExecutableTarget));
    }

    #[cfg(unix)]
    #[test]
    fn unix_directories_and_missing_paths_are_not_treated_as_executables() {
        use std::os::unix::fs::PermissionsExt;

        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        // Directories always carry execute bits; they open in the file manager.
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        assert_eq!(decide_open(&file_url(dir.path())), Open);
        assert_eq!(
            decide_open(&file_url(&dir.path().join("missing.txt"))),
            Open
        );
        // Non-file schemes never reach the stat.
        assert_eq!(decide_open("https://example.com/x"), Open);
    }

    #[test]
    fn every_auto_detected_scheme_is_allowed() {
        // A scheme added to auto-detection without a matching allow-list entry
        // would produce links that refuse to open; this fails instead.
        for scheme in freminal_terminal_emulator::AUTO_DETECT_SCHEMES {
            let scheme = std::str::from_utf8(scheme).expect("scheme literals are ASCII");
            // The smallest valid target for the scheme's shape: `file:` needs
            // an absolute path, `mailto:` an address, the rest a host.
            let rest = match scheme {
                "file://" => "/tmp/x",
                "mailto:" => "a@b.c",
                _ => "example.com",
            };
            let target = format!("{scheme}{rest}");
            assert_eq!(classify_link(&target), Open, "{target}");
        }
    }

    #[test]
    fn the_worker_wakes_only_after_its_failure_can_be_taken() {
        use std::sync::mpsc::channel;

        let mut route = LinkRoute::default();
        route.set_opener(Box::new(|target, report| {
            open_link_using(target, report, |_| Err(std::io::Error::other("no opener")))
        }));
        let (woken, wakes) = channel();
        route.open(
            PaneId::first(),
            "https://a.example/".to_owned(),
            move || {
                let _ = woken.send(());
            },
        );
        wakes
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("woken");
        let failures: Vec<_> = route.take_failures().collect();
        assert_eq!(failures, [(PaneId::first(), LinkFailure::Opener)]);
        assert_eq!(route.take_failures().count(), 0);
    }

    #[test]
    fn a_target_refused_at_once_is_waiting_when_open_returns() {
        let route = LinkRoute::default();
        route.open(PaneId::first(), "ssh://host/x".to_owned(), || {});
        let failures: Vec<_> = route.take_failures().collect();
        assert_eq!(
            failures,
            [(PaneId::first(), LinkFailure::Refused(SchemeNotAllowed))]
        );
    }

    /// A clock that reads `first`, and then `after` later.
    fn clock(after: Duration) -> impl FnMut() -> Instant {
        let first = Instant::now();
        let mut reads = [first, first + after].into_iter();
        move || reads.next().expect("the clock is read twice")
    }

    #[test]
    fn an_opener_that_fails_is_reported_only_if_it_fails_soon() {
        let failing = |_: &str| Err(std::io::Error::other("no opener"));
        for (after, reported) in [
            (Duration::ZERO, Some(LinkFailure::Opener)),
            (OPENER_FAILURE_WINDOW, Some(LinkFailure::Opener)),
            (OPENER_FAILURE_WINDOW + Duration::from_nanos(1), None),
            (Duration::from_secs(3600), None),
        ] {
            let told = failure_to_report("https://a.example/", failing, clock(after));
            assert_eq!(told, reported, "{after:?}");
        }
    }

    #[test]
    fn a_refusal_is_reported_however_long_it_took() {
        let refusal = LinkFailure::Refused(ExecutableTarget);
        assert!(is_worth_reporting(refusal, Duration::from_secs(3600)));
        let told = failure_to_report("file:///home/u/x.desktop", |_| Ok(()), Instant::now);
        assert_eq!(told, Some(refusal));
    }

    #[test]
    fn a_target_that_opens_is_reported_by_nothing() {
        let told = failure_to_report("https://a.example/", |_| Ok(()), Instant::now);
        assert_eq!(told, None);
    }

    #[test]
    fn the_worker_does_not_hand_a_refused_target_to_the_system() {
        let mut asked = false;
        let failure = open_checked("file:///home/u/x.desktop", |_| {
            asked = true;
            Ok(())
        });
        assert_eq!(failure, Err(LinkFailure::Refused(ExecutableTarget)));
        assert!(!asked);
    }

    #[test]
    fn a_refused_target_is_logged_by_length_never_by_content() {
        let target = "javascript:SECRETSECRET".to_owned();
        let decision = classify_link(&target);
        assert!(matches!(decision, Refused(_)), "{decision:?}");

        let mut refused = false;
        let logged = freminal_terminal_emulator::log_capture::capture(|| {
            refused = refuse_logged(&target, decision);
        });

        assert!(refused);
        for (level, text) in &logged {
            assert!(
                !text.contains("SECRETSECRET"),
                "the target leaked into a {level} log line: {text}"
            );
        }
        assert!(
            logged
                .iter()
                .any(|(level, text)| *level == tracing::Level::WARN
                    && text.contains("Refusing to open hyperlink")),
            "the refusal warning is still logged: {logged:?}"
        );
        assert!(
            logged
                .iter()
                .any(|(_, text)| text.contains("Refused hyperlink target: 23 bytes")),
            "the target's length is logged: {logged:?}"
        );
    }
}

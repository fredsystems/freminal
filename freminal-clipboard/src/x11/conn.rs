//! Connecting to the X server and the small protocol helpers every X11
//! thread uses.
//!
//! Every connection is an `x11rb` `RustConnection`: the pure-Rust connection,
//! with no libxcb and no foreign calls.

use x11rb::connection::Connection;
use x11rb::errors::{ConnectError, ConnectionError, ReplyError, ReplyOrIdError};
use x11rb::protocol::xproto::{
    Atom, ConnectionExt as _, CreateWindowAux, EventMask, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT};

/// An X request failed, with nothing of the server's description kept: it is
/// free text, and clipboard code never logs free text from a peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    /// The server could not be reached or refused the connection.
    #[error("the X server could not be reached")]
    Connect,
    /// The connection broke, or the server answered with an error.
    #[error("the X connection failed")]
    Protocol,
}

impl From<ConnectError> for Failure {
    fn from(error: ConnectError) -> Self {
        tracing::debug!(%error, "X11 clipboard could not connect");
        Self::Connect
    }
}

impl From<ConnectionError> for Failure {
    fn from(error: ConnectionError) -> Self {
        tracing::debug!(%error, "X11 clipboard connection error");
        Self::Protocol
    }
}

impl From<ReplyError> for Failure {
    fn from(error: ReplyError) -> Self {
        tracing::debug!(%error, "X11 clipboard request failed");
        Self::Protocol
    }
}

impl From<ReplyOrIdError> for Failure {
    fn from(error: ReplyOrIdError) -> Self {
        tracing::debug!(%error, "X11 clipboard request failed");
        Self::Protocol
    }
}

/// Whether atom interning may create atoms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interning {
    /// Create the atom if the server has none of that name.
    Create,
    /// Return `NONE` for a name the server does not know. A name nobody has
    /// interned cannot be the target of any selection, so a read need not
    /// create it.
    ExistingOnly,
}

/// A connection with one hidden 1x1 `InputOnly` window.
pub struct HiddenWindow {
    pub conn: RustConnection,
    pub window: Window,
}

/// Connects to the server named by `$DISPLAY` and creates a hidden window
/// selecting `event_mask`.
///
/// # Errors
///
/// [`Failure::Connect`] when the server cannot be reached, [`Failure::Protocol`]
/// when the window cannot be made.
pub fn open_hidden_window(event_mask: EventMask) -> Result<HiddenWindow, Failure> {
    let (conn, screen) = RustConnection::connect(None)?;
    let root = conn
        .setup()
        .roots
        .get(screen)
        .ok_or(Failure::Protocol)?
        .root;
    let window = conn.generate_id()?;
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        COPY_FROM_PARENT,
        &CreateWindowAux::new().event_mask(event_mask),
    )?
    .check()?;
    Ok(HiddenWindow { conn, window })
}

/// Interns every name in `names` in one pipelined batch and returns the atoms
/// in the same order.
///
/// # Errors
///
/// [`Failure::Protocol`] when a request fails.
pub fn intern_all<const N: usize>(
    conn: &RustConnection,
    names: [&str; N],
    interning: Interning,
) -> Result<[Atom; N], Failure> {
    let existing_only = interning == Interning::ExistingOnly;
    let cookies = names
        .iter()
        .map(|name| conn.intern_atom(existing_only, name.as_bytes()))
        .collect::<Result<Vec<_>, _>>()?;
    let atoms = cookies
        .into_iter()
        .map(|cookie| cookie.reply().map(|reply| reply.atom))
        .collect::<Result<Vec<Atom>, _>>()?;
    atoms.try_into().map_err(|_| Failure::Protocol)
}

/// Interns `names` (any number) in one pipelined batch and returns the atoms
/// in the same order; with [`Interning::ExistingOnly`] a name the server does
/// not know comes back as `NONE`.
///
/// # Errors
///
/// [`Failure::Protocol`] when a request fails.
pub fn intern_many(
    conn: &RustConnection,
    names: &[String],
    interning: Interning,
) -> Result<Vec<Atom>, Failure> {
    let existing_only = interning == Interning::ExistingOnly;
    let cookies = names
        .iter()
        .map(|name| conn.intern_atom(existing_only, name.as_bytes()))
        .collect::<Result<Vec<_>, _>>()?;
    cookies
        .into_iter()
        .map(|cookie| {
            cookie
                .reply()
                .map(|reply| reply.atom)
                .map_err(Failure::from)
        })
        .collect()
}

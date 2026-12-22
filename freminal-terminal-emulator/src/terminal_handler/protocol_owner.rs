// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which protocol subsystem a piece of per-request state belongs to.
//!
//! Consent requests and paced reply streams are both owned by a protocol
//! subsystem that finds its own state again by a key; [`ProtocolOwner`] names
//! the subsystem and carries that key, so the two registries share one type.

/// Opaque key of one file-transfer session, allocated by the file-transfer
/// subsystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionKey(u64);

impl SessionKey {
    /// The key with raw value `value`.
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// The raw value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Opaque key of one clipboard request, allocated by the clipboard subsystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestKey(u64);

impl RequestKey {
    /// The key with raw value `value`.
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// The raw value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// The protocol subsystem a request or stream belongs to, and the key it finds
/// its own state by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProtocolOwner {
    /// A file-transfer session.
    FileTransfer(SessionKey),
    /// The refusals of file-transfer starts that began no session, which share
    /// one reply stream per pane.
    FileTransferRefusals,
    /// A clipboard request.
    KittyClipboard(RequestKey),
    /// The statuses of the kitty clipboard protocol: one source per pane.
    KittyClipboardStatus,
    /// The one kitty graphics command, per pane, waiting for the user to allow
    /// it to read a file or shared-memory object.
    KittyGraphicsFile,
}

// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Kitty graphics protocol handler for [`TerminalHandler`].
//!
//! This module implements all Kitty graphics APC (`_G`) command processing:
//!
//! - Dispatch (`handle_kitty_graphics`) — routes commands by action type
//! - Query (`handle_kitty_query`) — responds to `a=q` capability queries
//! - Feature query (`handle_kitty_feature_query`) — answers `a=q` with `e=`
//!   from what freminal supports, without loading anything
//! - Chunked transfer (`handle_kitty_chunk_start`, `handle_kitty_chunk`) — assembles
//!   multi-chunk payloads before dispatch
//! - Single-command path (`handle_kitty_single`) — decodes payload and places image
//! - Put (`handle_kitty_put`) — places a previously stored image by ID
//! - Payload decoding (`decode_kitty_payload`, `resolve_kitty_transmission`,
//!   `read_kitty_file`, `require_kitty_dimensions`) — resolves transmission medium
//!   and decodes pixel formats (RGB, RGBA, PNG)
//! - Image placement (`place_kitty_image`) — stores `InlineImage` and places cells
//! - Reply (`send_kitty_reply`) — sends the OK or error APC to the PTY and owns
//!   the `q=` quiet policy
//! - Delete (`handle_kitty_delete`) — removes images by various targets

use std::collections::HashSet;

use conv2::ValueFrom;
use freminal_common::buffer_states::kitty_graphics::{
    FeatureQueryTarget, HostMediaOffer, ImageUsageHint, KittyAction, KittyControlData, KittyFormat,
    KittyGraphicsCommand, KittyGraphicsError, KittyResponseId, KittyTransmission, SentFlagValues,
    format_feature_query_reply_body, format_kitty_response_body,
};

use freminal_buffer::buffer::{ImagePlacementMode, PlaceImageRequest, PlacementCursor};
use freminal_buffer::image_store::{
    AnimationRunMode, FrameSeek, ImagePixelFormat, ImageProtocol, InlineImage, SourceCrop,
    SubCellOffset, next_image_id, next_placement_instance_id,
};
use freminal_buffer::placement_store::{
    MAX_RELATIVE_PLACEMENT_DEPTH, Placement, PlacementAnchor, PlacementError, PlacementInstance,
    PlacementKey, PlacementRef, PlacementSelector, PlacementSize, PlacementsGeneration,
    RemovedPlacements, RowClip, VirtualPolicy,
};

use super::TerminalHandler;
use super::chunk_assembler::{BoundedChunkAssembler, ChunkEncoding, ChunkLimits};
use super::graphics_consent::{ImageEntry, ImageGate, ImageRefusal};
#[cfg(unix)]
use super::host_fs::FileIdentity;
use super::host_fs::{HostFileError, is_refused_kitty_path, open_regular_kitty_file};
use super::kitty_placement_size::{
    KittyPlacementBasis, kitty_placement_size, kitty_virtual_placement_size,
};
use super::placement_evictions::log_placement_evictions;
use super::{KittyImageState, KittyTransfer, ReplacedImage};
use crate::ansi_components::apc::MAX_APC_BYTES;

/// Default gap (ms) kitty applies to a newly-created animation frame when
/// `z=` is absent or `0`. The root frame's default gap is `0` (gapless,
/// tracked separately via `InlineImage::root_gap_ms`), and playback skips a
/// gapless frame. This is the only place the default lives: the GUI clock
/// reads the stored gaps as they are.
const DEFAULT_ANIMATION_FRAME_GAP_MS: u32 = 40;

/// Where an `a=f` frame transmission writes its pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameWrite {
    /// Rewrite the existing frame with this 1-based number (`r=N`, N within
    /// the frame count). The canvas is that frame itself.
    Edit(u32),
    /// Append a new frame (no `r=`, or `r=` past the end of the frames).
    Append,
}

impl FrameWrite {
    /// Resolve the `r=` key against an image's frame count: a frame that
    /// exists is edited, anything else (absent, `0`, or past the end) appends.
    fn resolve(r: Option<u32>, frame_count: usize) -> Self {
        match r.filter(|&frame| frame > 0) {
            Some(frame) if usize::value_from(frame).is_ok_and(|n| n <= frame_count) => {
                Self::Edit(frame)
            }
            _ => Self::Append,
        }
    }

    /// The usage hint of the frame this write produces.
    ///
    /// The frame is built from the command's own data and from the frame it is
    /// composited onto: the edited frame, or the base frame `c=` of a new one
    /// (a new frame on a fresh canvas has no other source). It is transient if
    /// either source is.
    fn composed_usage_hint(
        self,
        cmd: &KittyGraphicsCommand,
        image: &InlineImage,
    ) -> ImageUsageHint {
        let base_frame = match self {
            Self::Edit(frame) => Some(frame),
            Self::Append => cmd.control.display_cols.filter(|&frame| frame > 0),
        };
        let base_hint = base_frame
            .and_then(|frame| image.frame_usage_hint(frame))
            .unwrap_or_default();
        cmd.control.usage_hint.merged_with(base_hint)
    }
}

/// What a Kitty delete (`a=d`) does with the image *data* once the placements
/// are gone.
///
/// The protocol spells this as the case of the `d=` key: lowercase
/// (`d=a`, `d=i`, ...) removes placements only, uppercase (`d=A`, `d=I`, ...)
/// also frees the stored image data when nothing else references it. The parser
/// surfaces that as `KittyControlData::delete_free_data`, a protocol-format
/// flag; everything below the dispatch takes this enum instead of a bare
/// `bool`, so a call site reads `Keep` or `Free` rather than `true`/`false`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImageDataDisposition {
    /// Remove the placements; keep the image data (lowercase `d=`).
    Keep,
    /// Also free the image data when nothing else references it (uppercase
    /// `d=`).
    Free,
}

impl ImageDataDisposition {
    /// Whether the image data is to be freed.
    const fn frees_data(self) -> bool {
        matches!(self, Self::Free)
    }
}

impl From<bool> for ImageDataDisposition {
    /// The protocol boundary: `KittyControlData::delete_free_data`.
    fn from(delete_free_data: bool) -> Self {
        if delete_free_data {
            Self::Free
        } else {
            Self::Keep
        }
    }
}

/// Maximum number of decoded bytes accepted for one Kitty graphics image.
///
/// 400 MiB (419,430,400 bytes). kitty's own `MAX_DATA_SZ` is 400,000,000
/// bytes; freminal's cap is about 5% looser, which admits the same images
/// (a 10000 x 10000 RGBA image is exactly 400,000,000 bytes). It caps both a
/// chunked transfer's assembled payload and a `t=f` / `t=t` file.
const MAX_KITTY_DATA_BYTES: usize = 400 * 1024 * 1024;

/// Maximum number of bytes read from a `t=f` / `t=t` file transmission.
///
/// The same cap as [`MAX_KITTY_DATA_BYTES`] (400 MiB; kitty's `MAX_DATA_SZ` is
/// 400,000,000 bytes). The read is first limited to the `S` window, or to the
/// pixel size for raw formats; a read that would still exceed this cap is
/// rejected outright rather than truncated.
const MAX_KITTY_FILE_BYTES: usize = MAX_KITTY_DATA_BYTES;

/// The largest `s=` or `v=` (in pixels) a raw or animation-frame
/// transmission may name, and the widest or tallest PNG freminal decodes.
///
/// Matches kitty's own limit (10000 pixels per side). At four bytes per pixel
/// the largest accepted raw image is 400,000,000 bytes, which is below
/// [`MAX_KITTY_DATA_BYTES`], so a dimension that passes this check can never
/// ask for more data than a transfer may carry.
const MAX_KITTY_IMAGE_DIMENSION: u32 = 10_000;

/// The most memory the PNG decoder may allocate at once, in bytes (512 MiB).
///
/// This is the `image` crate's default, set explicitly so a change to that
/// default cannot widen what a PNG sent by a terminal program may allocate.
/// A 10000 x 10000 RGBA8 image (400,000,000 bytes) fits; a 16-bit RGBA image of
/// that size does not and is refused as too large to decode.
const MAX_KITTY_PNG_DECODE_ALLOC_BYTES: u64 = 512 * 1024 * 1024;

/// The caps applied to a chunked Kitty graphics transfer.
///
/// A chunk is at most one APC sequence ([`MAX_APC_BYTES`]); the assembled
/// payload is at most [`MAX_KITTY_DATA_BYTES`].
const KITTY_CHUNK_LIMITS: ChunkLimits = ChunkLimits {
    max_chunk_bytes: MAX_APC_BYTES,
    max_total_bytes: MAX_KITTY_DATA_BYTES,
};

/// The wire text of [`KittyGraphicsError::HostMediumUnreadable`], pinned
/// independently of the variant so tests catch a change to the reply bytes.
#[cfg(test)]
const KITTY_FILE_ERROR_RESPONSE: &str = "EBADF:Failed to read image file";

/// Whether `medium` makes the terminal read a host file or shared-memory
/// object chosen by the sender (`t=f`, `t=t`, `t=s`), as opposed to carrying
/// the image inline (`t=d`).
///
/// No wildcard: a new medium must be classified here.
const fn medium_reads_host(medium: KittyTransmission) -> bool {
    match medium {
        KittyTransmission::Direct => false,
        KittyTransmission::File | KittyTransmission::TempFile | KittyTransmission::SharedMemory => {
            true
        }
    }
}

#[cfg(any(test, feature = "test-utils"))]
thread_local! {
    /// How many times a host medium was opened to be read on this thread; see
    /// [`TerminalHandler::host_media_opens_attempted`].
    static HOST_MEDIA_OPENS_ATTEMPTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The reply to send for a failure to turn a `medium` transmission into an
/// image.
///
/// For a host-reading medium every failure collapses to
/// [`KittyGraphicsError::HostMediumUnreadable`], whatever the detailed `error`
/// is: the distinction between "missing", "wrong size", "not a PNG" and so on
/// would let a remote party probe the host's files. It is also the reply when
/// file-backed transmission is refused by configuration, so a client cannot
/// tell "disabled" from "unreadable". Direct transmission keeps its detailed
/// `error`. The detailed reason belongs in the debug log.
const fn medium_error_reply(
    medium: KittyTransmission,
    error: KittyGraphicsError,
) -> KittyGraphicsError {
    if medium_reads_host(medium) {
        KittyGraphicsError::HostMediumUnreadable
    } else {
        error
    }
}

/// The transmission medium `control` selects (`t=`, default direct).
pub(super) fn kitty_medium(control: &KittyControlData) -> KittyTransmission {
    control.transmission.unwrap_or(KittyTransmission::Direct)
}

/// The `s` and `v` of a raw-format command, or why they cannot be used: either
/// is missing, either is zero, or either is past [`MAX_KITTY_IMAGE_DIMENSION`].
///
/// The one check of a raw image's declared size, shared by the decode and by
/// the consent gate, which refuses a host-medium command that would fail it
/// before asking the user about it.
pub(super) fn raw_dimensions(control: &KittyControlData) -> Result<(u32, u32), KittyGraphicsError> {
    let width = control.src_width.ok_or(KittyGraphicsError::MissingWidth)?;
    let height = control
        .src_height
        .ok_or(KittyGraphicsError::MissingHeight)?;
    if width == 0 || height == 0 {
        return Err(KittyGraphicsError::ZeroDimension);
    }
    if width > MAX_KITTY_IMAGE_DIMENSION || height > MAX_KITTY_IMAGE_DIMENSION {
        return Err(KittyGraphicsError::ImageDimensionsTooLarge);
    }
    Ok((width, height))
}

/// Whether an animation frame names a rectangle past
/// [`MAX_KITTY_IMAGE_DIMENSION`], whatever its pixel format.
pub(super) fn frame_rect_oversize(control: &KittyControlData) -> bool {
    let oversize =
        |dimension: Option<u32>| dimension.is_some_and(|pixels| pixels > MAX_KITTY_IMAGE_DIMENSION);
    oversize(control.src_width) || oversize(control.src_height)
}

/// Substring a `t=t` file's path must contain before freminal will delete it.
const KITTY_TEMP_FILE_MARKER: &str = "tty-graphics-protocol";

/// Why a Kitty file transmission (`t=f` / `t=t`) was refused, or why the
/// `t=t` cleanup of the file could not be carried out.
///
/// Never sent to the client (see [`KittyGraphicsError::HostMediumUnreadable`]); it exists
/// for the debug log.
#[derive(Debug, thiserror::Error)]
enum KittyFileError {
    #[error("path is not valid UTF-8")]
    NotUtf8,
    #[error("path is not absolute")]
    NotAbsolute,
    /// The path is not a drive-letter absolute path (UNC, device, verbatim,
    /// or drive-relative), so resolving it could contact a remote host.
    #[cfg(windows)]
    #[error("path is not a local drive-letter path")]
    NotLocalPath,
    #[error("failed to canonicalise path: {0}")]
    Canonicalize(std::io::Error),
    #[error("path is under a refused prefix (/proc, /sys, /dev)")]
    RefusedPrefix,
    #[error("failed to open file: {0}")]
    Open(std::io::Error),
    #[error("not a regular file")]
    NotRegularFile,
    #[error("failed to read file: {0}")]
    Read(std::io::Error),
    #[error("file exceeds the {MAX_KITTY_FILE_BYTES}-byte limit")]
    TooLarge,
    /// The file ended before the requested range did, or the offset is at or
    /// past its end.
    #[error("file is shorter than the requested range")]
    ShortRead,
    /// The path no longer resolves to the object that was opened.
    #[cfg(any(unix, windows))]
    #[error("path no longer resolves to the opened file")]
    ChangedDuringOpen,
    /// The path has no parent directory or no file name to delete by.
    #[cfg(unix)]
    #[error("path has no parent directory or file name")]
    DeleteTargetInvalid,
    /// The entry at the path is no longer the file that was read.
    #[cfg(unix)]
    #[error("entry is no longer the file that was read")]
    DeleteTargetChanged,
    #[error("failed to delete file: {0}")]
    Delete(std::io::Error),
}

impl From<HostFileError> for KittyFileError {
    fn from(error: HostFileError) -> Self {
        match error {
            HostFileError::Open(e) => Self::Open(e),
            HostFileError::NotRegularFile => Self::NotRegularFile,
        }
    }
}

/// What a `t=f` / `t=t` transmission intends to do with the file it reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KittyFileUse {
    /// `t=f`: read the file and leave it alone.
    Read,
    /// `t=t`: read the file, then delete it if it is a temporary file.
    Consume,
}

/// What happens to a file after it has been read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KittyFileFate {
    Keep,
    Delete,
}

/// The fate of the file at `canonical` for a transmission that `usage`
/// describes.
///
/// Only a [`KittyFileUse::Consume`] of a file that passes
/// [`may_delete_kitty_temp_file`] is deleted. It is decided before the file is
/// opened because on Windows the deletion is requested by the open itself.
fn kitty_file_fate(usage: KittyFileUse, canonical: &std::path::Path) -> KittyFileFate {
    match usage {
        KittyFileUse::Read => KittyFileFate::Keep,
        KittyFileUse::Consume => {
            if may_delete_kitty_temp_file(canonical) {
                KittyFileFate::Delete
            } else {
                KittyFileFate::Keep
            }
        }
    }
}

/// A file read for a `t=f` / `t=t` transmission.
struct LoadedKittyFile {
    /// The canonical path the file was opened through.
    canonical: std::path::PathBuf,
    /// The file contents.
    data: Vec<u8>,
    /// Whether the file is deleted once read. On Windows it already has been
    /// by the time this value exists: the handle that read it was marked for
    /// deletion and has been dropped. If the open that allows marking was
    /// refused (a sharing violation or access denied) the file was read
    /// through an ordinary open instead and this is [`KittyFileFate::Keep`].
    fate: KittyFileFate,
    /// The identity of the opened object, so a `t=t` deletion can be bound
    /// to the file that was actually read rather than to whatever the path
    /// names by then.
    #[cfg(unix)]
    identity: FileIdentity,
}

/// How a file opened for a deleting `t=t` read was obtained.
#[cfg(windows)]
enum KittyDeleteOpen {
    /// Opened with `DELETE` access, and the handle resolves to the vetted
    /// path: it may be marked for deletion once the read has run.
    Deletable(std::fs::File),
    /// `DELETE` access was refused, so the file was opened for reading only
    /// and must be left in place.
    ReadOnly(std::fs::File),
}

/// Open `canonical` for reading with the access needed to delete it by
/// handle, and confirm the handle is the file that was vetted.
///
/// Windows has no handle-relative unlink in `std`, and deleting by pathname
/// would delete whatever the path names by then. `FILE_FLAG_DELETE_ON_CLOSE`
/// is not used because it fires on every close, including when the handle
/// turns out to be a different file. Instead the open asks for `DELETE`
/// access (and shares read, write and delete, so it cannot fail on another
/// process holding the file open, which `t=t` clients routinely do), and the
/// caller marks the file for deletion with [`mark_handle_for_deletion`] only
/// after the read has run, and only for a [`KittyDeleteOpen::Deletable`]
/// handle.
///
/// The open does not follow a link in the final path component
/// (`FILE_FLAG_OPEN_REPARSE_POINT`), so a link swapped in after
/// canonicalisation is opened as the link itself, and the handle is rejected
/// unless it is a regular file that is not a reparse point. The target of such
/// a link is never opened, read or deleted, and neither is the link.
///
/// The path the handle resolves to (`GetFinalPathNameByHandleW`) must equal
/// `canonical`. A handle that resolves elsewhere means the path was swapped
/// between canonicalisation and the open; it is refused as
/// [`KittyFileError::ChangedDuringOpen`], so nothing is read or deleted.
///
/// Asking for `DELETE` access can be refused (a sharing violation, because
/// another process holds the file open without `FILE_SHARE_DELETE`, or access
/// denied, for example on a read-only file). The image must still load, so
/// that refusal falls back to an ordinary read-only open that is never
/// deleted.
#[cfg(windows)]
fn open_regular_kitty_file_for_delete(
    canonical: &std::path::Path,
) -> Result<KittyDeleteOpen, KittyFileError> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Foundation::GENERIC_READ;
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let file = match std::fs::OpenOptions::new()
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(canonical)
    {
        Ok(file) => file,
        Err(e) if delete_open_refusal_allows_plain_read(&e) => {
            tracing::debug!(
                "Kitty graphics: not deleting the file: open with delete access refused ({e}); reading without deletion"
            );
            return Ok(KittyDeleteOpen::ReadOnly(open_regular_kitty_file(
                canonical,
            )?));
        }
        Err(e) => return Err(KittyFileError::Open(e)),
    };

    let metadata = file.metadata().map_err(KittyFileError::Open)?;
    if !metadata.is_file() || is_reparse_point_attributes(metadata.file_attributes()) {
        return Err(KittyFileError::NotRegularFile);
    }

    let final_path = final_path_of_handle(&file).map_err(KittyFileError::Open)?;
    match check_handle_path(&final_path, canonical) {
        HandlePathCheck::Matched => Ok(KittyDeleteOpen::Deletable(file)),
        HandlePathCheck::Mismatched => Err(KittyFileError::ChangedDuringOpen),
    }
}

/// Whether the path an open handle resolves to is the path that was vetted.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HandlePathCheck {
    Matched,
    Mismatched,
}

/// Compare the path a handle resolves to with the canonical path that was
/// vetted before the open.
///
/// Both are the normalised `\\?\` DOS form (`std::fs::canonicalize` and
/// `GetFinalPathNameByHandleW` with `VOLUME_NAME_DOS | FILE_NAME_NORMALIZED`
/// both report the on-disk spelling of the file), so the comparison is exact.
/// It is deliberately not case-insensitive: on a directory marked
/// case-sensitive, two names that differ only in case are different files, and
/// a false mismatch only costs a refused read while a false match could accept
/// a swapped entry. Pure logic, testable on every platform.
#[cfg(any(windows, test))]
fn check_handle_path(final_path: &std::ffi::OsStr, canonical: &std::path::Path) -> HandlePathCheck {
    if final_path == canonical.as_os_str() {
        HandlePathCheck::Matched
    } else {
        HandlePathCheck::Mismatched
    }
}

/// The longest path `GetFinalPathNameByHandleW` can return, in UTF-16 units
/// including the terminating NUL: the 32 767-unit extended-length path limit
/// plus one.
#[cfg(any(windows, test))]
const MAX_FINAL_PATH_UNITS: usize = 32_768;
/// The first buffer offered to `GetFinalPathNameByHandleW`; almost every path
/// fits, so the retry is the exception.
#[cfg(windows)]
const INITIAL_FINAL_PATH_UNITS: usize = 1024;
/// Calls made to `GetFinalPathNameByHandleW` before giving up: one with the
/// initial buffer, one with the size it reported, and one spare in case the
/// path grew in between.
#[cfg(windows)]
const MAX_FINAL_PATH_ATTEMPTS: usize = 3;

/// What to do after a call to `GetFinalPathNameByHandleW`.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FinalPathStep {
    /// The call succeeded; the path is this many UTF-16 units long.
    Complete(usize),
    /// The buffer was too small; call again with a buffer of this many units.
    Retry(usize),
    /// The call failed, or asked for more than [`MAX_FINAL_PATH_UNITS`].
    Failed,
}

/// Interpret the return value of `GetFinalPathNameByHandleW` for a buffer of
/// `buffer_len` units.
///
/// `0` is failure. A value below `buffer_len` is the length written, without
/// the NUL. A value at or above it is the size needed including the NUL, and is
/// honoured only up to [`MAX_FINAL_PATH_UNITS`] so a hostile or corrupt
/// answer cannot drive an unbounded allocation. Pure logic, testable on every
/// platform.
#[cfg(any(windows, test))]
fn final_path_step(returned: u32, buffer_len: usize) -> FinalPathStep {
    // An unrepresentable size is treated as an oversized one.
    let returned = usize::value_from(returned).unwrap_or(usize::MAX);
    if returned == 0 {
        FinalPathStep::Failed
    } else if returned < buffer_len {
        FinalPathStep::Complete(returned)
    } else if returned > buffer_len && returned <= MAX_FINAL_PATH_UNITS {
        FinalPathStep::Retry(returned)
    } else {
        FinalPathStep::Failed
    }
}

/// The path `file`'s handle resolves to, as the normalised DOS path.
#[cfg(windows)]
fn final_path_of_handle(file: &std::fs::File) -> std::io::Result<std::ffi::OsString> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    };

    let mut buffer = vec![0u16; INITIAL_FINAL_PATH_UNITS];
    for _ in 0..MAX_FINAL_PATH_ATTEMPTS {
        let units = u32::value_from(buffer.len())
            .map_err(|_| std::io::Error::other("final path buffer too large"))?;
        // SAFETY: FFI call; `file` owns a valid handle for the duration of the
        // call, and `buffer` is a writable allocation of exactly `units`
        // UTF-16 units that outlives it.
        let returned = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                units,
                VOLUME_NAME_DOS | FILE_NAME_NORMALIZED,
            )
        };
        match final_path_step(returned, buffer.len()) {
            FinalPathStep::Complete(len) => {
                return buffer
                    .get(..len)
                    .map(std::ffi::OsString::from_wide)
                    .ok_or_else(|| std::io::Error::other("final path length out of range"));
            }
            FinalPathStep::Retry(needed) => buffer.resize(needed, 0),
            FinalPathStep::Failed if returned == 0 => return Err(std::io::Error::last_os_error()),
            FinalPathStep::Failed => return Err(std::io::Error::other("final path too long")),
        }
    }
    Err(std::io::Error::other("final path kept changing size"))
}

/// Mark the file `file` is open on for deletion, effective when the last
/// handle to it closes.
///
/// `SetFileInformationByHandle` with `FileDispositionInfo` acts on the file
/// object the handle refers to, so the file deleted is the file that was read.
/// The handle must have been opened with `DELETE` access.
#[cfg(windows)]
fn mark_handle_for_deletion(file: &std::fs::File) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };

    // `DeleteFile` is a Win32 `BOOLEAN` (a byte); `TRUE` is 1.
    let info = FILE_DISPOSITION_INFO {
        DeleteFile: u8::from(true),
    };
    let size = u32::value_from(std::mem::size_of::<FILE_DISPOSITION_INFO>())
        .map_err(|_| std::io::Error::other("disposition info too large"))?;
    // SAFETY: FFI call; `file` owns a valid handle for the duration of the
    // call, and `info` is a live `FILE_DISPOSITION_INFO` of exactly `size`
    // bytes, which is the structure `FileDispositionInfo` names.
    let succeeded = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&info).cast(),
            size,
        )
    };
    if succeeded == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Read `canonical` on Windows, deleting it afterwards when `fate` says to.
///
/// A file whose fate is [`KittyFileFate::Delete`] is opened by
/// [`open_regular_kitty_file_for_delete`]. After the read has run, whatever its
/// outcome, the file is marked for deletion through the same handle and the
/// handle is closed, so the file is gone by the time this returns. A refused
/// delete-access open reads without deleting and reports
/// [`KittyFileFate::Keep`].
#[cfg(windows)]
fn read_vetted_kitty_file(
    _original: &std::path::Path,
    canonical: std::path::PathBuf,
    fate: KittyFileFate,
    window: FileWindow,
    cap: u64,
) -> Result<LoadedKittyFile, KittyFileError> {
    let (file, fate) = match fate {
        KittyFileFate::Keep => (open_regular_kitty_file(&canonical)?, KittyFileFate::Keep),
        KittyFileFate::Delete => match open_regular_kitty_file_for_delete(&canonical)? {
            KittyDeleteOpen::Deletable(file) => (file, KittyFileFate::Delete),
            KittyDeleteOpen::ReadOnly(file) => (file, KittyFileFate::Keep),
        },
    };

    // Read through a duplicate so the original handle stays open to carry the
    // deletion mark.
    let read = file
        .try_clone()
        .map_err(KittyFileError::Read)
        .and_then(|reader| read_file_window(reader, window, cap));

    if fate == KittyFileFate::Delete
        && let Err(e) = mark_handle_for_deletion(&file)
    {
        tracing::debug!("Kitty graphics: failed to mark the file for deletion: {e}");
    }
    drop(file);

    Ok(LoadedKittyFile {
        canonical,
        data: read?,
        fate,
    })
}

/// `ERROR_ACCESS_DENIED`.
#[cfg(any(windows, test))]
const WIN32_ERROR_ACCESS_DENIED: i32 = 5;
/// `ERROR_SHARING_VIOLATION`.
#[cfg(any(windows, test))]
const WIN32_ERROR_SHARING_VIOLATION: i32 = 32;
/// `FILE_ATTRIBUTE_REPARSE_POINT`.
#[cfg(any(windows, test))]
const WIN32_FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

/// Whether a failed delete-on-close open should fall back to an ordinary
/// read-only open.
///
/// A sharing violation or access-denied error from the open means the
/// `DELETE` access could not be granted, not that the file cannot be read.
/// Any other error (not found, a bad path) would fail the plain open too.
/// Pure logic over the raw OS error, so it is testable on every platform.
#[cfg(any(windows, test))]
fn delete_open_refusal_allows_plain_read(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(WIN32_ERROR_ACCESS_DENIED | WIN32_ERROR_SHARING_VIOLATION)
    )
}

/// Whether Windows file `attributes` mark a reparse point (symlink, junction,
/// or other link-like object). Pure logic, testable on every platform.
#[cfg(any(windows, test))]
const fn is_reparse_point_attributes(attributes: u32) -> bool {
    attributes & WIN32_FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// Bind the refused-prefix check to the object that was actually opened.
///
/// Mirrors kitty's `is_ok_to_read_image_file`: after opening, the path is
/// resolved again, vetted again, and the object it resolves to must be the
/// one the handle refers to (`samestat(stat(realpath), fstat(fd))`).
/// Without this, a path component could be swapped for a symlink into
/// `/proc`, `/sys` or `/dev` between the first canonicalisation and the open.
///
/// `/proc`, `/sys` and `/dev` are separate filesystems, so a handle opened
/// inside them cannot share `(dev, ino)` with a file at a permitted path: if
/// the identities match, the object read is the one at the vetted path.
///
/// Unix only. Other platforms have no refused prefixes (see
/// [`FileIdentity`]), so there is nothing for a swap to bypass.
///
/// Returns the identity of the opened object.
#[cfg(unix)]
fn verify_opened_kitty_file(
    file: &std::fs::File,
    original: &std::path::Path,
    canonical: &std::path::Path,
) -> Result<FileIdentity, KittyFileError> {
    let opened = FileIdentity::of(&file.metadata().map_err(KittyFileError::Open)?);

    let recanonical = std::fs::canonicalize(original).map_err(KittyFileError::Canonicalize)?;
    if is_refused_kitty_path(&recanonical) {
        return Err(KittyFileError::RefusedPrefix);
    }
    if recanonical != canonical {
        return Err(KittyFileError::ChangedDuringOpen);
    }

    let current = std::fs::metadata(&recanonical).map_err(KittyFileError::Open)?;
    if FileIdentity::of(&current) == opened {
        Ok(opened)
    } else {
        Err(KittyFileError::ChangedDuringOpen)
    }
}

/// Read at most `cap` bytes from `reader`; exceeding the cap is an error.
fn read_capped(reader: impl std::io::Read, cap: u64) -> Result<Vec<u8>, KittyFileError> {
    use std::io::Read;

    let mut data = Vec::new();
    // One byte past the cap lets us tell "exactly cap" from "more than cap".
    reader
        .take(cap.saturating_add(1))
        .read_to_end(&mut data)
        .map_err(KittyFileError::Read)?;
    match u64::value_from(data.len()) {
        Ok(len) if len <= cap => Ok(data),
        _ => Err(KittyFileError::TooLarge),
    }
}

/// The part of a `t=f` / `t=t` file, or of a `t=s` shared-memory object, a
/// transmission asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct FileWindow {
    /// Byte offset to start reading at (`O=`).
    offset: u64,
    /// Number of bytes to read (`S=`); `None` reads to the end of the file or
    /// object. An `S=0` is the same as no `S=`.
    length: Option<u64>,
    /// The most bytes worth reading, when the pixel format fixes it
    /// (`s=` x `v=` x bytes per pixel for uncompressed raw data). A longer file
    /// or object is read only this far, not refused.
    format_cap: Option<u64>,
}

/// Read the [`FileWindow`] of the already-opened, already-verified `file`.
///
/// The read goes through [`read_capped`], so nothing is allocated from the
/// sender's `S=`: the buffer grows only as bytes arrive, and a window past
/// `cap` bytes is refused as [`KittyFileError::TooLarge`]. Production passes
/// [`MAX_KITTY_FILE_BYTES`]. A read that comes up short of an
/// explicit `S=`, or that finds nothing at all (an offset at or past the end
/// of the file), is [`KittyFileError::ShortRead`].
fn read_file_window(
    mut file: std::fs::File,
    window: FileWindow,
    cap: u64,
) -> Result<Vec<u8>, KittyFileError> {
    use std::io::{Read as _, Seek as _, SeekFrom};

    file.seek(SeekFrom::Start(window.offset))
        .map_err(KittyFileError::Read)?;

    let limit = match (window.length, window.format_cap) {
        (Some(length), Some(format_cap)) => Some(length.min(format_cap)),
        (Some(bound), None) | (None, Some(bound)) => Some(bound),
        (None, None) => None,
    };
    let data = match limit {
        Some(limit) => read_capped(file.take(limit), cap)?,
        None => read_capped(file, cap)?,
    };

    // An explicit `S=` must be fully present; otherwise some data must be.
    let required = if window.length.is_some() {
        limit.unwrap_or(1).max(1)
    } else {
        1
    };
    match u64::value_from(data.len()) {
        Ok(len) if len >= required => Ok(data),
        _ => Err(KittyFileError::ShortRead),
    }
}

/// Whether `path_str` may be passed to the filesystem on Windows.
///
/// Only drive-letter absolute paths are allowed. A UNC or verbatim path
/// makes Windows open an SMB connection to the named host as soon as it is
/// resolved (even by `canonicalize`), leaking an `NTLMv2` challenge-response, so this must be checked before any filesystem
/// call. Pure string logic, so it is testable on every platform; production
/// code calls it only under `cfg(windows)`.
#[cfg(any(windows, test))]
fn kitty_path_allowed_on_windows(path_str: &str) -> bool {
    freminal_common::windows_path::classify_windows_path(path_str).is_local_absolute()
}

/// Validate, open and read the file named by a `t=f` / `t=t` payload.
///
/// `window` selects the byte range read from the opened, verified handle.
///
/// The result carries the canonical path and (on unix) the identity of the
/// opened object, so a `t=t` deletion targets exactly what was read. On
/// Windows a file whose fate is [`KittyFileFate::Delete`] is marked for
/// deletion through its handle and is gone once this function returns. On
/// either platform a marked file is also deleted when this function fails
/// after the open; see [`read_opened_kitty_file`] and
/// [`read_vetted_kitty_file`].
fn load_kitty_file(
    payload: &[u8],
    usage: KittyFileUse,
    window: FileWindow,
) -> Result<LoadedKittyFile, KittyFileError> {
    let path_str = std::str::from_utf8(payload).map_err(|_| KittyFileError::NotUtf8)?;
    // Before ANY filesystem call: `is_absolute` is true for a UNC path and
    // `canonicalize` would contact its host.
    #[cfg(windows)]
    if !kitty_path_allowed_on_windows(path_str) {
        return Err(KittyFileError::NotLocalPath);
    }
    let path = std::path::Path::new(path_str);
    if !path.is_absolute() {
        return Err(KittyFileError::NotAbsolute);
    }

    let canonical = std::fs::canonicalize(path).map_err(KittyFileError::Canonicalize)?;
    if is_refused_kitty_path(&canonical) {
        return Err(KittyFileError::RefusedPrefix);
    }

    let fate = kitty_file_fate(usage, &canonical);
    let cap = u64::value_from(MAX_KITTY_FILE_BYTES).map_err(|_| KittyFileError::TooLarge)?;
    read_vetted_kitty_file(path, canonical, fate, window, cap)
}

/// Read the file at `canonical` on unix, deleting it if `fate` says to and the
/// read fails.
///
/// Nothing is deleted before the open succeeds, so a refused policy or a
/// failed open leaves the file alone. Once `file` is open, every failure
/// ([`verify_opened_kitty_file`], a read error, an oversized file, a window
/// the file cannot supply) of a [`KittyFileFate::Delete`] file deletes it
/// through [`delete_kitty_temp_entry`], matching Windows, where the deletion
/// mark is set whatever the read did. The deletion is checked against the
/// identity of the handle that was opened, so when the path was swapped for
/// another file the replacement is refused and survives.
///
/// `cap` is the most bytes a read may return; see [`read_file_window`].
#[cfg(unix)]
fn read_opened_kitty_file(
    file: std::fs::File,
    original: &std::path::Path,
    canonical: std::path::PathBuf,
    fate: KittyFileFate,
    window: FileWindow,
    cap: u64,
) -> Result<LoadedKittyFile, KittyFileError> {
    let opened = FileIdentity::of(&file.metadata().map_err(KittyFileError::Open)?);
    let read = verify_opened_kitty_file(&file, original, &canonical)
        .and_then(|identity| read_file_window(file, window, cap).map(|data| (identity, data)));
    match read {
        Ok((identity, data)) => Ok(LoadedKittyFile {
            canonical,
            data,
            fate,
            identity,
        }),
        Err(error) => {
            if fate == KittyFileFate::Delete {
                if let Err(e) = delete_kitty_temp_entry(&canonical, opened) {
                    tracing::debug!("Kitty graphics: kept temp file after a failed read: {e}");
                } else {
                    tracing::debug!("Kitty graphics: deleted temp file after a failed read");
                }
            }
            Err(error)
        }
    }
}

/// Open and read the file at `canonical` on unix. See
/// [`read_opened_kitty_file`] for what a failure does to the file.
#[cfg(unix)]
fn read_vetted_kitty_file(
    original: &std::path::Path,
    canonical: std::path::PathBuf,
    fate: KittyFileFate,
    window: FileWindow,
    cap: u64,
) -> Result<LoadedKittyFile, KittyFileError> {
    let file = open_regular_kitty_file(&canonical)?;
    read_opened_kitty_file(file, original, canonical, fate, window, cap)
}

/// Whether a `t=t` file at `canonical` may be deleted after reading.
///
/// Requires both that the file lives inside a known temporary directory
/// (`temp_dir()`, `/tmp` or `/dev/shm`, each canonicalised) and that its path
/// contains `tty-graphics-protocol`, so a client cannot use `t=t` to delete
/// arbitrary readable files.
fn may_delete_kitty_temp_file(canonical: &std::path::Path) -> bool {
    if !canonical.to_string_lossy().contains(KITTY_TEMP_FILE_MARKER) {
        return false;
    }
    [
        std::env::temp_dir(),
        std::path::PathBuf::from("/tmp"),
        std::path::PathBuf::from("/dev/shm"),
    ]
    .iter()
    .filter_map(|dir| std::fs::canonicalize(dir).ok())
    .any(|dir| canonical.starts_with(dir))
}

/// Delete the `t=t` file that `loaded` was read from.
///
/// The caller has already decided the file may be deleted
/// ([`may_delete_kitty_temp_file`]). The deletion is bound to the file that
/// was read rather than to the pathname:
///
/// 1. the parent directory is opened (`O_NOFOLLOW | O_DIRECTORY`), fixing
///    the directory the entry is resolved in;
/// 2. the entry is opened relative to that directory handle (`O_NOFOLLOW`)
///    and must be a regular file with the same `(dev, ino)` as the file that
///    was read;
/// 3. only then is the entry unlinked, relative to the same directory handle.
///
/// Residual: there is still a window between steps 2 and 3 in which the
/// entry can be replaced, but within a fixed directory handle the only thing
/// that can be removed is a name that was just verified to be a link to the
/// inode that was read, or a replacement placed by someone with write access
/// to that directory. Pathname resolution can no longer redirect the unlink
/// to a different directory.
#[cfg(unix)]
fn delete_kitty_temp_file(loaded: &LoadedKittyFile) -> Result<(), KittyFileError> {
    delete_kitty_temp_entry(&loaded.canonical, loaded.identity)
}

/// Delete the entry at `canonical` if it is still the object `identity`
/// names. See [`delete_kitty_temp_file`] for the procedure and its residual
/// window; this form exists so a file whose read failed, and so produced no
/// [`LoadedKittyFile`], can be deleted the same way.
#[cfg(unix)]
fn delete_kitty_temp_entry(
    canonical: &std::path::Path,
    identity: FileIdentity,
) -> Result<(), KittyFileError> {
    use nix::fcntl::{OFlag, open, openat};
    use nix::sys::stat::Mode;
    use nix::unistd::{UnlinkatFlags, unlinkat};

    let (Some(parent), Some(name)) = (canonical.parent(), canonical.file_name()) else {
        return Err(KittyFileError::DeleteTargetInvalid);
    };

    let dirfd = open(
        parent,
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW,
        Mode::empty(),
    )
    .map_err(|e| KittyFileError::Delete(std::io::Error::from(e)))?;

    let entry = openat(
        &dirfd,
        name,
        OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| KittyFileError::Delete(std::io::Error::from(e)))?;
    let metadata = std::fs::File::from(entry)
        .metadata()
        .map_err(KittyFileError::Delete)?;
    if !metadata.is_file() || FileIdentity::of(&metadata) != identity {
        return Err(KittyFileError::DeleteTargetChanged);
    }

    unlinkat(&dirfd, name, UnlinkatFlags::NoRemoveDir)
        .map_err(|e| KittyFileError::Delete(std::io::Error::from(e)))
}

/// Confirm the deletion of the `t=t` file that `loaded` was read from.
///
/// Windows: [`load_kitty_file`] marked the file for deletion through the handle
/// that read it and dropped that handle, so the file deleted is the file read
/// (see [`open_regular_kitty_file_for_delete`]). All that is left is to report
/// an entry still present at the path, which means something else held it open
/// at the time.
#[cfg(windows)]
fn delete_kitty_temp_file(loaded: &LoadedKittyFile) -> Result<(), KittyFileError> {
    if loaded.canonical.exists() {
        Err(KittyFileError::Delete(std::io::Error::other(
            "file still present after its handle was closed",
        )))
    } else {
        Ok(())
    }
}

/// The layout of the pixel buffer [`TerminalHandler::decode_kitty_payload`]
/// produces for a transmission with this control data.
///
/// Every colour format is decoded to RGBA; only `f=8` and `f=16` keep their
/// palette indices.
const fn kitty_pixel_format(control: &KittyControlData) -> ImagePixelFormat {
    match control.format {
        Some(KittyFormat::Indexed8) => ImagePixelFormat::Indexed8,
        Some(KittyFormat::IndexedAlpha16) => ImagePixelFormat::IndexedAlpha16,
        Some(KittyFormat::Rgb | KittyFormat::Rgba | KittyFormat::Png) | None => {
            ImagePixelFormat::Rgba8
        }
    }
}

/// The error for raw pixel data of `actual` bytes where the dimensions call
/// for `expected`: too little data is `ENODATA`, too much is `EFBIG`.
const fn raw_pixel_length_error(actual: usize, expected: usize) -> Option<KittyGraphicsError> {
    if actual < expected {
        Some(KittyGraphicsError::InsufficientData)
    } else if actual > expected {
        Some(KittyGraphicsError::TooMuchData)
    } else {
        None
    }
}

/// Where the cursor goes after a placement `control` asks for: with `C=1` it
/// stays where it was, otherwise it moves past the placement's rectangle.
const fn kitty_placement_cursor(control: &KittyControlData) -> PlacementCursor {
    if control.no_cursor_movement {
        PlacementCursor::Unmoved
    } else {
        PlacementCursor::AfterRectangle
    }
}

/// The reply ids for `control` when it addressed the stored image
/// `image_key` (a store key, which may exceed `u32`).
fn reply_id_for_image(control: &KittyControlData, image_key: u64) -> KittyResponseId {
    KittyResponseId::for_command(control, u32::value_from(image_key).unwrap_or_default())
}

/// The reply ids for an `a=q` query that sent `control`.
///
/// A query is answered under its `i=` only: it echoes neither `I=` nor `p=`,
/// and one without `i=` (including one with `I=` alone) gets no reply at all.
fn query_reply_id(control: &KittyControlData) -> KittyResponseId {
    KittyResponseId {
        image_id: control.sent_image_id().unwrap_or_default(),
        ..KittyResponseId::default()
    }
}

/// The reply ids for a chunked transfer whose first chunk sent `control`.
///
/// A transfer that is a query is answered like any other query (see
/// [`query_reply_id`]), so a failure partway through its chunks echoes the
/// same ids its success would have. Every other transfer is answered under
/// all of its own ids.
fn transfer_reply_id(control: &KittyControlData) -> KittyResponseId {
    if control.action == Some(KittyAction::Query) {
        query_reply_id(control)
    } else {
        KittyResponseId::for_command(control, control.sent_image_id().unwrap_or_default())
    }
}

/// The `q=` that governs the reply to a chunked transfer.
///
/// The first chunk's `q` applies, replaced by the last chunk's when that one
/// is non-zero.
const fn chunked_transfer_quiet(first: u8, last: u8) -> u8 {
    if last == 0 { first } else { last }
}

/// Log the length of a shared-memory object name at debug level.
///
/// The name is sender-supplied, and it names an object on the host, so it never
/// appears in a log at any level; the length is the most that is recorded.
#[cfg(any(unix, windows))]
fn log_shm_object_len(context: &str, name: &str) {
    tracing::debug!(
        "Kitty graphics: {context}: object name of {} bytes",
        name.len()
    );
}

/// Why a `f=100` payload was not turned into pixels.
#[derive(Debug, thiserror::Error)]
enum KittyPngError {
    /// The header claims more than the dimension or allocation limits allow.
    #[error("PNG exceeds the decode limits: {0}")]
    OverLimit(image::ImageError),
    /// The payload is not a PNG the decoder accepts.
    #[error("PNG decode failed: {0}")]
    Malformed(image::ImageError),
}

impl KittyPngError {
    /// The reply for this failure on direct transmission. A host medium
    /// collapses it further (see [`medium_error_reply`]).
    const fn reply(&self) -> KittyGraphicsError {
        match self {
            Self::OverLimit(_) => KittyGraphicsError::ImageTooLargeToDecode,
            Self::Malformed(_) => KittyGraphicsError::PngDecodeFailed,
        }
    }
}

/// Decode `data` as a PNG, and only as a PNG, into 8-bit RGBA.
///
/// The format is fixed rather than sniffed: `f=100` is PNG, so a GIF, JPEG or
/// WebP sent under it is refused instead of reaching those decoders. The
/// header is checked against [`MAX_KITTY_IMAGE_DIMENSION`] and
/// [`MAX_KITTY_PNG_DECODE_ALLOC_BYTES`] before any pixel buffer is allocated.
fn decode_png_limited(data: &[u8]) -> Result<image::RgbaImage, KittyPngError> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_KITTY_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_KITTY_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_KITTY_PNG_DECODE_ALLOC_BYTES);

    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Png);
    reader.limits(limits);
    match reader.decode() {
        Ok(decoded) => Ok(decoded.to_rgba8()),
        Err(error @ image::ImageError::Limits(_)) => Err(KittyPngError::OverLimit(error)),
        Err(error) => Err(KittyPngError::Malformed(error)),
    }
}

/// What a transmission's pixel format allows it to carry, derived before the
/// medium is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PayloadLimits {
    /// The exact byte length uncompressed raw pixel data must have
    /// (`s=` x `v=` x bytes per pixel); `None` for PNG.
    raw_len: Option<usize>,
    /// The most an `o=z` payload may inflate to.
    max_decompressed: usize,
}

impl PayloadLimits {
    /// Limits for raw pixel data of exactly `raw_len` bytes.
    const fn raw(raw_len: usize) -> Self {
        Self {
            raw_len: Some(raw_len),
            max_decompressed: raw_len,
        }
    }

    /// Limits for PNG data: `S=` bounds the inflated size when given (the
    /// spec requires it with compression), otherwise the transfer cap does.
    fn png(data_size: Option<u32>) -> Self {
        let max_decompressed = data_size
            .filter(|&size| size > 0)
            .and_then(|size| usize::value_from(size).ok())
            .map_or(MAX_KITTY_DATA_BYTES, |size| size.min(MAX_KITTY_DATA_BYTES));
        Self {
            raw_len: None,
            max_decompressed,
        }
    }
}

/// Inflate an RFC 1950 zlib stream (kitty `o=z`), producing at most `limit`
/// bytes. Returns the decompressed bytes, or an error on malformed input or
/// if the stream inflates to more than `limit` bytes.
///
/// The bound matters because zlib compresses runs of identical bytes by a
/// factor of roughly 1000, so a payload well inside the transfer caps can
/// otherwise inflate to a size that exhausts memory. At most `limit + 1`
/// bytes are ever read from the decoder.
///
/// This is RFC 1950 "zlib" (a two-byte header + Adler-32 trailer around raw
/// DEFLATE data), not gzip (RFC 1952) and not raw DEFLATE — `o=z` in the
/// kitty spec specifically means zlib-wrapped data, hence
/// [`flate2::read::ZlibDecoder`] rather than `GzDecoder`/`DeflateDecoder`.
fn inflate_zlib(data: &[u8], limit: usize) -> Result<Vec<u8>, std::io::Error> {
    use std::io::Read as _;
    // One byte past the limit is enough to tell "exactly at" from "over".
    let read_cap = u64::value_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .take(read_cap)
        .read_to_end(&mut out)?;
    if out.len() > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("decompressed data exceeds the {limit}-byte limit"),
        ));
    }
    Ok(out)
}

/// The longest shared-memory object name accepted, in bytes (Linux and other
/// POSIX systems).
///
/// Linux and glibc cap a shared-memory name at `NAME_MAX` (255) bytes, counted
/// after the optional leading `/` (glibc's `shm_open` strips it before it
/// builds the `/dev/shm` path; see `shm_open(3)`, `ENAMETOOLONG`).
#[cfg(all(unix, not(target_os = "macos")))]
const MAX_SHM_NAME_BYTES: usize = 255;

/// The longest shared-memory object name accepted, in bytes (macOS).
///
/// XNU caps a POSIX shared-memory name at `PSHMNAMLEN` (31) bytes, and counts
/// the leading `/` (`pshm_open` in `bsd/kern/posix_shm.c` returns
/// `ENAMETOOLONG` beyond it).
#[cfg(target_os = "macos")]
const MAX_SHM_NAME_BYTES: usize = 31;

/// The longest shared-memory object name accepted, in bytes (Windows).
///
/// `MAX_PATH` (260) is the documented limit on a named file-mapping object's
/// name (`CreateFileMappingW`, "lpName"). It counts UTF-16 units, so counting
/// UTF-8 bytes can only refuse a non-ASCII name slightly early, never admit
/// one that is too long.
#[cfg(windows)]
const MAX_SHM_NAME_BYTES: usize = 260;

/// The length of `name` as the platform's shared-memory limit counts it.
#[cfg(all(unix, not(target_os = "macos")))]
fn shm_name_measured_len(name: &str) -> usize {
    name.strip_prefix('/').unwrap_or(name).len()
}

/// The length of `name` as the platform's shared-memory limit counts it.
#[cfg(any(target_os = "macos", windows))]
const fn shm_name_measured_len(name: &str) -> usize {
    name.len()
}

/// Is `name` a safe shared-memory object name for kitty `t=s` transmission?
///
/// The kitty spec says terminals must accept a name with or without a leading
/// `/` (sandboxed macOS clients can only use `app-group-id/name`, and a name
/// may hold an interior `/`) and pass it unmodified to `shm_open()` and
/// `shm_unlink()`. So those forms are accepted. Refused, as defence in depth
/// (no legitimate form needs any of them): an empty name, a NUL byte, a `..`
/// path component (split on `/`), and a name longer than the platform allows
/// ([`MAX_SHM_NAME_BYTES`]).
///
/// This is a plain string check with no platform-specific API, so it is
/// shared by both the POSIX (`shm_open`) and Windows (`OpenFileMappingW`)
/// `read_kitty_shared_memory` implementations below — kitty clients use
/// the same POSIX-style shm name on every platform.
fn shm_name_is_safe(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('\0')
        && name.split('/').all(|component| component != "..")
        && shm_name_measured_len(name) <= MAX_SHM_NAME_BYTES
}

/// Why a `t=s` shared-memory read range was refused by [`shm_read_bounds`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
enum ShmBoundsError {
    /// The range does not fit within the object (or `offset + length`
    /// overflowed `u64`).
    #[error("shared memory read out of bounds")]
    OutOfBounds,
    /// The requested length exceeds [`MAX_KITTY_DATA_BYTES`].
    #[error("shared memory read exceeds the {MAX_KITTY_DATA_BYTES}-byte limit")]
    TooLarge,
}

impl ShmBoundsError {
    /// The error response sent to the client for this refusal.
    const fn reply(self) -> KittyGraphicsError {
        match self {
            Self::OutOfBounds => KittyGraphicsError::ShmReadOutOfBounds,
            Self::TooLarge => KittyGraphicsError::ShmReadTooLarge,
        }
    }
}

/// Compute the `(offset, length)` byte range to read from a shared-memory
/// object of `object_len` bytes, given the resolved `O=` byte offset, the
/// (optional) `S=` byte count and the (optional) `format_cap`.
///
/// `format_cap` is the most the pixel format can use (`s=` x `v=` x bytes per
/// pixel for uncompressed raw data); as for `t=f` / `t=t` files, the read is
/// clamped to it rather than refused, so an object longer than the image is
/// read only as far as the image needs. The clamp comes first, so an `S=` or
/// object length past the format's size is not an error on its own.
///
/// Fails with [`ShmBoundsError::TooLarge`] if the length to read exceeds
/// [`MAX_KITTY_DATA_BYTES`] (the same cap `t=f` / `t=t` files and chunked
/// transfers obey), whether it came from `S=` or from the object's own
/// length. This is checked before the bounds comparison so that no caller
/// ever maps or allocates for an oversize request. Fails with
/// [`ShmBoundsError::OutOfBounds`] if the range doesn't fit within the
/// object (including on `u64` overflow while adding offset and length).
///
/// This is pure arithmetic with no platform-specific API, so it is shared
/// by both the POSIX and Windows `read_kitty_shared_memory`
/// implementations. The Windows path has no equivalent to POSIX `fstat`
/// (a Windows file-mapping handle doesn't expose its own size), so it
/// passes `u64::MAX` as `object_len` — this still gets the cap and the
/// checked `offset + read_len` overflow protection, just without a real
/// upper bound; the real bound is enforced by `MapViewOfFile` failing if
/// the mapping is smaller than requested.
fn shm_read_bounds(
    object_len: u64,
    offset: u64,
    data_size: Option<u64>,
    format_cap: Option<u64>,
) -> Result<(u64, u64), ShmBoundsError> {
    let read_len = data_size.unwrap_or_else(|| object_len.saturating_sub(offset));
    let read_len = format_cap.map_or(read_len, |format_cap| read_len.min(format_cap));
    let cap = u64::value_from(MAX_KITTY_DATA_BYTES).unwrap_or(u64::MAX);
    if read_len > cap {
        return Err(ShmBoundsError::TooLarge);
    }
    let end = offset
        .checked_add(read_len)
        .ok_or(ShmBoundsError::OutOfBounds)?;
    if end <= object_len {
        Ok((offset, read_len))
    } else {
        Err(ShmBoundsError::OutOfBounds)
    }
}

/// Whether freminal may `shm_unlink` a `t=s` object after reading it.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShmUnlinkDecision {
    /// The object belongs to this process's effective user: unlink it.
    Unlink,
    /// The object belongs to a different user: leave it alone.
    SkipForeignOwner,
}

/// Decide whether a `t=s` object may be unlinked after it was read.
///
/// kitty's `graphics.c` unlinks every shared-memory object it successfully
/// opened, whatever its name — there is no naming convention for `t=s`
/// (the `tty-graphics-protocol` substring rule applies only to `t=t`
/// temporary files). The relevant comment in the `load_image_data_from_file`
/// caller reads: "Client created temporary files and shared memory objects
/// that were successfully opened are removed even when loading fails".
///
/// freminal keeps that behaviour but adds an ownership check, because the
/// name is sender-supplied: an application could otherwise make the
/// terminal destroy another user's (or a system service's) shared-memory
/// object that the terminal merely has read permission on. The object is
/// unlinked only when its owner (`fstat` `st_uid` of the opened
/// descriptor) is the terminal's effective uid. The read itself is not
/// affected by this decision. It is only ever asked about a genuine
/// shared-memory object: anything else (a FIFO, a directory) is refused by
/// [`open_kitty_shm_object`] before it is read or unlinked.
///
/// `shm_unlink` takes a name, not a descriptor, so a swap of the name
/// between the open and the unlink cannot be excluded entirely; the check
/// narrows the window to objects the terminal's own user owns.
#[cfg(unix)]
const fn shm_unlink_decision(owner_uid: u32, euid: u32) -> ShmUnlinkDecision {
    if owner_uid == euid {
        ShmUnlinkDecision::Unlink
    } else {
        ShmUnlinkDecision::SkipForeignOwner
    }
}

/// Why a POSIX `t=s` shared-memory object was not opened for reading.
#[cfg(unix)]
#[derive(Debug, thiserror::Error)]
enum KittyShmOpenError {
    /// `shm_open` failed (most often: there is no object of that name).
    #[cfg(not(target_os = "openbsd"))]
    #[error("shared memory object could not be opened: {0}")]
    Open(nix::errno::Errno),
    /// `fstat` on the opened descriptor failed, so what it refers to is
    /// unknown.
    #[cfg(not(target_os = "openbsd"))]
    #[error("shared memory object could not be inspected: {0}")]
    Inspect(std::io::Error),
    /// The name resolved to something that is not a shared-memory object,
    /// such as a FIFO or a directory planted in the shared-memory directory.
    #[cfg(not(target_os = "openbsd"))]
    #[error("shared memory name does not refer to a shared memory object")]
    NotSharedMemory,
    /// `t=s` is never read on this platform (see [`open_kitty_shm_object`]).
    #[cfg(target_os = "openbsd")]
    #[error("shared memory transmission is not supported on this platform")]
    Unsupported,
}

#[cfg(unix)]
impl KittyShmOpenError {
    /// The detailed error for this failure; the medium's uniform reply is
    /// applied on top of it (see [`medium_error_reply`]).
    const fn reply(&self) -> KittyGraphicsError {
        match self {
            #[cfg(not(target_os = "openbsd"))]
            Self::Open(_) => KittyGraphicsError::ShmObjectNotFound,
            #[cfg(not(target_os = "openbsd"))]
            Self::Inspect(_) | Self::NotSharedMemory => KittyGraphicsError::HostMediumUnreadable,
            #[cfg(target_os = "openbsd")]
            Self::Unsupported => KittyGraphicsError::HostMediumUnreadable,
        }
    }
}

/// The `shm_open` flags for reading a `t=s` object.
///
/// The C libraries of the `linux` (glibc, musl), `netbsd` and `dragonfly`
/// targets implement `shm_open` as an `open(2)` of a path in a
/// world-writable directory (`/dev/shm`, `/var/shm`, `/var/run/shm`) and
/// pass the caller's flags through, so another program can plant a FIFO
/// under the name the sender chose. Opening a FIFO read-only blocks until a
/// writer appears, which would stall the PTY thread forever; `O_NONBLOCK`
/// makes that open return at once (POSIX `open`: with `O_NONBLOCK` set, "an
/// `open()` for reading-only shall return without delay"), and
/// [`is_shm_object`] then refuses it. `O_NONBLOCK` has no effect
/// on reading a regular file.
///
/// `O_NOFOLLOW` (which the glibc, musl and `netbsd` libraries add anyway, but
/// the `dragonfly` one does not) keeps a symlink planted under the name from redirecting the open, and
/// `O_NOCTTY` keeps a planted terminal device from becoming the controlling
/// terminal; either is refused by [`is_shm_object`] in any case.
///
/// An unknown platform gets these flags too: if its `shm_open` rejects one,
/// `t=s` fails cleanly instead of risking the hang.
#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd"))
))]
fn kitty_shm_open_flags() -> nix::fcntl::OFlag {
    use nix::fcntl::OFlag;
    OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW | OFlag::O_NOCTTY
}

/// The `shm_open` flags for reading a `t=s` object (macOS and FreeBSD).
///
/// Both keep shared-memory names in a kernel table, not in a filesystem, so
/// `shm_open` can only ever return a shared-memory object and there is no
/// FIFO to block on. FreeBSD's `shm_open2` rejects `O_NONBLOCK` with
/// `EINVAL` (`kern_shm_open2` in `sys/kern/uipc_shm.c`), so it is not added.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
const fn kitty_shm_open_flags() -> nix::fcntl::OFlag {
    nix::fcntl::OFlag::O_RDONLY
}

/// Whether `meta` (from `fstat` on an opened `t=s` descriptor) describes a
/// genuine shared-memory object.
///
/// Where `shm_open` opens a path, a genuine object is a regular file; a FIFO,
/// directory or device under the name is refused. FreeBSD reports its
/// kernel objects as regular files too (`shm_stat` sets `S_IFREG`).
#[cfg(all(unix, not(any(target_os = "macos", target_os = "openbsd"))))]
fn is_shm_object(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_file()
}

/// Whether `meta` describes a genuine shared-memory object (macOS).
///
/// XNU's `shm_open` can only return a POSIX shared-memory descriptor (the
/// names live in the kernel's `pshm` cache, not a filesystem), and its
/// `pshm_stat` reports only the permission bits in `st_mode`, with no file
/// type, so a regular-file check would refuse every genuine object.
#[cfg(target_os = "macos")]
const fn is_shm_object(_meta: &std::fs::Metadata) -> bool {
    true
}

/// Open the `t=s` object `name` for reading and confirm it is a genuine
/// shared-memory object, returning it with its `fstat` metadata.
///
/// The open cannot block (see [`kitty_shm_open_flags`]) and the type check
/// is made on the opened descriptor, so it cannot be raced. Nothing is read
/// from, or unlinked for, an object this refuses.
#[cfg(all(unix, not(target_os = "openbsd")))]
fn open_kitty_shm_object(
    name: &str,
) -> Result<(std::fs::File, std::fs::Metadata), KittyShmOpenError> {
    use nix::sys::mman::shm_open;
    use nix::sys::stat::Mode;

    let fd =
        shm_open(name, kitty_shm_open_flags(), Mode::empty()).map_err(KittyShmOpenError::Open)?;
    let file = std::fs::File::from(fd);
    let meta = file.metadata().map_err(KittyShmOpenError::Inspect)?;
    if is_shm_object(&meta) {
        Ok((file, meta))
    } else {
        Err(KittyShmOpenError::NotSharedMemory)
    }
}

/// `t=s` on OpenBSD: always refused, without opening anything.
///
/// OpenBSD's libc implements `shm_open` as an `open(2)` of
/// `/tmp/<sha256 of the name>.shm` (`lib/libc/gen/shm_open.c`). That path is
/// predictable and `/tmp` is world-writable, so another program can
/// pre-create it as a FIFO, and opening a FIFO read-only blocks until a
/// writer appears, stalling the PTY thread forever. libc's own regular-file
/// check runs only after that open returns, and it rejects `O_NONBLOCK` with
/// `EINVAL`, so there is no way to open the object without risking the hang.
#[cfg(target_os = "openbsd")]
const fn open_kitty_shm_object(
    _name: &str,
) -> Result<(std::fs::File, std::fs::Metadata), KittyShmOpenError> {
    Err(KittyShmOpenError::Unsupported)
}

/// Why reading the contents of a POSIX `t=s` shared-memory object failed.
#[cfg(unix)]
#[derive(Debug, thiserror::Error)]
enum KittyShmError {
    #[error("shared memory object has an invalid size")]
    InvalidSize,
    #[error(transparent)]
    Bounds(#[from] ShmBoundsError),
    #[error("failed to read shared memory object: {0}")]
    Read(std::io::Error),
    /// The object ended before the requested range did, i.e. it was
    /// truncated between the `fstat` that sized the read and the read itself.
    #[error("shared memory object was truncated during the read")]
    Truncated,
}

#[cfg(unix)]
impl KittyShmError {
    /// The error response sent to the client for this failure.
    const fn reply(&self) -> KittyGraphicsError {
        match self {
            Self::InvalidSize => KittyGraphicsError::InvalidShmSize,
            Self::Bounds(bounds) => bounds.reply(),
            Self::Read(_) | Self::Truncated => KittyGraphicsError::HostMediumUnreadable,
        }
    }
}

/// The most a `t=s` read grows its buffer by before reading again.
#[cfg(all(unix, not(target_os = "macos")))]
const KITTY_SHM_READ_CHUNK: usize = 1024 * 1024;

/// Read `read_len` bytes at `offset` from the shared-memory object `file`
/// with positioned reads.
///
/// `offset` / `read_len` come from [`shm_read_bounds`] over an object
/// length that was observed earlier and may be stale. This deliberately does
/// not `mmap` the object: per POSIX `mmap`, referencing a page of a mapping
/// beyond the end of the underlying object (here: one a hostile client
/// truncated with `ftruncate` after our `fstat`) raises `SIGBUS`, which
/// kills the terminal, and mapping only the requested range is not enough
/// because the range itself can be truncated away. `pread` instead returns
/// a short count (or zero at end of object), which is reported as
/// [`KittyShmError::Truncated`].
///
/// macOS has its own implementation below: XNU shared-memory objects do not
/// support `read` / `pread` at all (`ESPIPE`).
#[cfg(all(unix, not(target_os = "macos")))]
fn read_kitty_shm_range(
    file: &std::fs::File,
    offset: u64,
    read_len: u64,
) -> Result<Vec<u8>, KittyShmError> {
    use std::os::unix::fs::FileExt as _;

    let len = usize::value_from(read_len).map_err(|_| ShmBoundsError::TooLarge)?;

    // Grow the buffer a chunk at a time, as bytes are actually read, rather
    // than zero-filling the whole (up to 400 MiB) request before the first
    // read: an object that is shorter than its stale `fstat` length, or one
    // truncated mid-read, then costs at most one chunk beyond what it really
    // held before it is reported as `Truncated`.
    let mut buf: Vec<u8> = Vec::new();
    while buf.len() < len {
        let start = buf.len();
        let chunk = (len - start).min(KITTY_SHM_READ_CHUNK);
        buf.try_reserve(chunk)
            .map_err(|_| ShmBoundsError::TooLarge)?;
        buf.resize(start + chunk, 0);

        let mut done: usize = 0;
        while done < chunk {
            let at = offset
                .checked_add(
                    u64::value_from(start + done).map_err(|_| ShmBoundsError::OutOfBounds)?,
                )
                .ok_or(ShmBoundsError::OutOfBounds)?;
            match file.read_at(&mut buf[start + done..start + chunk], at) {
                Ok(0) => return Err(KittyShmError::Truncated),
                Ok(n) => done += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(KittyShmError::Read(e)),
            }
        }
    }
    Ok(buf)
}

/// Read `read_len` bytes at `offset` from the shared-memory object `file`
/// (macOS).
///
/// XNU POSIX shared-memory objects support neither `read` nor `pread`
/// (they fail with `ESPIPE`), so the only way to read one is `mmap`, which is
/// what kitty itself does. The SIGBUS hazard that rules `mmap` out on other
/// systems does not exist here: XNU fixes a shared-memory object's size at its
/// first `ftruncate` and rejects every later one (`pshm_truncate` in
/// `bsd/kern/posix_shm.c` returns `EINVAL` once the object is defined), so the
/// object cannot shrink under the mapping. The size is re-read from the open
/// descriptor here, so the mapped range is always inside the object. XNU
/// reports that size rounded up to whole pages, so a read without `S=` may
/// include trailing zero padding, as kitty does.
#[cfg(target_os = "macos")]
fn read_kitty_shm_range(
    file: &std::fs::File,
    offset: u64,
    read_len: u64,
) -> Result<Vec<u8>, KittyShmError> {
    use nix::sys::mman::{MapFlags, ProtFlags, mmap, munmap};

    let object_len = file.metadata().map_err(KittyShmError::Read)?.len();
    let end = offset
        .checked_add(read_len)
        .ok_or(ShmBoundsError::OutOfBounds)?;
    if end > object_len {
        return Err(KittyShmError::Truncated);
    }
    let len = usize::value_from(read_len).map_err(|_| ShmBoundsError::TooLarge)?;
    let Some(map_len) = usize::value_from(end)
        .ok()
        .and_then(std::num::NonZeroUsize::new)
    else {
        return Ok(Vec::new());
    };
    let start = usize::value_from(offset).map_err(|_| ShmBoundsError::OutOfBounds)?;

    // SAFETY: `file` is an open shared-memory object of `object_len` bytes,
    // and `map_len` (= offset + read_len) <= `object_len` was checked above.
    // XNU never lets the object shrink after its size is set (see the doc
    // comment), so every mapped page stays backed. The mapping is read-only,
    // nothing derived from it outlives this function, and it is unmapped
    // below.
    let ptr = unsafe {
        mmap(
            None,
            map_len,
            ProtFlags::PROT_READ,
            MapFlags::MAP_SHARED,
            file,
            0,
        )
    }
    .map_err(|e| KittyShmError::Read(std::io::Error::from(e)))?;

    // SAFETY: `ptr` is valid for `map_len` bytes and `start + len ==
    // map_len`.
    let copied =
        unsafe { std::slice::from_raw_parts(ptr.as_ptr().cast::<u8>().add(start), len) }.to_vec();

    // SAFETY: `ptr` / `map_len` are exactly what `mmap` returned above.
    if let Err(e) = unsafe { munmap(ptr, map_len.get()) } {
        tracing::warn!("Kitty graphics: failed to unmap shared memory object: {e}");
    }
    Ok(copied)
}

/// Size the read of an opened shared-memory object from `meta` and read it.
#[cfg(unix)]
fn read_kitty_shm_object(
    file: &std::fs::File,
    object_len: Option<u64>,
    window: FileWindow,
) -> Result<Vec<u8>, KittyShmError> {
    let object_len = object_len.ok_or(KittyShmError::InvalidSize)?;
    let (offset, read_len) =
        shm_read_bounds(object_len, window.offset, window.length, window.format_cap)?;
    read_kitty_shm_range(file, offset, read_len)
}

/// Whether `control` could belong to a continuation chunk of a chunked
/// transfer.
///
/// Per the kitty graphics spec, continuation chunks carry only `m` and
/// optionally `q`; every other key is taken from the first chunk. Comparing
/// against a default with `more_data` and `quiet` reset is therefore exact:
/// it stays correct as `KittyControlData` gains keys, because any key set to
/// a non-default value makes the chunk a new command instead.
///
/// The exact sent values (`sent_values`) and the feature-query target are
/// read only by a feature query, which never reaches this check, so they are
/// reset with `m` and `q`: a stray `e=` or `N=2` does not turn a chunk into a
/// new command.
fn is_bare_continuation(control: &KittyControlData) -> bool {
    let mut rest = control.clone();
    rest.more_data = false;
    rest.quiet = 0;
    rest.sent_values = SentFlagValues::default();
    rest.feature_query = None;
    rest == KittyControlData::default()
}

/// Whether `control` continues the chunked transfer in `state`.
///
/// A chunk with no `a=` continues it, and so does one repeating the action the
/// transfer started with (an absent `a=` means transmit). A chunk naming any
/// other action is a new command.
fn continues_kitty_transfer(state: &KittyImageState, control: &KittyControlData) -> bool {
    let transfer_action = state.control.action.unwrap_or(KittyAction::Transmit);
    control
        .action
        .is_none_or(|action| action == transfer_action)
}

/// Whether `control` is a chunk of the tail of an abandoned transfer whose
/// action was `discarded`, and so is swallowed rather than run as a command.
///
/// That is a bare continuation, optionally repeating the abandoned transfer's
/// own `a=`: a client sending `a=f,m=1` ... `a=f,m=0` repeats the action on
/// every chunk. A different `a=`, or any key beyond `m`, `q` and that `a=`,
/// makes the chunk a new command.
fn continues_discarded_transfer(discarded: KittyAction, control: &KittyControlData) -> bool {
    if control.action.is_some_and(|action| action != discarded) {
        return false;
    }
    let mut rest = control.clone();
    rest.action = None;
    is_bare_continuation(&rest)
}

#[cfg(any(test, feature = "test-utils"))]
impl TerminalHandler {
    /// How many times a file or shared-memory object was opened for reading on
    /// the calling thread since it started, whether or not the read or the
    /// decode that follows succeeded. It exists so a test can tell that
    /// nothing was opened without a licence when the open leaves no trace of
    /// its own (a file that is read and not deleted, an image that fails to
    /// decode). Only the difference between two calls means anything.
    #[must_use]
    pub fn host_media_opens_attempted(&self) -> u64 {
        HOST_MEDIA_OPENS_ATTEMPTED.with(std::cell::Cell::get)
    }
}

impl TerminalHandler {
    /// Dispatch a parsed Kitty graphics command.
    pub(super) fn handle_kitty_graphics(&mut self, cmd: KittyGraphicsCommand) {
        // Checked before anything else, for every action and for a
        // continuation chunk too.
        if cmd.control.names_both_image_id_and_number() {
            self.reject_kitty_command_with_both_ids(&cmd);
            return;
        }

        // A feature query is answered before the transfer state is looked at:
        // it has no effect on a chunked transfer in progress, and its `m=`
        // and payload are ignored, so it is never a chunk of one.
        if cmd.control.action == Some(KittyAction::Query)
            && let Some(target) = cmd.control.feature_query
        {
            self.handle_kitty_feature_query(&cmd, target);
            return;
        }

        let action = cmd.control.action.unwrap_or(KittyAction::Transmit);

        // If this is a continuation chunk for an in-progress chunked transfer,
        // append the payload.  Continuation chunks carry `m` and optionally
        // `q`, and a client may repeat the transfer's own `a=` on them. An
        // `a=` naming a different action is a new command, and any stale
        // chunked state must be discarded.
        match &self.kitty_transfer {
            KittyTransfer::Receiving(state) if continues_kitty_transfer(state, &cmd.control) => {
                self.handle_kitty_chunk(&cmd);
                return;
            }
            KittyTransfer::Discarding(discarded)
                if continues_discarded_transfer(*discarded, &cmd.control) =>
            {
                // Tail of a transfer that was already abandoned: drop it.
                self.handle_kitty_discarded_chunk(&cmd);
                return;
            }
            KittyTransfer::Receiving(state) => {
                // Explicit action on a new command while a chunked transfer is
                // in progress — discard the stale accumulator.
                tracing::warn!(
                    "Kitty graphics: discarding incomplete chunked transfer \
                     (id={:?}) due to new command (a={action:?})",
                    state.control.image_id,
                );
                self.kitty_transfer = KittyTransfer::Idle;
            }
            KittyTransfer::Discarding(_) => {
                // A new command ends the abandoned transfer's silent tail. This
                // includes a command naming another action, and one that
                // carries more than a continuation chunk may (`a=t` is the
                // default action).
                tracing::debug!(
                    "Kitty graphics: new command (a={action:?}) ends discarded transfer"
                );
                self.kitty_transfer = KittyTransfer::Idle;
            }
            KittyTransfer::Idle => {}
        }

        tracing::debug!(
            "Kitty graphics: dispatch a={action:?} i={:?} m={} q={}",
            cmd.control.image_id,
            cmd.control.more_data,
            cmd.control.quiet,
        );

        match action {
            KittyAction::Query => {
                if cmd.control.more_data {
                    // First chunk of a chunked query: the load runs once, on
                    // the final chunk.
                    self.handle_kitty_chunk_start(cmd);
                } else {
                    self.handle_kitty_query(&cmd);
                }
            }
            KittyAction::Transmit | KittyAction::TransmitAndDisplay | KittyAction::Put => {
                if cmd.control.more_data {
                    // First chunk of a chunked transfer — start accumulating.
                    self.handle_kitty_chunk_start(cmd);
                } else {
                    // Single-chunk command (or final chunk with no prior state).
                    self.handle_kitty_single(&cmd, action);
                }
            }
            KittyAction::Delete => {
                self.handle_kitty_delete(&cmd);
            }
            KittyAction::AnimationFrame => {
                if cmd.control.more_data {
                    // First chunk of a chunked animation-frame transfer —
                    // reuse the same accumulation path as image transmit.
                    self.handle_kitty_chunk_start(cmd);
                } else {
                    self.handle_kitty_animation_frame(&cmd);
                }
            }
            KittyAction::AnimationControl => {
                self.handle_kitty_animation_control(&cmd);
            }
            KittyAction::AnimationCompose => {
                self.handle_kitty_animation_compose(&cmd);
            }
        }
    }

    /// Answer a command that names an image by both `i=` and `I=`.
    ///
    /// Replies `EINVAL` (subject to `q=2`) echoing `i`, `I` and `p`, and drops
    /// the command. A chunked transfer in progress ends with it: its remaining
    /// continuation chunks are swallowed when this one announced more data
    /// (`m=1`), and the transfer is over when it did not.
    fn reject_kitty_command_with_both_ids(&mut self, cmd: &KittyGraphicsCommand) {
        // The action of the transfer the rejected chunk belongs to: the live
        // transfer's when this chunk continues it, otherwise its own.
        let (quiet, action) = match &self.kitty_transfer {
            KittyTransfer::Receiving(state) if continues_kitty_transfer(state, &cmd.control) => (
                chunked_transfer_quiet(state.control.quiet, cmd.control.quiet),
                state.control.action.unwrap_or(KittyAction::Transmit),
            ),
            _ => (
                cmd.control.quiet,
                cmd.control.action.unwrap_or(KittyAction::Transmit),
            ),
        };
        let id = KittyResponseId::for_command(
            &cmd.control,
            cmd.control.sent_image_id().unwrap_or_default(),
        );
        self.send_kitty_error(id, quiet, KittyGraphicsError::BothIdAndNumber);
        self.kitty_transfer = if cmd.control.more_data {
            KittyTransfer::Discarding(action)
        } else {
            KittyTransfer::Idle
        };
    }

    /// Handle `a=q` — load an image exactly as a transmit would, store nothing.
    ///
    /// The query runs the same medium consent, medium read, inflate, decode
    /// and size and dimension checks as a transmit (it goes through
    /// [`Self::decode_kitty_payload`]), then drops the pixels: the image
    /// store, its quota, the number map, the placements and the cursor are
    /// untouched, and an existing image with the queried id is left alone. A
    /// marked `t=t` file or a `t=s` object is consumed as for a transmit,
    /// because the client handed it over for exactly one load.
    ///
    /// The reply is `OK` or the error the transmit would have produced, echoing
    /// only `i=`. A query without `i=` loads but is never answered (`I=`
    /// alone is silent too). `q=` is applied by [`Self::send_kitty_reply`].
    fn handle_kitty_query(&mut self, cmd: &KittyGraphicsCommand) {
        let id = query_reply_id(&cmd.control);
        let quiet = cmd.control.quiet;

        if cmd.payload.is_empty() {
            tracing::debug!("Kitty graphics: empty payload for a=Query; ignoring");
            self.send_kitty_error(id, quiet, KittyGraphicsError::NoPayload);
            return;
        }

        if self.decode_kitty_payload(cmd, id, quiet).is_some() {
            self.send_kitty_reply(id, quiet, Ok(()));
        }
    }

    /// Handle a feature query: `a=q` with an `e=` key.
    ///
    /// It asks which keys freminal supports for the action `e=` names and
    /// performs nothing: no image is loaded or stored, and the payload, `m=`
    /// and any transfer in progress are left alone. Like every query it must
    /// carry `i=`; with `I=` alone, or neither, it is not answered (both ids
    /// is rejected earlier). The reply is always `OK`, so `q=1` and `q=2`
    /// both suppress it; [`Self::send_kitty_reply_formatted`] applies both
    /// rules. See [`format_feature_query_reply_body`] for the reply and the
    /// supported keys.
    fn handle_kitty_feature_query(&self, cmd: &KittyGraphicsCommand, target: FeatureQueryTarget) {
        let id = query_reply_id(&cmd.control);
        self.send_kitty_reply_formatted(id, cmd.control.quiet, Ok(()), || {
            format_feature_query_reply_body(
                id.image_id,
                target,
                &cmd.control,
                self.host_media_offer(),
            )
        });
    }

    /// Whether a feature-query reply lists the host media (`t=f`, `t=t`,
    /// `t=s`) as supported.
    fn host_media_offer(&self) -> HostMediaOffer {
        if self.host_media_offered() {
            HostMediaOffer::Offered
        } else {
            HostMediaOffer::Withheld
        }
    }

    /// Start a chunked Kitty graphics transfer (first chunk, `m=1`).
    fn handle_kitty_chunk_start(&mut self, cmd: KittyGraphicsCommand) {
        // The dispatcher has already returned any earlier transfer to `Idle`
        // (a chunk of it would have continued it instead), so there is no
        // accumulator to discard here.

        // A transmit that replaces a stored image frees it as its data starts
        // to arrive, as for an unchunked one: the id is gone even if the
        // transfer then fails.
        let replaced = self.discard_kitty_image_replaced_by(
            &cmd.control,
            cmd.control.action.unwrap_or(KittyAction::Transmit),
        );

        // The sender-supplied `S=` is never used to size an allocation; the
        // assembler grows only as bytes actually arrive.
        let mut data = BoundedChunkAssembler::new(KITTY_CHUNK_LIMITS);
        if let Err(err) = data.push(&cmd.payload, ChunkEncoding::Raw) {
            // The first chunk is `m=1`, so more chunks follow: swallow them.
            tracing::warn!("Kitty graphics: chunked transfer abandoned: {err}");
            self.send_kitty_error(
                transfer_reply_id(&cmd.control),
                cmd.control.quiet,
                KittyGraphicsError::ChunkTransferTooLarge,
            );
            self.kitty_transfer =
                KittyTransfer::Discarding(cmd.control.action.unwrap_or(KittyAction::Transmit));
            return;
        }

        tracing::debug!(
            "Kitty graphics: started chunked transfer (id={:?})",
            cmd.control.image_id,
        );
        self.kitty_transfer_counter = self.kitty_transfer_counter.next();
        self.kitty_transfer = KittyTransfer::Receiving(Box::new(KittyImageState {
            serial: self.kitty_transfer_counter,
            replaced,
            control: cmd.control,
            data,
        }));
    }

    /// Drop a continuation chunk of an abandoned transfer, silently.
    ///
    /// The final chunk (`m=0`) ends the transfer, returning to `Idle`.
    fn handle_kitty_discarded_chunk(&mut self, cmd: &KittyGraphicsCommand) {
        tracing::trace!(
            "Kitty graphics: dropping chunk of abandoned transfer ({} bytes, more={})",
            cmd.payload.len(),
            cmd.control.more_data,
        );
        if !cmd.control.more_data {
            self.kitty_transfer = KittyTransfer::Idle;
        }
    }

    /// Abandon the in-progress transfer after a chunk error.
    ///
    /// The caller has already sent the error reply. If the offending chunk was
    /// not the final one, the remaining chunks are swallowed (`Discarding`,
    /// carrying the transfer's action); if it was the final chunk the transfer
    /// is over.
    fn abandon_kitty_transfer(&mut self, cmd: &KittyGraphicsCommand) {
        let action = match &self.kitty_transfer {
            KittyTransfer::Receiving(state) => state.control.action,
            KittyTransfer::Idle | KittyTransfer::Discarding(_) => cmd.control.action,
        }
        .unwrap_or(KittyAction::Transmit);
        self.kitty_transfer = if cmd.control.more_data {
            KittyTransfer::Discarding(action)
        } else {
            KittyTransfer::Idle
        };
    }

    /// React to a kitty graphics APC the parser dropped for being over its
    /// size cap.
    ///
    /// The dropped command is unknown, so it cannot be answered or run. If a
    /// chunked transfer is in progress it is assumed to have lost a chunk, and
    /// carrying on would assemble the image around a hole: the transfer is
    /// abandoned with `EFBIG` under its own ids and the first chunk's `q`
    /// (the dropped chunk's `q` is unknowable). Whether the dropped chunk was
    /// the final one is unknowable too, so the rest of the transfer is
    /// swallowed (`Discarding`) up to a chunk with `m=0`; any new command ends
    /// that early.
    ///
    /// With no transfer in progress there is nothing to abandon and no ids to
    /// answer under: the state is left as it is (`Discarding` stays
    /// `Discarding`, `Idle` stays `Idle`) and nothing is written.
    pub(super) fn handle_kitty_graphics_dropped(&mut self) {
        let KittyTransfer::Receiving(state) = &self.kitty_transfer else {
            tracing::debug!("Kitty graphics: oversize command dropped; no transfer in progress");
            return;
        };

        let id = transfer_reply_id(&state.control);
        let quiet = state.control.quiet;
        let action = state.control.action.unwrap_or(KittyAction::Transmit);

        tracing::warn!(
            "Kitty graphics: chunked transfer abandoned: a chunk was over the APC size cap \
             and dropped ({} bytes received so far)",
            state.data.len(),
        );
        self.send_kitty_error(id, quiet, KittyGraphicsError::ChunkTransferTooLarge);
        self.kitty_transfer = KittyTransfer::Discarding(action);
    }

    /// Append a chunk to the in-progress Kitty graphics transfer.
    ///
    /// If `m=0` (final chunk), finalise the transfer and dispatch.
    fn handle_kitty_chunk(&mut self, cmd: &KittyGraphicsCommand) {
        let KittyTransfer::Receiving(state) = &mut self.kitty_transfer else {
            tracing::warn!("Kitty graphics: chunk received with no active transfer; ignoring");
            return;
        };

        if let Err(err) = state.data.push(&cmd.payload, ChunkEncoding::Raw) {
            tracing::warn!("Kitty graphics: chunked transfer abandoned: {err}");
            // An overflow on an intermediate chunk is answered with the first
            // chunk's `q`; on the final chunk the last chunk's `q` also counts.
            let id = transfer_reply_id(&state.control);
            let quiet = if cmd.control.more_data {
                state.control.quiet
            } else {
                chunked_transfer_quiet(state.control.quiet, cmd.control.quiet)
            };
            self.send_kitty_error(id, quiet, KittyGraphicsError::ChunkTransferTooLarge);
            self.abandon_kitty_transfer(cmd);
            return;
        }

        if cmd.control.more_data {
            // More chunks to come.
            tracing::debug!(
                "Kitty graphics: appended chunk ({} bytes total so far)",
                state.data.len(),
            );
        } else {
            // Final chunk — take ownership and dispatch.
            let KittyTransfer::Receiving(final_state) = std::mem::take(&mut self.kitty_transfer)
            else {
                // Unreachable: `state` above borrowed the transfer as `Receiving`.
                return;
            };

            let total = final_state.data.len();
            let mut control = final_state.control;
            control.quiet = chunked_transfer_quiet(control.quiet, cmd.control.quiet);
            let payload = match final_state.data.finish() {
                Ok(payload) => payload,
                Err(err) => {
                    // Final chunk: the transfer is over (state is already Idle).
                    tracing::warn!("Kitty graphics: chunked transfer abandoned: {err}");
                    self.send_kitty_error(
                        transfer_reply_id(&control),
                        control.quiet,
                        KittyGraphicsError::ChunkTransferTooLarge,
                    );
                    return;
                }
            };

            tracing::debug!("Kitty graphics: chunked transfer complete ({total} bytes)");

            let action = control.action.unwrap_or(KittyAction::Transmit);
            let final_cmd = KittyGraphicsCommand { control, payload };
            match action {
                KittyAction::AnimationFrame => self.handle_kitty_animation_frame(&final_cmd),
                KittyAction::Query => self.handle_kitty_query(&final_cmd),
                _ => self.handle_kitty_single(&final_cmd, action),
            }
        }
    }

    /// Handle a single (non-chunked) Kitty graphics command.
    ///
    /// Decodes the image payload according to the format (`f=24` RGB, `f=32`
    /// RGBA, `f=100` PNG), computes display dimensions, stores as an
    /// `InlineImage`, and places into the buffer.
    pub(super) fn handle_kitty_single(&mut self, cmd: &KittyGraphicsCommand, action: KittyAction) {
        let image_id_hint = cmd.control.image_id.unwrap_or(0);
        let quiet = cmd.control.quiet;

        // `a=p` (Put) with an empty payload means "display a previously
        // transmitted image by its ID."  Look up the image from the store
        // instead of trying to decode an empty payload.
        if action == KittyAction::Put && cmd.payload.is_empty() {
            self.handle_kitty_put(cmd, image_id_hint, quiet);
            return;
        }

        // A chunked transfer already freed the image when its first chunk
        // arrived, so for it this finds nothing stored and does nothing.
        self.discard_kitty_image_replaced_by(&cmd.control, action);

        let id = KittyResponseId::for_command(&cmd.control, image_id_hint);

        if cmd.payload.is_empty() {
            tracing::warn!("Kitty graphics: empty payload for a={action:?}; ignoring");
            self.send_kitty_error(id, quiet, KittyGraphicsError::NoPayload);
            return;
        }

        // A host medium under `ask` waits for the user here, before anything is
        // opened; the command runs again from the top once it is allowed.
        match self.image_consent_gate(cmd, ImageEntry::Single(action), id) {
            ImageGate::Proceed => {}
            ImageGate::Waiting | ImageGate::Refused => return,
        }

        // Decode payload into pixels + dimensions (RGBA, or palette indices for
        // f=8 and f=16).
        let Some((pixels, img_width_px, img_height_px)) = self.decode_kitty_payload(cmd, id, quiet)
        else {
            return; // Error already sent by decode_kitty_payload.
        };

        // Compute display size in cells and place the image.
        self.place_kitty_image(
            &cmd.control,
            action,
            pixels,
            img_width_px,
            img_height_px,
            image_id_hint,
            quiet,
        );
    }

    /// Resolve the target image id for a by-reference command (`a=p` put,
    /// `a=f` animation frame).
    ///
    /// Prefers a nonzero `i=` (image id). If `i=` is absent or zero, resolves
    /// `I=` (image number) to the id of the newest image transmitted with
    /// that number. Returns `None` if neither resolves to a stored image
    /// reference — callers are responsible for sending the appropriate
    /// `ENOENT` response.
    fn resolve_kitty_image_id(&self, control: &KittyControlData) -> Option<u64> {
        match control.image_id {
            Some(id) if id != 0 => Some(u64::from(id)),
            _ => control
                .image_number
                .and_then(|number| self.buffer.image_store().newest_id_for_number(number)),
        }
    }

    /// Resolve the target image id for a by-reference command (`a=p` put,
    /// `a=f` animation frame), sending the `I=`-specific `ENOENT` response
    /// and returning `None` if `I=` was given but does not resolve to a
    /// stored image.
    ///
    /// `reply_id` is the id set the `ENOENT` echoes (without its `i`).
    ///
    /// When neither `i=` nor `I=` is given (or `i=` is stale), returns
    /// `Some` wrapping the raw hint — the caller's subsequent image-store
    /// lookup will fail and send the generic `ENOENT` response in that case.
    fn resolve_kitty_reference_id(
        &self,
        control: &KittyControlData,
        image_id_hint: u32,
        reply_id: KittyResponseId,
        quiet: u8,
    ) -> Option<u64> {
        if let Some(id) = self.resolve_kitty_image_id(control) {
            return Some(id);
        }
        if control.sent_image_number().is_some() {
            // `I=` was given but no image with that number is stored: the
            // reply echoes `I` (and `p`, `r`) but no `i`.
            self.send_kitty_error(
                KittyResponseId {
                    image_id: 0,
                    ..reply_id
                },
                quiet,
                KittyGraphicsError::ImageNotFound,
            );
            return None;
        }
        Some(u64::from(image_id_hint))
    }

    /// The size of a displayed kitty placement of an image `image_px` pixels
    /// large, from the command's `c=`/`r=`, the placement's source crop and
    /// its `X=`/`Y=` offset, in this terminal's cells.
    ///
    /// Reads nothing from the stored image and writes nothing to it: the size
    /// belongs to the placement alone. See [`kitty_placement_size`].
    fn kitty_display_size(
        &self,
        control: &KittyControlData,
        image_px: (u32, u32),
        source_crop: Option<SourceCrop>,
        subcell_offset: Option<SubCellOffset>,
    ) -> PlacementSize {
        kitty_placement_size(KittyPlacementBasis {
            cols: control.display_cols,
            rows: control.display_rows,
            source_px: source_crop.map_or(image_px, |crop| (crop.width, crop.height)),
            offset_px: subcell_offset.map_or((0, 0), |offset| (offset.x, offset.y)),
            cell_px: (self.cell_pixel_width, self.cell_pixel_height),
        })
    }

    /// Register a virtual (Unicode placeholder) placement of `image_id`, an
    /// image `image_px` pixels large, in the active screen's placement store,
    /// named by `control`'s placement id and carrying its `z`. Shared by
    /// [`Self::handle_kitty_put`] and [`Self::place_kitty_image`].
    ///
    /// The store keeps one virtual placement per named key (a re-registration
    /// replaces it in place) and adds a new one for every unnamed
    /// registration; see `Buffer::register_virtual_placement`. Its size is
    /// [`kitty_virtual_placement_size`].
    fn register_virtual_placement(
        &mut self,
        control: &KittyControlData,
        image_id: u64,
        image_px: (u32, u32),
    ) {
        let size = kitty_virtual_placement_size(
            KittyPlacementBasis {
                cols: control.display_cols,
                rows: control.display_rows,
                source_px: image_px,
                offset_px: (0, 0),
                cell_px: (self.cell_pixel_width, self.cell_pixel_height),
            },
            self.win_size(),
        );
        let stored = self.buffer.register_virtual_placement(
            PlacementKey {
                image_id,
                placement_id: control.placement_id.unwrap_or(0),
            },
            size,
            control.z_index.unwrap_or(0),
        );
        log_placement_evictions(stored.evictions);
    }

    /// Handle `a=p` (Put) — display a previously transmitted image.
    ///
    /// Looks up the image by `i=<image_id>` (or, if absent, resolves `I=`
    /// to the newest image with that number) in the image store and places
    /// it into the buffer. The placement's size comes from the command
    /// (`c=`/`r=`, crop, offset); the stored image is not changed.
    fn handle_kitty_put(&mut self, cmd: &KittyGraphicsCommand, image_id: u32, quiet: u8) {
        /// Most stored image ids listed in the unknown-id debug log.
        const MAX_LISTED_IDS: usize = 16;

        let miss_id = KittyResponseId::for_command(&cmd.control, image_id);

        // `U=1` with `P=` is refused before anything is looked up: the answer
        // does not depend on which images exist.
        if cmd.control.unicode_placeholder && cmd.control.parent_image_id.is_some() {
            self.send_kitty_reply(
                miss_id,
                quiet,
                Err(KittyGraphicsError::RelativePlacementVirtual),
            );
            return;
        }

        let Some(id) = self.resolve_kitty_reference_id(&cmd.control, image_id, miss_id, quiet)
        else {
            return;
        };

        // Look up the previously transmitted image. Only its size is needed:
        // the placement names the stored image by id and copies nothing.
        let Some(stored_size) = self
            .buffer
            .image_store()
            .get(id)
            .map(|image| (image.width_px, image.height_px))
        else {
            tracing::debug!(
                "Kitty graphics: a=p for unknown image id={image_id} \
                 (store has {} images)",
                self.buffer.image_store().len(),
            );
            let store_len = self.buffer.image_store().len();
            tracing::debug!(
                "Kitty graphics: stored image ids: {:?}{}",
                self.buffer
                    .image_store()
                    .iter()
                    .map(|(k, _)| k)
                    .take(MAX_LISTED_IDS)
                    .collect::<Vec<_>>(),
                if store_len > MAX_LISTED_IDS {
                    format!(" … ({} more)", store_len - MAX_LISTED_IDS)
                } else {
                    String::new()
                },
            );
            self.send_kitty_error(miss_id, quiet, KittyGraphicsError::ImageNotFound);
            return;
        };

        let reply_id =
            KittyResponseId::for_command(&cmd.control, u32::value_from(id).unwrap_or_default());

        // Relative placement (`P=` present) — intercept before the
        // virtual/normal placement paths below. A failure to place is the
        // reply to an `a=p`.
        if cmd.control.parent_image_id.is_some() {
            let outcome = self.handle_kitty_relative_placement(&cmd.control, id);
            self.send_kitty_reply(reply_id, quiet, outcome);
            return;
        }

        if cmd.control.unicode_placeholder {
            self.register_virtual_placement(&cmd.control, id, stored_size);
        } else {
            self.stamp_kitty_put(cmd, id, stored_size);
        }

        self.send_kitty_reply(reply_id, quiet, Ok(()));
    }

    /// Stamp a non-virtual (cell-materialized) `a=p` placement at the
    /// cursor, restoring the cursor afterward if `C=1` was requested. The
    /// buffer records it in its placement store, so it can act as a relative-
    /// placement parent. Resolves the `x=`/`y=`/`w=`/`h=`
    /// source-crop against the image's own pixel dimensions.
    ///
    /// Split out of [`Self::handle_kitty_put`] to keep that function within
    /// the line-count lint limit.
    fn stamp_kitty_put(
        &mut self,
        cmd: &KittyGraphicsCommand,
        id: u64,
        (width_px, height_px): (u32, u32),
    ) {
        let source_crop = resolve_source_crop(&cmd.control, width_px, height_px);
        let subcell_offset = self.resolve_subcell_offset(&cmd.control);
        let size = self.kitty_display_size(
            &cmd.control,
            (width_px, height_px),
            source_crop,
            subcell_offset,
        );
        let cursor = self.buffer.cursor().pos;
        tracing::debug!(
            "Kitty graphics: a=p placing image id={id} at cursor ({},{}) \
             {}x{} cells, C={}",
            cursor.x,
            cursor.y,
            size.cols,
            size.rows,
            u8::from(cmd.control.no_cursor_movement),
        );

        // Kitty spec REPLACE semantics: a second `a=p` put
        // with the SAME non-zero `p=` replaces that one placement; `p=0`/
        // unspecified means multiple, independently-coexisting placements,
        // so it must NOT clear anything here. The store entry is replaced
        // in place and keeps its identity, so the placements relative to it
        // keep following it.

        // Mint a fresh placement-instance id for this DISPLAY put — every
        // `a=p` put is a distinct on-screen placement, even a `p=0`/
        // unspecified one that shares an image id with another placement. A
        // re-put of a named placement keeps the instance the buffer holds.
        let placement_instance = next_placement_instance_id();
        let placed = self.buffer.place_stored_image_with_cursor(
            id,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Kitty,
                image_number: cmd.control.image_number,
                placement_id: cmd.control.placement_id,
                z_index: cmd.control.z_index.unwrap_or(0),
                source_crop,
                placement_instance,
                subcell_offset,
                mode: ImagePlacementMode::Inline,
                size,
            },
            kitty_placement_cursor(&cmd.control),
        );
        if let Some(placed) = placed {
            log_placement_evictions(placed.evictions);
        }
    }

    /// Decode a Kitty graphics payload into pixel data.
    ///
    /// Handles the transmission medium (`t=d` direct, `t=f` file path,
    /// `t=t` temp file, `t=s` shared memory) to resolve the raw image bytes,
    /// then decodes according to the pixel format (`f=8`, `f=16`, `f=24`,
    /// `f=32`, `f=100`). The result is RGBA except for `f=8` and `f=16`,
    /// whose palette indices are returned as sent (see
    /// [`kitty_pixel_format`] for the layout the caller must record).
    ///
    /// For the raw formats the dimensions are validated first, because they
    /// bound how much a file read may return and how far `o=z` may inflate.
    ///
    /// Returns `None` if decoding fails (an error response is sent to the PTY).
    fn decode_kitty_payload(
        &mut self,
        cmd: &KittyGraphicsCommand,
        id: KittyResponseId,
        quiet: u8,
    ) -> Option<(Vec<u8>, u32, u32)> {
        let format = cmd.control.format.unwrap_or(KittyFormat::Rgba);

        match format {
            KittyFormat::Rgba
            | KittyFormat::Rgb
            | KittyFormat::Indexed8
            | KittyFormat::IndexedAlpha16 => {
                let bytes_per_pixel: usize = match format {
                    KittyFormat::Indexed8 => 1,
                    KittyFormat::IndexedAlpha16 => 2,
                    KittyFormat::Rgb => 3,
                    KittyFormat::Rgba | KittyFormat::Png => 4,
                };
                let (w, h) = self.require_kitty_dimensions(cmd, id, quiet)?;
                // `w` and `h` are `u32`; on 32-bit platforms the multiplication
                // could overflow, so use saturating arithmetic to avoid wrap.
                let w_us = usize::value_from(w).unwrap_or(0);
                let h_us = usize::value_from(h).unwrap_or(0);
                let pixel_count = w_us.saturating_mul(h_us);
                let expected = pixel_count.saturating_mul(bytes_per_pixel);

                let image_data = self.resolve_and_decompress_kitty_payload(
                    cmd,
                    id,
                    quiet,
                    PayloadLimits::raw(expected),
                )?;
                if let Some(error) = raw_pixel_length_error(image_data.len(), expected) {
                    tracing::warn!(
                        "Kitty raw pixels: expected {expected} bytes, got {}",
                        image_data.len()
                    );
                    self.send_kitty_medium_error(kitty_medium(&cmd.control), id, quiet, error);
                    return None;
                }
                // RGBA is stored as received, and indexed data keeps its
                // indices (the renderer resolves them against the palette);
                // only RGB needs expanding.
                if format != KittyFormat::Rgb {
                    return Some((image_data, w, h));
                }
                let mut rgba = Vec::with_capacity(pixel_count.saturating_mul(4));
                // `as_chunks` yields fixed-size arrays rather than slices
                // (clippy 1.98's `chunks_exact_to_as_chunks`). A trailing
                // partial pixel is discarded exactly as `chunks_exact` did.
                for [r, g, b] in image_data.as_chunks::<3>().0 {
                    rgba.extend_from_slice(&[*r, *g, *b, 255]);
                }
                Some((rgba, w, h))
            }
            KittyFormat::Png => {
                let image_data = self.resolve_and_decompress_kitty_payload(
                    cmd,
                    id,
                    quiet,
                    PayloadLimits::png(cmd.control.data_size),
                )?;
                match decode_png_limited(&image_data) {
                    Ok(rgba_img) => {
                        let w = rgba_img.width();
                        let h = rgba_img.height();
                        if w == 0 || h == 0 {
                            self.send_kitty_medium_error(
                                kitty_medium(&cmd.control),
                                id,
                                quiet,
                                KittyGraphicsError::DecodedZeroDimensions,
                            );
                            return None;
                        }
                        Some((rgba_img.into_raw(), w, h))
                    }
                    Err(e) => {
                        tracing::warn!("Kitty PNG decode failed");
                        tracing::debug!("Kitty PNG decode failed: {e}");
                        self.send_kitty_medium_error(
                            kitty_medium(&cmd.control),
                            id,
                            quiet,
                            e.reply(),
                        );
                        None
                    }
                }
            }
        }
    }

    /// Resolve the transmission medium and apply `o=z` (RFC 1950 zlib)
    /// decompression, producing the raw bytes ready for format
    /// interpretation (`f=24`/`f=32`/`f=100`).
    ///
    /// Decompressed output larger than `limits.max_decompressed` is refused
    /// the same way a corrupt zlib stream is. `limits.raw_len` bounds how much
    /// of an uncompressed `t=f` / `t=t` file is read.
    fn resolve_and_decompress_kitty_payload(
        &mut self,
        cmd: &KittyGraphicsCommand,
        id: KittyResponseId,
        quiet: u8,
        limits: PayloadLimits,
    ) -> Option<Vec<u8>> {
        use freminal_common::buffer_states::kitty_graphics::KittyCompression;

        let compressed = matches!(cmd.control.compression, Some(KittyCompression::Zlib));
        // A compressed stream is not bounded by the pixel count (an
        // incompressible image grows slightly), so only plain raw data caps
        // the read.
        let format_cap = if compressed { None } else { limits.raw_len };
        let image_data = self.resolve_kitty_transmission(cmd, id, quiet, format_cap)?;

        if !compressed {
            return Some(image_data);
        }

        match inflate_zlib(&image_data, limits.max_decompressed) {
            Ok(decompressed) => Some(decompressed),
            Err(e) => {
                tracing::warn!("Kitty graphics: zlib decompression failed");
                tracing::debug!("Kitty graphics: zlib decompression failed: {e}");
                self.send_kitty_medium_error(
                    kitty_medium(&cmd.control),
                    id,
                    quiet,
                    KittyGraphicsError::ZlibDecompressionFailed,
                );
                None
            }
        }
    }

    /// Resolve Kitty transmission medium to raw image bytes.
    ///
    /// - `Direct` (default): payload is already the image data.
    /// - `File`: payload is a UTF-8 file path; read the file from disk.
    /// - `TempFile`: same as `File`, but delete the file after reading.
    /// - `SharedMemory`: payload is a POSIX shared memory object name (`t=s`).
    ///   The object is unlinked after reading per spec.
    ///
    /// For `t=f`, `t=t` and `t=s` alike, `O=` / `S=` select the byte range
    /// read (`S=0` is the same as no `S=`: read to the end), and `format_cap`
    /// (when the pixel format fixes the data length) is the most that is read.
    fn resolve_kitty_transmission(
        &mut self,
        cmd: &KittyGraphicsCommand,
        id: KittyResponseId,
        quiet: u8,
        format_cap: Option<usize>,
    ) -> Option<Vec<u8>> {
        let payload = cmd.payload.as_slice();
        let medium = kitty_medium(&cmd.control);

        // The consent gate: before any file or shared-memory access, and
        // before anything is removed. Refusal replies exactly as a failed open
        // does, so "disabled" is indistinguishable from "unreadable". A
        // transmit that reaches here under `ask` was allowed (once, or for the
        // pane) before it ran again; a query is never asked about, so it is
        // refused unless the pane holds a grant.
        if medium_reads_host(medium) && !self.host_media_read_permitted() {
            let reason = if cmd.control.action == Some(KittyAction::Query) {
                ImageRefusal::Probe
            } else {
                ImageRefusal::Policy
            };
            self.refuse_image_file(id, quiet, reason);
            return None;
        }

        let window = FileWindow {
            offset: u64::from(cmd.control.data_offset.unwrap_or(0)),
            length: cmd
                .control
                .data_size
                .filter(|&size| size > 0)
                .map(u64::from),
            format_cap: format_cap.and_then(|cap| u64::value_from(cap).ok()),
        };

        // The one place a host medium is opened, once the consent gate above
        // has passed; counted whether or not the read or the decode succeeds.
        #[cfg(any(test, feature = "test-utils"))]
        if medium_reads_host(medium) {
            HOST_MEDIA_OPENS_ATTEMPTED.with(|opens| opens.set(opens.get().saturating_add(1)));
        }

        match medium {
            KittyTransmission::Direct => Some(payload.to_vec()),
            KittyTransmission::File => {
                self.read_kitty_file(payload, id, quiet, KittyFileUse::Read, window)
            }
            KittyTransmission::TempFile => {
                self.read_kitty_file(payload, id, quiet, KittyFileUse::Consume, window)
            }
            KittyTransmission::SharedMemory => {
                self.read_kitty_shared_memory(payload, id, quiet, window)
            }
        }
    }

    /// Read a Kitty graphics file from disk (`t=f` / `t=t`).
    ///
    /// The payload bytes are interpreted as a UTF-8 absolute file path, which
    /// is canonicalised and vetted by [`load_kitty_file`]. For
    /// [`KittyFileUse::Consume`] (`t=t`), the file is removed after reading, but only when it
    /// lives in a known temporary directory and carries the
    /// `tty-graphics-protocol` marker (see [`may_delete_kitty_temp_file`]).
    /// Such a file is removed even when the read fails after the open (too
    /// large, short read, read error), inside [`load_kitty_file`]; a file the
    /// policy refuses, or that cannot be opened, is never touched.
    ///
    /// `window` selects the byte range (`O=` / `S=`) read from the opened
    /// file; a range the file cannot supply fails like any other read.
    ///
    /// Every failure is answered with the single response
    /// `EBADF:Failed to read image file`, so the client cannot use the
    /// response to probe which paths exist or are readable. The detailed
    /// reason is only logged at debug level.
    fn read_kitty_file(
        &self,
        payload: &[u8],
        id: KittyResponseId,
        quiet: u8,
        usage: KittyFileUse,
        window: FileWindow,
    ) -> Option<Vec<u8>> {
        let delete_after = usage == KittyFileUse::Consume;
        let loaded = match load_kitty_file(payload, usage, window) {
            Ok(loaded) => loaded,
            Err(e) => {
                tracing::debug!("Kitty graphics: refusing file transmission: {e}");
                self.send_kitty_error(id, quiet, KittyGraphicsError::HostMediumUnreadable);
                return None;
            }
        };

        // The path is sender-supplied and names a file on the host, so no log
        // line below carries it.
        tracing::debug!(
            "Kitty graphics: read {} bytes from file (delete_after={delete_after})",
            loaded.data.len(),
        );

        if delete_after {
            if loaded.fate == KittyFileFate::Delete {
                if let Err(e) = delete_kitty_temp_file(&loaded) {
                    // Not fatal -- we still have the data.
                    tracing::debug!("Kitty graphics: failed to delete temp file: {e}");
                } else {
                    tracing::debug!("Kitty graphics: deleted temp file");
                }
            } else {
                tracing::debug!(
                    "Kitty graphics: not deleting the file: not a tty-graphics-protocol file in a temporary directory, or deletion was not possible"
                );
            }
        }

        Some(loaded.data)
    }

    /// Read a Kitty shared-memory object (`t=s`).
    ///
    /// The payload bytes are the UTF-8 POSIX shared-memory object name
    /// (e.g. `/kitty-shm-1234`). `window` (`O=` / `S=` and the pixel
    /// format's size) selects the byte range to read: without `S=` (or with
    /// `S=0`) the whole object from the offset is read, and for raw pixel
    /// data no more than `s=` x `v=` x bytes per pixel is read, as for files.
    /// At most [`MAX_KITTY_DATA_BYTES`] are read; a larger request is refused.
    /// Every failure is answered with the uniform
    /// [`KittyGraphicsError::HostMediumUnreadable`]. The contents are read
    /// with positioned reads, never `mmap`
    /// (see [`read_kitty_shm_range`]). Like kitty, the object is unlinked
    /// after reading regardless of outcome, but only when it is owned by
    /// this process's effective user (see [`shm_unlink_decision`]).
    ///
    /// Security: the name is passed to `shm_open` / `shm_unlink` unmodified,
    /// with or without a leading slash and with interior slashes allowed, as
    /// the spec requires. An empty name, a NUL byte, a `..` path component or
    /// a name over the platform maximum (see [`shm_name_is_safe`]) is refused
    /// before any `shm_open` call is attempted. The open never blocks, and a
    /// name that resolves to anything but a shared-memory object (a FIFO, a
    /// directory) is refused without being read or unlinked; on OpenBSD
    /// `t=s` is always refused (see [`open_kitty_shm_object`]).
    #[cfg(unix)]
    fn read_kitty_shared_memory(
        &self,
        payload: &[u8],
        id: KittyResponseId,
        quiet: u8,
        window: FileWindow,
    ) -> Option<Vec<u8>> {
        use nix::sys::mman::shm_unlink;
        use nix::unistd::geteuid;
        use std::os::unix::fs::MetadataExt;

        let name = match std::str::from_utf8(payload) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("Kitty graphics: shared memory name is not valid UTF-8: {e}");
                self.send_kitty_medium_error(
                    KittyTransmission::SharedMemory,
                    id,
                    quiet,
                    KittyGraphicsError::InvalidShmName,
                );
                return None;
            }
        };

        if !shm_name_is_safe(name) {
            tracing::warn!("Kitty graphics: refusing shared memory object name");
            log_shm_object_len("refusing shared memory object name", name);
            self.send_kitty_error(id, quiet, KittyGraphicsError::HostMediumUnreadable);
            return None;
        }

        let (file, meta) = match open_kitty_shm_object(name) {
            Ok(opened) => opened,
            Err(e) => {
                tracing::warn!("Kitty graphics: shared memory object not read: {e}");
                log_shm_object_len("shared memory object not read", name);
                self.send_kitty_medium_error(KittyTransmission::SharedMemory, id, quiet, e.reply());
                return None;
            }
        };

        let decision = shm_unlink_decision(meta.uid(), geteuid().as_raw());
        let object_len = Some(meta.size());

        let result = match read_kitty_shm_object(&file, object_len, window) {
            Ok(bytes) => Some(bytes),
            Err(e) => {
                tracing::warn!("Kitty graphics: failed to read shared memory object: {e}");
                log_shm_object_len("failed to read shared memory object", name);
                self.send_kitty_medium_error(KittyTransmission::SharedMemory, id, quiet, e.reply());
                None
            }
        };

        // kitty unlinks every shared-memory object it opened, regardless of
        // outcome (see `shm_unlink_decision` for the citation); freminal
        // does the same but only for objects its own effective user owns.
        // A failure here is logged but does not fail an otherwise-successful
        // read (the data has already been copied out).
        match decision {
            ShmUnlinkDecision::Unlink => {
                if let Err(e) = shm_unlink(name) {
                    tracing::warn!("Kitty graphics: failed to unlink shared memory object: {e}");
                    log_shm_object_len("failed to unlink shared memory object", name);
                }
            }
            ShmUnlinkDecision::SkipForeignOwner => {
                tracing::debug!("Kitty graphics: not unlinking shared memory object: {decision:?}");
                log_shm_object_len("not unlinking shared memory object", name);
            }
        }

        result
    }

    /// Read a Kitty shared-memory object (`t=s`) — Windows implementation.
    ///
    /// The payload bytes are the UTF-8 named-mapping object name — kitty
    /// clients use the same POSIX-style shm name (e.g. `/kitty-shm-1234`)
    /// on every platform, so this opens it via `OpenFileMappingW` rather
    /// than `shm_open`. A non-zero `S=` (`window.length`) is **required**
    /// on Windows: unlike POSIX (where `fstat` reports the shm object's
    /// size, letting `S=` be omitted or `0` to mean "read to the end"), a
    /// Windows file-mapping handle does not expose its own length, so there
    /// is no way to resolve an implicit read length; `S=0` is answered like
    /// a missing `S=`. `O=` defaults to `0`, as on POSIX, and the pixel
    /// format's size (`window.format_cap`) caps the read as it does on POSIX.
    ///
    /// Security: the same [`shm_name_is_safe`] refusal used on POSIX
    /// applies here before any `OpenFileMappingW` call is attempted — see
    /// its doc comment for why this floor still applies on Windows.
    ///
    /// Unlike POSIX (which unlinks the shm object after reading — the
    /// kitty spec expects the reader to destroy it), Windows named file
    /// mappings have no unlink-by-name equivalent: the object is
    /// destroyed only once every handle to it (across every process) is
    /// closed. This function closes *its own* handle after reading; it
    /// cannot and does not destroy the underlying object.
    #[cfg(windows)]
    fn read_kitty_shared_memory(
        &self,
        payload: &[u8],
        id: KittyResponseId,
        quiet: u8,
        window: FileWindow,
    ) -> Option<Vec<u8>> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Memory::{
            FILE_MAP_READ, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
        };

        let name = match std::str::from_utf8(payload) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("Kitty graphics: shared memory name is not valid UTF-8: {e}");
                self.send_kitty_medium_error(
                    KittyTransmission::SharedMemory,
                    id,
                    quiet,
                    KittyGraphicsError::InvalidShmName,
                );
                return None;
            }
        };

        if !shm_name_is_safe(name) {
            tracing::warn!("Kitty graphics: refusing shared memory object name");
            log_shm_object_len("refusing shared memory object name", name);
            self.send_kitty_error(id, quiet, KittyGraphicsError::HostMediumUnreadable);
            return None;
        }

        // Windows file-mapping handles don't expose their own size (unlike
        // POSIX `fstat`), so an explicit, non-zero `S=` is required to know
        // how much to read (an `S=0` has already been read as no `S=`).
        let Some(data_size) = window.length else {
            tracing::warn!(
                "Kitty graphics: shared memory read on Windows requires an explicit S= size"
            );
            log_shm_object_len(
                "shared memory read on Windows requires an explicit S= size",
                name,
            );
            self.send_kitty_medium_error(
                KittyTransmission::SharedMemory,
                id,
                quiet,
                KittyGraphicsError::ShmSizeRequired,
            );
            return None;
        };

        let offset = window.offset;
        let (offset, read_len) = match shm_read_bounds(
            u64::MAX,
            offset,
            Some(data_size),
            window.format_cap,
        ) {
            Ok(range) => range,
            Err(e) => {
                tracing::warn!(
                    "Kitty graphics: shared memory read refused: {e} (offset={offset}, data_size={data_size})"
                );
                log_shm_object_len("shared memory read refused", name);
                self.send_kitty_medium_error(KittyTransmission::SharedMemory, id, quiet, e.reply());
                return None;
            }
        };

        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();

        // SAFETY: FFI call; `wide` is a NUL-terminated UTF-16 string built
        // just above and is kept alive for the duration of this call.
        let handle = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, wide.as_ptr()) };
        if handle.is_null() {
            tracing::warn!("Kitty graphics: shared memory object not found");
            log_shm_object_len("shared memory object not found", name);
            self.send_kitty_medium_error(
                KittyTransmission::SharedMemory,
                id,
                quiet,
                KittyGraphicsError::ShmObjectNotFound,
            );
            return None;
        }

        // Map from the start of the object up to `offset + read_len` bytes
        // rather than starting the mapping at `offset` — this sidesteps
        // `MapViewOfFile`'s allocation-granularity alignment requirement on
        // the file offset (which only applies to
        // `dwFileOffsetHigh`/`dwFileOffsetLow`, both `0` here). `offset +
        // read_len` cannot overflow `u64`: `shm_read_bounds` above already
        // performed that checked addition and returned `Some`.
        let map_len = usize::value_from(offset + read_len).unwrap_or(usize::MAX);

        // SAFETY: FFI call; `handle` is the valid, just-opened mapping
        // handle from `OpenFileMappingW` above and has not been closed.
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_READ, 0, 0, map_len) };
        let base = view.Value;
        if base.is_null() {
            tracing::warn!("Kitty graphics: failed to map shared memory object");
            log_shm_object_len("failed to map shared memory object", name);
            self.send_kitty_error(id, quiet, KittyGraphicsError::HostMediumUnreadable);
            // SAFETY: `handle` was returned by the successful
            // `OpenFileMappingW` call above and has not been closed yet.
            unsafe { CloseHandle(handle) };
            return None;
        }

        let offset_usize = usize::value_from(offset).unwrap_or(0);
        let read_len_usize = usize::value_from(read_len).unwrap_or(0);

        // SAFETY: `base` is valid for `map_len` bytes (the mapping length
        // just requested above); `offset_usize + read_len_usize ==
        // map_len`, so the range read here is fully within the mapping.
        let bytes = unsafe {
            std::slice::from_raw_parts(base.cast::<u8>().add(offset_usize), read_len_usize)
        };
        let copied = bytes.to_vec();

        // SAFETY: `view` is exactly the address returned by the matching
        // `MapViewOfFile` call above and has not been unmapped yet.
        unsafe { UnmapViewOfFile(view) };
        // SAFETY: `handle` is exactly the handle returned by the matching
        // `OpenFileMappingW` call above and has not been closed yet.
        unsafe { CloseHandle(handle) };

        Some(copied)
    }

    /// Extract required `s` (width) and `v` (height) from Kitty control data.
    ///
    /// Returns `None` and sends an error if either is missing, if either is
    /// zero, or if either exceeds [`MAX_KITTY_IMAGE_DIMENSION`]. A zero or
    /// oversize dimension is refused here, before the caller compares the data
    /// length against `s` x `v` x channels, so it is never reported as a
    /// data-length error and never sizes an allocation.
    fn require_kitty_dimensions(
        &self,
        cmd: &KittyGraphicsCommand,
        id: KittyResponseId,
        quiet: u8,
    ) -> Option<(u32, u32)> {
        match raw_dimensions(&cmd.control) {
            Ok(dimensions) => Some(dimensions),
            Err(error) => {
                self.send_kitty_medium_error(kitty_medium(&cmd.control), id, quiet, error);
                None
            }
        }
    }

    /// Compute display dimensions, store an `InlineImage`, and optionally place
    /// it into the buffer.
    // All parameters are required image placement inputs; grouping into a struct would obscure
    // the data flow without reducing coupling.
    #[allow(clippy::too_many_arguments)]
    fn place_kitty_image(
        &mut self,
        control: &KittyControlData,
        action: KittyAction,
        pixels: Vec<u8>,
        img_width_px: u32,
        img_height_px: u32,
        image_id_hint: u32,
        quiet: u8,
    ) {
        if img_width_px == 0 || img_height_px == 0 {
            self.send_kitty_medium_error(
                kitty_medium(control),
                KittyResponseId::for_command(control, image_id_hint),
                quiet,
                KittyGraphicsError::ZeroDimension,
            );
            return;
        }

        let assigned_id = if image_id_hint > 0 {
            u64::from(image_id_hint)
        } else if control.sent_image_number().is_some() {
            // An image numbered with `I=` but not given an `i=` gets the
            // smallest client id not in use, so the id echoed in the reply is
            // always a valid `u32` and ids freed by a delete are reused.
            let Some(free_id) = self.buffer.image_store().smallest_free_client_id() else {
                tracing::debug!(
                    "Kitty graphics: every client image id is in use; dropping the transmit"
                );
                return;
            };
            u64::from(free_id)
        } else {
            // A transmit that names its image by neither `i=` nor `I=` cannot
            // be addressed later and is never answered. It takes a counter id,
            // which lies above the client id range, so a client-chosen id can
            // neither replace it nor delete it.
            next_image_id()
        };

        let inline_image = InlineImage {
            id: assigned_id,
            pixels: std::sync::Arc::from(pixels),
            pixel_format: kitty_pixel_format(control),
            width_px: img_width_px,
            height_px: img_height_px,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: freminal_buffer::image_store::AnimationControl::default(),
            // `N` belongs to transmitted data; a placement command ignores it.
            usage_hint: match action {
                KittyAction::Put => ImageUsageHint::Persistent,
                _ => control.usage_hint,
            },
        };

        self.buffer.insert_image(inline_image);

        // `I=` always creates a new image (already given a fresh id above,
        // since a bare `I=<n>` has no `i=`) — record it as the newest image
        // with that number so later by-number references (`a=p,I=`,
        // `a=f,I=`, `d=n`) resolve to it.
        if let Some(number) = control.image_number {
            self.buffer
                .image_store_mut()
                .associate_number(number, assigned_id);
        }

        let should_display = matches!(action, KittyAction::TransmitAndDisplay | KittyAction::Put);

        // The reply to a transmit is the transmit's own result: a failure to
        // place the image afterwards is never reported.
        let reply_id =
            KittyResponseId::for_command(control, u32::value_from(assigned_id).unwrap_or_default());

        // Relative placement (`P=` present) — intercept before the
        // virtual/normal placement paths below. Only meaningful when the
        // action actually displays the image; a plain `a=t` transmit with
        // stray `P=`/`Q=` fields falls through to the normal store-only path
        // below.
        if control.parent_image_id.is_some() && should_display {
            if let Err(error) = self.handle_kitty_relative_placement(control, assigned_id) {
                tracing::debug!(
                    "Kitty graphics: relative placement after transmit failed ({error}); \
                     the transmit is still acknowledged"
                );
            }
            self.send_kitty_reply(reply_id, quiet, Ok(()));
            return;
        }

        // If this is a virtual (Unicode placeholder) placement, store it in
        // the buffer's virtual placements instead of placing cells in the buffer.
        if control.unicode_placeholder {
            self.register_virtual_placement(control, assigned_id, (img_width_px, img_height_px));
        } else if should_display {
            self.stamp_kitty_transmit_display(control, assigned_id, (img_width_px, img_height_px));
        } else {
            tracing::debug!(
                "Kitty graphics: stored image id={assigned_id} (a={action:?}, not placing), \
                 {img_width_px}x{img_height_px} px",
            );
        }

        self.send_kitty_reply(reply_id, quiet, Ok(()));
    }

    /// Stamp a non-virtual, non-relative `a=T` (transmit-and-display) or
    /// `a=t` immediately-displayed placement at the cursor, restoring the
    /// cursor afterward if `C=1` was requested. The buffer records it in its
    /// placement store, so it can act as a relative-placement parent.
    /// Mirrors [`Self::stamp_kitty_put`]'s handling of source-crop, sub-cell
    /// offset, and REPLACE semantics for the `a=p` (Put) path.
    ///
    /// Split out of [`Self::place_kitty_image`] to keep that function
    /// within the line-count lint limit.
    fn stamp_kitty_transmit_display(
        &mut self,
        control: &KittyControlData,
        assigned_id: u64,
        (img_width_px, img_height_px): (u32, u32),
    ) {
        let source_crop = resolve_source_crop(control, img_width_px, img_height_px);
        let subcell_offset = self.resolve_subcell_offset(control);
        let size = self.kitty_display_size(
            control,
            (img_width_px, img_height_px),
            source_crop,
            subcell_offset,
        );
        tracing::debug!(
            "Kitty graphics: placing image id={assigned_id} at cursor, \
             {}x{} cells, {img_width_px}x{img_height_px} px",
            size.cols,
            size.rows,
        );

        // Kitty spec REPLACE semantics: a second `a=T`
        // with the SAME non-zero `p=` replaces that one placement;
        // `p=0`/unspecified means multiple, independently-coexisting
        // placements, so it must NOT clear anything here.

        // Mint a fresh placement-instance id for this DISPLAY put —
        // every `a=T` display is a distinct on-screen placement, even a
        // `p=0`/unspecified one that shares an image id with another
        // placement.
        let placement_instance = next_placement_instance_id();
        let placed = self.buffer.place_stored_image_with_cursor(
            assigned_id,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Kitty,
                image_number: control.image_number,
                placement_id: control.placement_id,
                z_index: control.z_index.unwrap_or(0),
                source_crop,
                placement_instance,
                subcell_offset,
                mode: ImagePlacementMode::Inline,
                size,
            },
            kitty_placement_cursor(control),
        );
        if let Some(placed) = placed {
            log_placement_evictions(placed.evictions);
        }
    }

    /// Handle a Kitty relative placement (`P=`/`Q=`/`H=`/`V=` present on
    /// `a=p` or `a=T`).
    ///
    /// The checks run in the order the protocol gives: `EINVAL` for a
    /// placement that is also virtual, `ENOPARENT` when the parent cannot be
    /// found (see [`Self::resolve_kitty_parent`]), `EINVAL` when the parent is
    /// the placement itself, `ECYCLE` when the placement would become its own
    /// ancestor, then `ETOODEEP` when the chain would pass
    /// [`MAX_RELATIVE_PLACEMENT_DEPTH`] links. The chain counts the links
    /// below the placement as well as above it: re-putting a named placement
    /// keeps its descendants, so one that would push any of them past the
    /// limit is refused and nothing changes.
    ///
    /// The child is then stored in the buffer's placement store with an anchor
    /// relative to its parent (see
    /// [`freminal_buffer::buffer::Buffer::place_relative_image`]): it follows
    /// the parent wherever the parent goes and goes with it. The cursor never
    /// moves for a relative placement, whatever `C=` says.
    ///
    /// Sends no reply. Whether a failure is reported depends on the command:
    /// an `a=p` answers it, an `a=T` does not (its reply is the transmit's).
    ///
    /// # Errors
    ///
    /// Returns the error naming why the child cannot be placed.
    fn handle_kitty_relative_placement(
        &mut self,
        control: &KittyControlData,
        child_image_id: u64,
    ) -> Result<(), KittyGraphicsError> {
        // A relative placement cannot itself be virtual. (A virtual placement
        // MAY be a parent; it just can't also be `U=1` while carrying `P=`.)
        if control.unicode_placeholder {
            return Err(KittyGraphicsError::RelativePlacementVirtual);
        }

        let Some(parent_image_id) = control.parent_image_id else {
            // Only called when `parent_image_id.is_some()`; defensive guard.
            return Ok(());
        };
        let parent_img = u64::from(parent_image_id);
        let parent_pid = control.parent_placement_id.unwrap_or(0);

        let Some(parent) = self.resolve_kitty_parent(parent_img, parent_pid) else {
            return Err(KittyGraphicsError::ParentPlacementNotFound);
        };

        let child_key = PlacementKey {
            image_id: child_image_id,
            placement_id: control.placement_id.unwrap_or(0),
        };
        let store = self.buffer.placements();
        if let PlacementRef::Real(parent_instance) = parent {
            // The named placement being re-put is its own parent.
            if store.instance_for_key(child_key) == Some(parent_instance) {
                return Err(KittyGraphicsError::RelativePlacementSelfParent);
            }
            if store.would_cycle(child_key, parent_instance) {
                return Err(KittyGraphicsError::RelativePlacementCycle);
            }
        }

        // The new child sits one link below its parent. A virtual parent ends
        // a chain, so it adds none of its own.
        let parent_links = match parent {
            PlacementRef::Real(instance) => store.relative_depth(instance).unwrap_or(0),
            PlacementRef::Virtual(_) => 0,
        };
        // Re-putting a named placement keeps the placements relative to it, so
        // its whole subtree moves down with it: the deepest descendant must
        // stay within the limit too. A new placement has no descendants.
        let subtree_height = store
            .instance_for_key(child_key)
            .map_or(0, |existing| store.relative_subtree_height(existing));
        if parent_links + 1 + subtree_height > MAX_RELATIVE_PLACEMENT_DEPTH {
            return Err(KittyGraphicsError::RelativePlacementTooDeep);
        }

        let h = control.h_offset.unwrap_or(0);
        let v = control.v_offset.unwrap_or(0);
        let anchor = match parent {
            PlacementRef::Real(parent) => PlacementAnchor::RelativeToPlacement { parent, h, v },
            PlacementRef::Virtual(parent) => PlacementAnchor::RelativeToVirtual { parent, h, v },
        };

        // Resolve the crop against the CHILD image's own pixel dimensions —
        // `x=`/`y=`/`w=`/`h=` on a relative `a=p` crop the child, not the
        // parent.
        let (child_width_px, child_height_px) = self
            .buffer
            .image_store()
            .get(child_image_id)
            .map_or((0, 0), |img| (img.width_px, img.height_px));
        let source_crop = resolve_source_crop(control, child_width_px, child_height_px);
        let subcell_offset = self.resolve_subcell_offset(control);
        let size = self.kitty_display_size(
            control,
            (child_width_px, child_height_px),
            source_crop,
            subcell_offset,
        );

        tracing::debug!(
            "Kitty graphics: relative placement child (image_id={child_image_id}, \
             placement_id={}) anchored at {anchor:?}",
            child_key.placement_id,
        );
        let placed = self.buffer.place_relative_image(Placement {
            key: child_key,
            instance: PlacementInstance::new(),
            protocol: ImageProtocol::Kitty,
            image_number: control.image_number,
            anchor,
            size,
            z_index: control.z_index.unwrap_or(0),
            source_crop,
            subcell_offset,
            clip: RowClip::default(),
            revision: PlacementsGeneration::default(),
        });
        match placed {
            Ok(stored) => {
                log_placement_evictions(stored.evictions);
                Ok(())
            }
            // Both were checked above; the store's own refusal is the same
            // answer should the two ever disagree.
            Err(PlacementError::MissingParent) => Err(KittyGraphicsError::ParentPlacementNotFound),
            Err(PlacementError::WouldCycle) => Err(KittyGraphicsError::RelativePlacementCycle),
        }
    }

    /// Resolve a relative-placement parent reference (`P=`/`Q=`) to a
    /// placement on the active screen.
    ///
    /// With a non-zero `Q`: the placement the store holds under the named key
    /// `(P, Q)`, else the virtual placement `(P, Q)`. With `Q` absent or 0:
    /// the parent image's oldest placement, real or virtual (the lowest
    /// instance; the spec leaves the choice open). `None` when there is no
    /// such placement or the parent image is not stored.
    fn resolve_kitty_parent(&self, parent_img: u64, parent_pid: u32) -> Option<PlacementRef> {
        if !self.buffer.image_store().contains(parent_img) {
            return None;
        }
        if parent_pid == 0 {
            return self.buffer.placements().oldest_of_image(parent_img);
        }
        let key = PlacementKey {
            image_id: parent_img,
            placement_id: parent_pid,
        };
        self.buffer
            .placements()
            .instance_for_key(key)
            .map(PlacementRef::Real)
            .or_else(|| {
                self.buffer
                    .virtual_placement_for(parent_img, parent_pid)
                    .map(|virtual_placement| PlacementRef::Virtual(virtual_placement.instance))
            })
    }

    /// Decode the transmitted rectangle for an `a=f` animation-frame
    /// command.
    ///
    /// Under `a=f`, `s`/`v` retain their transmit-group meaning (width and
    /// height of the transmitted rectangle); default to the full image
    /// dimensions when absent, per spec.
    fn decode_kitty_frame_rect(
        &mut self,
        cmd: &KittyGraphicsCommand,
        stored_image: &InlineImage,
        id: KittyResponseId,
        quiet: u8,
    ) -> Option<(Vec<u8>, u32, u32)> {
        // An animation frame names its rectangle with `s=` / `v=` whatever the
        // pixel format, so the dimension limit applies to PNG frames too.
        if frame_rect_oversize(&cmd.control) {
            self.send_kitty_medium_error(
                kitty_medium(&cmd.control),
                id,
                quiet,
                KittyGraphicsError::ImageDimensionsTooLarge,
            );
            return None;
        }

        let mut effective_control = cmd.control.clone();
        if effective_control.src_width.is_none() {
            effective_control.src_width = Some(stored_image.width_px);
        }
        if effective_control.src_height.is_none() {
            effective_control.src_height = Some(stored_image.height_px);
        }
        let effective_cmd = KittyGraphicsCommand {
            control: effective_control,
            payload: cmd.payload.clone(),
        };

        self.decode_kitty_payload(&effective_cmd, id, quiet)
    }

    /// Resolve the base canvas for an `a=f` animation-frame composite.
    ///
    /// An edit (`r=N`) uses frame N itself as the canvas, whole: neither `c=`
    /// nor `Y=` applies. A new frame seeds the canvas from the existing frame
    /// `c=` (`display_cols` under `a=f`) if given, otherwise from a fresh
    /// background-colored (`Y=`) canvas. Sends `ENOENT` and returns `None` if
    /// the frame the canvas comes from doesn't exist.
    fn resolve_frame_base_canvas(
        &self,
        cmd: &KittyGraphicsCommand,
        stored_image: &InlineImage,
        write: FrameWrite,
        id: KittyResponseId,
        quiet: u8,
    ) -> Option<Vec<u8>> {
        let canvas_w = stored_image.width_px;
        let canvas_h = stored_image.height_px;
        if let FrameWrite::Edit(frame) = write {
            let Some(frame_pixels) = stored_image.frame_pixels(frame) else {
                self.send_kitty_error(id, quiet, KittyGraphicsError::EditFrameNotFound);
                return None;
            };
            return Some(frame_pixels.to_vec());
        }
        match cmd.control.display_cols {
            Some(base_frame) if base_frame > 0 => {
                let Some(base_pixels) = stored_image.frame_pixels(base_frame) else {
                    self.send_kitty_error(id, quiet, KittyGraphicsError::BaseFrameNotFound);
                    return None;
                };
                Some(base_pixels.to_vec())
            }
            _ => {
                let bg = cmd.control.cell_y_offset.unwrap_or(0);
                Some(new_canvas_filled(canvas_w, canvas_h, bg))
            }
        }
    }

    /// Composite the decoded `a=f` rectangle `rect` (pixels, width, height)
    /// onto its base canvas, giving the frame's new pixels.
    ///
    /// Sends the error and returns `None` if the base frame is missing or the
    /// rectangle does not fit. The rectangle error goes through
    /// [`Self::send_kitty_medium_error`], so for a file-backed medium it cannot
    /// reveal the dimensions of the file.
    fn compose_kitty_frame_canvas(
        &self,
        cmd: &KittyGraphicsCommand,
        stored_image: &InlineImage,
        write: FrameWrite,
        rect: &(Vec<u8>, u32, u32),
    ) -> Option<Vec<u8>> {
        let (rect_pixels, rect_w, rect_h) = rect;
        let id = reply_id_for_image(&cmd.control, stored_image.id);
        let quiet = cmd.control.quiet;

        // Destination origin within the frame (`x`/`y`, default 0).
        let dest_x = cmd.control.src_x.unwrap_or(0);
        let dest_y = cmd.control.src_y.unwrap_or(0);

        let canvas_w = stored_image.width_px;
        let canvas_h = stored_image.height_px;

        let mut canvas = self.resolve_frame_base_canvas(cmd, stored_image, write, id, quiet)?;

        // Compose mode: `X=` (cell_x_offset under a=f), default alpha-blend.
        let overwrite = cmd.control.cell_x_offset.unwrap_or(0) != 0;
        if let Err(error) = composite_rect(
            &mut canvas,
            canvas_w,
            canvas_h,
            rect_pixels,
            *rect_w,
            *rect_h,
            dest_x,
            dest_y,
            overwrite,
        ) {
            self.send_kitty_medium_error(kitty_medium(&cmd.control), id, quiet, error);
            return None;
        }
        Some(canvas)
    }

    /// Handle `a=f` — transmit an animation frame.
    ///
    /// The transmitted rectangle (`x`/`y`/`s`/`v`) is composited onto a canvas
    /// using alpha-blend or overwrite (`X=`). With `r=N` naming an existing
    /// frame the canvas is that frame itself and the result replaces it; `c=`
    /// and `Y=` do not apply. Otherwise (no `r=`, or `r=` past the last frame)
    /// the canvas is the frame `c=` or a fresh background-filled (`Y=`) one
    /// and the result is appended. `z=` sets the frame's gap to the next one.
    ///
    /// The animation-frame pool is a budget, not an eviction target: a frame
    /// that would grow it past the budget is refused with `ENOSPC` and nothing
    /// is stored or evicted.
    pub(super) fn handle_kitty_animation_frame(&mut self, cmd: &KittyGraphicsCommand) {
        let image_id_hint = cmd.control.image_id.unwrap_or(0);
        let miss_id = KittyResponseId::for_command(&cmd.control, image_id_hint);
        let quiet = cmd.control.quiet;

        let Some(image_key) =
            self.resolve_kitty_reference_id(&cmd.control, image_id_hint, miss_id, quiet)
        else {
            return;
        };

        let Some(stored_image) = self.buffer.image_store().get(image_key).cloned() else {
            self.send_kitty_error(miss_id, quiet, KittyGraphicsError::ImageNotFound);
            return;
        };

        // The ids every later reply echoes: the image the command resolved to.
        let id = reply_id_for_image(&cmd.control, image_key);

        // Frames are composited as RGBA, which an index cannot be, so a frame
        // is refused when either the image or the data is indexed.
        if stored_image.pixel_format.is_indexed()
            || cmd.control.format.is_some_and(KittyFormat::is_indexed)
        {
            self.send_kitty_error(id, quiet, KittyGraphicsError::IndexedAnimationUnsupported);
            return;
        }

        if cmd.payload.is_empty() {
            self.send_kitty_error(id, quiet, KittyGraphicsError::NoPayload);
            return;
        }

        // A host medium under `ask` waits for the user here, before anything is
        // opened; the command runs again from the top once it is allowed.
        match self.image_consent_gate(cmd, ImageEntry::AnimationFrame, id) {
            ImageGate::Proceed => {}
            ImageGate::Waiting | ImageGate::Refused => return,
        }

        let Some(rect) = self.decode_kitty_frame_rect(cmd, &stored_image, id, quiet) else {
            return; // Error already sent by decode_kitty_payload.
        };

        let write = FrameWrite::resolve(cmd.control.display_rows, stored_image.frame_count());
        let Some(canvas) = self.compose_kitty_frame_canvas(cmd, &stored_image, write, &rect) else {
            return; // Error already sent by compose_kitty_frame_canvas.
        };

        // Gap-to-next-frame (`z=`): `None` means "leave it as it is".
        let gap_ms = resolve_gap_ms(cmd.control.z_index);
        let usage_hint = write.composed_usage_hint(cmd, &stored_image);

        let mut image_to_store = stored_image;
        // Either way the reply names the 1-based number of the frame written.
        let written_frame = match write {
            FrameWrite::Edit(frame) => {
                if !image_to_store.set_frame_pixels(frame, std::sync::Arc::from(canvas)) {
                    self.send_kitty_error(id, quiet, KittyGraphicsError::EditFrameNotFound);
                    return;
                }
                if let Some(gap) = gap_ms {
                    image_to_store.set_frame_gap(frame, gap);
                }
                frame
            }
            FrameWrite::Append => {
                let new_gap = gap_ms.unwrap_or(DEFAULT_ANIMATION_FRAME_GAP_MS);
                image_to_store.push_frame(std::sync::Arc::from(canvas), new_gap);
                // The root frame is number 1; `frames` holds the rest.
                u32::value_from(image_to_store.frames.len())
                    .map_or(u32::MAX, |extra| extra.saturating_add(1))
            }
        };
        image_to_store.set_frame_usage_hint(written_frame, usage_hint);

        if !self.store_animation_edit(image_to_store) {
            self.send_kitty_error(id, quiet, KittyGraphicsError::AnimationFrameStorageFull);
            return;
        }

        self.send_kitty_reply(id.with_frame(written_frame), quiet, Ok(()));
    }

    /// Store an edited animated image in place, unless that would take the
    /// animation-frame pool past its budget. Returns `false`, having stored
    /// and evicted nothing, when the pool refuses the change (or the image is
    /// no longer stored).
    fn store_animation_edit(&mut self, image: InlineImage) -> bool {
        let store = self.buffer.image_store_mut();
        store.admits_animation_change(&image) && store.replace_image(image)
    }

    /// Handle `a=a` — control animation playback.
    ///
    /// Processes, in this order: the gap of frame `r=` (`z=`), the seek to
    /// frame `c=`, the run mode `s=`, then the loop count `v=`. The seek and
    /// the loop reset are one-shot events (a generation the GUI clock applies
    /// once), not sticky state. `I=` names the newest image with that number.
    /// Per kitty convention, `a=a` never sends an OK response (errors are
    /// still surfaced).
    fn handle_kitty_animation_control(&mut self, cmd: &KittyGraphicsCommand) {
        let image_id_hint = cmd.control.image_id.unwrap_or(0);
        let quiet = cmd.control.quiet;

        // `r=` names the frame the command addressed, so a failure echoes it.
        let miss_id = KittyResponseId::for_command(&cmd.control, image_id_hint);
        let miss_id = cmd
            .control
            .display_rows
            .map_or(miss_id, |frame| miss_id.with_frame(frame));

        let Some(image_key) =
            self.resolve_kitty_reference_id(&cmd.control, image_id_hint, miss_id, quiet)
        else {
            return;
        };
        let Some(mut stored_image) = self.buffer.image_store().get(image_key).cloned() else {
            self.send_kitty_error(miss_id, quiet, KittyGraphicsError::ImageNotFound);
            return;
        };

        // `r`/`z` (display_rows/z_index under a=a) — per-frame gap. `z=0`
        // leaves the gap alone; a negative `z` makes the frame gapless.
        if let Some(r) = cmd.control.display_rows
            && let Some(gap) = resolve_gap_ms(cmd.control.z_index)
        {
            stored_image.set_frame_gap(r, gap);
        }

        // `c` (display_cols under a=a) — seek. Only a frame that exists is
        // sought; whether it differs from the frame on screen is the GUI
        // clock's to judge, since only it knows the frame on screen.
        if let Some(c) = cmd.control.display_cols
            && c >= 1
            && usize::value_from(c).is_ok_and(|frame| frame <= stored_image.frame_count())
        {
            stored_image.animation.seek = FrameSeek {
                generation: stored_image.animation.seek.generation.wrapping_add(1),
                frame: c,
            };
        }

        // `s` (src_width under a=a) — run mode. Any non-zero `s` also
        // restarts the loop count (`s=1` stops without moving the frame).
        if let Some(s) = cmd.control.src_width
            && s != 0
        {
            stored_image.animation.run_mode = match s {
                1 => AnimationRunMode::Stopped,
                2 => AnimationRunMode::RunLoading,
                3 => AnimationRunMode::Running,
                _ => stored_image.animation.run_mode,
            };
            stored_image.animation.loop_reset_generation =
                stored_image.animation.loop_reset_generation.wrapping_add(1);
        }

        // `v` (src_height under a=a) — loop count; `0` ignored.
        if let Some(v) = cmd.control.src_height
            && v != 0
        {
            stored_image.animation.loop_count = v;
        }

        // Animation control changes no frame data, so the pool cannot refuse
        // it, and it must not evict anything either.
        self.buffer.image_store_mut().replace_image(stored_image);

        // `a=a` is silent by kitty convention — no OK/ACK response is sent
        // even when quiet < 1.
    }

    /// Resolve the `a=c` source (`r=`) and destination (`c=`) 1-based frame
    /// numbers from control data, sending `EINVAL` and returning `None` if
    /// either is missing.
    fn require_compose_frame_numbers(
        &self,
        cmd: &KittyGraphicsCommand,
        id: KittyResponseId,
        quiet: u8,
    ) -> Option<(u32, u32)> {
        let Some(src_frame) = cmd.control.display_rows else {
            self.send_kitty_error(id, quiet, KittyGraphicsError::MissingSourceFrame);
            return None;
        };
        let Some(dest_frame) = cmd.control.display_cols else {
            self.send_kitty_error(id, quiet, KittyGraphicsError::MissingDestinationFrame);
            return None;
        };
        Some((src_frame, dest_frame))
    }

    /// Borrow (and clone the `Arc`) a frame's pixels by 1-based frame number,
    /// sending `ENOENT` and returning `None` if the frame does not exist.
    fn require_compose_frame_pixels(
        &self,
        image: &InlineImage,
        frame: u32,
        id: KittyResponseId,
        quiet: u8,
    ) -> Option<std::sync::Arc<[u8]>> {
        let Some(pixels) = image.frame_pixels(frame).cloned() else {
            self.send_kitty_error(id, quiet, KittyGraphicsError::FrameNotFound);
            return None;
        };
        Some(pixels)
    }

    /// Handle `a=c` — compose animation frames.
    ///
    /// Copies a pixel rectangle from a source frame (`r=`, offset `X`/`Y`)
    /// onto a destination frame (`c=`, offset `x`/`y`), sized `w`/`h`, using
    /// alpha-blend or overwrite (`C=`).
    fn handle_kitty_animation_compose(&mut self, cmd: &KittyGraphicsCommand) {
        let image_id_hint = cmd.control.image_id.unwrap_or(0);
        // `a=c` echoes `i`, `I` and `p` but never `r`: its `r=` is the source
        // frame, not a frame the reply names.
        let id = KittyResponseId::for_command(&cmd.control, image_id_hint);
        let quiet = cmd.control.quiet;

        let Some(image_key) =
            self.resolve_kitty_reference_id(&cmd.control, image_id_hint, id, quiet)
        else {
            return;
        };
        let Some(mut stored_image) = self.buffer.image_store().get(image_key).cloned() else {
            self.send_kitty_error(id, quiet, KittyGraphicsError::ImageNotFound);
            return;
        };

        // Composition blends colours; a palette index has no colour of its own.
        if stored_image.pixel_format.is_indexed() {
            self.send_kitty_error(id, quiet, KittyGraphicsError::IndexedCompositionUnsupported);
            return;
        }

        let Some((src_frame, dest_frame)) = self.require_compose_frame_numbers(cmd, id, quiet)
        else {
            return;
        };

        let Some(src_pixels) =
            self.require_compose_frame_pixels(&stored_image, src_frame, id, quiet)
        else {
            return;
        };
        let Some(dest_pixels) =
            self.require_compose_frame_pixels(&stored_image, dest_frame, id, quiet)
        else {
            return;
        };

        let img_w = stored_image.width_px;
        let img_h = stored_image.height_px;
        let rect = resolve_compose_rect(cmd, img_w, img_h);

        // Same-frame overlapping rects are invalid (reading and writing the
        // same pixels in one compose is undefined).
        if src_frame == dest_frame && rect.overlaps_self() {
            self.send_kitty_error(id, quiet, KittyGraphicsError::OverlappingRects);
            return;
        }

        let Some(rect_pixels) = extract_rect(
            &src_pixels,
            img_w,
            img_h,
            rect.src_x,
            rect.src_y,
            rect.width,
            rect.height,
        ) else {
            self.send_kitty_error(id, quiet, KittyGraphicsError::SourceRectOutOfBounds);
            return;
        };

        // `C` (no_cursor_movement under a=c) — compose mode.
        let overwrite = cmd.control.no_cursor_movement;

        let mut dest_canvas = dest_pixels.to_vec();
        if let Err(error) = composite_rect(
            &mut dest_canvas,
            img_w,
            img_h,
            &rect_pixels,
            rect.width,
            rect.height,
            rect.dest_x,
            rect.dest_y,
            overwrite,
        ) {
            self.send_kitty_error(id, quiet, error);
            return;
        }

        // The destination now holds pixels from both frames, so it is
        // transient if either was. Both frames were found above.
        let composed_hint = stored_image
            .frame_usage_hint(dest_frame)
            .unwrap_or_default()
            .merged_with(stored_image.frame_usage_hint(src_frame).unwrap_or_default());

        if !stored_image.set_frame_pixels(dest_frame, std::sync::Arc::from(dest_canvas)) {
            self.send_kitty_error(id, quiet, KittyGraphicsError::DestinationFrameNotFound);
            return;
        }
        stored_image.set_frame_usage_hint(dest_frame, composed_hint);

        if !self.store_animation_edit(stored_image) {
            self.send_kitty_error(id, quiet, KittyGraphicsError::AnimationFrameStorageFull);
            return;
        }

        self.send_kitty_reply(id, quiet, Ok(()));
    }

    /// Send the failure reply for a transmission over `medium`, respecting
    /// quiet mode.
    ///
    /// The one place that makes file-backed media (`t=f`, `t=t`, `t=s`)
    /// answer every failure with [`KittyGraphicsError::HostMediumUnreadable`];
    /// see [`medium_error_reply`]. `error` is the detailed reason a direct
    /// transmission would get, and is logged for the others.
    fn send_kitty_medium_error(
        &self,
        medium: KittyTransmission,
        id: KittyResponseId,
        quiet: u8,
        error: KittyGraphicsError,
    ) {
        let reply = medium_error_reply(medium, error);
        if reply != error {
            tracing::debug!("Kitty graphics: {medium:?} failure reported uniformly: {error}");
        }
        self.send_kitty_error(id, quiet, reply);
    }

    /// Send a Kitty graphics error response, respecting quiet mode.
    pub(super) fn send_kitty_error(
        &self,
        id: KittyResponseId,
        quiet: u8,
        error: KittyGraphicsError,
    ) {
        self.send_kitty_reply(id, quiet, Err(error));
    }

    /// Send the reply to a Kitty graphics command, applying `q=`.
    ///
    /// The one place that decides whether a reply is sent. A command that
    /// sent neither `i=` nor `I=` is never answered, success or error (`id`
    /// is not [addressed](KittyResponseId::is_addressed)); `q=1` suppresses
    /// `OK`, `q=2` suppresses errors as well. `id` carries the `i`, `I`, `p`
    /// and `r` echo fields.
    fn send_kitty_reply(
        &self,
        id: KittyResponseId,
        quiet: u8,
        outcome: Result<(), KittyGraphicsError>,
    ) {
        self.send_kitty_reply_formatted(id, quiet, outcome, || {
            format_kitty_response_body(id, Ok(()))
        });
    }

    /// [`Self::send_kitty_reply`] with the body of a successful reply supplied
    /// by `ok_body`, for a reply that carries more than the ids (the feature
    /// query). The gate and `q=` are applied here, before `ok_body` runs, so
    /// every reply follows one rule. An error is formatted as usual.
    fn send_kitty_reply_formatted(
        &self,
        id: KittyResponseId,
        quiet: u8,
        outcome: Result<(), KittyGraphicsError>,
        ok_body: impl FnOnce() -> String,
    ) {
        if !id.is_addressed() {
            return;
        }
        let response = match outcome {
            Ok(()) => {
                if quiet >= 1 {
                    return;
                }
                ok_body()
            }
            Err(error) => {
                // quiet=2 suppresses all responses (including errors).
                if quiet >= 2 {
                    tracing::debug!(
                        "Kitty graphics: error suppressed by q=2: id={} {error}",
                        id.image_id
                    );
                    return;
                }
                format_kitty_response_body(id, Err(error))
            }
        };
        self.write_apc_response(&response);
    }

    /// Handle `a=d` — delete images.
    ///
    /// Every `d=` target is implemented, each in its lowercase form (remove
    /// the placements) and its uppercase form (also free the image data once
    /// nothing references it). An absent `d=` means `d=a`.
    ///
    /// Each target selects placements in the buffer's placement store, by
    /// geometry or by identity (see [`PlacementSelector`]); what happens to the
    /// image data afterwards is [`Self::settle_deleted_images`]'s.
    fn handle_kitty_delete(&mut self, cmd: &KittyGraphicsCommand) {
        use freminal_common::buffer_states::kitty_graphics::KittyDeleteTarget;

        let target = cmd.control.delete_target.unwrap_or(KittyDeleteTarget::All);
        let free_data = ImageDataDisposition::from(cmd.control.delete_free_data);

        match target {
            KittyDeleteTarget::All => self.handle_kitty_delete_all(free_data),
            KittyDeleteTarget::ById => self.handle_kitty_delete_by_id(cmd, free_data),
            KittyDeleteTarget::ByNumber => self.handle_kitty_delete_by_number(cmd, free_data),
            KittyDeleteTarget::AtCursor => self.handle_kitty_delete_at_cursor(free_data),
            KittyDeleteTarget::Frames => self.handle_kitty_delete_frames(cmd, free_data),
            KittyDeleteTarget::AtCell => self.handle_kitty_delete_at_cell(cmd, free_data),
            KittyDeleteTarget::AtCellZIndex => {
                self.handle_kitty_delete_at_cell_z_index(cmd, free_data);
            }
            KittyDeleteTarget::IdRange => self.handle_kitty_delete_id_range(cmd, free_data),
            KittyDeleteTarget::InColumn => self.handle_kitty_delete_in_column(cmd, free_data),
            KittyDeleteTarget::InRow => self.handle_kitty_delete_in_row(cmd, free_data),
            KittyDeleteTarget::AtZIndex => self.handle_kitty_delete_at_z_index(cmd, free_data),
        }
    }

    /// Remove the placements `selector` selects (virtual ones too when
    /// `virtuals` says so), then settle the image data.
    ///
    /// `named` are the images the command itself names (`i=`, `I=`, `d=r`'s
    /// range): their data is settled even when none of them lost a placement.
    fn delete_kitty_placements(
        &mut self,
        selector: PlacementSelector,
        virtuals: VirtualPolicy,
        named: &[u64],
        free_data: ImageDataDisposition,
    ) {
        let removed = self.buffer.remove_placements_matching(selector, virtuals);
        tracing::debug!(
            "Kitty graphics: delete {selector:?} removed {} placement(s) and {} virtual \
             placement(s) (free_data={free_data:?})",
            removed.real.len(),
            removed.virtuals.len(),
        );
        self.settle_deleted_images(&removed, named, free_data);
    }

    /// Decide what becomes of the image data after a delete removed
    /// `removed`.
    ///
    /// Only an image with no placement left, real or virtual, scrollback
    /// included, can be freed. Of those, the uppercase forms free every one;
    /// the lowercase forms free only an image the client cannot name (its id
    /// came from the terminal's own counter, so nothing could place it again)
    /// and an image whose placement went because the placement it is relative
    /// to was removed. The candidates are the images that lost a placement and
    /// `named`.
    fn settle_deleted_images(
        &mut self,
        removed: &RemovedPlacements,
        named: &[u64],
        free_data: ImageDataDisposition,
    ) {
        let mut candidates = removed.image_ids();
        if !named.is_empty() {
            let mut seen: HashSet<u64> = candidates.iter().copied().collect();
            candidates.extend(named.iter().copied().filter(|id| seen.insert(*id)));
        }
        candidates.retain(|id| self.buffer.image_store().contains(*id));
        if free_data.frees_data() {
            for id in self.buffer.images_without_placements(&candidates) {
                self.buffer.image_store_mut().remove(id);
            }
        } else {
            let cascaded: Vec<u64> = removed.cascaded_image_ids().into_iter().collect();
            self.buffer
                .free_images_left_without_placements(&candidates, &cascaded);
        }
    }

    /// `d=a`/`d=A` — delete every placement visible on screen or below it.
    ///
    /// Virtual (Unicode placeholder) placements have no position and stay, as
    /// do placements wholly in the scrollback.
    fn handle_kitty_delete_all(&mut self, free_data: ImageDataDisposition) {
        self.delete_kitty_placements(
            PlacementSelector::VisibleOrBelow,
            VirtualPolicy::Keep,
            &[],
            free_data,
        );
    }

    /// `d=i`/`d=I` — delete placements for image id `i=`, optionally
    /// narrowed to a single placement id `p=`.
    fn handle_kitty_delete_by_id(
        &mut self,
        cmd: &KittyGraphicsCommand,
        free_data: ImageDataDisposition,
    ) {
        let Some(image_id) = cmd.control.image_id else {
            return;
        };
        self.delete_kitty_image_placements(
            u64::from(image_id),
            cmd.control.placement_id,
            free_data,
        );
    }

    /// `d=n`/`d=N` — delete placements for the newest image with number `I=`.
    fn handle_kitty_delete_by_number(
        &mut self,
        cmd: &KittyGraphicsCommand,
        free_data: ImageDataDisposition,
    ) {
        let Some(number) = cmd.control.image_number else {
            return;
        };
        let Some(id) = self.buffer.image_store().newest_id_for_number(number) else {
            tracing::debug!("Kitty graphics: d=n/d=N finds no image with number={number}");
            return;
        };
        self.delete_kitty_image_placements(id, cmd.control.placement_id, free_data);
    }

    /// Delete the placements of image `id`: with a non-zero `placement_id`
    /// only the placement with that id (real or virtual), otherwise every
    /// placement of the image, virtual ones included.
    ///
    /// An image the command names whose placements are already gone has its
    /// data settled too, but only when no placement id narrows the command.
    fn delete_kitty_image_placements(
        &mut self,
        id: u64,
        placement_id: Option<u32>,
        free_data: ImageDataDisposition,
    ) {
        match placement_id {
            Some(placement_id) if placement_id != 0 => self.delete_kitty_placements(
                PlacementSelector::Key(PlacementKey {
                    image_id: id,
                    placement_id,
                }),
                VirtualPolicy::AlsoRemove,
                &[],
                free_data,
            ),
            _ => self.delete_kitty_placements(
                PlacementSelector::Image(id),
                VirtualPolicy::AlsoRemove,
                &[id],
                free_data,
            ),
        }
    }

    /// `d=c`/`d=C` — delete placements intersecting the cursor cell.
    ///
    /// Kitty graphics spec, "Deleting images": `c` or `C` is "Delete all
    /// placements that intersect with the current cursor position." Only the
    /// placements that cover that one cell go, not everything on its row, so a
    /// second placement of the same image elsewhere survives.
    fn handle_kitty_delete_at_cursor(&mut self, free_data: ImageDataDisposition) {
        let cursor = self.buffer.cursor_screen_pos();
        self.delete_kitty_placements(
            PlacementSelector::AtCell {
                col: cursor.x,
                row: cursor.y,
            },
            VirtualPolicy::Keep,
            &[],
            free_data,
        );
    }

    /// `d=f`/`d=F` — delete the single animation frame `r=` of the `i=`/`I=`
    /// image.
    ///
    /// Kitty graphics spec, "Deleting images": `f`/`F` deletes animation
    /// frames. The target is frame `r` (1-based), clamped to the last frame;
    /// an absent or zero `r` names the root frame. Deleting the root promotes
    /// frame 2 to be the root with its own gap, and later frames renumber
    /// down by one. Placements are untouched, and no reply is ever sent.
    ///
    /// An image with no frame other than the root has nothing to delete
    /// frame-wise: the uppercase form then removes the whole image together
    /// with its placements, and the lowercase form does nothing.
    fn handle_kitty_delete_frames(
        &mut self,
        cmd: &KittyGraphicsCommand,
        free_data: ImageDataDisposition,
    ) {
        let Some(id) = self.resolve_kitty_image_id(&cmd.control) else {
            tracing::debug!("Kitty graphics: d=f/d=F with no resolvable image id; ignoring");
            return;
        };
        let Some(mut stored_image) = self.buffer.image_store().get(id).cloned() else {
            return;
        };

        if !stored_image.is_animated() {
            if free_data.frees_data() {
                tracing::debug!(
                    "Kitty graphics: d=F on single-frame image id={id}; deleting the image"
                );
                self.delete_kitty_placements(
                    PlacementSelector::Image(id),
                    VirtualPolicy::AlsoRemove,
                    &[id],
                    free_data,
                );
            }
            return;
        }

        let frame_count = u32::value_from(stored_image.frame_count()).unwrap_or(u32::MAX);
        let target = cmd.control.display_rows.unwrap_or(0).clamp(1, frame_count);
        tracing::debug!(
            "Kitty graphics: deleting frame {target} of {frame_count} for image id={id}"
        );
        if !remove_image_frame(&mut stored_image, target) {
            return;
        }
        // Tell the GUI clock which frame went, so it renumbers the frame it
        // is showing the way the stored frames were renumbered. The control
        // keeps the recent deletions, so several between two ticks all count.
        stored_image.animation.record_deletion(target);
        // Removing a frame only shrinks the pool: nothing to refuse or evict.
        self.buffer.image_store_mut().replace_image(stored_image);
    }

    /// Resolve the `x=` key of a delete command to a 0-based column.
    ///
    /// Kitty graphics spec, "Deleting images": "The values of the x and y keys
    /// are the same as cursor positions (i.e. x=1, y=1 is the top left cell)."
    /// They are therefore 1-based coordinates of the SCREEN. A key of `0` names
    /// no column (kitty compares `start_column <= x - 1`, which `0` never
    /// satisfies), so it returns `None`. An absent key falls back to the
    /// cursor's column (freminal behaviour; the spec is silent).
    fn resolve_delete_column(&self, cmd: &KittyGraphicsCommand) -> Option<usize> {
        match cmd.control.src_x {
            Some(x) => usize::value_from(x).ok()?.checked_sub(1),
            None => Some(self.buffer.cursor_screen_pos().x),
        }
    }

    /// Resolve the `y=` key of a delete command to a 0-based row of the
    /// unscrolled screen.
    ///
    /// `y` is a 1-based SCREEN row (see [`Self::resolve_delete_column`]); `0`
    /// names no row and returns `None`, and an absent key falls back to the
    /// cursor's row.
    fn resolve_delete_row(&self, cmd: &KittyGraphicsCommand) -> Option<usize> {
        match cmd.control.src_y {
            Some(y) => usize::value_from(y).ok()?.checked_sub(1),
            None => Some(self.buffer.cursor_screen_pos().y),
        }
    }

    /// Resolve the `x=`/`y=` keys of `d=p`/`d=P`/`d=q`/`d=Q` to a cell, as
    /// `(col, row)` in 0-based screen coordinates. `None` when either
    /// coordinate names no cell.
    fn resolve_delete_cell(&self, cmd: &KittyGraphicsCommand) -> Option<(usize, usize)> {
        Some((
            self.resolve_delete_column(cmd)?,
            self.resolve_delete_row(cmd)?,
        ))
    }

    /// `d=p`/`d=P` — delete placements intersecting cell `x=`,`y=`.
    fn handle_kitty_delete_at_cell(
        &mut self,
        cmd: &KittyGraphicsCommand,
        free_data: ImageDataDisposition,
    ) {
        let Some((col, row)) = self.resolve_delete_cell(cmd) else {
            tracing::debug!(
                "Kitty graphics: d=p/d=P cell (x={:?}, y={:?}) names no cell; ignoring",
                cmd.control.src_x,
                cmd.control.src_y,
            );
            return;
        };
        self.delete_kitty_placements(
            PlacementSelector::AtCell { col, row },
            VirtualPolicy::Keep,
            &[],
            free_data,
        );
    }

    /// `d=q`/`d=Q` — delete placements intersecting cell `x=`,`y=` with
    /// z-index `z=`.
    fn handle_kitty_delete_at_cell_z_index(
        &mut self,
        cmd: &KittyGraphicsCommand,
        free_data: ImageDataDisposition,
    ) {
        let Some((col, row)) = self.resolve_delete_cell(cmd) else {
            tracing::debug!(
                "Kitty graphics: d=q/d=Q cell (x={:?}, y={:?}) names no cell; ignoring",
                cmd.control.src_x,
                cmd.control.src_y,
            );
            return;
        };
        let z = cmd.control.z_index.unwrap_or(0);
        self.delete_kitty_placements(
            PlacementSelector::AtCellWithZ { col, row, z },
            VirtualPolicy::Keep,
            &[],
            free_data,
        );
    }

    /// `d=r`/`d=R` — delete images with id in `[x=, y=]`.
    fn handle_kitty_delete_id_range(
        &mut self,
        cmd: &KittyGraphicsCommand,
        free_data: ImageDataDisposition,
    ) {
        let low = u64::from(cmd.control.src_x.unwrap_or(0));
        let high = u64::from(cmd.control.src_y.unwrap_or(0));
        let named: Vec<u64> = self
            .buffer
            .image_store()
            .iter()
            .map(|(&id, _)| id)
            .filter(|&id| id >= low && id <= high)
            .collect();
        self.delete_kitty_placements(
            PlacementSelector::ImagesInRange {
                first: low,
                last: high,
            },
            VirtualPolicy::AlsoRemove,
            &named,
            free_data,
        );
    }

    /// `d=x`/`d=X` — delete placements intersecting column `x=`.
    ///
    /// Kitty graphics spec: "Delete all placements that intersect the
    /// specified column, specified using the x key." `x=` is 1-based (see
    /// [`Self::resolve_delete_column`]); every row counts.
    fn handle_kitty_delete_in_column(
        &mut self,
        cmd: &KittyGraphicsCommand,
        free_data: ImageDataDisposition,
    ) {
        let Some(col) = self.resolve_delete_column(cmd) else {
            tracing::debug!(
                "Kitty graphics: d=x/d=X column x={:?} names no column; ignoring",
                cmd.control.src_x,
            );
            return;
        };
        self.delete_kitty_placements(
            PlacementSelector::InColumn(col),
            VirtualPolicy::Keep,
            &[],
            free_data,
        );
    }

    /// `d=y`/`d=Y` — delete placements intersecting row `y=`.
    ///
    /// Kitty graphics spec: "Delete all placements that intersect the
    /// specified row, specified using the y key." `y=` is a 1-based screen row
    /// (see [`Self::resolve_delete_row`]); every column counts.
    fn handle_kitty_delete_in_row(
        &mut self,
        cmd: &KittyGraphicsCommand,
        free_data: ImageDataDisposition,
    ) {
        let Some(row) = self.resolve_delete_row(cmd) else {
            tracing::debug!(
                "Kitty graphics: d=y/d=Y row y={:?} names no row; ignoring",
                cmd.control.src_y,
            );
            return;
        };
        self.delete_kitty_placements(
            PlacementSelector::InRow(row),
            VirtualPolicy::Keep,
            &[],
            free_data,
        );
    }

    /// `d=z`/`d=Z` — delete placements with z-index `z=`.
    fn handle_kitty_delete_at_z_index(
        &mut self,
        cmd: &KittyGraphicsCommand,
        free_data: ImageDataDisposition,
    ) {
        let z = cmd.control.z_index.unwrap_or(0);
        self.delete_kitty_placements(
            PlacementSelector::WithZ(z),
            VirtualPolicy::Keep,
            &[],
            free_data,
        );
    }

    /// Free the stored image a transmit with `control` replaces, if any.
    ///
    /// Only a transmit (`a=t` / `a=T`) that names its image with `i=` replaces
    /// one. The old image, its placements and its frames go first, before the
    /// new data is read or validated, so a transmit that then fails leaves the
    /// id gone rather than holding stale data.
    ///
    /// Reports whether a stored image was removed; it changes nothing about
    /// what is removed or when.
    fn discard_kitty_image_replaced_by(
        &mut self,
        control: &KittyControlData,
        action: KittyAction,
    ) -> ReplacedImage {
        if matches!(
            action,
            KittyAction::Transmit | KittyAction::TransmitAndDisplay
        ) && let Some(client_id) = control.sent_image_id()
        {
            self.discard_kitty_image_for_retransmit(u64::from(client_id))
        } else {
            ReplacedImage::NothingStored
        }
    }

    /// Remove image `id` completely ahead of a transmit that replaces it.
    ///
    /// Removes every placement of the image, real and virtual, together with
    /// the placements relative to them, and then the image itself (frames and
    /// animation state live in the stored image and go with it). An image
    /// shown only by a relative placement that went with the cascade is left
    /// with no placement, and is freed like any image whose last placement
    /// went that way ([`Self::settle_deleted_images`]). Does nothing when the
    /// id is not stored, and says which of the two happened.
    fn discard_kitty_image_for_retransmit(&mut self, id: u64) -> ReplacedImage {
        if !self.buffer.image_store().contains(id) {
            return ReplacedImage::NothingStored;
        }
        tracing::debug!("Kitty graphics: transmit replaces stored image id={id}");
        let removed = self
            .buffer
            .remove_placements_matching(PlacementSelector::Image(id), VirtualPolicy::AlsoRemove);
        self.buffer.image_store_mut().remove(id);
        self.settle_deleted_images(&removed, &[], ImageDataDisposition::Keep);
        ReplacedImage::Removed
    }

    /// Resolve `a=p`/`a=T` `X=`/`Y=` control keys into a [`SubCellOffset`]
    /// for the display path only.
    ///
    /// `X=`/`Y=` (`cell_x_offset`/`cell_y_offset`) shift the drawing origin
    /// within the placement's top-left cell by that many PIXELS. Clamped to
    /// strictly less than the current cell pixel dimensions (a client could
    /// request an offset at or past the cell edge — kitty requires it be
    /// less than the cell size). Returns `None` when both axes are absent
    /// or `0`, so the renderer's "no offset" fast path is used.
    ///
    /// Must be called ONLY from the DISPLAY sites ([`Self::stamp_kitty_put`],
    /// [`Self::place_kitty_image`]'s display branch, and
    /// [`Self::handle_kitty_relative_placement`]) — `cell_x_offset`/
    /// `cell_y_offset` are the SAME control-data fields read by
    /// [`resolve_compose_rect`] for `a=c` (compose) with different meaning
    /// (source top-left there, not a display sub-cell shift), and are not
    /// meaningful at all on the Unicode-placeholder path.
    fn resolve_subcell_offset(&self, control: &KittyControlData) -> Option<SubCellOffset> {
        let x = control.cell_x_offset.unwrap_or(0);
        let y = control.cell_y_offset.unwrap_or(0);
        if x == 0 && y == 0 {
            return None;
        }
        let x = x.min(self.cell_pixel_width.saturating_sub(1));
        let y = y.min(self.cell_pixel_height.saturating_sub(1));
        Some(SubCellOffset { x, y })
    }
}

/// Resolved geometry for an `a=c` (animation compose) command: rect size
/// plus the destination and source top-left coordinates.
struct ComposeRect {
    width: u32,
    height: u32,
    dest_x: u32,
    dest_y: u32,
    src_x: u32,
    src_y: u32,
}

impl ComposeRect {
    /// Returns `true` if the destination rect and source rect (same size,
    /// different origins) overlap. Only meaningful when source and
    /// destination are the same frame.
    const fn overlaps_self(&self) -> bool {
        let overlap_x = self.dest_x < self.src_x.saturating_add(self.width)
            && self.src_x < self.dest_x.saturating_add(self.width);
        let overlap_y = self.dest_y < self.src_y.saturating_add(self.height)
            && self.src_y < self.dest_y.saturating_add(self.height);
        overlap_x && overlap_y
    }
}

/// Resolve `a=c` control data into compose rectangle geometry: `w`/`h`
/// (`src_rect_width`/`src_rect_height`) default to the full image size when
/// absent or `0`; `x`/`y` are the destination top-left, `X`/`Y`
/// (`cell_x_offset`/`cell_y_offset`) are the source top-left.
fn resolve_compose_rect(
    cmd: &KittyGraphicsCommand,
    img_width: u32,
    img_height: u32,
) -> ComposeRect {
    let width = cmd
        .control
        .src_rect_width
        .filter(|&w| w > 0)
        .unwrap_or(img_width);
    let height = cmd
        .control
        .src_rect_height
        .filter(|&h| h > 0)
        .unwrap_or(img_height);

    ComposeRect {
        width,
        height,
        dest_x: cmd.control.src_x.unwrap_or(0),
        dest_y: cmd.control.src_y.unwrap_or(0),
        src_x: cmd.control.cell_x_offset.unwrap_or(0),
        src_y: cmd.control.cell_y_offset.unwrap_or(0),
    }
}

/// Resolve `a=p`/`a=T` `x=`/`y=`/`w=`/`h=` control keys into a
/// [`SourceCrop`] for the display path only.
///
/// `x=`/`y=` default to `0` (top-left) when absent; `w=`/`h=` (`0` or
/// absent) default to "the rest of the image" from that origin — matching
/// the same "0/absent means full" idiom as [`resolve_compose_rect`]. If the
/// resolved rectangle covers the whole image from the origin, `None` is
/// returned so the renderer's full-image fast path is used. The rectangle
/// is defensively clamped to the image's pixel bounds — a client could
/// request `x`/`w` past the edge.
fn resolve_source_crop(
    control: &KittyControlData,
    img_width_px: u32,
    img_height_px: u32,
) -> Option<SourceCrop> {
    let x = control.src_x.unwrap_or(0);
    let y = control.src_y.unwrap_or(0);
    let width = control
        .src_rect_width
        .filter(|&w| w > 0)
        .unwrap_or_else(|| img_width_px.saturating_sub(x));
    let height = control
        .src_rect_height
        .filter(|&h| h > 0)
        .unwrap_or_else(|| img_height_px.saturating_sub(y));

    // No crop at all (full image from origin) → None, so the renderer's
    // fast path is used.
    if x == 0 && y == 0 && width >= img_width_px && height >= img_height_px {
        None
    } else {
        // Clamp the crop to the image bounds (defensive; a client could
        // send x/w past the edge).
        let x = x.min(img_width_px);
        let y = y.min(img_height_px);
        let width = width.min(img_width_px.saturating_sub(x));
        let height = height.min(img_height_px.saturating_sub(y));
        if width == 0 || height == 0 {
            None
        } else {
            Some(SourceCrop {
                x,
                y,
                width,
                height,
            })
        }
    }
}

/// Resolve a kitty `z=` gap value into a stored gap in milliseconds.
///
/// `None` or `Some(0)` means "leave the default unchanged" (returns `None`);
/// a negative value means "gapless" (returns `Some(0)`); a positive value is
/// used as-is.
fn resolve_gap_ms(z: Option<i32>) -> Option<u32> {
    match z {
        None | Some(0) => None,
        Some(v) if v < 0 => Some(0),
        Some(v) => u32::try_from(v).ok(),
    }
}

/// Remove frame `frame` (1-based) from `image`, renumbering later frames down.
///
/// Frame 1 is the root: removing it promotes frame 2, pixels and gap, to be
/// the root. Every frame is stored as a full canvas of the image size, so no
/// frame needs re-basing. Returns `false` and changes nothing when `frame` is
/// not a removable frame (zero, past the end, or the only frame).
fn remove_image_frame(image: &mut InlineImage, frame: u32) -> bool {
    match frame {
        0 => false,
        1 => {
            if image.frames.is_empty() {
                return false;
            }
            let promoted = image.frames.remove(0);
            image.pixels = promoted.pixels;
            image.root_gap_ms = promoted.gap_ms;
            image.usage_hint = promoted.usage_hint;
            true
        }
        n => {
            let index = usize::value_from(n - 2).unwrap_or(usize::MAX);
            if index >= image.frames.len() {
                return false;
            }
            image.frames.remove(index);
            true
        }
    }
}

/// Build a fresh RGBA canvas of `width x height` pixels filled with `bg`, a
/// packed 32-bit RGBA integer (`0xRRGGBBAA`). `bg == 0` yields transparent
/// black.
fn new_canvas_filled(width: u32, height: u32, bg: u32) -> Vec<u8> {
    let width_px = usize::value_from(width).unwrap_or(0);
    let height_px = usize::value_from(height).unwrap_or(0);
    let pixel_count = width_px.saturating_mul(height_px);

    let red = u8::try_from((bg >> 24) & 0xFF).unwrap_or(0);
    let green = u8::try_from((bg >> 16) & 0xFF).unwrap_or(0);
    let blue = u8::try_from((bg >> 8) & 0xFF).unwrap_or(0);
    let alpha = u8::try_from(bg & 0xFF).unwrap_or(0);

    let mut canvas = Vec::with_capacity(pixel_count.saturating_mul(4));
    for _ in 0..pixel_count {
        canvas.extend_from_slice(&[red, green, blue, alpha]);
    }
    canvas
}

/// Alpha-blend `src` over `dst` (straight, non-premultiplied RGBA), each a
/// 4-byte `[r, g, b, a]` slice.
fn alpha_blend(src: &[u8], dst: &[u8]) -> [u8; 4] {
    let sa = u32::from(src[3]);
    let da = u32::from(dst[3]);
    let out_a = sa + da * (255 - sa) / 255;
    if out_a == 0 {
        return [0, 0, 0, 0];
    }
    let mut out = [0u8; 4];
    for (channel, out_channel) in out.iter_mut().take(3).enumerate() {
        let sc = u32::from(src[channel]);
        let dc = u32::from(dst[channel]);
        let mixed = (sc * sa + dc * da * (255 - sa) / 255) / out_a;
        *out_channel = u8::try_from(mixed.min(255)).unwrap_or(255);
    }
    out[3] = u8::try_from(out_a.min(255)).unwrap_or(255);
    out
}

/// Composite a decoded rectangle (`rect`, `rect_width x rect_height` RGBA)
/// onto `canvas` (`canvas_width x canvas_height` RGBA) at `(dest_left,
/// dest_top)`, either by alpha-blending (default) or overwriting.
///
/// Returns [`KittyGraphicsError::RectOutOfBounds`] if the rect does not fit
/// within the canvas bounds.
#[allow(clippy::too_many_arguments, clippy::similar_names)]
// Pixel-compositing geometry inherently needs all of these; grouping into a
// struct would obscure the call sites without reducing coupling. The
// width/height and x/y parameter pairs are the idiomatic naming for pixel
// rects; renaming them away from that convention would reduce readability
// without addressing any real ambiguity risk.
fn composite_rect(
    canvas: &mut [u8],
    canvas_width: u32,
    canvas_height: u32,
    rect: &[u8],
    rect_width: u32,
    rect_height: u32,
    dest_left: u32,
    dest_top: u32,
    overwrite: bool,
) -> Result<(), KittyGraphicsError> {
    let canvas_width_px = usize::value_from(canvas_width).unwrap_or(0);
    let canvas_height_px = usize::value_from(canvas_height).unwrap_or(0);
    let rect_width_px = usize::value_from(rect_width).unwrap_or(0);
    let rect_height_px = usize::value_from(rect_height).unwrap_or(0);
    let dest_left_px = usize::value_from(dest_left).unwrap_or(0);
    let dest_top_px = usize::value_from(dest_top).unwrap_or(0);

    if dest_left_px.saturating_add(rect_width_px) > canvas_width_px
        || dest_top_px.saturating_add(rect_height_px) > canvas_height_px
    {
        return Err(KittyGraphicsError::RectOutOfBounds);
    }

    for row in 0..rect_height_px {
        let src_row_start = row.saturating_mul(rect_width_px).saturating_mul(4);
        let dst_row = dest_top_px + row;
        for col in 0..rect_width_px {
            let src_idx = src_row_start + col.saturating_mul(4);
            let dst_col = dest_left_px + col;
            let dst_idx = (dst_row.saturating_mul(canvas_width_px) + dst_col).saturating_mul(4);

            let Some(src_px) = rect.get(src_idx..src_idx + 4) else {
                continue;
            };
            let Some(dst_px) = canvas.get(dst_idx..dst_idx + 4) else {
                continue;
            };

            let blended = if overwrite {
                [src_px[0], src_px[1], src_px[2], src_px[3]]
            } else {
                alpha_blend(src_px, dst_px)
            };

            if let Some(dst) = canvas.get_mut(dst_idx..dst_idx + 4) {
                dst.copy_from_slice(&blended);
            }
        }
    }

    Ok(())
}

/// Extract a `w x h` pixel rectangle at `(x, y)` from a full `img_w x img_h`
/// RGBA buffer. Returns `None` if the rect is out of bounds.
#[allow(clippy::similar_names)]
// The width/height and x/y parameter pairs are the idiomatic naming for
// pixel rects; renaming them away from that convention would reduce
// readability without addressing any real ambiguity risk.
fn extract_rect(
    pixels: &[u8],
    img_width: u32,
    img_height: u32,
    left: u32,
    top: u32,
    rect_width: u32,
    rect_height: u32,
) -> Option<Vec<u8>> {
    let img_width_px = usize::value_from(img_width).unwrap_or(0);
    let img_height_px = usize::value_from(img_height).unwrap_or(0);
    let left_px = usize::value_from(left).unwrap_or(0);
    let top_px = usize::value_from(top).unwrap_or(0);
    let rect_width_px = usize::value_from(rect_width).unwrap_or(0);
    let rect_height_px = usize::value_from(rect_height).unwrap_or(0);

    if left_px.saturating_add(rect_width_px) > img_width_px
        || top_px.saturating_add(rect_height_px) > img_height_px
    {
        return None;
    }

    let mut out = Vec::with_capacity(
        rect_width_px
            .saturating_mul(rect_height_px)
            .saturating_mul(4),
    );
    for row in 0..rect_height_px {
        let src_row = top_px + row;
        let row_start = (src_row.saturating_mul(img_width_px) + left_px).saturating_mul(4);
        let row_end = row_start.saturating_add(rect_width_px.saturating_mul(4));
        let slice = pixels.get(row_start..row_end)?;
        out.extend_from_slice(slice);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::{
        KittyFileFate, KittyFileUse, WIN32_FILE_ATTRIBUTE_REPARSE_POINT, delete_kitty_temp_file,
        load_kitty_file, open_regular_kitty_file_for_delete,
    };

    /// The property the macOS `mmap` reader relies on: XNU rejects a second
    /// `ftruncate` of a shared-memory object, so it can never shrink under a
    /// mapping (the SIGBUS race the other platforms avoid with `pread`).
    #[test]
    #[cfg(target_os = "macos")]
    fn macos_shm_object_size_is_fixed_after_the_first_truncate() {
        let (name, file) = create_test_shm_sized(3 * 4096);
        let _cleanup = ShmGuard(name);
        // XNU reports the size rounded up to the page size, so compare against
        // what it reported before the attempt, not the requested length.
        let before = file.metadata().expect("fstat").len();
        assert!(before >= 3 * 4096);
        assert!(
            file.set_len(100).is_err(),
            "XNU must refuse to shrink a sized shm object"
        );
        assert_eq!(file.metadata().expect("fstat").len(), before);
    }

    /// macOS: ranges inside the object read exactly; a range past its end is
    /// `Truncated`, never a mapping beyond the object.
    #[test]
    #[cfg(target_os = "macos")]
    fn macos_shm_range_reads_and_bounds() {
        let data: Vec<u8> = (0..10_000u32)
            .map(|i| u8::try_from(i % 251).unwrap())
            .collect();
        let name = create_test_shm_object(&data);
        let _cleanup = ShmGuard(name.clone());
        let reader = std::fs::File::from(
            nix::sys::mman::shm_open(
                name.as_str(),
                nix::fcntl::OFlag::O_RDONLY,
                nix::sys::stat::Mode::empty(),
            )
            .expect("open reader"),
        );
        let got = read_kitty_shm_range(&reader, 777, 5000).expect("range read");
        assert_eq!(got, data[777..5777]);
        // XNU rounds the object up to whole pages (bytes past the data but
        // inside the last page read as zeros, never SIGBUS); a range past the
        // reported, page-rounded size is refused without mapping it.
        let object_len = reader.metadata().expect("fstat").len();
        assert!(matches!(
            read_kitty_shm_range(&reader, 0, object_len + 1),
            Err(KittyShmError::Truncated)
        ));
        assert_eq!(
            read_kitty_shm_range(&reader, 0, 0).expect("empty"),
            Vec::<u8>::new()
        );
    }

    use super::{
        FileWindow, FinalPathStep, HandlePathCheck, KittyFileError, MAX_FINAL_PATH_UNITS,
        MAX_KITTY_IMAGE_DIMENSION, MAX_SHM_NAME_BYTES, PayloadLimits, ShmBoundsError,
        WIN32_ERROR_ACCESS_DENIED, WIN32_ERROR_SHARING_VIOLATION, check_handle_path,
        decode_png_limited, delete_open_refusal_allows_plain_read, final_path_step,
        is_reparse_point_attributes, kitty_path_allowed_on_windows, read_capped, shm_name_is_safe,
        shm_read_bounds,
    };
    #[cfg(unix)]
    use super::{
        HostFileError, KittyFileUse, delete_kitty_temp_file, load_kitty_file,
        open_regular_kitty_file, verify_opened_kitty_file,
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    use super::{KITTY_SHM_READ_CHUNK, read_kitty_shm_object};
    #[cfg(unix)]
    use super::{
        KittyShmError, MAX_KITTY_DATA_BYTES, ShmUnlinkDecision, read_kitty_shm_range,
        shm_unlink_decision,
    };
    #[cfg(target_os = "linux")]
    use super::{KittyShmOpenError, open_kitty_shm_object};
    use freminal_common::{
        buffer_states::{
            format_tag::FormatTag,
            kitty_graphics::{
                KittyAction, KittyControlData, KittyGraphicsCommand, KittyResponseId,
            },
        },
        colors::TerminalColor,
        pty_write::PtyWrite,
    };

    use super::ImageDataDisposition;
    use super::ImagePixelFormat;
    use super::ImageProtocol;
    use super::ImageUsageHint;
    use super::SourceCrop;
    use freminal_buffer::image_store::ImageSizeMode;

    use super::super::{
        AltScreenAction, AltScreenMode, KittyImageState, KittyTransfer, TerminalHandler,
    };
    use super::{KITTY_FILE_ERROR_RESPONSE, KittyGraphicsError, medium_error_reply};
    use super::{
        Placement, PlacementAnchor, PlacementInstance, PlacementKey, PlacementSize,
        PlacementsGeneration, RowClip,
    };
    use freminal_buffer::placement_store::{PlaceholderRun, ResolvedPlacement};
    use freminal_common::buffer_states::buffer_type::BufferType;
    use freminal_common::buffer_states::kitty_graphics::KittyDeleteTarget;
    use freminal_common::buffer_states::kitty_graphics::{KittyFormat, KittyTransmission};
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};

    // ------------------------------------------------------------------
    // Kitty graphics direct transfer tests
    // ------------------------------------------------------------------

    /// Helper: create a `TerminalHandler` with a write channel and return
    /// `(handler, rx)` so tests can inspect PTY responses.
    fn kitty_handler() -> (TerminalHandler, crossbeam_channel::Receiver<PtyWrite>) {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        (handler, rx)
    }

    /// Like [`kitty_handler`], with file-backed transmission (`t=f`, `t=t`,
    /// `t=s`) enabled, as `[security] allow_kitty_file_transfer = "allow"` does.
    /// Tests that exercise reading must start from this one; the default
    /// handler refuses those media.
    fn kitty_handler_allowing_files() -> (TerminalHandler, crossbeam_channel::Receiver<PtyWrite>) {
        let (mut handler, rx) = kitty_handler();
        handler.set_host_capabilities(HostCapabilities {
            kitty_file_transmission: KittyFileTransmission::Allowed,
            ..HostCapabilities::default()
        });
        (handler, rx)
    }

    /// Generate a unique, POSIX-style shared-memory object name that is safe
    /// to pass to `shm_open` / `CreateFileMappingW` on every platform.
    ///
    /// macOS caps POSIX shm names at `PSHMNAMLEN` (31 characters, *including*
    /// the leading `/`) and returns `ENAMETOOLONG` for anything longer —
    /// unlike Linux, which allows up to `NAME_MAX` (255). The descriptive
    /// `/freminal_test_shm_{pid}_{label}` names previously used here
    /// overflowed that limit on macOS, so names are kept deliberately short.
    ///
    /// Uniqueness across concurrently-running test binaries and across the
    /// tests within one binary comes from the low bits of the process id
    /// combined with a per-binary atomic counter, hex-encoded. The result
    /// (e.g. `/frm_2a3f_1`) stays well under 31 characters while satisfying
    /// [`shm_name_is_safe`] (single leading slash, no embedded slash, no
    /// `..`, no NUL).
    #[cfg(any(unix, windows))]
    fn unique_shm_name() -> String {
        use std::sync::atomic::{AtomicU32, Ordering};

        static COUNTER: AtomicU32 = AtomicU32::new(0);

        // Mask the pid to 16 bits so the hex stays at most 4 characters; the
        // atomic counter guarantees intra-binary uniqueness regardless.
        let pid = std::process::id() & 0xffff;
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        format!("/frm_{pid:x}_{seq:x}")
    }

    /// Helper: build a `KittyGraphicsCommand` with the given control data and
    /// raw RGBA payload for a 2x2 image.
    fn kitty_rgba_2x2_cmd(action: KittyAction) -> KittyGraphicsCommand {
        use freminal_common::buffer_states::kitty_graphics::{KittyControlData, KittyFormat};

        // 2x2 RGBA = 16 bytes.
        let rgba_data: Vec<u8> = vec![
            255, 0, 0, 255, // red
            0, 255, 0, 255, // green
            0, 0, 255, 255, // blue
            255, 255, 0, 255, // yellow
        ];

        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(action),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(42),
                ..KittyControlData::default()
            },
            payload: rgba_data,
        }
    }

    /// Create a minimal 2x2 red PNG image as raw bytes.
    fn make_test_png() -> Vec<u8> {
        use image::ImageEncoder;
        let mut png_buf = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut png_buf);
        // 2x2 RGBA image: all red
        let rgba_data: [u8; 16] = [
            255, 0, 0, 255, // pixel (0,0)
            255, 0, 0, 255, // pixel (1,0)
            255, 0, 0, 255, // pixel (0,1)
            255, 0, 0, 255, // pixel (1,1)
        ];
        encoder
            .write_image(&rgba_data, 2, 2, image::ExtendedColorType::Rgba8)
            .unwrap();
        png_buf
    }

    #[test]
    fn kitty_single_rgba_transmit_and_display_places_image() {
        use freminal_common::buffer_states::kitty_graphics::KittyAction;

        let (mut handler, _rx) = kitty_handler();
        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);

        handler.handle_kitty_graphics(cmd);

        // Image should be placed in the buffer.
        let has_image = has_any_placement(&handler);
        assert!(
            has_image,
            "Expected image cells after Kitty TransmitAndDisplay"
        );

        // Image should be in the store.
        assert!(
            handler.buffer().image_store().get(42).is_some(),
            "Expected image id=42 in the image store"
        );
    }

    #[test]
    fn kitty_single_rgba_transmit_only_stores_but_does_not_place() {
        use freminal_common::buffer_states::kitty_graphics::KittyAction;

        let (mut handler, _rx) = kitty_handler();
        let cmd = kitty_rgba_2x2_cmd(KittyAction::Transmit);

        handler.handle_kitty_graphics(cmd);

        // Image should be in the store but NOT placed in cells.
        assert!(
            handler.buffer().image_store().get(42).is_some(),
            "Expected image id=42 in the store after Transmit"
        );

        let has_image = has_any_placement(&handler);
        assert!(!has_image, "Transmit-only should not place image cells");
    }

    #[test]
    fn kitty_single_rgb_converts_to_rgba() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        // 2x2 RGB = 12 bytes (no alpha channel).
        let rgb_data: Vec<u8> = vec![
            255, 0, 0, // red
            0, 255, 0, // green
            0, 0, 255, // blue
            255, 255, 0, // yellow
        ];

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgb),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(99),
                ..KittyControlData::default()
            },
            payload: rgb_data,
        };

        handler.handle_kitty_graphics(cmd);

        // The stored image should have RGBA pixels (16 bytes for 2x2).
        let img = handler.buffer().image_store().get(99).unwrap();
        assert_eq!(
            img.pixels.len(),
            16,
            "RGB should be converted to RGBA (4 bytes/pixel)"
        );
        // Verify alpha was inserted: first pixel should be [255, 0, 0, 255].
        assert_eq!(&img.pixels[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn kitty_single_png_decodes_and_places() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        let png_data = make_test_png(); // 2x2 red PNG.

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Png),
                image_id: Some(77),
                // PNG does not require s/v — dimensions come from the image.
                ..KittyControlData::default()
            },
            payload: png_data,
        };

        handler.handle_kitty_graphics(cmd);

        let img = handler.buffer().image_store().get(77).unwrap();
        assert_eq!(img.width_px, 2);
        assert_eq!(img.height_px, 2);
        // PNG decoded to RGBA: 2*2*4 = 16 bytes.
        assert_eq!(img.pixels.len(), 16);
    }

    #[test]
    fn kitty_single_rgba_missing_dimensions_sends_error() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, rx) = kitty_handler();

        // RGBA payload but no s/v dimensions → should send error.
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                image_id: Some(10),
                // No src_width or src_height!
                ..KittyControlData::default()
            },
            payload: vec![0; 16],
        };

        handler.handle_kitty_graphics(cmd);

        // Should NOT be stored.
        assert!(
            handler.buffer().image_store().get(10).is_none(),
            "Image should not be stored when dimensions are missing"
        );

        // Should have sent an error response.
        let response = rx.try_recv().unwrap();
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(s.contains("EINVAL"), "Expected EINVAL error, got: {s}");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_single_rgba_payload_size_mismatch_sends_error() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, rx) = kitty_handler();

        // Says 2x2 RGBA (expects 16 bytes) but payload is only 8 bytes.
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(11),
                ..KittyControlData::default()
            },
            payload: vec![0; 8], // too small
        };

        handler.handle_kitty_graphics(cmd);

        assert!(handler.buffer().image_store().get(11).is_none());

        let response = rx.try_recv().unwrap();
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert_eq!(s, "\x1b_Gi=11;ENODATA:insufficient image data\x1b\\");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_single_empty_payload_sends_enodata() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, rx) = kitty_handler();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(12),
                ..KittyControlData::default()
            },
            payload: Vec::new(), // empty
        };

        handler.handle_kitty_graphics(cmd);

        let response = rx.try_recv().unwrap();
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(s.contains("ENODATA"), "Expected ENODATA error, got: {s}");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_single_ok_response_sent_for_verbose_mode() {
        use freminal_common::buffer_states::kitty_graphics::KittyAction;

        let (mut handler, rx) = kitty_handler();

        // quiet=0 (default) → should send OK.
        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd);

        let response = rx.try_recv().unwrap();
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(s.contains("OK"), "Expected OK response, got: {s}");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_single_quiet_1_suppresses_ok() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, rx) = kitty_handler();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(50),
                quiet: 1, // suppress OK but not errors
                ..KittyControlData::default()
            },
            payload: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
            ],
        };

        handler.handle_kitty_graphics(cmd);

        // Image should still be placed.
        assert!(handler.buffer().image_store().get(50).is_some());

        // But no OK response should be sent.
        assert!(
            rx.try_recv().is_err(),
            "quiet=1 should suppress OK response"
        );
    }

    #[test]
    fn kitty_single_quiet_2_suppresses_all_responses() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, rx) = kitty_handler();

        // quiet=2 with a bad payload → error should be suppressed.
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(51),
                quiet: 2,
                ..KittyControlData::default()
            },
            payload: vec![0; 8], // wrong size → EINVAL
        };

        handler.handle_kitty_graphics(cmd);

        // No response at all.
        assert!(
            rx.try_recv().is_err(),
            "quiet=2 should suppress all responses including errors"
        );
    }

    #[test]
    fn kitty_delete_all_lowercase_keeps_store_data() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget,
        };

        let (mut handler, _rx) = kitty_handler();

        // First, place an image.
        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd);
        assert!(handler.buffer().image_store().get(42).is_some());

        // Delete all (lowercase `a`) — placements only, data kept.
        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::All),
                delete_free_data: false,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);

        // Store data must survive a lowercase `d=a`.
        assert!(
            handler.buffer().image_store().get(42).is_some(),
            "lowercase 'a' must keep the image data in the store"
        );

        // No image cells should remain (visible placements are cleared).
        assert!(
            !has_any_placement(&handler),
            "Delete all should clear visible image cells"
        );
    }

    #[test]
    fn kitty_delete_all_uppercase_frees_store_data() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget,
        };

        let (mut handler, _rx) = kitty_handler();

        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd);
        assert!(handler.buffer().image_store().get(42).is_some());

        // Delete all (uppercase `A`) — placements AND (unreferenced) data.
        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::All),
                delete_free_data: true,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);

        assert!(
            handler.buffer().image_store().get(42).is_none(),
            "uppercase 'A' should free the now-unreferenced image data"
        );

        assert!(
            !has_any_placement(&handler),
            "Delete all should clear visible image cells"
        );
    }

    #[test]
    fn kitty_delete_by_id_lowercase_keeps_store_data() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        // Place image id=42.
        let cmd1 = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd1);

        // Place image id=99.
        let cmd2 = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(99),
                ..KittyControlData::default()
            },
            payload: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
            ],
        };
        handler.handle_kitty_graphics(cmd2);

        assert!(handler.buffer().image_store().get(42).is_some());
        assert!(handler.buffer().image_store().get(99).is_some());

        // Delete only id=42, lowercase `i` — placements only, data kept.
        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::ById),
                image_id: Some(42),
                delete_free_data: false,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);

        assert!(
            handler.buffer().image_store().get(42).is_some(),
            "lowercase 'i' must keep id=42's data in the store"
        );
        assert!(
            handler.buffer().image_store().get(99).is_some(),
            "id=99 should be unaffected by delete-by-id of 42"
        );
        // But the placement for id=42 must be gone.
        assert_eq!(
            placements_showing_image(&handler, 42),
            0,
            "id=42's placement should be cleared"
        );
    }

    #[test]
    fn kitty_delete_by_id_uppercase_frees_only_target() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        // Place image id=42.
        let cmd1 = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd1);

        // Place image id=99.
        let cmd2 = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(99),
                ..KittyControlData::default()
            },
            payload: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
            ],
        };
        handler.handle_kitty_graphics(cmd2);

        assert!(handler.buffer().image_store().get(42).is_some());
        assert!(handler.buffer().image_store().get(99).is_some());

        // Delete only id=42, uppercase `I` — placements AND unreferenced data.
        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::ById),
                image_id: Some(42),
                delete_free_data: true,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);

        assert!(
            handler.buffer().image_store().get(42).is_none(),
            "id=42 should be removed"
        );
        assert!(
            handler.buffer().image_store().get(99).is_some(),
            "id=99 should survive delete-by-id of 42"
        );
    }

    /// `d=i,p=<n>` must narrow deletion to the ONE named
    /// placement — a second, independent placement of the SAME image id
    /// with a DIFFERENT `p=` must survive.
    #[test]
    fn kitty_delete_by_id_with_placement_id_narrows_to_named_placement() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget,
        };

        let (mut handler, rx) = kitty_handler();

        // Placement p=5 of image id=42 at (col=0, row=0).
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));
        let mut cmd_p5 = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd_p5.control.placement_id = Some(5);
        handler.handle_kitty_graphics(cmd_p5);
        let _ = recv_response(&rx);

        // Placement p=9 of the SAME image id=42, via `a=p` (Put), at a
        // different screen position.
        handler.buffer_mut().set_cursor_pos(Some(5), Some(3));
        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                placement_id: Some(9),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);
        let _ = recv_response(&rx);

        assert!(
            count_placement_with_id(&handler, 42, 5) > 0,
            "p=5 should exist before delete"
        );
        assert!(
            count_placement_with_id(&handler, 42, 9) > 0,
            "p=9 should exist before delete"
        );

        // Delete only p=5 of image id=42.
        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::ById),
                image_id: Some(42),
                placement_id: Some(5),
                delete_free_data: false,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);

        assert_eq!(
            count_placement_with_id(&handler, 42, 5),
            0,
            "p=5's cells should be cleared"
        );
        assert!(
            count_placement_with_id(&handler, 42, 9) > 0,
            "p=9's cells must survive deletion of p=5"
        );
    }

    #[test]
    fn kitty_delete_at_cursor_uppercase_keeps_data_if_referenced_elsewhere() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget,
        };

        let (mut handler, _rx) = kitty_handler();

        // Place image id=42 at the cursor (row 0).
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));
        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd);

        // Place the SAME image again, elsewhere (row 5), via `a=p` (Put) —
        // a second on-screen reference to image id=42.
        handler.buffer_mut().set_cursor_pos(Some(5), Some(3));
        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                placement_id: Some(1),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        // Delete AtCursor (uppercase `C`) targets only the cursor's row
        // (row 0), leaving row 5's placement of the same image intact —
        // so the data must survive even though `free_data` was requested.
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));
        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::AtCursor),
                delete_free_data: true,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);

        assert!(
            handler.buffer().image_store().get(42).is_some(),
            "id=42 is still referenced at row 5; data must be kept"
        );
        assert!(
            placement_covering(&handler, 0, 0).is_none(),
            "row 0's placement should still be cleared"
        );
    }

    #[test]
    fn kitty_delete_at_cursor_clears_images_at_cursor_row() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget,
        };

        let (mut handler, _rx) = kitty_handler();

        // Place an image (will be at row 0).
        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd);

        // Cursor should now be below the image. Move it back to row 0.
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));

        // Delete at cursor (row 0 only).
        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::AtCursor),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);

        // Nothing should cover row 0 any more.
        assert!(
            placement_covering(&handler, 0, 0).is_none(),
            "AtCursor delete should remove row 0's placement"
        );
    }

    #[test]
    fn kitty_delete_at_cursor_uppercase_frees_unreferenced_data() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget,
        };

        let (mut handler, _rx) = kitty_handler();

        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd);
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));

        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::AtCursor),
                delete_free_data: true,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);

        assert!(
            handler.buffer().image_store().get(42).is_none(),
            "uppercase 'C' should free the now-unreferenced image data"
        );
    }

    #[test]
    fn kitty_display_cols_and_rows_override() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(55),
                display_cols: Some(10),
                display_rows: Some(5),
                ..KittyControlData::default()
            },
            payload: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
            ],
        };

        handler.handle_kitty_graphics(cmd);

        let size = only_placement_size(&handler);
        assert_eq!((size.cols, size.rows), (10, 5));
        let img = handler.buffer().image_store().get(55).unwrap();
        assert_eq!((img.width_px, img.height_px), (2, 2));
    }

    // -----------------------------------------------------------------------
    // ImageSizeMode provenance
    // -----------------------------------------------------------------------

    /// The size of the only placement the active screen holds.
    fn only_placement_size(handler: &TerminalHandler) -> PlacementSize {
        let store = handler.buffer().placements();
        assert_eq!(store.len(), 1, "exactly one placement");
        store.iter().next().map(|p| p.size).expect("one placement")
    }

    #[test]
    fn kitty_transmit_with_display_cols_and_rows_sets_explicit_cells_mode() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(60),
                display_cols: Some(10),
                display_rows: Some(5),
                ..KittyControlData::default()
            },
            payload: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
            ],
        };

        handler.handle_kitty_graphics(cmd);

        assert_eq!(
            only_placement_size(&handler).mode,
            ImageSizeMode::ExplicitCells,
            "explicit c=/r= on a=T should set ExplicitCells"
        );
    }

    #[test]
    fn kitty_transmit_without_display_cols_and_rows_sets_native_pixels_mode() {
        use freminal_common::buffer_states::kitty_graphics::KittyAction;

        let (mut handler, _rx) = kitty_handler();

        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd);

        assert_eq!(
            only_placement_size(&handler).mode,
            ImageSizeMode::NativePixels,
            "no c=/r= on a=T should default to NativePixels"
        );
    }

    #[test]
    fn kitty_put_with_display_cols_and_rows_sets_explicit_cells_mode() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, _rx) = kitty_handler();

        // Transmit only (no display), then Put it with an explicit c=/r= override.
        let cmd = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        handler.handle_kitty_graphics(cmd);

        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                display_cols: Some(6),
                display_rows: Some(3),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        assert_eq!(
            only_placement_size(&handler).mode,
            ImageSizeMode::ExplicitCells,
            "explicit c=/r= on a=p should set ExplicitCells"
        );
    }

    #[test]
    fn kitty_put_without_display_cols_and_rows_sets_native_pixels_mode() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, _rx) = kitty_handler();

        let cmd = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        handler.handle_kitty_graphics(cmd);

        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        assert_eq!(
            only_placement_size(&handler).mode,
            ImageSizeMode::NativePixels,
            "no c=/r= on a=p should default to NativePixels"
        );
    }

    #[test]
    fn kitty_query_rgb_format_responds_ok() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, rx) = kitty_handler();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                format: Some(KittyFormat::Rgb),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(31),
                ..KittyControlData::default()
            },
            payload: vec![0, 0, 0], // exactly one RGB pixel
        };

        handler.handle_kitty_graphics(cmd);

        let response = rx.try_recv().unwrap();
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(
                    s.contains("OK"),
                    "f=24 (RGB) query with matching data should succeed, got: {s}"
                );
                assert!(!s.contains("ENOTSUP"), "f=24 should NOT be unsupported");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
        assert!(
            handler.buffer().image_store().get(31).is_none(),
            "a query must not store the image"
        );
    }

    #[test]
    fn kitty_query_rgb_format_with_short_payload_answers_enodata() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, rx) = kitty_handler();

        // Two RGB pixels declared, one pixel of data sent.
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                format: Some(KittyFormat::Rgb),
                src_width: Some(2),
                src_height: Some(1),
                image_id: Some(31),
                ..KittyControlData::default()
            },
            payload: vec![0, 0, 0],
        });

        let reply = rx.try_recv().expect("a reply");
        let PtyWrite::Write(bytes) = reply else {
            panic!("Expected PtyWrite::Write");
        };
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            text.contains("i=31;ENODATA:insufficient image data"),
            "got: {text}"
        );
        assert!(rx.try_recv().is_err(), "exactly one reply");
    }

    #[test]
    fn kitty_chunked_transfer_assembles_and_places() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        // Full RGBA payload for 2x2 = 16 bytes, split into two 8-byte chunks.
        let full_payload: Vec<u8> = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
        ];

        // First chunk (more_data=true).
        let chunk1 = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(88),
                more_data: true,
                ..KittyControlData::default()
            },
            payload: full_payload[..8].to_vec(),
        };

        // Last chunk (more_data=false / default).
        let chunk2 = KittyGraphicsCommand {
            control: KittyControlData {
                more_data: false,
                ..KittyControlData::default()
            },
            payload: full_payload[8..].to_vec(),
        };

        handler.handle_kitty_graphics(chunk1);
        // After first chunk, image should NOT be in the store yet.
        assert!(
            handler.buffer().image_store().get(88).is_none(),
            "Image should not appear until final chunk"
        );

        handler.handle_kitty_graphics(chunk2);
        // After final chunk, image should be stored and placed.
        assert!(
            handler.buffer().image_store().get(88).is_some(),
            "Image should appear after final chunk"
        );

        let has_image = has_any_placement(&handler);
        assert!(has_image, "Chunked TransmitAndDisplay should place image");
    }

    // ------------------------------------------------------------------
    // Kitty Unicode placeholder tests
    // ------------------------------------------------------------------

    /// Helper: create a Kitty command with `unicode_placeholder = true` for a 2×2 RGBA image.
    fn kitty_virtual_2x2_cmd() -> KittyGraphicsCommand {
        use freminal_common::buffer_states::kitty_graphics::{KittyControlData, KittyFormat};

        let rgba_data: Vec<u8> = vec![
            255, 0, 0, 255, // red
            0, 255, 0, 255, // green
            0, 0, 255, 255, // blue
            255, 255, 0, 255, // yellow
        ];

        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(42),
                placement_id: Some(0),
                unicode_placeholder: true,
                ..KittyControlData::default()
            },
            payload: rgba_data,
        }
    }

    /// Helper: build a `FormatTag` whose foreground encodes an image ID and
    /// whose underline color encodes a placement ID using 24-bit RGB.
    fn format_for_placeholder(image_id: u32, placement_id: u32) -> FormatTag {
        use freminal_common::buffer_states::cursor::StateColors;

        let fg = TerminalColor::Custom(
            u8::try_from((image_id >> 16) & 0xFF).unwrap_or(0),
            u8::try_from((image_id >> 8) & 0xFF).unwrap_or(0),
            u8::try_from(image_id & 0xFF).unwrap_or(0),
        );

        let ul = TerminalColor::Custom(
            u8::try_from((placement_id >> 16) & 0xFF).unwrap_or(0),
            u8::try_from((placement_id >> 8) & 0xFF).unwrap_or(0),
            u8::try_from(placement_id & 0xFF).unwrap_or(0),
        );

        let mut tag = FormatTag::default();
        tag.colors = StateColors {
            color: fg,
            underline_color: ul,
            ..tag.colors
        };
        tag
    }

    /// U+10EEEE without any diacritics (bare placeholder char).
    const PLACEHOLDER_BYTES: &[u8] = &[0xF4, 0x8E, 0xBB, 0xAE];

    /// U+10EEEE followed by one diacritic (row=0 → U+0305).
    fn placeholder_with_row(row_idx: usize) -> Vec<u8> {
        let mut bytes = PLACEHOLDER_BYTES.to_vec();
        let diacritic =
            char::from_u32(DIACRITICS_FOR_TESTS[row_idx]).expect("valid diacritic codepoint");
        let mut buf = [0u8; 4];
        let encoded = diacritic.encode_utf8(&mut buf);
        bytes.extend_from_slice(encoded.as_bytes());
        bytes
    }

    /// U+10EEEE followed by two diacritics (row + col).
    fn placeholder_with_row_col(row_idx: usize, col_idx: usize) -> Vec<u8> {
        let mut bytes = PLACEHOLDER_BYTES.to_vec();
        for &idx in &[row_idx, col_idx] {
            let diacritic =
                char::from_u32(DIACRITICS_FOR_TESTS[idx]).expect("valid diacritic codepoint");
            let mut buf = [0u8; 4];
            let encoded = diacritic.encode_utf8(&mut buf);
            bytes.extend_from_slice(encoded.as_bytes());
        }
        bytes
    }

    /// A few diacritics from the table for test convenience.
    /// Index 0 = U+0305, index 1 = U+030D, index 2 = U+030E, etc.
    const DIACRITICS_FOR_TESTS: &[u32] = &[0x0305, 0x030D, 0x030E, 0x0310, 0x0312, 0x033D];

    /// The placeholder runs of the visible window.
    fn placeholder_runs(handler: &TerminalHandler) -> std::sync::Arc<[PlaceholderRun]> {
        handler.buffer().placeholder_runs_in_window(0, 0)
    }

    /// `(origin row, origin col, len, tile row, tile col)` of each run.
    fn run_shapes(handler: &TerminalHandler) -> Vec<(u64, u32, u32, u32, u32)> {
        placeholder_runs(handler)
            .iter()
            .map(|run| {
                (
                    run.origin_row.get(),
                    run.origin_col,
                    run.len,
                    run.tile_row,
                    run.tile_col,
                )
            })
            .collect()
    }

    /// The tile of an image a placeholder cell shows, read from the run that
    /// covers the cell.
    struct ShownTile {
        /// The image the cell shows.
        image_id: u64,
        /// The tile row of the image.
        row_in_image: u32,
        /// The tile column of the image.
        col_in_image: u32,
        /// The instance of the virtual placement the cell names.
        placement_instance: u64,
    }

    /// The tile the placeholder cell at `(row, col)` of the visible window
    /// shows, or `None` when no run covers it.
    fn placeholder_cell(
        handler: &TerminalHandler,
        (row, col): (usize, usize),
    ) -> Option<ShownTile> {
        let window_start = handler.buffer().placement_window(0, 0).0;
        let col = u32::try_from(col).ok()?;
        placeholder_runs(handler)
            .iter()
            .find(|run| {
                run.origin_row.rows_after(window_start) == Some(row)
                    && run.origin_col <= col
                    && col < run.origin_col + run.len
            })
            .map(|run| ShownTile {
                image_id: run.image_id,
                row_in_image: run.tile_row,
                col_in_image: run.tile_col + (col - run.origin_col),
                placement_instance: run.virtual_instance.get(),
            })
    }

    /// Merge the visible window and read its row epochs, as a snapshot does.
    fn row_epochs(handler: &mut TerminalHandler) -> std::sync::Arc<[u64]> {
        let _ = handler
            .buffer_mut()
            .visible_as_tchars_and_tags_extended_arc(0, 0);
        handler.buffer_mut().visible_row_epochs(0, 0)
    }

    /// The text of the cell at `(row, col)`, marks included.
    fn cell_text(handler: &TerminalHandler, (row, col): (usize, usize)) -> String {
        handler.buffer().rows()[row].cells()[col].into_utf8(handler.buffer().clusters())
    }

    /// The text of a placeholder with `marks` after it.
    fn placeholder_text(marks: &[usize]) -> String {
        std::iter::once('\u{10EEEE}')
            .chain(
                marks
                    .iter()
                    .map(|&idx| char::from_u32(DIACRITICS_FOR_TESTS[idx]).expect("a code point")),
            )
            .collect()
    }

    #[test]
    fn kitty_virtual_placement_stores_but_does_not_place_cells() {
        let (mut handler, _rx) = kitty_handler();
        let cmd = kitty_virtual_2x2_cmd();

        handler.handle_kitty_graphics(cmd);

        // Image should be in the store.
        assert!(
            handler.buffer().image_store().get(42).is_some(),
            "Image id=42 should be in the image store"
        );

        // But NO image cells should be placed in the buffer.
        assert!(
            !has_any_placement(&handler),
            "Virtual placement should NOT place image cells directly"
        );

        // Virtual placement should be stored.
        assert!(
            handler.buffer().has_virtual_placements(),
            "Virtual placements table should have an entry"
        );
        assert!(
            handler.buffer().virtual_placement_for(42, 0).is_some(),
            "Should have virtual placement for (image_id=42, placement_id=0)"
        );
    }

    #[test]
    fn kitty_placeholder_chars_show_their_image_through_runs() {
        let (mut handler, _rx) = kitty_handler();

        // Step 1: Create a virtual placement with U=1.
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());

        // Step 2: Set foreground to encode image_id=42, underline to placement_id=0.
        handler.set_format(format_for_placeholder(42, 0));

        // Step 3: Send two placeholder chars (row=0, col=0) and (row=0, col=1)
        // with explicit row+col diacritics.
        let mut data = placeholder_with_row_col(0, 0);
        data.extend_from_slice(&placeholder_with_row_col(0, 1));
        handler.handle_data(&data);

        // The cells are text.
        assert_eq!(cell_text(&handler, (0, 0)), placeholder_text(&[0, 0]));
        assert_eq!(cell_text(&handler, (0, 1)), placeholder_text(&[0, 1]));

        // The two cells are one run of image 42 starting at tile (0, 0), and
        // each cell shows its tile of it.
        assert_eq!(run_shapes(&handler), vec![(0, 0, 2, 0, 0)]);
        let p0 = placeholder_cell(&handler, (0, 0)).expect("cell (0,0) shows an image");
        assert_eq!(p0.image_id, 42, "Cell (0,0) should reference image_id=42");
        assert_eq!((p0.row_in_image, p0.col_in_image), (0, 0));
        let p1 = placeholder_cell(&handler, (0, 1)).expect("cell (0,1) shows an image");
        assert_eq!(p1.image_id, 42, "Cell (0,1) should reference image_id=42");
        assert_eq!((p1.row_in_image, p1.col_in_image), (0, 1));
    }

    /// A placeholder is text with the current SGR attributes: the foreground
    /// colour that names the image is stored on the cell, and the cell takes
    /// one column.
    #[test]
    fn kitty_placeholder_cell_keeps_its_sgr_colours() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.set_format(format_for_placeholder(42, 0));

        handler.handle_data(&placeholder_with_row_col(0, 0));

        let tag = handler.buffer().rows()[0].cells()[0].tag();
        assert_eq!(tag.colors.color, TerminalColor::Custom(0, 0, 42));
        assert_eq!(handler.buffer().cursor().pos.x, 1);
    }

    /// Two INDEPENDENT `a=p,U=1` registrations of the SAME image with
    /// `p=0`/unspecified coexist in the store, but a placeholder with no
    /// underline colour names the NEWEST of them whenever the row is
    /// resolved, so cells written before the second registration follow it.
    #[test]
    fn kitty_p_zero_placeholders_resolve_to_the_newest_virtual_placement() {
        let (mut handler, _rx) = kitty_handler();

        // First registration of the virtual placement (image=42, p=0).
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        let first_instance = handler
            .buffer()
            .virtual_placement_for(42, 0)
            .expect("registered")
            .instance
            .get();

        let fmt = format_for_placeholder(42, 0);
        handler.set_format(fmt.clone());
        handler.handle_data(&placeholder_with_row_col(0, 0));
        assert_eq!(
            placeholder_cell(&handler, (0, 0))
                .expect("shows an image")
                .placement_instance,
            first_instance
        );

        // Second, independent registration of the SAME (image_id,
        // placement_id) key: a put of the stored image (transmitting image 42
        // again would replace the image and drop the first registration).
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(42),
            placement_id: Some(0),
            unicode_placeholder: true,
            ..KittyControlData::default()
        }));
        let second_instance = handler
            .buffer()
            .virtual_placement_for(42, 0)
            .expect("registered")
            .instance
            .get();
        assert_ne!(first_instance, second_instance);
        handler.set_format(fmt);
        handler.handle_data(&placeholder_with_row_col(0, 1));

        for col in 0..2 {
            assert_eq!(
                placeholder_cell(&handler, (0, col))
                    .expect("shows an image")
                    .placement_instance,
                second_instance,
                "cell {col} names the newest virtual placement"
            );
        }
        assert_eq!(
            run_shapes(&handler),
            vec![(0, 0, 2, 0, 0)],
            "so both cells are one run"
        );
    }

    #[test]
    fn kitty_placeholder_inheritance_no_diacritics() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.set_format(format_for_placeholder(42, 0));

        // First placeholder with explicit row=0, col=0, then one with NO
        // diacritics: it inherits row 0 and column 1 from its left neighbour.
        handler.handle_data(&placeholder_with_row_col(0, 0));
        handler.handle_data(PLACEHOLDER_BYTES);

        let p0 = placeholder_cell(&handler, (0, 0)).expect("first shows an image");
        assert_eq!((p0.row_in_image, p0.col_in_image), (0, 0));
        let p1 = placeholder_cell(&handler, (0, 1)).expect("second shows an image");
        assert_eq!(p1.row_in_image, 0);
        assert_eq!(p1.col_in_image, 1, "Inherited col should be prev_col + 1");
    }

    #[test]
    fn kitty_placeholder_inheritance_row_only_diacritic() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.set_format(format_for_placeholder(42, 0));

        // First cell: row=0, col=0 (explicit). Second cell: row=0 only, so
        // it inherits col=1 from its left neighbour.
        handler.handle_data(&placeholder_with_row_col(0, 0));
        handler.handle_data(&placeholder_with_row(0));

        let p1 = placeholder_cell(&handler, (0, 1)).expect("second shows an image");
        assert_eq!(p1.row_in_image, 0);
        assert_eq!(p1.col_in_image, 1, "Should inherit col+1 from previous");
    }

    /// A new line starts with no left neighbour: a row-only placeholder on it
    /// is column 0 of its own row, however the cursor got there.
    #[test]
    fn kitty_placeholder_new_row_resets_col() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.set_format(format_for_placeholder(42, 0));

        handler.handle_data(&placeholder_with_row_col(0, 0));
        handler.handle_data(PLACEHOLDER_BYTES);
        handler.handle_newline();
        handler.handle_carriage_return();

        // Row 1 with a row-only diacritic: nothing to its left, so column 0.
        handler.handle_data(&placeholder_with_row(1));

        let p = placeholder_cell(&handler, (1, 0)).expect("the new row shows an image");
        assert_eq!(p.row_in_image, 1, "Should be row 1");
        assert_eq!(p.col_in_image, 0, "New row should start at col 0");
    }

    /// CR LF between placeholders: a bare placeholder on the new line does not
    /// inherit from the line above; it is tile (0, 0).
    #[test]
    fn kitty_bare_placeholder_after_cr_lf_does_not_inherit_from_the_row_above() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.set_format(format_for_placeholder(42, 0));

        handler.handle_data(&placeholder_with_row_col(1, 1));
        handler.handle_carriage_return();
        handler.handle_newline();
        handler.handle_data(PLACEHOLDER_BYTES);

        let above = placeholder_cell(&handler, (0, 0)).expect("the first shows an image");
        assert_eq!((above.row_in_image, above.col_in_image), (1, 1));
        let below = placeholder_cell(&handler, (1, 0)).expect("the second shows an image");
        assert_eq!(
            (below.row_in_image, below.col_in_image),
            (0, 0),
            "nothing to its left on the new line: it starts at the image's origin"
        );
    }

    /// CUP to an unrelated cell between placeholders: a bare placeholder there
    /// has no placeholder to its left, so it does not inherit from the one
    /// written before the move.
    #[test]
    fn kitty_bare_placeholder_after_cup_does_not_inherit() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.set_format(format_for_placeholder(42, 0));

        handler.handle_data(&placeholder_with_row_col(1, 1));
        // CUP to row 5, column 10 (1-based 6;11), far from the first cell.
        handler.handle_cursor_pos(Some(11), Some(6));
        handler.handle_data(PLACEHOLDER_BYTES);

        let moved = placeholder_cell(&handler, (5, 10)).expect("the moved cell shows an image");
        assert_eq!((moved.row_in_image, moved.col_in_image), (0, 0));
        assert_eq!(
            run_shapes(&handler),
            vec![(0, 0, 1, 1, 1), (5, 10, 1, 0, 0)],
            "two runs, not one continued run"
        );
    }

    /// A placeholder that lands directly right of another one after a cursor
    /// move still continues from it: the rule is about the cell on the left, not
    /// about what was written last.
    #[test]
    fn kitty_bare_placeholder_after_a_move_to_a_placeholders_right_continues() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.set_format(format_for_placeholder(42, 0));

        handler.handle_data(&placeholder_with_row_col(1, 0));
        handler.handle_cursor_pos(Some(10), Some(10));
        handler.handle_cursor_pos(Some(2), Some(1));
        handler.handle_data(PLACEHOLDER_BYTES);

        let continued = placeholder_cell(&handler, (0, 1)).expect("the cell shows an image");
        assert_eq!((continued.row_in_image, continued.col_in_image), (1, 1));
    }

    /// A diacritic arriving in a later chunk attaches to the placeholder cell
    /// and changes its tile: the cell text grows by the mark.
    #[test]
    fn kitty_split_chunk_diacritic_attaches_and_changes_the_tile() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.set_format(format_for_placeholder(42, 0));

        handler.handle_data(&placeholder_with_row(0));
        let before = placeholder_cell(&handler, (0, 0)).expect("shows an image");
        assert_eq!((before.row_in_image, before.col_in_image), (0, 0));

        // The column mark arrives alone, in the next chunk.
        handler.handle_data("\u{030D}".as_bytes());

        assert_eq!(handler.buffer().rows()[0].cells().len(), 1);
        assert_eq!(cell_text(&handler, (0, 0)), placeholder_text(&[0, 1]));
        let after = placeholder_cell(&handler, (0, 0)).expect("shows an image");
        assert_eq!((after.row_in_image, after.col_in_image), (0, 1));
        assert_eq!(handler.buffer().cursor().pos.x, 1);
    }

    /// With autowrap on, placeholders fill a row like text and continue on the
    /// next. The first cell of the new row has no left neighbour, so a bare
    /// placeholder there starts at the image's origin instead of continuing
    /// the tile columns of the row above.
    #[test]
    fn kitty_placeholders_wrap_at_the_right_margin_like_text() {
        let mut handler = TerminalHandler::new(4, 4);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.set_format(format_for_placeholder(42, 0));

        // Five placeholders in a 4-column screen: the first carries its row
        // and column, the rest continue.
        let mut data = placeholder_with_row_col(0, 0);
        for _ in 0..4 {
            data.extend_from_slice(PLACEHOLDER_BYTES);
        }
        handler.handle_data(&data);

        assert_eq!(handler.buffer().rows().len(), 2, "the fifth wrapped");
        assert_eq!(
            run_shapes(&handler),
            vec![(0, 0, 4, 0, 0), (1, 0, 1, 0, 0)],
            "the wrapped cell is a run of its own at tile (0, 0): its left \
             neighbour on the new row is none"
        );
        assert_eq!(cell_text(&handler, (1, 0)), placeholder_text(&[]));
    }

    /// A mark that is not in the diacritic table leaves only its own slot
    /// unknown. In the row slot it continues the row from the placeholder on
    /// the left, and is row 0 when there is none; the column mark after it is
    /// still read.
    #[test]
    fn kitty_unknown_row_mark_follows_the_continuation_rule() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.set_format(format_for_placeholder(42, 0));

        // U+0300 is a combining mark outside the table.
        let unknown_row_then_col_1 = "\u{10EEEE}\u{0300}\u{030D}";

        // With a left neighbour at (row 1, col 0): the row continues as 1.
        handler.handle_data(&placeholder_with_row_col(1, 0));
        handler.handle_data(unknown_row_then_col_1.as_bytes());
        let continued = placeholder_cell(&handler, (0, 1)).expect("shows an image");
        assert_eq!((continued.row_in_image, continued.col_in_image), (1, 1));

        // With nothing to its left: the unknown row is 0.
        handler.handle_cursor_pos(Some(11), Some(4));
        handler.handle_data(unknown_row_then_col_1.as_bytes());
        let alone = placeholder_cell(&handler, (3, 10)).expect("shows an image");
        assert_eq!((alone.row_in_image, alone.col_in_image), (0, 1));
    }

    #[test]
    fn kitty_placeholder_no_virtual_placement_is_stored_as_text() {
        let (mut handler, _rx) = kitty_handler();
        // Do NOT create any virtual placement.
        handler.set_format(format_for_placeholder(99, 0));

        handler.handle_data(&placeholder_with_row_col(0, 0));

        // The cell holds the placeholder text and draws no image.
        assert_eq!(cell_text(&handler, (0, 0)), placeholder_text(&[0, 0]));
        assert!(placeholder_runs(&handler).is_empty());
        assert!(placeholder_cell(&handler, (0, 0)).is_none());
    }

    /// A placeholder written before its virtual placement exists shows once
    /// the placement is registered: the runs appear and the row is redrawn.
    #[test]
    fn kitty_placeholder_written_before_its_virtual_placement_shows_once_registered() {
        let (mut handler, _rx) = kitty_handler();
        handler.set_format(format_for_placeholder(42, 0));
        handler.handle_data(&placeholder_with_row_col(0, 0));
        assert!(placeholder_runs(&handler).is_empty());
        let before = row_epochs(&mut handler);

        // The image and its virtual placement arrive afterwards.
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());

        assert_eq!(run_shapes(&handler), vec![(0, 0, 1, 0, 0)]);
        let shown = placeholder_cell(&handler, (0, 0)).expect("now shows an image");
        assert_eq!(shown.image_id, 42);
        assert_eq!(cell_text(&handler, (0, 0)), placeholder_text(&[0, 0]));
        assert_ne!(
            row_epochs(&mut handler)[0],
            before[0],
            "the row of the new run is bumped so it is redrawn"
        );
    }

    /// Re-transmitting an image removes its virtual placements and leaves the
    /// placeholder text; a new `a=p,U=1` shows the same cells again.
    #[test]
    fn kitty_retransmit_leaves_placeholder_text_and_a_new_virtual_placement_shows_it() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.set_format(format_for_placeholder(42, 0));
        handler.handle_data(&placeholder_with_row_col(0, 0));
        handler.handle_data(PLACEHOLDER_BYTES);
        assert_eq!(run_shapes(&handler), vec![(0, 0, 2, 0, 0)]);
        let texts = [cell_text(&handler, (0, 0)), cell_text(&handler, (0, 1))];

        // Re-transmit the same image id as a plain transmit (a=t): the
        // image's virtual placements go.
        let mut retransmit = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        retransmit.control.image_id = Some(42);
        handler.handle_kitty_graphics(retransmit);

        assert!(
            handler.buffer().virtual_placement_for(42, 0).is_none(),
            "the virtual placement went with the old image"
        );
        assert!(placeholder_runs(&handler).is_empty(), "nothing to draw");
        assert_eq!(
            [cell_text(&handler, (0, 0)), cell_text(&handler, (0, 1))],
            texts,
            "the placeholder text is untouched"
        );

        // A new virtual placement of the same image shows the cells again.
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(42),
            placement_id: Some(0),
            unicode_placeholder: true,
            ..KittyControlData::default()
        }));
        assert_eq!(run_shapes(&handler), vec![(0, 0, 2, 0, 0)]);
        assert!(placeholder_cell(&handler, (0, 1)).is_some());
    }

    /// Writes two placeholders on row 0 and returns what the cells hold.
    fn two_placeholders_with_runs(handler: &mut TerminalHandler) -> [String; 2] {
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.set_format(format_for_placeholder(42, 0));
        handler.handle_data(&placeholder_with_row_col(0, 0));
        handler.handle_data(PLACEHOLDER_BYTES);
        assert_eq!(run_shapes(handler), vec![(0, 0, 2, 0, 0)]);
        [cell_text(handler, (0, 0)), cell_text(handler, (0, 1))]
    }

    /// `d=z,z=0` takes image placements by z-index: it leaves placeholder
    /// text and its runs alone, though placeholders draw at z 0 too.
    #[test]
    fn kitty_delete_by_z_index_leaves_placeholder_text_and_runs() {
        let (mut handler, _rx) = kitty_handler();
        let texts = two_placeholders_with_runs(&mut handler);

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::AtZIndex),
                z_index: Some(0),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });

        assert_eq!(
            [cell_text(&handler, (0, 0)), cell_text(&handler, (0, 1))],
            texts
        );
        assert_eq!(run_shapes(&handler), vec![(0, 0, 2, 0, 0)]);
    }

    /// `d=a` never erases placeholder text, and it leaves the image's virtual
    /// placement alone, so the cells still draw.
    #[test]
    fn kitty_delete_all_leaves_placeholder_text() {
        let (mut handler, _rx) = kitty_handler();
        let texts = two_placeholders_with_runs(&mut handler);

        handler.handle_kitty_graphics(delete_all_cmd());

        assert_eq!(
            [cell_text(&handler, (0, 0)), cell_text(&handler, (0, 1))],
            texts
        );
        assert!(placeholder_cell(&handler, (0, 0)).is_some());
        assert_eq!(run_shapes(&handler), vec![(0, 0, 2, 0, 0)]);
    }

    /// `d=a` and `d=A` take the placements visible on screen; a virtual
    /// placement has no position, so both leave it, and with it the image
    /// data it displays.
    #[test]
    fn kitty_delete_all_keeps_virtual_placements() {
        use freminal_common::buffer_states::kitty_graphics::{KittyControlData, KittyDeleteTarget};

        for free_data in [false, true] {
            let (mut handler, _rx) = kitty_handler();
            handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
            assert!(handler.buffer().has_virtual_placements());

            handler.handle_kitty_graphics(KittyGraphicsCommand {
                control: KittyControlData {
                    action: Some(KittyAction::Delete),
                    delete_target: Some(KittyDeleteTarget::All),
                    delete_free_data: free_data,
                    ..KittyControlData::default()
                },
                payload: Vec::new(),
            });

            assert!(
                handler.buffer().has_virtual_placements(),
                "free_data={free_data}: d=a must not remove virtual placements"
            );
            assert!(
                handler.buffer().image_store().contains(42),
                "free_data={free_data}: the virtual placement still references the image"
            );
        }
    }

    /// `d=i` with a placement id removes only that placement, virtual or not;
    /// without one it removes every placement of the image, virtual ones
    /// included.
    #[test]
    fn kitty_delete_by_id_clears_matching_virtual_placements() {
        use freminal_common::buffer_states::kitty_graphics::{KittyControlData, KittyDeleteTarget};

        let delete = |image_id, placement_id| KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::ById),
                image_id: Some(image_id),
                placement_id,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };

        let (mut handler, _rx) = kitty_handler();
        transmit_virtual_42(&mut handler, 1);
        put_virtual_42(&mut handler, 2);
        assert!(handler.buffer().virtual_placement_for(42, 1).is_some());
        assert!(handler.buffer().virtual_placement_for(42, 2).is_some());

        // `p=1` names exactly one placement.
        handler.handle_kitty_graphics(delete(42, Some(1)));
        assert!(handler.buffer().virtual_placement_for(42, 1).is_none());
        assert!(
            handler.buffer().virtual_placement_for(42, 2).is_some(),
            "the other virtual placement of the image stays"
        );

        // No `p`: every placement of the image goes.
        handler.handle_kitty_graphics(delete(42, None));
        assert!(
            !handler.buffer().has_virtual_placements(),
            "Delete by ID=42 should clear the remaining virtual placement"
        );
    }

    #[test]
    fn text_with_no_virtual_placements_advances_the_cursor() {
        let (mut handler, _rx) = kitty_handler();

        handler.handle_data(b"Hello World");

        // Cursor should have advanced.
        let cursor = handler.buffer().cursor();
        assert_eq!(
            cursor.pos.x, 11,
            "Cursor should be at column 11 after 'Hello World'"
        );
    }

    /// Transmit image 42 (2x2) as a virtual placement named `placement_id`
    /// (`p=0` registers an unnamed one).
    fn transmit_virtual_42(handler: &mut TerminalHandler, placement_id: u32) {
        let mut cmd = kitty_virtual_2x2_cmd();
        cmd.control.placement_id = Some(placement_id);
        handler.handle_kitty_graphics(cmd);
    }

    /// Put the stored image 42 as a further virtual placement named
    /// `placement_id`.
    fn put_virtual_42(handler: &mut TerminalHandler, placement_id: u32) {
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(42),
            placement_id: Some(placement_id),
            unicode_placeholder: true,
            ..KittyControlData::default()
        }));
    }

    /// The virtual placement instance the first cell of row 0 shows, if it
    /// shows an image.
    fn first_cell_instance(handler: &TerminalHandler) -> Option<u64> {
        placeholder_cell(handler, (0, 0)).map(|p| p.placement_instance)
    }

    /// A placeholder whose underline colour encodes placement id 0 resolves
    /// to the image's virtual placement even when that one was registered
    /// with `p=5`.
    #[test]
    fn a_placeholder_with_placement_id_zero_matches_a_named_virtual_placement() {
        let (mut handler, _rx) = kitty_handler();
        transmit_virtual_42(&mut handler, 5);
        let registered = handler
            .buffer()
            .virtual_placement_for(42, 5)
            .expect("p=5 registered")
            .instance
            .get();

        handler.set_format(format_for_placeholder(42, 0));
        handler.handle_data(&placeholder_with_row_col(0, 0));

        assert_eq!(first_cell_instance(&handler), Some(registered));
    }

    /// A non-zero placement id on a placeholder names exactly that virtual
    /// placement: with only `(id, 0)` registered there is nothing to match,
    /// so the placeholder draws nothing.
    #[test]
    fn a_placeholder_with_a_non_zero_placement_id_does_not_fall_back_to_the_unnamed_one() {
        let (mut handler, _rx) = kitty_handler();
        transmit_virtual_42(&mut handler, 0);

        handler.set_format(format_for_placeholder(42, 7));
        handler.handle_data(&placeholder_with_row_col(0, 0));

        assert!(
            placeholder_cell(&handler, (0, 0)).is_none(),
            "no virtual placement 7 exists, so nothing is drawn"
        );
        assert_eq!(
            cell_text(&handler, (0, 0)),
            placeholder_text(&[0, 0]),
            "the placeholder is still text"
        );
        assert_eq!(
            handler.buffer().cursor().pos.x,
            1,
            "the cell still advances the cursor"
        );
    }

    /// A non-zero placement id picks its own virtual placement out of
    /// several of the same image, newer or not.
    #[test]
    fn a_placeholder_with_a_non_zero_placement_id_matches_exactly() {
        let (mut handler, _rx) = kitty_handler();
        transmit_virtual_42(&mut handler, 5);
        put_virtual_42(&mut handler, 6);
        let five = handler
            .buffer()
            .virtual_placement_for(42, 5)
            .expect("p=5 registered")
            .instance
            .get();

        handler.set_format(format_for_placeholder(42, 5));
        handler.handle_data(&placeholder_with_row_col(0, 0));

        assert_eq!(first_cell_instance(&handler), Some(five));
    }

    /// Placement id 0 takes the image's most recently registered virtual
    /// placement, whether it is named or unnamed.
    #[test]
    fn a_placeholder_with_placement_id_zero_picks_the_newest_virtual_placement() {
        let (mut handler, _rx) = kitty_handler();
        transmit_virtual_42(&mut handler, 5);
        put_virtual_42(&mut handler, 0);
        let unnamed = handler
            .buffer()
            .virtual_placement_for(42, 0)
            .expect("two registered")
            .instance
            .get();
        let five = handler
            .buffer()
            .virtual_placement_for(42, 5)
            .expect("p=5 registered")
            .instance
            .get();
        assert_ne!(unnamed, five);

        handler.set_format(format_for_placeholder(42, 0));
        handler.handle_data(&placeholder_with_row_col(0, 0));
        assert_eq!(
            first_cell_instance(&handler),
            Some(unnamed),
            "the unnamed placement is newer"
        );

        // Re-registering the older named placement replaces it in place and
        // keeps its instance, so it does not become the newest created.
        put_virtual_42(&mut handler, 5);
        handler.handle_data(&placeholder_with_row_col(0, 1));
        let second = placeholder_cell(&handler, (0, 1))
            .expect("second placeholder resolves")
            .placement_instance;
        assert_eq!(second, unnamed);
    }

    // -----------------------------------------------------------------------
    // Kitty relative placement tests
    // -----------------------------------------------------------------------

    /// Helper: build a bare `a=p` (Put) command with the given control data
    /// overrides layered onto sensible defaults for relative-placement
    /// tests.
    fn kitty_put_cmd(control: &KittyControlData) -> KittyGraphicsCommand {
        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                ..control.clone()
            },
            payload: Vec::new(),
        }
    }

    /// Helper: transmit (store only, `a=t`) a 2x2 RGBA image with the given
    /// id, without displaying it.
    fn transmit_only(handler: &mut TerminalHandler, image_id: u32) {
        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        cmd.control.image_id = Some(image_id);
        handler.handle_kitty_graphics(cmd);
    }

    /// Read the next PTY response and return it as a `String`, panicking if
    /// none is available or it isn't a `PtyWrite::Write`.
    fn recv_response(rx: &crossbeam_channel::Receiver<PtyWrite>) -> String {
        match rx.try_recv().expect("expected a PTY response") {
            PtyWrite::Write(bytes) => String::from_utf8(bytes).expect("valid UTF-8 response"),
            resize @ (PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize) => {
                panic!("expected PtyWrite::Write, got {resize:?}")
            }
        }
    }

    /// Count the stored placements of `image_id` named `placement_id`
    /// (narrowing tests). A kitty placement stamps no cell, so this asks the
    /// store.
    fn count_placement_with_id(
        handler: &TerminalHandler,
        image_id: u64,
        placement_id: u32,
    ) -> usize {
        handler
            .buffer()
            .placements()
            .iter()
            .filter(|p| p.key.image_id == image_id && p.key.placement_id == placement_id)
            .count()
    }

    /// The placement of the active screen that covers the cell at retained
    /// row index `row` and column `col`, after its clip. A kitty placement
    /// stamps no cell, so "is there an image at this cell" is asked of the
    /// store.
    fn placement_covering(
        handler: &TerminalHandler,
        row: usize,
        col: usize,
    ) -> Option<ResolvedPlacement> {
        let buffer = handler.buffer();
        buffer.resolved_placements().iter().copied().find(|p| {
            let first = usize::try_from(p.clip.top).unwrap_or(usize::MAX);
            let end =
                usize::try_from(p.size.rows.saturating_sub(p.clip.bottom)).unwrap_or(usize::MAX);
            let rows_hit = (first..end).any(|offset| {
                buffer.row_index_of(p.origin_row.saturating_add(offset)) == Some(row)
            });
            let col = i64::try_from(col).unwrap_or(i64::MAX);
            let cols_hit =
                p.origin_col <= col && col < p.origin_col.saturating_add(i64::from(p.size.cols));
            rows_hit && cols_hit
        })
    }

    /// Whether the active screen's store holds any placement.
    fn has_any_placement(handler: &TerminalHandler) -> bool {
        !handler.buffer().placements().is_empty()
    }

    /// The first placement of `image_id` in the active screen's store.
    fn stored_placement(handler: &TerminalHandler, image_id: u64) -> Option<Placement> {
        handler
            .buffer()
            .placements()
            .iter()
            .find(|placement| placement.key.image_id == image_id)
            .copied()
    }

    /// The first placement of `image_id` with its anchors followed.
    fn resolved_placement(handler: &TerminalHandler, image_id: u64) -> Option<ResolvedPlacement> {
        handler
            .buffer()
            .resolved_placements()
            .iter()
            .find(|placement| placement.image_id == image_id)
            .copied()
    }

    /// The origin of an absolutely anchored placement.
    fn absolute_origin(placement: &Placement) -> (RowNumber, usize) {
        match placement.anchor {
            PlacementAnchor::Absolute {
                origin_row,
                origin_col,
            } => (
                origin_row,
                usize::try_from(origin_col).expect("a column fits usize"),
            ),
            other @ (PlacementAnchor::RelativeToPlacement { .. }
            | PlacementAnchor::RelativeToVirtual { .. }) => {
                panic!("expected an absolute anchor, got {other:?}")
            }
        }
    }

    /// The origin of a resolved placement, as a row number and a column.
    fn resolved_origin(placement: &ResolvedPlacement) -> (RowNumber, usize) {
        (
            placement.origin_row,
            usize::try_from(placement.origin_col).expect("a resolved column is not negative"),
        )
    }

    #[test]
    fn kitty_plain_put_is_stored_with_the_stamped_origin() {
        let (mut handler, _rx) = kitty_handler();
        handler.buffer_mut().set_cursor_pos(Some(3), Some(5));

        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd);

        let placement = stored_placement(&handler, 42).expect("a stored placement for image 42");
        assert_eq!(absolute_origin(&placement), (RowNumber::new(5), 3));
    }

    /// Two `a=p`/`a=T` puts of the SAME image with `p=0`/unspecified are
    /// MULTIPLE COEXISTING placements per the kitty spec:
    /// both sets of cells must remain on screen, each stamped with its
    /// OWN, distinct `placement_instance` id (so the renderer buckets them
    /// as two separate quads instead of merging into one).
    #[test]
    fn kitty_two_displays_same_image_p_unspecified_coexist_with_distinct_instances() {
        let (mut handler, rx) = kitty_handler();

        // First display at (col=0, row=0). `kitty_rgba_2x2_cmd`'s 2x2px
        // image resolves to a 1x1 CELL footprint at the default 8x16px
        // cell size, so only the origin cell itself carries the placement.
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));
        let cmd1 = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd1);
        let _ = recv_response(&rx);

        // Second, independent display of the SAME image id=42 at a
        // DIFFERENT screen position (col=3, row=5), still `p=0`/unspecified.
        handler.buffer_mut().set_cursor_pos(Some(3), Some(5));
        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);
        let _ = recv_response(&rx);

        let instance_at = |row: usize, col: usize| {
            placement_covering(&handler, row, col).map(|p| p.instance.get())
        };

        let first_instance = instance_at(0, 0).expect("first placement cell should have image");
        let second_instance = instance_at(5, 3).expect("second placement cell should have image");

        assert_ne!(
            first_instance, second_instance,
            "two independent p=0 placements of the same image must get \
             distinct placement_instance ids so they don't merge in the renderer"
        );
        // BOTH placements' cells must still be present — coexistence, not
        // replacement.
        assert!(instance_at(0, 0).is_some());
        assert!(instance_at(5, 3).is_some());
    }

    /// A second `a=p`/`a=T` put with the SAME NON-ZERO `placement_id`
    /// REPLACES the first placement (kitty spec): the old
    /// placement's cells must be cleared, leaving only the new placement's
    /// cells (at its own screen position) on screen.
    #[test]
    fn kitty_second_put_same_nonzero_placement_id_replaces_first() {
        let (mut handler, rx) = kitty_handler();

        // First put: image id=42, p=5, at (col=0, row=0).
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));
        let mut cmd1 = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd1.control.placement_id = Some(5);
        handler.handle_kitty_graphics(cmd1);
        let _ = recv_response(&rx);

        let has_image_at =
            |h: &TerminalHandler, row: usize, col: usize| placement_covering(h, row, col).is_some();
        assert!(
            has_image_at(&handler, 0, 0),
            "first put's cell should exist before replace"
        );

        // Second put: SAME image id=42, SAME p=5, but at a DIFFERENT
        // screen position (col=3, row=5) — this must REPLACE, clearing
        // the first put's cells.
        handler.buffer_mut().set_cursor_pos(Some(3), Some(5));
        let mut cmd2 = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd2.control.placement_id = Some(5);
        handler.handle_kitty_graphics(cmd2);
        let _ = recv_response(&rx);

        assert!(
            !has_image_at(&handler, 0, 0),
            "REPLACE must clear the old placement's cells"
        );
        assert!(
            has_image_at(&handler, 5, 3),
            "the new placement's cells must be present"
        );

        // Exactly one stored placement for (42, 5), at the NEW origin.
        assert_eq!(handler.buffer().placements().len(), 1);
        let placement = stored_placement(&handler, 42).expect("a stored placement for (42, 5)");
        assert_eq!(placement.key.placement_id, 5);
        assert_eq!(absolute_origin(&placement), (RowNumber::new(5), 3));
    }

    #[test]
    fn kitty_relative_placement_with_real_parent_resolves_at_offset() {
        let (mut handler, rx) = kitty_handler();
        handler.buffer_mut().set_cursor_pos(Some(3), Some(5));

        // Parent image A (id=42), displayed at (row=5, col=3). Override the
        // display size to 10x5 cells so the buffer grows enough rows for
        // the relative child's V=1 offset to land inside existing bounds
        // (the buffer starts with a single row and grows only as far as
        // whatever is placed into it).
        let mut cmd_a = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd_a.control.display_cols = Some(5);
        cmd_a.control.display_rows = Some(10);
        handler.handle_kitty_graphics(cmd_a);
        let _ = recv_response(&rx); // A's OK response.
        let parent = stored_placement(&handler, 42).expect("parent A stored");
        let (parent_row, parent_col) = absolute_origin(&parent);

        // Child image B (id=99), transmitted but not displayed yet.
        transmit_only(&mut handler, 99);
        let _ = recv_response(&rx); // B's transmit-only OK response.

        // Put B relative to A: H=2, V=1.
        let put_cmd = kitty_put_cmd(&KittyControlData {
            image_id: Some(99),
            parent_image_id: Some(42),
            h_offset: Some(2),
            v_offset: Some(1),
            ..KittyControlData::default()
        });
        handler.handle_kitty_graphics(put_cmd);

        let response = recv_response(&rx);
        assert!(
            !response.contains("ENOPARENT")
                && !response.contains("EINVAL")
                && !response.contains("ECYCLE")
                && !response.contains("ETOODEEP"),
            "expected success response, got: {response}"
        );

        let stored = stored_placement(&handler, 99).expect("child B stored");
        assert_eq!(
            stored.anchor,
            PlacementAnchor::RelativeToPlacement {
                parent: parent.instance,
                h: 2,
                v: 1,
            },
            "the child is stored relative to its parent, not at a fixed cell"
        );
        let child = resolved_placement(&handler, 99).expect("child B resolves");
        assert_eq!(
            resolved_origin(&child),
            (parent_row.offset(1), parent_col + 2)
        );
    }

    /// Regression test: the stored placement's origin must be the TRUE
    /// stamped origin, not the cursor row/col read *before* calling
    /// `Buffer::place_image`. But
    /// `Buffer::place_image` may call `enforce_scrollback_limit` internally,
    /// which drains rows from the top of the buffer and shifts the image's
    /// TRUE stamped origin upward by the drained row count. Small,
    /// fresh-buffer unit tests never exercise this because they never fill
    /// scrollback — it only bites in a live session with real scrollback
    /// history. This test forces a drain to happen *during* the same
    /// `place_image` call that stamps a real placement, and asserts the
    /// stored placement's origin row matches the row where the
    /// image's cells were *actually* stamped (ground truth), not the stale
    /// pre-call cursor row.
    ///
    /// The expected-origin arithmetic accounts for a second effect: whenever
    /// placing an image forces a scrollback drain, the
    /// post-drain cursor target always lands exactly one row past the
    /// image's new last row — i.e. exactly at the trimmed buffer's tail —
    /// so `place_image`'s "append a blank row below the image" step always
    /// finds no such row, appends one, and that freshly appended row is
    /// itself immediately drained by exactly one more row. See the
    /// two-stage derivation inline below (this is not a coincidence of
    /// this test's specific numbers — `origin_row` in this
    /// drain-triggering regime always works out to
    /// `max_rows - display_rows - 1`, independent of the starting cursor
    /// row, which is exactly why the origin row computed from the stale
    /// cursor and the true `origin_row` differ by a fixed amount rather than
    /// by however many rows `grow_buffer_rows` happened to produce).
    #[test]
    fn kitty_stored_placement_origin_survives_scrollback_drain() {
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 24).with_scrollback_limit(3);
        handler.set_write_tx(tx);
        // max_rows = height(24) + scrollback_limit(3) = 27.

        // Grow the buffer to 20 rows (below max_rows — no drain yet),
        // leaving the cursor at the last row (19), analogous to a
        // long-running session that has accumulated some scrollback.
        // `grow_buffer_rows` drives plain line feeds (not `place_image`),
        // so this setup's row-count/cursor contract is independent of
        // `place_image`'s own cursor-placement behavior.
        grow_buffer_rows(&mut handler, 20);
        assert_eq!(handler.buffer().rows().len(), 20);
        assert_eq!(handler.buffer().cursor().pos.y, 19);
        let stale_cursor_row = handler.buffer().cursor().pos.y;

        // Place a real (cell-stamped) image tall enough that stamping it
        // grows the buffer well past max_rows (27), forcing
        // `enforce_scrollback_limit` to drain rows from the top *during*
        // this same `place_image` call.
        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd.control.image_id = Some(77);
        cmd.control.display_cols = Some(1);
        cmd.control.display_rows = Some(15);
        handler.handle_kitty_graphics(cmd);

        let placement = stored_placement(&handler, 77).expect("a stored placement for image 77");
        let (placement_origin_row, placement_origin_col) = absolute_origin(&placement);

        // Stage 1: stamping the image grows the buffer to
        // stale_cursor_row(19) + display_rows(15) = 34 rows, then
        // `enforce_scrollback_limit` drains it back to max_rows(27):
        // first_drain = 34 - 27 = 7.
        let rows_after_stamp = stale_cursor_row + 15; // 19 + 15 = 34
        let first_drain = rows_after_stamp - 27; // 34 - 27 = 7
        let row_after_first_drain = stale_cursor_row - first_drain; // 19 - 7 = 12

        // Stage 2: the post-first-drain cursor target
        // (row_after_first_drain + display_rows = 12 + 15 = 27) lands
        // exactly at max_rows(27) — one past the image's now-last row —
        // so `place_image` appends a fresh row there and immediately
        // drains it again by exactly 1.
        let second_drain = 1;
        let expected_origin_row = row_after_first_drain - second_drain; // 12 - 1 = 11
        let expected_drained_total = first_drain + second_drain; // 8

        assert_ne!(
            expected_origin_row, stale_cursor_row,
            "test setup must actually force a drain, or it can't distinguish \
             the fix from the bug"
        );
        // The recorded origin is a stable row NUMBER. It was
        // taken at the pre-drain cursor row (row 19, base 0) and, being
        // stable, still names the image's top row; that row's retained index
        // after the drains is what this test compares.
        assert_eq!(
            placement_origin_row,
            RowNumber::new(19),
            "origin_row must be the number of the row the image was stamped on"
        );
        assert_eq!(
            handler.buffer().row_index_of(placement_origin_row),
            Some(expected_origin_row),
            "origin_row must resolve to the post-drain stamped row, not \
             the stale pre-call cursor row"
        );
        assert_eq!(
            stale_cursor_row - expected_drained_total,
            expected_origin_row,
            "sanity: origin_row = stale_cursor_row - total rows drained \
             across both drain stages"
        );
        assert_eq!(placement_origin_col, 0);

        // Ground truth: the placement covers the recorded origin cell.
        let origin_index = handler
            .buffer()
            .row_index_of(placement_origin_row)
            .expect("origin row is retained");
        assert_eq!(
            placement_covering(&handler, origin_index, placement_origin_col).map(|p| p.image_id),
            Some(77),
            "expected the placement to cover the recorded origin_row/origin_col"
        );
    }

    /// A recorded placement origin is a stable row NUMBER, so it
    /// keeps naming the image's row when LATER output evicts rows above it
    /// (the old physical origin drifted onto a different row).
    #[test]
    fn kitty_stored_placement_stays_attached_to_its_row_across_eviction() {
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 24).with_scrollback_limit(3);
        handler.set_write_tx(tx);

        grow_buffer_rows(&mut handler, 10);
        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd.control.image_id = Some(61);
        cmd.control.display_cols = Some(1);
        cmd.control.display_rows = Some(1);
        handler.handle_kitty_graphics(cmd);
        let (placement_row, placement_col) =
            absolute_origin(&stored_placement(&handler, 61).expect("a stored placement"));
        let index_at_placement = handler
            .buffer()
            .row_index_of(placement_row)
            .expect("origin row is retained at placement time");

        // Later output evicts rows above the image (max 27 rows retained).
        grow_buffer_rows(&mut handler, 20);
        assert!(
            handler.buffer().row_base() > RowNumber::ZERO,
            "setup must evict rows"
        );

        let placement_after = stored_placement(&handler, 61).expect("placement still stored");
        assert_eq!(
            absolute_origin(&placement_after).0,
            placement_row,
            "eviction must not rewrite the recorded origin"
        );
        let index_now = handler
            .buffer()
            .row_index_of(placement_row)
            .expect("the image's row is still retained");
        assert!(index_now < index_at_placement, "eviction shifted the index");
        assert_eq!(
            placement_covering(&handler, index_now, placement_col).map(|p| p.image_id),
            Some(61),
            "the recorded origin must still name the row holding the image"
        );
    }

    /// A relative placement made AFTER eviction resolves its
    /// parent's row through the stable number, not through a drifted index.
    #[test]
    fn kitty_relative_child_lands_below_its_parent_after_eviction() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 24).with_scrollback_limit(3);
        handler.set_write_tx(tx);

        grow_buffer_rows(&mut handler, 10);
        let mut cmd_a = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd_a.control.image_id = Some(62);
        cmd_a.control.display_cols = Some(2);
        cmd_a.control.display_rows = Some(3);
        handler.handle_kitty_graphics(cmd_a);
        let _ = recv_response(&rx);
        let parent = stored_placement(&handler, 62).expect("parent stored");
        let (parent_row, _) = absolute_origin(&parent);

        grow_buffer_rows(&mut handler, 20);
        assert!(
            handler.buffer().row_base() > RowNumber::ZERO,
            "setup must evict rows"
        );

        transmit_only(&mut handler, 63);
        let _ = recv_response(&rx);
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(63),
            parent_image_id: Some(62),
            h_offset: Some(0),
            v_offset: Some(1),
            ..KittyControlData::default()
        }));
        let _ = recv_response(&rx);

        let child = resolved_placement(&handler, 63).expect("child resolves");
        assert_eq!(child.origin_row, parent_row.offset(1));
        let child_index = handler
            .buffer()
            .row_index_of(child.origin_row)
            .expect("child's row is retained");
        let parent_index = handler
            .buffer()
            .row_index_of(parent_row)
            .expect("parent's row is retained");
        assert_eq!(
            child_index,
            parent_index + 1,
            "one row below the parent's origin"
        );
    }

    #[test]
    fn image_data_disposition_follows_the_protocol_flag() {
        assert_eq!(
            ImageDataDisposition::from(false),
            ImageDataDisposition::Keep
        );
        assert_eq!(ImageDataDisposition::from(true), ImageDataDisposition::Free);
        assert!(!ImageDataDisposition::Keep.frees_data());
        assert!(ImageDataDisposition::Free.frees_data());
    }

    /// Place a 1x1 image with `image_id` at the cursor and return the
    /// response-draining receiver the handler is wired to.
    fn place_at_cursor(
        handler: &mut TerminalHandler,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
        image_id: u32,
    ) {
        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd.control.image_id = Some(image_id);
        cmd.control.display_cols = Some(1);
        cmd.control.display_rows = Some(1);
        handler.handle_kitty_graphics(cmd);
        let _ = recv_response(rx);
    }

    /// Place a relative child of `parent` at vertical offset `v` and return
    /// the APC response.
    fn place_relative_child(
        handler: &mut TerminalHandler,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
        child: u32,
        parent: u32,
        v: i32,
    ) -> String {
        place_relative_child_at(handler, rx, child, parent, (0, v))
    }

    /// Place a relative child of `parent` at offset `(h, v)` and return the
    /// APC response.
    fn place_relative_child_at(
        handler: &mut TerminalHandler,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
        child: u32,
        parent: u32,
        (h, v): (i32, i32),
    ) -> String {
        transmit_only(handler, child);
        let _ = recv_response(rx);
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(child),
            parent_image_id: Some(parent),
            h_offset: Some(h),
            v_offset: Some(v),
            ..KittyControlData::default()
        }));
        recv_response(rx)
    }

    /// Whether some placement of the active screen shows image `image_id`
    /// at a position it resolves to.
    fn any_placement_shows_image(handler: &TerminalHandler, image_id: u64) -> bool {
        handler
            .buffer()
            .resolved_placements()
            .iter()
            .any(|p| p.image_id == image_id)
    }

    /// A negative `V=` that carries the child above row 0 used to
    /// saturate onto row 0. It has no row to land on: accepted and stored (it
    /// still goes with its parent), but it resolves to nothing and shows
    /// nothing.
    #[test]
    fn kitty_relative_child_above_row_zero_is_not_clamped_onto_row_zero() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 24);
        handler.set_write_tx(tx);

        // Parent on the very first row of a fresh primary buffer (number 0).
        place_at_cursor(&mut handler, &rx, 70);
        let parent = stored_placement(&handler, 70).expect("parent stored");
        assert_eq!(
            absolute_origin(&parent).0,
            RowNumber::ZERO,
            "setup: parent on row 0"
        );

        let response = place_relative_child(&mut handler, &rx, 71, 70, -1);
        assert!(
            response.contains("OK"),
            "the placement is accepted, got {response:?}"
        );
        assert!(
            stored_placement(&handler, 71).is_some(),
            "the child is stored so it can follow its parent"
        );
        assert!(
            resolved_placement(&handler, 71).is_none(),
            "no row exists above row 0, so it resolves to nothing"
        );
        assert!(
            !any_placement_shows_image(&handler, 71),
            "and nothing is shown on row 0 (or anywhere)"
        );
    }

    /// The boundary: `V=-1` from row 1 lands exactly on row 0.
    #[test]
    fn kitty_relative_child_landing_exactly_on_row_zero_resolves() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 24);
        handler.set_write_tx(tx);

        handler.handle_newline();
        handler.handle_carriage_return();
        place_at_cursor(&mut handler, &rx, 72);
        assert_eq!(
            absolute_origin(&stored_placement(&handler, 72).expect("parent stored")).0,
            RowNumber::new(1)
        );

        let _ = place_relative_child(&mut handler, &rx, 73, 72, -1);
        let child = resolved_placement(&handler, 73).expect("child resolves");
        assert_eq!(child.origin_row, RowNumber::ZERO);
        assert_eq!(
            placement_covering(&handler, 0, 0).map(|p| p.image_id),
            Some(73)
        );
    }

    /// The alternate screen's rows are numbered from `1 << 63`; an offset past
    /// the first alternate row must not saturate into (or across to) the
    /// primary namespace.
    #[test]
    fn kitty_relative_child_above_the_first_alternate_row_does_not_resolve() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 24);
        handler.set_write_tx(tx);

        handler.handle_alternate_screen(AltScreenMode::SaveClear1049, AltScreenAction::Enter);
        place_at_cursor(&mut handler, &rx, 74);
        let (parent_row, _) = absolute_origin(&stored_placement(&handler, 74).expect("stored"));
        // Entering clears the alternate screen into a fresh store, so the
        // first alternate row is the store's base, not `ALTERNATE_BASE`.
        assert_eq!(parent_row, handler.buffer().row_base());
        assert!(parent_row.is_alternate());

        // The clear on entry issued 24 rows (numbers `ALTERNATE_BASE..+24`)
        // ahead of the store, so the parent's offset must reach 25 rows up to
        // cross out of the alternate namespace.
        let response = place_relative_child(&mut handler, &rx, 75, 74, -25);
        assert!(response.contains("OK"), "accepted, got {response:?}");
        assert!(
            resolved_placement(&handler, 75).is_none(),
            "an origin saturated to the last primary number would alias a primary row"
        );
        assert!(!any_placement_shows_image(&handler, 75));
    }

    /// Re-putting a named child at a position that holds no row replaces it in
    /// place: it shows nowhere any more, and one placement remains.
    #[test]
    fn kitty_relative_reput_to_an_unrepresentable_position_shows_nothing() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 24);
        handler.set_write_tx(tx);

        handler.handle_newline();
        handler.handle_carriage_return();
        place_at_cursor(&mut handler, &rx, 76);
        transmit_only(&mut handler, 77);
        let _ = recv_response(&rx);
        let put = |v: i32| {
            kitty_put_cmd(&KittyControlData {
                image_id: Some(77),
                placement_id: Some(1),
                parent_image_id: Some(76),
                v_offset: Some(v),
                ..KittyControlData::default()
            })
        };
        handler.handle_kitty_graphics(put(0));
        let _ = recv_response(&rx);
        assert!(any_placement_shows_image(&handler, 77), "setup: shown");
        let instance = stored_placement(&handler, 77).expect("stored").instance;

        handler.handle_kitty_graphics(put(-5));
        let _ = recv_response(&rx);

        assert!(
            !any_placement_shows_image(&handler, 77),
            "the old position is replaced and the new one shows nothing"
        );
        let kept = stored_placement(&handler, 77).expect("still stored");
        assert_eq!(kept.instance, instance, "replaced in place");
        assert_eq!(
            handler
                .buffer()
                .placements()
                .iter()
                .filter(|p| p.key.image_id == 77)
                .count(),
            1
        );
        assert!(resolved_placement(&handler, 77).is_none());
    }

    // ── Pruning placements whose origin was evicted ────────────

    /// Drive `lines` newline outputs through the batch entry point, the way a
    /// PTY read does.
    fn push_newlines(handler: &mut TerminalHandler, lines: usize) {
        let outputs =
            vec![freminal_common::buffer_states::terminal_output::TerminalOutput::Newline; lines];
        handler.process_outputs(&outputs);
    }

    #[test]
    fn placements_with_evicted_origins_leave_the_store() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 4).with_scrollback_limit(3);
        handler.set_write_tx(tx);

        place_at_cursor(&mut handler, &rx, 80);
        let (origin, _) = absolute_origin(&stored_placement(&handler, 80).expect("stored"));

        // A batch that scrolls but does not reach the origin keeps the entry.
        push_newlines(&mut handler, 3);
        assert!(
            handler.buffer().row_base() <= origin,
            "setup: origin still retained"
        );
        assert!(stored_placement(&handler, 80).is_some());

        // Enough further output evicts the origin row.
        push_newlines(&mut handler, 20);
        assert!(
            handler.buffer().row_base() > origin,
            "setup: origin evicted"
        );
        assert!(
            stored_placement(&handler, 80).is_none(),
            "an evicted origin must not stay in the store forever"
        );
    }

    #[test]
    fn eviction_keeps_placements_that_are_still_retained() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 4).with_scrollback_limit(3);
        handler.set_write_tx(tx);

        place_at_cursor(&mut handler, &rx, 81);
        push_newlines(&mut handler, 20);
        // Placed late: its origin is inside the retained window.
        place_at_cursor(&mut handler, &rx, 82);
        push_newlines(&mut handler, 1);
        let (late, _) = absolute_origin(&stored_placement(&handler, 82).expect("stored"));
        assert!(handler.buffer().row_base() <= late);

        assert!(stored_placement(&handler, 81).is_none());
        assert!(stored_placement(&handler, 82).is_some());
    }

    /// A child of a virtual parent has no row of its own to evict: it is
    /// positioned from the parent's placeholder cells, so evicting row 0 must
    /// not delete it.
    #[test]
    fn eviction_keeps_children_of_virtual_parents() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 4).with_scrollback_limit(3);
        handler.set_write_tx(tx);

        // A virtual parent, then a relative child against it.
        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd.control.image_id = Some(90);
        cmd.control.placement_id = Some(1);
        cmd.control.unicode_placeholder = true;
        cmd.control.display_cols = Some(2);
        cmd.control.display_rows = Some(2);
        handler.handle_kitty_graphics(cmd);
        let _ = recv_response(&rx);
        assert!(handler.buffer().virtual_placement_for(90, 1).is_some());
        transmit_only(&mut handler, 91);
        let _ = recv_response(&rx);
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(91),
            parent_image_id: Some(90),
            parent_placement_id: Some(1),
            v_offset: Some(1),
            ..KittyControlData::default()
        }));
        let _ = recv_response(&rx);
        let child = stored_placement(&handler, 91).expect("stored");
        assert!(
            matches!(child.anchor, PlacementAnchor::RelativeToVirtual { .. }),
            "setup: anchored on the virtual placement"
        );

        push_newlines(&mut handler, 30);
        assert!(handler.buffer().row_base() > RowNumber::ZERO);
        assert!(
            stored_placement(&handler, 91).is_some(),
            "a virtual-parent child must survive eviction of row 0"
        );
    }

    /// A width-changing reflow renumbers every row; the buffer carries the
    /// placement origins through its `ReflowRemap`.
    #[test]
    fn kitty_placement_follows_its_image_through_reflow() {
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(40, 6);
        handler.set_write_tx(tx);

        // A long line that re-wraps at the new width, so the rows below it
        // change index.
        handler.handle_data(&[b'x'; 70]);
        handler.handle_newline();
        handler.handle_carriage_return();
        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd.control.image_id = Some(64);
        cmd.control.display_cols = Some(1);
        cmd.control.display_rows = Some(1);
        handler.handle_kitty_graphics(cmd);
        let (before_row, _) = absolute_origin(&stored_placement(&handler, 64).expect("stored"));

        handler.handle_resize(20, 6, 0, 0);

        assert!(
            handler.buffer().row_index_of(before_row).is_none(),
            "reflow renumbers rows, so the old number no longer resolves"
        );
        let after = stored_placement(&handler, 64).expect("placement still stored");
        let (after_row, after_col) = absolute_origin(&after);
        assert_ne!(after_row, before_row, "origin was remapped");
        let index = handler
            .buffer()
            .row_index_of(after_row)
            .expect("the remapped origin resolves to a retained row");
        assert_eq!(
            placement_covering(&handler, index, after_col).map(|p| p.image_id),
            Some(64),
            "the remapped origin must name the row now holding the image"
        );
        assert!(
            handler.buffer_mut().take_reflow_remap().is_none(),
            "the handler consumed the buffer's pending remap"
        );
    }

    // ── Placement maps are per screen ───────────────────────────────────────

    /// Place a 1x1 real image `id` at the cursor of the active screen.
    fn place_real(handler: &mut TerminalHandler, id: u32) {
        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd.control.image_id = Some(id);
        cmd.control.display_cols = Some(1);
        cmd.control.display_rows = Some(1);
        handler.handle_kitty_graphics(cmd);
    }

    /// Whether the active screen's visible window lists a placement of image `id`
    /// or a placeholder run that shows it.
    fn visible_shows_image(handler: &TerminalHandler, id: u64) -> bool {
        handler
            .buffer()
            .placements_in_window(0, 0)
            .iter()
            .any(|p| p.image_id == id)
            || placeholder_runs(handler)
                .iter()
                .any(|run| run.image_id == id)
    }

    fn delete_all_cmd() -> KittyGraphicsCommand {
        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::All),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        }
    }

    /// Alternate-screen placements persist across a `?47` leave and re-entry,
    /// and are never visible on the primary screen in between.
    #[test]
    fn alternate_placements_persist_across_47_leave_and_enter() {
        let (mut handler, _rx) = kitty_handler();
        place_real(&mut handler, 65);

        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        place_real(&mut handler, 66);
        assert!(
            absolute_origin(&stored_placement(&handler, 66).expect("stored"))
                .0
                .is_alternate()
        );

        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Leave);
        assert!(stored_placement(&handler, 65).is_some());
        assert!(stored_placement(&handler, 66).is_none());
        assert!(!visible_shows_image(&handler, 66));

        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        assert!(stored_placement(&handler, 66).is_some());
        assert!(stored_placement(&handler, 65).is_none());
        assert!(any_placement_shows_image(&handler, 66));
        assert!(visible_shows_image(&handler, 66));

        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Leave);
        assert!(
            stored_placement(&handler, 65).is_some(),
            "the primary's placement was parked, not lost"
        );
    }

    /// `?1049` enter blanks the alternate screen, so it drops the placements
    /// (real and virtual) recorded against it; the primary's are untouched.
    #[test]
    fn entering_1049_clears_the_alternate_placements() {
        let (mut handler, _rx) = kitty_handler();
        place_real(&mut handler, 65);

        handler.handle_alternate_screen(AltScreenMode::SaveClear1049, AltScreenAction::Enter);
        place_real(&mut handler, 66);
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        assert!(stored_placement(&handler, 66).is_some());
        assert!(handler.buffer().virtual_placement_for(42, 0).is_some());

        handler.handle_alternate_screen(AltScreenMode::SaveClear1049, AltScreenAction::Leave);
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        assert!(
            stored_placement(&handler, 66).is_some(),
            "leaving does not clear the parked alternate screen"
        );
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Leave);

        handler.handle_alternate_screen(AltScreenMode::SaveClear1049, AltScreenAction::Enter);
        assert!(handler.buffer().placements().is_empty());
        assert!(!handler.buffer().has_virtual_placements());
        assert!(!any_placement_shows_image(&handler, 66));
        handler.handle_alternate_screen(AltScreenMode::SaveClear1049, AltScreenAction::Leave);
        assert!(stored_placement(&handler, 65).is_some());
    }

    /// `?1047` leave clears the alternate screen, and with it the placements.
    #[test]
    fn leaving_1047_clears_the_alternate_placements() {
        let (mut handler, _rx) = kitty_handler();
        place_real(&mut handler, 65);

        handler.handle_alternate_screen(AltScreenMode::Clearing1047, AltScreenAction::Enter);
        place_real(&mut handler, 66);
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.handle_alternate_screen(AltScreenMode::Clearing1047, AltScreenAction::Leave);

        assert!(
            handler
                .buffer()
                .virtual_placement_on_screen(BufferType::Alternate, 42, 0)
                .is_none()
        );
        assert!(stored_placement(&handler, 65).is_some());

        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        assert!(handler.buffer().placements().is_empty());
        assert!(!visible_shows_image(&handler, 66));
    }

    /// RIS clears the placement stores of both screens, parked or not.
    #[test]
    fn full_reset_clears_the_placements_of_both_screens() {
        let (mut handler, _rx) = kitty_handler();
        place_real(&mut handler, 65);
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        place_real(&mut handler, 66);
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Leave);

        handler.full_reset();

        assert!(handler.buffer().placements().is_empty());
        for screen in [BufferType::Primary, BufferType::Alternate] {
            assert!(
                handler
                    .buffer()
                    .virtual_placement_on_screen(screen, 42, 0)
                    .is_none()
            );
        }
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        assert!(handler.buffer().placements().is_empty());
    }

    /// A `?1047` leave while already on the primary screen is a no-op, so it
    /// must not clear a parked alternate screen's placements.
    #[test]
    fn leaving_1047_from_the_primary_keeps_the_parked_alternate_placements() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        place_real(&mut handler, 66);
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Leave);

        handler.handle_alternate_screen(AltScreenMode::Clearing1047, AltScreenAction::Leave);

        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        assert!(stored_placement(&handler, 66).is_some());
    }

    /// `d=a` acts on the active screen's placements only, in both directions.
    #[test]
    fn delete_all_on_the_alternate_leaves_primary_placements_alone() {
        let (mut handler, _rx) = kitty_handler();
        place_real(&mut handler, 65);
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());

        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        place_real(&mut handler, 66);
        handler.handle_kitty_graphics(delete_all_cmd());
        assert!(handler.buffer().placements().is_empty());
        assert!(!any_placement_shows_image(&handler, 66));

        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Leave);
        assert!(stored_placement(&handler, 65).is_some());
        assert!(handler.buffer().virtual_placement_for(42, 0).is_some());
        assert!(any_placement_shows_image(&handler, 65));
    }

    #[test]
    fn delete_all_on_the_primary_leaves_alternate_placements_alone() {
        let (mut handler, _rx) = kitty_handler();
        place_real(&mut handler, 65);
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        place_real(&mut handler, 66);
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Leave);

        handler.handle_kitty_graphics(delete_all_cmd());
        assert!(handler.buffer().placements().is_empty());

        assert!(
            handler
                .buffer()
                .virtual_placement_on_screen(BufferType::Alternate, 42, 0)
                .is_some()
        );
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        assert!(stored_placement(&handler, 66).is_some());
        assert!(any_placement_shows_image(&handler, 66));
    }

    /// A virtual placement made on the alternate screen is neither visible nor
    /// resolvable on the primary screen, and resolves again on re-entry.
    #[test]
    fn alternate_virtual_placement_is_not_resolvable_on_the_primary() {
        let (mut handler, _rx) = kitty_handler();
        handler.set_format(format_for_placeholder(42, 0));
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        handler.handle_kitty_graphics(kitty_virtual_2x2_cmd());
        assert!(handler.buffer().virtual_placement_for(42, 0).is_some());
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Leave);

        assert!(!handler.buffer().has_virtual_placements());
        handler.handle_data(&placeholder_with_row_col(0, 0));
        assert_eq!(
            cell_text(&handler, (0, 0)),
            placeholder_text(&[0, 0]),
            "a placeholder stays text"
        );
        assert!(
            placeholder_cell(&handler, (0, 0)).is_none(),
            "the primary has no virtual placement, so nothing is drawn"
        );
        assert!(!visible_shows_image(&handler, 42));

        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));
        handler.handle_data(&placeholder_with_row_col(0, 0));
        assert!(
            placeholder_cell(&handler, (0, 0)).is_some(),
            "the alternate screen's own virtual placement resolves"
        );
    }

    /// A width reflow of the primary screen leaves the parked alternate
    /// screen's placements (and their row numbers) untouched.
    #[test]
    fn reflow_on_the_primary_does_not_touch_parked_alternate_placements() {
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(40, 6);
        handler.set_write_tx(tx);
        handler.handle_data(&[b'x'; 70]);
        handler.handle_newline();
        handler.handle_carriage_return();
        place_real(&mut handler, 64);
        let (primary_before, _) = absolute_origin(&stored_placement(&handler, 64).expect("stored"));

        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        place_real(&mut handler, 66);
        let alt_before = absolute_origin(&stored_placement(&handler, 66).expect("stored"));
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Leave);

        handler.handle_resize(20, 6, 0, 0);

        let (primary_after, _) = absolute_origin(&stored_placement(&handler, 64).expect("stored"));
        assert_ne!(
            primary_after, primary_before,
            "the primary placement was remapped"
        );

        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        let alt_after = absolute_origin(&stored_placement(&handler, 66).expect("stored"));
        assert_eq!(
            alt_after, alt_before,
            "the alternate never reflows, so its placement keeps its row"
        );
        let index = handler
            .buffer()
            .row_index_of(alt_after.0)
            .expect("the parked alternate placement still resolves to a row");
        assert_eq!(
            placement_covering(&handler, index, alt_after.1).map(|p| p.image_id),
            Some(66)
        );
    }

    /// A resize while the alternate screen is active reflows the parked
    /// primary: its placements are remapped, not lost.
    #[test]
    fn resize_on_the_alternate_remaps_parked_primary_placements() {
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(40, 6);
        handler.set_write_tx(tx);
        handler.handle_data(&[b'x'; 70]);
        handler.handle_newline();
        handler.handle_carriage_return();
        place_real(&mut handler, 64);
        let (before, _) = absolute_origin(&stored_placement(&handler, 64).expect("stored"));

        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        handler.handle_resize(20, 6, 0, 0);
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Leave);

        let (after_row, after_col) =
            absolute_origin(&stored_placement(&handler, 64).expect("stored"));
        assert_ne!(after_row, before, "origin was remapped");
        let index = handler
            .buffer()
            .row_index_of(after_row)
            .expect("the remapped origin resolves to a retained row");
        assert_eq!(
            placement_covering(&handler, index, after_col).map(|p| p.image_id),
            Some(64),
            "the remapped origin names the row now holding the image"
        );
    }

    /// Shrinking the height while the primary is active drops a parked
    /// alternate placement whose row the resize evicted from the parked store.
    #[test]
    fn shrinking_height_prunes_parked_alternate_placements_on_evicted_rows() {
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 6);
        handler.set_write_tx(tx);
        handler.handle_alternate_screen(AltScreenMode::SaveClear1049, AltScreenAction::Enter);
        place_real(&mut handler, 66);
        handler.buffer_mut().set_cursor_pos(Some(0), Some(4));
        place_real(&mut handler, 67);
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Leave);

        handler.handle_resize(80, 3, 0, 0);

        let (base, next) = handler
            .buffer()
            .parked_row_span(BufferType::Alternate)
            .expect("the alternate screen is parked");
        handler.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
        assert!(
            stored_placement(&handler, 66).is_none(),
            "its row left the parked store"
        );
        let survivor = stored_placement(&handler, 67).expect("the surviving row's placement");
        let (survivor_row, _) = absolute_origin(&survivor);
        assert!(base <= survivor_row && survivor_row < next);
    }

    #[test]
    fn kitty_relative_placement_enoparent_when_parent_missing() {
        let (mut handler, rx) = kitty_handler();
        transmit_only(&mut handler, 99);
        let _ = recv_response(&rx);

        let put_cmd = kitty_put_cmd(&KittyControlData {
            image_id: Some(99),
            parent_image_id: Some(9999),
            ..KittyControlData::default()
        });
        handler.handle_kitty_graphics(put_cmd);

        let response = recv_response(&rx);
        assert!(
            response.contains("ENOPARENT"),
            "expected ENOPARENT, got: {response}"
        );
    }

    #[test]
    fn kitty_relative_placement_einval_when_also_virtual() {
        let (mut handler, rx) = kitty_handler();
        transmit_only(&mut handler, 99);
        let _ = recv_response(&rx);

        let put_cmd = kitty_put_cmd(&KittyControlData {
            image_id: Some(99),
            parent_image_id: Some(1),
            unicode_placeholder: true,
            ..KittyControlData::default()
        });
        handler.handle_kitty_graphics(put_cmd);

        let response = recv_response(&rx);
        assert!(
            response.contains("EINVAL"),
            "expected EINVAL, got: {response}"
        );
    }

    #[test]
    fn kitty_relative_placement_etoodeep_beyond_depth_8() {
        let (mut handler, rx) = kitty_handler();

        // Root: image id 0, displayed normally (no parent).
        let mut cmd_root = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd_root.control.image_id = Some(1);
        handler.handle_kitty_graphics(cmd_root);
        let _ = recv_response(&rx);

        // Build a chain of relative placements 2..=9, each relative to the
        // previous one. ids 2..=9 reach depths 1..=8 — all must succeed.
        for id in 2..=9u32 {
            transmit_only(&mut handler, id);
            let _ = recv_response(&rx);

            let put_cmd = kitty_put_cmd(&KittyControlData {
                image_id: Some(id),
                parent_image_id: Some(id - 1),
                h_offset: Some(1),
                v_offset: Some(0),
                ..KittyControlData::default()
            });
            handler.handle_kitty_graphics(put_cmd);
            let response = recv_response(&rx);
            assert!(
                !response.contains("ETOODEEP"),
                "id={id} (depth {}) must be allowed, got: {response}",
                id - 1
            );
        }

        // The 10th image (id=10), relative to id=9 (depth 8), would reach
        // depth 9 — the 9th link — and must be rejected.
        transmit_only(&mut handler, 10);
        let _ = recv_response(&rx);
        let put_cmd = kitty_put_cmd(&KittyControlData {
            image_id: Some(10),
            parent_image_id: Some(9),
            h_offset: Some(1),
            v_offset: Some(0),
            ..KittyControlData::default()
        });
        handler.handle_kitty_graphics(put_cmd);
        let response = recv_response(&rx);
        assert!(
            response.contains("ETOODEEP"),
            "expected ETOODEEP, got: {response}"
        );
    }

    /// Place image `id` (named placement 1), absolutely when `parent` is
    /// `None` and one cell right of image `parent`'s placement otherwise, and
    /// return the reply to the put.
    fn put_in_chain(
        handler: &mut TerminalHandler,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
        id: u32,
        parent: Option<u32>,
    ) -> String {
        transmit_only(handler, id);
        let _ = recv_response(rx);
        re_put_in_chain(handler, rx, id, parent)
    }

    /// Put the already transmitted image `id` again as named placement 1.
    fn re_put_in_chain(
        handler: &mut TerminalHandler,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
        id: u32,
        parent: Option<u32>,
    ) -> String {
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(id),
            placement_id: Some(1),
            parent_image_id: parent,
            parent_placement_id: parent.map(|_| 1),
            h_offset: parent.map(|_| 1),
            v_offset: parent.map(|_| 0),
            ..KittyControlData::default()
        }));
        recv_response(rx)
    }

    /// A relative tree for the re-put tests: image 20 is a root with a chain
    /// of relative placements below it down to image `20 + tip_links`, and
    /// image 30 is a separate root with image 31 relative to it and image 32
    /// relative to 31 (two links below it). Returns the handler, its receiver
    /// and the chain's last image.
    fn re_put_tree(
        tip_links: u32,
    ) -> (TerminalHandler, crossbeam_channel::Receiver<PtyWrite>, u32) {
        let (mut handler, rx) = kitty_handler();
        assert!(put_in_chain(&mut handler, &rx, 20, None).contains("OK"));
        for id in 21..=20 + tip_links {
            let reply = put_in_chain(&mut handler, &rx, id, Some(id - 1));
            assert!(reply.contains("OK"), "chain link {id}: {reply}");
        }
        assert!(put_in_chain(&mut handler, &rx, 30, None).contains("OK"));
        assert!(put_in_chain(&mut handler, &rx, 31, Some(30)).contains("OK"));
        assert!(put_in_chain(&mut handler, &rx, 32, Some(31)).contains("OK"));
        (handler, rx, 20 + tip_links)
    }

    #[test]
    fn kitty_re_put_that_pushes_a_descendant_past_the_depth_limit_is_etoodeep_and_changes_nothing()
    {
        // The chain's last placement is six links down. Image 30 would sit on
        // the seventh, its child on the eighth and its grandchild on the
        // ninth, past the limit, although the new parent's own chain is fine.
        let (mut handler, rx, tip) = re_put_tree(6);
        let generation = handler.buffer().placements().generation();
        let stored: Vec<Placement> = handler.buffer().placements().iter().copied().collect();
        let child_before = resolved_origin(&resolved_placement(&handler, 31).expect("child"));
        let grandchild_before =
            resolved_origin(&resolved_placement(&handler, 32).expect("grandchild"));

        let reply = re_put_in_chain(&mut handler, &rx, 30, Some(tip));
        assert!(
            reply.contains("ETOODEEP"),
            "expected ETOODEEP, got: {reply}"
        );

        assert_eq!(
            handler.buffer().placements().generation(),
            generation,
            "a refused re-put does not advance the generation"
        );
        let after: Vec<Placement> = handler.buffer().placements().iter().copied().collect();
        assert_eq!(after, stored, "the placements are unchanged");
        assert_eq!(
            resolved_origin(&resolved_placement(&handler, 31).expect("child")),
            child_before
        );
        assert_eq!(
            resolved_origin(&resolved_placement(&handler, 32).expect("grandchild")),
            grandchild_before
        );
    }

    #[test]
    fn kitty_re_put_that_leaves_every_descendant_at_the_depth_limit_is_accepted() {
        // The chain's last placement is five links down: image 30 sits on the
        // sixth, its child on the seventh and its grandchild on the eighth.
        let (mut handler, rx, tip) = re_put_tree(5);
        let reply = re_put_in_chain(&mut handler, &rx, 30, Some(tip));
        assert!(reply.contains("OK"), "expected OK, got: {reply}");

        let root = resolved_origin(&resolved_placement(&handler, 20).expect("root"));
        let grandchild = resolved_origin(
            &resolved_placement(&handler, 32).expect("the grandchild still resolves"),
        );
        // Eight links of one cell each separate the root from the grandchild,
        // all on the root's row.
        assert_eq!(grandchild, (root.0, root.1 + 8));
    }

    #[test]
    fn kitty_re_put_of_a_new_placement_is_not_counted_against_its_own_subtree() {
        // A placement with no descendants only has its own link to count, so
        // it can still sit on the eighth link.
        let (mut handler, rx, tip) = re_put_tree(7);
        let reply = put_in_chain(&mut handler, &rx, 40, Some(tip));
        assert!(reply.contains("OK"), "expected OK, got: {reply}");
    }

    #[test]
    fn kitty_relative_placement_ecycle_when_a_parent_is_re_put_under_its_child() {
        let (mut handler, rx) = kitty_handler();

        // Root placement (image=42, placement=1), no parent.
        let mut cmd_root = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd_root.control.placement_id = Some(1);
        handler.handle_kitty_graphics(cmd_root);
        let _ = recv_response(&rx);

        // A second placement of the SAME image (42, placement=2), relative
        // to (42, 1).
        let put_child = kitty_put_cmd(&KittyControlData {
            image_id: Some(42),
            placement_id: Some(2),
            parent_image_id: Some(42),
            parent_placement_id: Some(1),
            h_offset: Some(1),
            v_offset: Some(0),
            ..KittyControlData::default()
        });
        handler.handle_kitty_graphics(put_child);
        let response = recv_response(&rx);
        assert!(
            response.contains("OK"),
            "expected success storing (42,2), got: {response}"
        );

        // Now attempt to re-put (42, 1) as relative to (42, 2) — since
        // (42, 2) is already relative to (42, 1), this forms a cycle.
        let put_cycle = kitty_put_cmd(&KittyControlData {
            image_id: Some(42),
            placement_id: Some(1),
            parent_image_id: Some(42),
            parent_placement_id: Some(2),
            h_offset: Some(1),
            v_offset: Some(0),
            ..KittyControlData::default()
        });
        handler.handle_kitty_graphics(put_cycle);
        let response = recv_response(&rx);
        assert!(
            response.contains("ECYCLE"),
            "expected ECYCLE, got: {response}"
        );
        assert!(
            matches!(
                stored_placement(&handler, 42)
                    .expect("root still stored")
                    .anchor,
                PlacementAnchor::Absolute { .. }
            ),
            "the refused put changed nothing"
        );
    }

    /// `a=p` of an already-stored image at `(col, row)`, one cell large.
    fn put_again(
        handler: &mut TerminalHandler,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
        image_id: u32,
        (col, row): (usize, usize),
    ) {
        handler.buffer_mut().set_cursor_pos(Some(col), Some(row));
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(image_id),
            display_cols: Some(1),
            display_rows: Some(1),
            ..KittyControlData::default()
        }));
        let _ = recv_response(rx);
    }

    /// A relative put of image 2 naming only the parent image 1 (no `Q=`), at
    /// `V=1`, and its reply.
    fn put_child_of_image_one_without_q(
        handler: &mut TerminalHandler,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
    ) -> String {
        transmit_only(handler, 2);
        let _ = recv_response(rx);
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(2),
            parent_image_id: Some(1),
            v_offset: Some(1),
            ..KittyControlData::default()
        }));
        recv_response(rx)
    }

    /// `Q` absent names the parent image's OLDEST placement, not the newest
    /// and not an arbitrary one.
    #[test]
    fn kitty_relative_child_without_q_follows_the_oldest_real_placement() {
        let (mut handler, rx) = kitty_handler();
        grow_buffer_rows(&mut handler, 8);
        transmit_only(&mut handler, 1);
        let _ = recv_response(&rx);
        put_again(&mut handler, &rx, 1, (0, 1));
        put_again(&mut handler, &rx, 1, (0, 4));
        let older = stored_placement(&handler, 1).expect("the older placement");

        let response = put_child_of_image_one_without_q(&mut handler, &rx);

        assert!(response.contains("OK"), "got {response:?}");
        let child = stored_placement(&handler, 2).expect("child stored");
        assert_eq!(
            child.anchor,
            PlacementAnchor::RelativeToPlacement {
                parent: older.instance,
                h: 0,
                v: 1,
            }
        );
        assert_eq!(
            resolved_origin(&resolved_placement(&handler, 2).expect("child resolves")),
            (RowNumber::new(2), 0),
            "one row below the older placement (row 1), not the newer one (row 4)"
        );
    }

    /// With both a real and a virtual placement of the parent image, the one
    /// created first is the parent, in either order.
    #[test]
    fn kitty_relative_child_without_q_compares_real_and_virtual_placements_by_age() {
        // The virtual placement is older.
        let (mut handler, rx) = kitty_handler();
        grow_buffer_rows(&mut handler, 6);
        transmit_only(&mut handler, 1);
        let _ = recv_response(&rx);
        register_virtual(&mut handler, 1, 4);
        put_again(&mut handler, &rx, 1, (0, 1));
        let response = put_child_of_image_one_without_q(&mut handler, &rx);
        assert!(response.contains("OK"), "got {response:?}");
        let virtual_parent = handler
            .buffer()
            .virtual_placement_for(1, 4)
            .expect("registered")
            .instance;
        assert_eq!(
            stored_placement(&handler, 2).expect("child stored").anchor,
            PlacementAnchor::RelativeToVirtual {
                parent: virtual_parent,
                h: 0,
                v: 1,
            },
            "the older virtual placement is the parent"
        );

        // The real placement is older.
        let (mut handler, rx) = kitty_handler();
        grow_buffer_rows(&mut handler, 6);
        transmit_only(&mut handler, 1);
        let _ = recv_response(&rx);
        put_again(&mut handler, &rx, 1, (0, 1));
        let real = stored_placement(&handler, 1).expect("the real placement");
        register_virtual(&mut handler, 1, 4);
        let response = put_child_of_image_one_without_q(&mut handler, &rx);
        assert!(response.contains("OK"), "got {response:?}");
        assert_eq!(
            stored_placement(&handler, 2).expect("child stored").anchor,
            PlacementAnchor::RelativeToPlacement {
                parent: real.instance,
                h: 0,
                v: 1,
            },
            "the older real placement is the parent"
        );
    }

    /// `Q` absent follows the parent image's OLDEST virtual placement, and the
    /// child is positioned from the placeholders that show that one, not from
    /// the ones that show the image's newest.
    #[test]
    fn kitty_relative_child_without_q_follows_the_oldest_virtual_placement() {
        let (mut handler, rx) = kitty_handler();
        grow_buffer_rows(&mut handler, 6);
        transmit_only(&mut handler, 1);
        let _ = recv_response(&rx);
        register_virtual(&mut handler, 1, 4);
        register_virtual(&mut handler, 1, 5);
        // The older placement (4) is shown at row 2, column 5; the newer one
        // (5) at row 4, column 0.
        stamp_parent_placeholder_block(&mut handler, 1, 4, 2, 5, 1, 1);
        stamp_parent_placeholder_block(&mut handler, 1, 5, 4, 0, 1, 1);

        let response = put_child_of_image_one_without_q(&mut handler, &rx);

        assert!(response.contains("OK"), "got {response:?}");
        let older = handler
            .buffer()
            .virtual_placement_for(1, 4)
            .expect("registered")
            .instance;
        assert_eq!(
            stored_placement(&handler, 2).expect("child stored").anchor,
            PlacementAnchor::RelativeToVirtual {
                parent: older,
                h: 0,
                v: 1,
            }
        );
        assert_eq!(
            resolved_origin(&resolved_placement(&handler, 2).expect("child resolves")),
            (RowNumber::new(3), 5),
            "one row below the older placement's placeholder, not the newer one's"
        );
    }

    /// Two unnamed virtual placements: `Q` absent takes the older. A
    /// placeholder with no placement id names the NEWEST of an image, so
    /// nothing shows the older one and the child draws nothing; it is not
    /// moved onto the newer placement's placeholders.
    #[test]
    fn kitty_relative_child_without_q_follows_the_oldest_of_two_unnamed_virtual_placements() {
        let (mut handler, rx) = kitty_handler();
        grow_buffer_rows(&mut handler, 6);
        transmit_only(&mut handler, 1);
        let _ = recv_response(&rx);
        register_virtual(&mut handler, 1, 0);
        register_virtual(&mut handler, 1, 0);
        stamp_parent_placeholder_block(&mut handler, 1, 0, 2, 5, 1, 1);
        let mut instances: Vec<PlacementInstance> = handler
            .buffer()
            .placements()
            .virtuals()
            .map(|v| v.instance)
            .collect();
        instances.sort();
        let [oldest, newest] = instances[..] else {
            panic!("setup: two virtual placements, got {instances:?}");
        };

        let response = put_child_of_image_one_without_q(&mut handler, &rx);

        assert!(response.contains("OK"), "got {response:?}");
        assert_eq!(
            stored_placement(&handler, 2).expect("child stored").anchor,
            PlacementAnchor::RelativeToVirtual {
                parent: oldest,
                h: 0,
                v: 1,
            }
        );
        assert!(
            handler
                .buffer()
                .placeholder_runs_in_window(0, 0)
                .iter()
                .all(|run| run.virtual_instance == newest),
            "setup: the placeholders show the newest placement"
        );
        assert!(
            resolved_placement(&handler, 2).is_none(),
            "no placeholder shows the placement the child follows"
        );
    }

    /// A named parent is looked up by `(P, Q)`: the real placement first,
    /// else the virtual placement.
    #[test]
    fn kitty_relative_child_with_q_names_the_real_then_the_virtual_placement() {
        let (mut handler, rx) = kitty_handler();
        grow_buffer_rows(&mut handler, 6);
        transmit_only(&mut handler, 1);
        let _ = recv_response(&rx);
        register_virtual(&mut handler, 1, 8);
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(1),
            placement_id: Some(7),
            display_cols: Some(1),
            display_rows: Some(1),
            ..KittyControlData::default()
        }));
        let _ = recv_response(&rx);
        let real = stored_placement(&handler, 1).expect("real (1, 7)");

        transmit_only(&mut handler, 2);
        let _ = recv_response(&rx);
        for (q, expect_virtual) in [(7, false), (8, true)] {
            handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
                image_id: Some(2),
                placement_id: Some(q),
                parent_image_id: Some(1),
                parent_placement_id: Some(q),
                ..KittyControlData::default()
            }));
            let response = recv_response(&rx);
            assert!(response.contains("OK"), "Q={q}: {response:?}");
            let anchor = handler
                .buffer()
                .placements()
                .iter()
                .find(|p| p.key.image_id == 2 && p.key.placement_id == q)
                .expect("child stored")
                .anchor;
            match (anchor, expect_virtual) {
                (PlacementAnchor::RelativeToPlacement { parent, .. }, false) => {
                    assert_eq!(parent, real.instance);
                }
                (PlacementAnchor::RelativeToVirtual { parent, .. }, true) => {
                    assert_eq!(
                        Some(parent),
                        handler
                            .buffer()
                            .virtual_placement_for(1, 8)
                            .map(|v| v.instance)
                    );
                }
                other => panic!("Q={q}: unexpected anchor {other:?}"),
            }
        }
    }

    /// The parent image has to exist in the image store: a placement left
    /// over from an image that is gone is no parent.
    #[test]
    fn kitty_relative_placement_to_a_parent_image_without_placements_is_enoparent() {
        let (mut handler, rx) = kitty_handler();
        transmit_only(&mut handler, 1);
        let _ = recv_response(&rx);
        let response = put_child_of_image_one_without_q(&mut handler, &rx);
        assert!(response.contains("ENOPARENT"), "got {response:?}");
    }

    /// A placement made its own parent: `EINVAL` when it exists, `ENOPARENT`
    /// when it does not exist yet (the parent lookup comes first).
    #[test]
    fn kitty_relative_placement_that_is_its_own_parent_is_einval_only_once_it_exists() {
        let (mut handler, rx) = kitty_handler();
        transmit_only(&mut handler, 1);
        let _ = recv_response(&rx);
        let self_parent = kitty_put_cmd(&KittyControlData {
            image_id: Some(1),
            placement_id: Some(1),
            parent_image_id: Some(1),
            parent_placement_id: Some(1),
            ..KittyControlData::default()
        });

        handler.handle_kitty_graphics(self_parent.clone());
        let response = recv_response(&rx);
        assert!(
            response.contains("ENOPARENT"),
            "(1, 1) does not exist yet, got {response:?}"
        );
        assert!(stored_placement(&handler, 1).is_none(), "nothing stored");

        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(1),
            placement_id: Some(1),
            ..KittyControlData::default()
        }));
        let _ = recv_response(&rx);
        let before = stored_placement(&handler, 1).expect("(1, 1) now exists");

        handler.handle_kitty_graphics(self_parent);
        let response = recv_response(&rx);
        assert!(
            response.contains("EINVAL"),
            "(1, 1) is its own parent, got {response:?}"
        );
        assert!(
            !response.contains("ECYCLE"),
            "not reported as a cycle, got {response:?}"
        );
        assert_eq!(
            stored_placement(&handler, 1).expect("still stored"),
            before,
            "the refused put changed nothing"
        );
    }

    /// `U=1` with `P=` is `EINVAL` before any lookup: even an image that does
    /// not exist and a parent that does not exist.
    #[test]
    fn kitty_virtual_relative_placement_is_einval_before_any_lookup() {
        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(7),
            parent_image_id: Some(99),
            parent_placement_id: Some(1),
            unicode_placeholder: true,
            ..KittyControlData::default()
        }));
        let response = recv_response(&rx);
        assert!(
            response.contains("EINVAL") && !response.contains("ENOENT"),
            "got {response:?}"
        );
    }

    /// A cycle is reported before the chain is measured: a chain that is both
    /// a cycle and too deep is `ECYCLE`.
    #[test]
    fn kitty_relative_cycle_is_reported_before_the_chain_is_too_deep() {
        let (mut handler, rx) = kitty_handler();
        // Image 1 is the root; images 2..=9 each hang off the one before:
        // image 9 sits eight links down.
        for id in 1..=9 {
            transmit_only(&mut handler, id);
            let _ = recv_response(&rx);
        }
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(1),
            placement_id: Some(1),
            ..KittyControlData::default()
        }));
        let _ = recv_response(&rx);
        for id in 2..=9 {
            handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
                image_id: Some(id),
                placement_id: Some(1),
                parent_image_id: Some(id - 1),
                parent_placement_id: Some(1),
                ..KittyControlData::default()
            }));
            let response = recv_response(&rx);
            assert!(response.contains("OK"), "image {id}: {response:?}");
        }

        // Re-putting the root under image 9 closes a loop (and the loop is nine
        // links long).
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(1),
            placement_id: Some(1),
            parent_image_id: Some(9),
            parent_placement_id: Some(1),
            ..KittyControlData::default()
        }));
        let response = recv_response(&rx);
        assert!(response.contains("ECYCLE"), "got {response:?}");
        assert!(!response.contains("ETOODEEP"), "got {response:?}");
    }

    /// Re-putting a named parent elsewhere keeps its identity, so a relative
    /// child follows it: the child's store entry is untouched and its resolved
    /// origin moves with the parent.
    #[test]
    fn kitty_relative_child_follows_a_named_parent_that_is_re_put_elsewhere() {
        let (mut handler, rx) = kitty_handler();
        grow_buffer_rows(&mut handler, 10);
        transmit_only(&mut handler, 1);
        let _ = recv_response(&rx);
        transmit_only(&mut handler, 2);
        let _ = recv_response(&rx);
        let parent_put = KittyControlData {
            image_id: Some(1),
            placement_id: Some(1),
            display_cols: Some(1),
            display_rows: Some(1),
            ..KittyControlData::default()
        };
        handler.buffer_mut().set_cursor_pos(Some(1), Some(2));
        handler.handle_kitty_graphics(kitty_put_cmd(&parent_put));
        let _ = recv_response(&rx);
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(2),
            placement_id: Some(1),
            parent_image_id: Some(1),
            parent_placement_id: Some(1),
            h_offset: Some(2),
            v_offset: Some(1),
            ..KittyControlData::default()
        }));
        let _ = recv_response(&rx);
        let parent_before = stored_placement(&handler, 1).expect("parent");
        let child_before = stored_placement(&handler, 2).expect("child");
        assert_eq!(
            resolved_origin(&resolved_placement(&handler, 2).expect("child resolves")),
            (RowNumber::new(3), 3)
        );

        handler.buffer_mut().set_cursor_pos(Some(5), Some(6));
        handler.handle_kitty_graphics(kitty_put_cmd(&parent_put));
        let _ = recv_response(&rx);

        let parent_after = stored_placement(&handler, 1).expect("parent");
        assert_eq!(
            parent_after.instance, parent_before.instance,
            "a named re-put keeps its identity"
        );
        assert_eq!(absolute_origin(&parent_after), (RowNumber::new(6), 5));
        let child_after = stored_placement(&handler, 2).expect("child still stored");
        assert_eq!(child_after.instance, child_before.instance);
        assert_eq!(
            child_after.anchor, child_before.anchor,
            "the child's anchor is relative, so it was not touched"
        );
        assert_eq!(
            resolved_origin(&resolved_placement(&handler, 2).expect("child resolves")),
            (RowNumber::new(7), 7),
            "the child follows its parent"
        );
    }

    /// Re-putting a relative child at a new offset replaces its placement in
    /// place: one placement remains, at the new offset.
    #[test]
    fn kitty_relative_child_reput_at_a_new_offset_replaces_the_placement() {
        let (mut handler, rx) = kitty_handler();
        grow_buffer_rows(&mut handler, 10);
        handler.buffer_mut().set_cursor_pos(Some(1), Some(2));
        place_at_cursor(&mut handler, &rx, 1);
        transmit_only(&mut handler, 2);
        let _ = recv_response(&rx);
        let put = |h: i32, v: i32| {
            kitty_put_cmd(&KittyControlData {
                image_id: Some(2),
                placement_id: Some(3),
                parent_image_id: Some(1),
                display_cols: Some(1),
                display_rows: Some(1),
                h_offset: Some(h),
                v_offset: Some(v),
                ..KittyControlData::default()
            })
        };
        handler.handle_kitty_graphics(put(1, 1));
        let _ = recv_response(&rx);
        let first = stored_placement(&handler, 2).expect("child stored");
        assert_eq!(placements_showing_image(&handler, 2), 1);

        handler.handle_kitty_graphics(put(3, 4));
        let _ = recv_response(&rx);

        assert_eq!(
            handler
                .buffer()
                .placements()
                .iter()
                .filter(|p| p.key.image_id == 2)
                .count(),
            1,
            "one stored placement"
        );
        let second = stored_placement(&handler, 2).expect("child stored");
        assert_eq!(second.instance, first.instance);
        assert_eq!(placements_showing_image(&handler, 2), 1, "still one");
        let child = resolved_placement(&handler, 2).expect("child resolves");
        assert_eq!(resolved_origin(&child), (RowNumber::new(6), 4));
        assert!(
            placement_covering(&handler, 3, 2).is_none_or(|p| p.image_id != 2),
            "nothing of the child is left at the old position"
        );
    }

    /// A virtual parent partly scrolled out of the window: the child is
    /// positioned from the placeholder cells the window still holds (the
    /// minimum row among those), and not at all when it holds none.
    #[test]
    fn virtual_parent_partly_out_of_the_window_resolves_from_the_visible_placeholders() {
        let (mut handler, _rx) = kitty_handler();
        register_virtual(&mut handler, 42, 0);
        // A 2x2 placeholder block at rows 5 and 6, then enough rows below it
        // (30 retained on a 24-row screen) that row 5 is scrollback and
        // row 6 is the window's first.
        grow_buffer_rows(&mut handler, 7);
        stamp_parent_placeholder_block(&mut handler, 42, 0, 5, 3, 2, 2);
        extend_buffer_rows(&mut handler, 30);
        store_virtual_child(&mut handler, 99, (42, 0), (1, 1));

        let in_window = handler.buffer().placements_in_window(0, 0);
        let child = in_window
            .iter()
            .find(|p| p.image_id == 99)
            .expect("the visible placeholder row positions the child");
        assert_eq!(
            resolved_origin(child),
            (RowNumber::new(7), 4),
            "minimum visible row (6) + V=1, minimum column (3) + H=1; not the \
             scrolled-off row 5"
        );

        // A window that also holds the scrolled-off row sees the whole block.
        let extended = handler.buffer().placements_in_window(0, 1);
        let child = extended
            .iter()
            .find(|p| p.image_id == 99)
            .expect("the extended window holds the whole block");
        assert_eq!(resolved_origin(child), (RowNumber::new(6), 4));
    }

    /// The same placeholders, all in scrollback: nothing positions the child.
    #[test]
    fn virtual_parent_wholly_in_scrollback_does_not_list_its_child() {
        let (mut handler, _rx) = kitty_handler();
        register_virtual(&mut handler, 42, 0);
        grow_buffer_rows(&mut handler, 3);
        stamp_parent_placeholder_block(&mut handler, 42, 0, 1, 3, 2, 2);
        extend_buffer_rows(&mut handler, 30);
        store_virtual_child(&mut handler, 99, (42, 0), (1, 1));

        assert!(
            handler
                .buffer()
                .placements_in_window(0, 0)
                .iter()
                .all(|p| p.image_id != 99),
            "no placeholder cell in the window, so the child is not listed"
        );
    }

    #[test]
    fn kitty_relative_placement_does_not_move_cursor() {
        let (mut handler, rx) = kitty_handler();
        handler.buffer_mut().set_cursor_pos(Some(10), Some(2));

        let cmd_a = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd_a);
        let _ = recv_response(&rx);

        // Cursor moved after placing A (place_image always advances it).
        let cursor_after_a = handler.buffer().cursor().pos;

        transmit_only(&mut handler, 99);
        let _ = recv_response(&rx);

        let put_cmd = kitty_put_cmd(&KittyControlData {
            image_id: Some(99),
            parent_image_id: Some(42),
            h_offset: Some(1),
            v_offset: Some(1),
            ..KittyControlData::default()
        });
        handler.handle_kitty_graphics(put_cmd);
        let _ = recv_response(&rx);

        let cursor_after_relative = handler.buffer().cursor().pos;
        assert_eq!(
            cursor_after_a, cursor_after_relative,
            "a relative placement must not move the cursor"
        );
    }

    /// Place a parent (image 42) and one relative child (image 99) of it, then
    /// delete the parent's placements by id with `free_data` as given.
    fn delete_parent_of_relative_child(
        handler: &mut TerminalHandler,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
        free_data: bool,
    ) {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyDeleteTarget};

        // Parent A (id=42).
        let cmd_a = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd_a);
        let _ = recv_response(rx);

        // Child B (id=99) relative to A.
        transmit_only(handler, 99);
        let _ = recv_response(rx);
        let put_cmd = kitty_put_cmd(&KittyControlData {
            image_id: Some(99),
            parent_image_id: Some(42),
            h_offset: Some(1),
            v_offset: Some(1),
            ..KittyControlData::default()
        });
        handler.handle_kitty_graphics(put_cmd);
        let _ = recv_response(rx);

        assert!(stored_placement(handler, 42).is_some());
        assert!(stored_placement(handler, 99).is_some());
        assert!(
            any_placement_shows_image(handler, 99),
            "setup: child placed"
        );

        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::ById),
                image_id: Some(42),
                delete_free_data: free_data,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);
    }

    /// Both cases of `d=i` remove the parent's placements, and with them the
    /// relative child and its cells. The case decides whether the parent's
    /// image data is freed; the child's image has lost its last placement
    /// through the cascade, so it is freed in either case.
    #[test]
    fn kitty_delete_by_id_cascades_to_relative_children_lowercase() {
        let (mut handler, rx) = kitty_handler();
        delete_parent_of_relative_child(&mut handler, &rx, false);

        assert!(
            stored_placement(&handler, 42).is_none(),
            "deleted parent must leave the store"
        );
        assert!(
            stored_placement(&handler, 99).is_none(),
            "the child goes with its parent, even for a lowercase delete"
        );
        assert!(
            !any_placement_shows_image(&handler, 99),
            "cascade delete must remove the child's placement"
        );
        assert!(
            handler.buffer().image_store().contains(42),
            "lowercase keeps the parent's image data"
        );
        assert!(
            !handler.buffer().image_store().contains(99),
            "the child's last placement went through the cascade: its image is freed"
        );
    }

    #[test]
    fn kitty_delete_by_id_cascades_to_relative_children() {
        let (mut handler, rx) = kitty_handler();
        delete_parent_of_relative_child(&mut handler, &rx, true);

        assert!(stored_placement(&handler, 42).is_none());
        assert!(stored_placement(&handler, 99).is_none());
        assert!(
            !any_placement_shows_image(&handler, 99),
            "cascade delete must remove the child's placement"
        );
        assert!(!handler.buffer().image_store().contains(42));
        assert!(!handler.buffer().image_store().contains(99));
    }

    #[test]
    fn kitty_relative_placement_virtual_parent_registers_without_resolving() {
        let (mut handler, rx) = kitty_handler();

        // Virtual parent A (id=42, U=1).
        let cmd_a = kitty_virtual_2x2_cmd();
        handler.handle_kitty_graphics(cmd_a);
        let _ = recv_response(&rx);
        assert!(handler.buffer().virtual_placement_for(42, 0).is_some());

        // Child B (id=99) relative to virtual A.
        transmit_only(&mut handler, 99);
        let _ = recv_response(&rx);
        let put_cmd = kitty_put_cmd(&KittyControlData {
            image_id: Some(99),
            parent_image_id: Some(42),
            ..KittyControlData::default()
        });
        handler.handle_kitty_graphics(put_cmd);

        let response = recv_response(&rx);
        assert!(
            !response.contains("ENOPARENT")
                && !response.contains("EINVAL")
                && !response.contains("ECYCLE")
                && !response.contains("ETOODEEP"),
            "expected success (register-only), got: {response}"
        );

        let child = stored_placement(&handler, 99).expect("child B stored against virtual parent");
        assert_eq!(
            child.anchor,
            PlacementAnchor::RelativeToVirtual {
                parent: handler
                    .buffer()
                    .virtual_placement_for(42, 0)
                    .expect("registered")
                    .instance,
                h: 0,
                v: 0,
            }
        );

        // B resolves to nothing — positioning is deferred to render time,
        // when the parent's placeholder cells are known.
        assert!(
            !any_placement_shows_image(&handler, 99),
            "a child of a virtual parent has no position yet"
        );
    }

    // ── Render-time positioning of virtual-parent relative
    //    children in the resolved placement list ──────────────────

    /// Grow the buffer to at least `rows` rows by driving `rows - 1` line
    /// feeds down column 0, from the buffer's initial single row. Used so
    /// tests can stamp parent placeholder cells at rows beyond the
    /// buffer's initial single row.
    ///
    /// This previously grew the buffer by stamping a throwaway image via
    /// `Buffer::place_image`. `place_image` appends an extra blank row and
    /// moves the cursor onto it after a tail
    /// placement — entirely correct production behavior, but it meant
    /// this generic row-growth test helper silently inherited whatever
    /// cursor-placement quirks `place_image` had, coupling unrelated
    /// tests (virtual-parent/relative-placement tests below, which only
    /// need *some* rows to exist and never read the resulting cursor
    /// position) to `place_image`'s internals. Driving plain line feeds
    /// instead keeps this helper's contract fixed and independent of
    /// `place_image`: after `grow_buffer_rows(handler, rows)`,
    /// `rows().len() == rows` and `cursor().pos.y == rows - 1` (assuming
    /// the buffer started at its default single row with the cursor at
    /// row 0 — true for every caller of this helper, which all operate on
    /// a freshly constructed handler).
    fn grow_buffer_rows(handler: &mut TerminalHandler, rows: usize) {
        for _ in 1..rows {
            handler.buffer_mut().handle_lf();
        }
    }

    /// Write a `rows x cols` block of placeholder text for
    /// `(image_id, placement_id)` with its top-left cell at retained row
    /// `start_row`, column `start_col`: each cell carries its own row and
    /// column mark, written through the ordinary text path. Used to put a
    /// virtual placement's placeholders at a known position (or to move them,
    /// to simulate scroll and reflow) without driving a full program.
    ///
    /// The cursor addresses the screen, so every row of the block must be on
    /// it when this is called: write the block, then grow the buffer past it.
    fn stamp_parent_placeholder_block(
        handler: &mut TerminalHandler,
        image_id: u64,
        placement_id: u32,
        start_row: usize,
        start_col: usize,
        rows: usize,
        cols: usize,
    ) {
        let first_screen_row = handler
            .buffer()
            .rows()
            .len()
            .saturating_sub(handler.win_size().1);
        handler.set_format(format_for_placeholder(
            u32::try_from(image_id).expect("a small image id"),
            placement_id,
        ));
        for row_in_image in 0..rows {
            for col_in_image in 0..cols {
                let screen_row = (start_row + row_in_image)
                    .checked_sub(first_screen_row)
                    .expect("the block's rows are on the screen");
                handler
                    .buffer_mut()
                    .set_cursor_pos(Some(start_col + col_in_image), Some(screen_row));
                handler.handle_data(&placeholder_with_row_col(row_in_image, col_in_image));
            }
        }
        handler.set_format(FormatTag::default());
    }

    /// Grow the buffer to `rows` rows with line feeds from wherever the cursor
    /// is, leaving what is already in it where it is.
    fn extend_buffer_rows(handler: &mut TerminalHandler, rows: usize) {
        while handler.buffer().rows().len() < rows {
            handler.buffer_mut().handle_lf();
        }
    }

    /// Register a 2x2 virtual placement of `image_id` named `placement_id`
    /// on the active screen's placement store.
    fn register_virtual(handler: &mut TerminalHandler, image_id: u64, placement_id: u32) {
        let control = KittyControlData {
            placement_id: Some(placement_id),
            display_cols: Some(2),
            display_rows: Some(2),
            ..KittyControlData::default()
        };
        handler.register_virtual_placement(&control, image_id, (1, 1));
    }

    /// Store a one-cell placement of `child_image` relative to the virtual
    /// placement `(parent_image, parent_placement)`, `h` columns and `v` rows
    /// from its placeholder cells.
    fn store_virtual_child(
        handler: &mut TerminalHandler,
        child_image: u64,
        (parent_image, parent_placement): (u64, u32),
        (h, v): (i32, i32),
    ) -> PlacementInstance {
        let parent = handler
            .buffer()
            .virtual_placement_for(parent_image, parent_placement)
            .expect("the virtual parent is registered")
            .instance;
        handler
            .buffer_mut()
            .place_relative_image(Placement {
                key: PlacementKey {
                    image_id: child_image,
                    placement_id: 0,
                },
                instance: PlacementInstance::new(),
                protocol: ImageProtocol::Kitty,
                image_number: None,
                anchor: PlacementAnchor::RelativeToVirtual { parent, h, v },
                size: PlacementSize {
                    cols: 1,
                    rows: 1,
                    mode: ImageSizeMode::ExplicitCells,
                },
                z_index: 0,
                source_crop: None,
                subcell_offset: None,
                clip: RowClip::default(),
                revision: PlacementsGeneration::default(),
            })
            .expect("a relative-to-virtual anchor is always accepted")
            .instance
    }

    #[test]
    fn virtual_parent_child_positioned_at_offset_from_placeholder_min() {
        let (mut handler, _rx) = kitty_handler();
        grow_buffer_rows(&mut handler, 5);

        // Parent virtual placement (42, 0), 2x2 tile.
        register_virtual(&mut handler, 42, 0);
        // Parent's placeholder cells currently sit at rows 2-3, cols 5-6
        // (min row=2, min col=5).
        stamp_parent_placeholder_block(&mut handler, 42, 0, 2, 5, 2, 2);

        // Child (99, 0), a single cell, stored with H=1, V=1.
        store_virtual_child(&mut handler, 99, (42, 0), (1, 1));

        // The snapshot's placement list resolves the child from the parent's
        // placeholder cells: row = parent min row (2) + V=1, col = parent min
        // col (5) + H=1.
        let resolved = resolved_placement(&handler, 99).expect("child resolves in the list");
        assert_eq!(resolved_origin(&resolved), (RowNumber::new(3), 6));
    }

    #[test]
    fn virtual_parent_child_with_zero_offset_sits_on_parent_min_origin() {
        let (mut handler, _rx) = kitty_handler();
        grow_buffer_rows(&mut handler, 5);

        register_virtual(&mut handler, 42, 0);
        stamp_parent_placeholder_block(&mut handler, 42, 0, 2, 5, 2, 2);

        // Child with H=0, V=0.
        store_virtual_child(&mut handler, 99, (42, 0), (0, 0));

        let resolved = resolved_placement(&handler, 99).expect("child resolves in the list");
        assert_eq!(
            resolved_origin(&resolved),
            (RowNumber::new(2), 5),
            "H=0,V=0: the child sits on the parent's minimum row and column"
        );
    }

    #[test]
    fn virtual_parent_child_skipped_when_parent_fully_scrolled_off() {
        let (mut handler, _rx) = kitty_handler();
        grow_buffer_rows(&mut handler, 5);

        // Register the virtual parent, but never stamp any placeholder
        // cells for it — simulates it having scrolled entirely out of the
        // visible window.
        register_virtual(&mut handler, 42, 0);
        store_virtual_child(&mut handler, 99, (42, 0), (1, 1));

        assert!(
            resolved_placement(&handler, 99).is_none(),
            "nor listed: its parent's placeholder cells are not in the window"
        );
        assert!(
            stored_placement(&handler, 99).is_some(),
            "but it stays stored, and shows again when the placeholders return"
        );
    }

    #[test]
    fn real_parent_child_is_listed_once_where_it_was_placed() {
        // A real-parent relative child follows its parent through a
        // relative-to-placement anchor, not a virtual one: it is listed exactly
        // once, at its parent's origin plus the offset.
        let (mut handler, rx) = kitty_handler();
        grow_buffer_rows(&mut handler, 3);

        // Real (non-virtual) parent placement of image 42 at (0, 0).
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));
        place_at_cursor(&mut handler, &rx, 42);

        // Child image 99 at H=1, V=1 from it.
        let _ = place_relative_child_at(&mut handler, &rx, 99, 42, (1, 1));

        let listed: Vec<_> = handler
            .buffer()
            .placements_in_window(0, 0)
            .iter()
            .filter(|p| p.image_id == 99)
            .map(resolved_origin)
            .collect();
        assert_eq!(
            listed,
            vec![(RowNumber::new(1), 1)],
            "the real-parent child is listed once, at the parent's origin plus (1, 1)"
        );
    }

    #[test]
    fn virtual_parent_child_follows_parent_across_snapshots() {
        let (mut handler, _rx) = kitty_handler();
        grow_buffer_rows(&mut handler, 10);

        register_virtual(&mut handler, 42, 0);
        store_virtual_child(&mut handler, 99, (42, 0), (1, 0));

        // First position: parent placeholder at (2, 5).
        stamp_parent_placeholder_block(&mut handler, 42, 0, 2, 5, 1, 1);
        assert_eq!(
            resolved_origin(&resolved_placement(&handler, 99).expect("listed")),
            (RowNumber::new(2), 6),
            "child follows H=1,V=0"
        );

        // Simulate scroll/reflow moving the parent's placeholder cell to a
        // different position (7, 1) — write text over the old cell first so
        // it isn't also picked up as a (stale) parent cell.
        handler.buffer_mut().set_cursor_pos(Some(5), Some(2));
        handler.handle_data(b"x");
        stamp_parent_placeholder_block(&mut handler, 42, 0, 7, 1, 1, 1);

        assert_eq!(
            resolved_origin(&resolved_placement(&handler, 99).expect("listed")),
            (RowNumber::new(7), 2),
            "the child is re-derived from the parent's new position, not cached"
        );
    }

    // -----------------------------------------------------------------------
    // Kitty graphics file path transmission tests (t=f, t=t, t=s)
    // -----------------------------------------------------------------------

    #[test]
    fn kitty_file_transmission_reads_png_from_disk() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat, KittyTransmission,
        };

        let (mut handler, _rx) = kitty_handler_allowing_files();

        // Write a minimal valid 1x1 red PNG to a temp file.
        let dir = std::env::temp_dir();
        let path = dir.join("freminal_test_kitty_file.png");
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
        img.save(&path).expect("failed to write test PNG");

        let path_bytes = path
            .to_str()
            .expect("non-UTF-8 temp path")
            .as_bytes()
            .to_vec();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Png),
                transmission: Some(KittyTransmission::File),
                image_id: Some(999),
                ..KittyControlData::default()
            },
            payload: path_bytes,
        };

        handler.handle_kitty_graphics(cmd);

        // Image should be in the store.
        assert!(
            handler.buffer().image_store().get(999).is_some(),
            "Expected image id=999 in the store after t=f transmission"
        );

        // Image should be placed in cells.
        let has_image = has_any_placement(&handler);
        assert!(
            has_image,
            "Expected image cells after t=f Kitty TransmitAndDisplay"
        );

        // Clean up.
        let _ = std::fs::remove_file(&path);
    }

    /// Write a 1x1 PNG to a uniquely-named file in `temp_dir()` whose name
    /// carries `prefix`, returning its path. The caller removes it.
    fn write_unique_png(prefix: &str) -> std::path::PathBuf {
        let file = freminal_common::test_temp::retry_on_delete_pending(|| {
            tempfile::Builder::new()
                .prefix(prefix)
                .suffix(".png")
                .tempfile_in(std::env::temp_dir())
        })
        .expect("failed to create temp file");
        let (_, path) = file.keep().expect("failed to persist temp file");
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 255, 0, 255]));
        img.save(&path).expect("failed to write test PNG");
        path
    }

    /// Send a `t=f` / `t=t` transmission for `payload` as image `id`.
    fn transmit_kitty_file(
        handler: &mut TerminalHandler,
        transmission: freminal_common::buffer_states::kitty_graphics::KittyTransmission,
        id: u32,
        payload: Vec<u8>,
    ) {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Png),
                transmission: Some(transmission),
                image_id: Some(id),
                ..KittyControlData::default()
            },
            payload,
        });
    }

    /// Drain `rx` and return every PTY write as text.
    fn drain_pty_text(rx: &crossbeam_channel::Receiver<PtyWrite>) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(msg) = rx.try_recv() {
            if let PtyWrite::Write(bytes) = msg {
                out.push(String::from_utf8_lossy(&bytes).into_owned());
            }
        }
        out
    }

    /// Assert a file transmission was refused with exactly the uniform
    /// `EBADF:Failed to read image file` response and stored no image.
    fn assert_file_refused(
        handler: &TerminalHandler,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
        id: u32,
    ) {
        assert!(
            handler.buffer().image_store().get(u64::from(id)).is_none(),
            "no image should be stored for a refused file"
        );
        let responses = drain_pty_text(rx);
        assert_eq!(responses.len(), 1, "expected exactly one response");
        assert!(
            responses[0].contains("EBADF:Failed to read image file"),
            "unexpected response: {:?}",
            responses[0]
        );
    }

    // -----------------------------------------------------------------------
    // Consent gate and uniform replies
    // -----------------------------------------------------------------------

    /// Drain `rx`, require exactly one PTY reply, and return it.
    fn sole_reply(rx: &crossbeam_channel::Receiver<PtyWrite>) -> String {
        let mut replies = drain_pty_text(rx);
        assert_eq!(replies.len(), 1, "expected exactly one reply: {replies:?}");
        replies.pop().unwrap_or_default()
    }

    /// Write `bytes` to a uniquely-named file in `temp_dir()` whose name
    /// carries `prefix`, returning its path. The caller removes it.
    fn write_unique_bytes(prefix: &str, bytes: &[u8]) -> std::path::PathBuf {
        use std::io::Write as _;

        let mut file = freminal_common::test_temp::retry_on_delete_pending(|| {
            tempfile::Builder::new()
                .prefix(prefix)
                .tempfile_in(std::env::temp_dir())
        })
        .expect("failed to create temp file");
        file.write_all(bytes).expect("failed to write temp file");
        let (_, path) = file.keep().expect("failed to persist temp file");
        path
    }

    /// The reply a transmission of a path that does not exist gets, as the
    /// reference every other failure and every refusal must equal.
    fn missing_file_reply(
        handler: &mut TerminalHandler,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
    ) -> String {
        let missing = std::env::temp_dir().join("freminal_kitty_no_such_file.png");
        transmit_kitty_file(
            handler,
            KittyTransmission::File,
            7,
            missing.to_str().expect("utf-8").as_bytes().to_vec(),
        );
        let reply = sole_reply(rx);
        assert!(
            reply.contains(KITTY_FILE_ERROR_RESPONSE),
            "unexpected reply for a missing file: {reply:?}"
        );
        reply
    }

    /// Transmit `path` as image 7 over `t=f` with `control`'s other keys, and
    /// return the sole reply.
    fn send_file_with(
        handler: &mut TerminalHandler,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
        control: &KittyControlData,
        path: &std::path::Path,
    ) -> String {
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                transmission: Some(KittyTransmission::File),
                image_id: Some(7),
                ..control.clone()
            },
            payload: path.to_str().expect("utf-8").as_bytes().to_vec(),
        });
        sole_reply(rx)
    }

    #[test]
    fn medium_error_reply_is_uniform_for_every_host_reading_medium() {
        for medium in [
            KittyTransmission::File,
            KittyTransmission::TempFile,
            KittyTransmission::SharedMemory,
        ] {
            for detail in [
                KittyGraphicsError::InsufficientData,
                KittyGraphicsError::PngDecodeFailed,
                KittyGraphicsError::ShmObjectNotFound,
                KittyGraphicsError::ShmReadTooLarge,
            ] {
                assert_eq!(
                    medium_error_reply(medium, detail).to_string(),
                    KITTY_FILE_ERROR_RESPONSE
                );
            }
        }
        // Direct transmission keeps its detailed replies.
        assert_eq!(
            medium_error_reply(
                KittyTransmission::Direct,
                KittyGraphicsError::PngDecodeFailed
            )
            .to_string(),
            "EBADPNG:PNG decode failed"
        );
    }

    #[test]
    fn kitty_file_transmission_is_refused_by_default() {
        assert_eq!(
            TerminalHandler::new(80, 24)
                .host_capabilities()
                .kitty_file_transmission,
            KittyFileTransmission::Refused
        );
    }

    #[test]
    fn refused_t_f_does_not_read_an_existing_png_and_replies_as_a_failed_open() {
        let (mut handler, rx) = kitty_handler();
        let reference = missing_file_reply(&mut handler, &rx);

        let path = write_unique_png("freminal_gate_f_");
        transmit_kitty_file(
            &mut handler,
            KittyTransmission::File,
            7,
            path.to_str().expect("utf-8").as_bytes().to_vec(),
        );
        let reply = sole_reply(&rx);
        let still_there = path.exists();
        let _ = std::fs::remove_file(&path);

        assert_eq!(reply, reference, "refusal must look like a failed open");
        assert!(handler.buffer().image_store().get(7).is_none());
        assert!(!has_any_placement(&handler));
        assert!(still_there);
    }

    #[test]
    fn asking_t_f_keeps_the_command_and_does_not_read_until_it_is_answered() {
        let (mut handler, rx) = kitty_handler();
        let reference = missing_file_reply(&mut handler, &rx);
        handler.set_host_capabilities(HostCapabilities {
            kitty_file_transmission: KittyFileTransmission::Ask,
            ..HostCapabilities::default()
        });

        let path = write_unique_png("freminal_gate_ask_f_");
        transmit_kitty_file(
            &mut handler,
            KittyTransmission::File,
            7,
            path.to_str().expect("utf-8").as_bytes().to_vec(),
        );
        let replies = drain_pty_text(&rx);
        let still_there = path.exists();
        let waiting = handler.input_hold();

        // A refusal of the kept command is exactly a failed open.
        let id = handler
            .take_window_commands()
            .into_iter()
            .find_map(|command| match command {
                freminal_common::buffer_states::window_manipulation::WindowManipulation::RequestConsent { id, .. } => Some(id),
                _ => None,
            })
            .expect("a consent request was queued");
        let _ = handler.deliver_consent(
            id,
            freminal_common::buffer_states::consent::ConsentAnswer::Decided(
                freminal_common::buffer_states::consent::ConsentDecision::Denied,
            ),
        );
        let refusal = sole_reply(&rx);
        let _ = std::fs::remove_file(&path);

        assert!(replies.is_empty(), "no reply while the user is asked");
        assert_eq!(waiting, crate::terminal_handler::InputHold::Held);
        assert_eq!(refusal, reference, "a denial must look like a failed open");
        assert!(handler.buffer().image_store().get(7).is_none());
        assert!(!has_any_placement(&handler));
        assert!(still_there);
    }

    #[test]
    fn refused_t_t_does_not_read_or_delete_a_marked_temp_file() {
        let (mut handler, rx) = kitty_handler();
        let reference = missing_file_reply(&mut handler, &rx);

        let path = write_unique_png("tty-graphics-protocol-gate-");
        transmit_kitty_file(
            &mut handler,
            KittyTransmission::TempFile,
            7,
            path.to_str().expect("utf-8").as_bytes().to_vec(),
        );
        let reply = sole_reply(&rx);
        let survived = path.exists();
        let _ = std::fs::remove_file(&path);

        assert_eq!(reply, reference);
        assert!(handler.buffer().image_store().get(7).is_none());
        assert!(survived, "a refused t=t must not delete the file");
    }

    #[test]
    #[cfg(unix)]
    fn refused_t_s_does_not_read_or_unlink_an_existing_object() {
        use nix::fcntl::OFlag;
        use nix::sys::mman::shm_open;
        use nix::sys::stat::Mode;

        let (mut handler, rx) = kitty_handler();
        let reference = missing_file_reply(&mut handler, &rx);

        let pixels: Vec<u8> = vec![255, 0, 0, 255, 0, 255, 0, 255];
        let name = create_test_shm_object(&pixels);
        let _cleanup = ShmGuard(name.clone());
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                transmission: Some(KittyTransmission::SharedMemory),
                src_width: Some(2),
                src_height: Some(1),
                data_size: Some(u32::try_from(pixels.len()).expect("fits")),
                image_id: Some(7),
                ..KittyControlData::default()
            },
            payload: name.clone().into_bytes(),
        });
        let reply = sole_reply(&rx);
        let still_there = shm_open(name.as_str(), OFlag::O_RDONLY, Mode::empty()).is_ok();

        assert_eq!(reply, reference);
        assert!(handler.buffer().image_store().get(7).is_none());
        assert!(still_there, "a refused t=s must not unlink the object");
    }

    #[test]
    fn the_gate_follows_live_capability_changes() {
        let (mut handler, rx) = kitty_handler();
        let path = write_unique_png("freminal_gate_live_");
        let payload = path.to_str().expect("utf-8").as_bytes().to_vec();

        transmit_kitty_file(&mut handler, KittyTransmission::File, 7, payload.clone());
        let refused = sole_reply(&rx);
        assert!(refused.contains(KITTY_FILE_ERROR_RESPONSE));
        assert!(handler.buffer().image_store().get(7).is_none());

        handler.set_host_capabilities(HostCapabilities {
            kitty_file_transmission: KittyFileTransmission::Allowed,
            ..HostCapabilities::default()
        });
        transmit_kitty_file(&mut handler, KittyTransmission::File, 8, payload.clone());
        assert!(handler.buffer().image_store().get(8).is_some());
        drain_pty_text(&rx);

        handler.set_host_capabilities(HostCapabilities::default());
        transmit_kitty_file(&mut handler, KittyTransmission::File, 9, payload);
        let _ = std::fs::remove_file(&path);
        assert!(handler.buffer().image_store().get(9).is_none());
        assert!(sole_reply(&rx).contains(KITTY_FILE_ERROR_RESPONSE));
    }

    /// Send `a=q i=31 q=quiet` for a 1x1 RGBA image with transmission medium
    /// `medium` and `payload` as its data (or path, or object name).
    fn query_with_payload(
        handler: &mut TerminalHandler,
        medium: KittyTransmission,
        payload: Vec<u8>,
        quiet: u8,
    ) {
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                format: Some(KittyFormat::Rgba),
                transmission: Some(medium),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(31),
                quiet,
                ..KittyControlData::default()
            },
            payload,
        });
    }

    /// Send `a=q i=31 q=quiet` with transmission medium `medium` and a path
    /// that does not exist.
    fn query_with_medium(handler: &mut TerminalHandler, medium: KittyTransmission, quiet: u8) {
        query_with_payload(handler, medium, b"/nonexistent".to_vec(), quiet);
    }

    #[test]
    fn query_for_a_refused_medium_gets_the_uniform_file_error() {
        for medium in [
            KittyTransmission::File,
            KittyTransmission::TempFile,
            KittyTransmission::SharedMemory,
        ] {
            let (mut handler, rx) = kitty_handler();
            query_with_medium(&mut handler, medium, 0);
            let reply = sole_reply(&rx);
            assert!(
                reply.contains(KITTY_FILE_ERROR_RESPONSE),
                "{medium:?}: {reply:?}"
            );
            assert!(!reply.contains(";OK"), "{medium:?}: {reply:?}");
        }
    }

    #[test]
    fn query_for_a_refused_medium_honours_quiet() {
        let (mut handler, rx) = kitty_handler();
        // q=1 only suppresses OK, so the error is still sent.
        query_with_medium(&mut handler, KittyTransmission::File, 1);
        assert!(sole_reply(&rx).contains(KITTY_FILE_ERROR_RESPONSE));
        // q=2 suppresses everything.
        query_with_medium(&mut handler, KittyTransmission::File, 2);
        let leftover = drain_pty_text(&rx);
        assert_eq!(leftover, Vec::<String>::new(), "q=2 must send nothing");
    }

    #[test]
    fn query_for_an_allowed_or_direct_medium_answers_by_the_load_outcome() {
        // Direct data needs no consent: valid data answers OK even while file
        // transmission is refused.
        let (mut refusing, rx) = kitty_handler();
        query_with_payload(
            &mut refusing,
            KittyTransmission::Direct,
            vec![1, 2, 3, 4],
            0,
        );
        assert!(sole_reply(&rx).contains("i=31;OK"));

        // With files allowed, a path that does not exist fails the load
        // exactly as a failed open does, and no medium answers OK without
        // having read anything.
        let (mut allowing, rx) = kitty_handler_allowing_files();
        for medium in [
            KittyTransmission::File,
            KittyTransmission::TempFile,
            KittyTransmission::SharedMemory,
        ] {
            query_with_medium(&mut allowing, medium, 0);
            let reply = sole_reply(&rx);
            assert!(
                reply.contains(&format!("i=31;{KITTY_FILE_ERROR_RESPONSE}")),
                "{medium:?}: {reply:?}"
            );
        }

        query_with_payload(
            &mut allowing,
            KittyTransmission::Direct,
            vec![1, 2, 3, 4],
            0,
        );
        assert!(sole_reply(&rx).contains("i=31;OK"));
    }

    /// Store a 1x1 RGBA image as `i=31` (transmit only) and drain its reply.
    /// Its single pixel is `[9, 9, 9, 255]`.
    fn store_image_31(handler: &mut TerminalHandler, rx: &crossbeam_channel::Receiver<PtyWrite>) {
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(31),
                ..KittyControlData::default()
            },
            payload: vec![9, 9, 9, 255],
        });
        assert!(sole_reply(rx).contains("i=31;OK"));
    }

    /// Assert the store still holds exactly image 31 with its original pixel.
    fn assert_only_image_31_untouched(handler: &TerminalHandler) {
        let store = handler.buffer().image_store();
        assert_eq!(store.len(), 1, "a query must not add or remove images");
        let image = store.get(31).expect("image 31 survives the query");
        assert_eq!(&image.pixels[..], &[9, 9, 9, 255]);
    }

    #[test]
    fn query_loads_rgb_rgba_and_png_without_touching_the_store() {
        let (mut handler, rx) = kitty_handler();
        store_image_31(&mut handler, &rx);
        let cursor_before = handler.cursor_pos();

        let png = make_test_png();
        for (format, width, height, payload) in [
            (KittyFormat::Rgb, 1, 1, vec![1, 2, 3]),
            (KittyFormat::Rgba, 1, 1, vec![1, 2, 3, 4]),
            (KittyFormat::Png, 0, 0, png),
        ] {
            handler.handle_kitty_graphics(KittyGraphicsCommand {
                control: KittyControlData {
                    action: Some(KittyAction::Query),
                    format: Some(format),
                    src_width: (width != 0).then_some(width),
                    src_height: (height != 0).then_some(height),
                    image_id: Some(31),
                    ..KittyControlData::default()
                },
                payload,
            });
            let reply = sole_reply(&rx);
            assert!(reply.contains("i=31;OK"), "{format:?}: {reply:?}");
            assert_only_image_31_untouched(&handler);
        }

        assert!(!has_any_placement(&handler), "nothing is placed");
        assert_eq!(handler.cursor_pos(), cursor_before, "the cursor stays put");
    }

    #[test]
    fn query_with_an_undecodable_png_answers_ebadpng() {
        let (mut handler, rx) = kitty_handler();
        store_image_31(&mut handler, &rx);

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                format: Some(KittyFormat::Png),
                image_id: Some(31),
                ..KittyControlData::default()
            },
            payload: b"definitely not a PNG".to_vec(),
        });

        assert!(sole_reply(&rx).contains("i=31;EBADPNG:PNG decode failed"));
        assert_only_image_31_untouched(&handler);
    }

    #[test]
    fn query_without_data_answers_enodata_like_a_transmit() {
        let (mut handler, rx) = kitty_handler();

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                image_id: Some(31),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });

        assert!(sole_reply(&rx).contains("i=31;ENODATA:no payload"));
    }

    #[test]
    fn query_runs_the_dimension_checks_of_a_transmit() {
        let (mut handler, rx) = kitty_handler();

        // No `s=` / `v=` for a raw format.
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                format: Some(KittyFormat::Rgba),
                image_id: Some(31),
                ..KittyControlData::default()
            },
            payload: vec![1, 2, 3, 4],
        });
        assert!(sole_reply(&rx).contains("i=31;EINVAL"));

        // Too much data for the declared 1x1 image.
        query_with_payload(&mut handler, KittyTransmission::Direct, vec![0; 8], 0);
        assert!(sole_reply(&rx).contains("i=31;EFBIG"));
    }

    #[test]
    fn query_without_an_image_id_loads_but_stays_silent() {
        let (mut handler, rx) = kitty_handler();

        for (image_id, image_number) in [(None, None), (None, Some(5))] {
            handler.handle_kitty_graphics(KittyGraphicsCommand {
                control: KittyControlData {
                    action: Some(KittyAction::Query),
                    format: Some(KittyFormat::Rgba),
                    src_width: Some(1),
                    src_height: Some(1),
                    image_id,
                    image_number,
                    ..KittyControlData::default()
                },
                // Neither valid data nor a failure may be answered.
                payload: vec![1, 2],
            });
            assert_eq!(drain_pty_text(&rx), Vec::<String>::new());
        }
        assert!(handler.buffer().image_store().is_empty());
    }

    #[test]
    fn query_through_a_readable_file_answers_ok_and_stores_nothing() {
        let (mut handler, rx) = kitty_handler_allowing_files();
        store_image_31(&mut handler, &rx);

        let path = write_unique_png("freminal_query_f_");
        query_with_png_file(&mut handler, KittyTransmission::File, &path);
        let reply = sole_reply(&rx);
        let still_there = path.exists();
        let _ = std::fs::remove_file(&path);

        assert!(reply.contains("i=31;OK"), "{reply:?}");
        assert!(still_there, "t=f never deletes the file");
        assert_only_image_31_untouched(&handler);
    }

    #[test]
    fn query_through_a_marked_temp_file_consumes_it() {
        let (mut handler, rx) = kitty_handler_allowing_files();
        store_image_31(&mut handler, &rx);

        let path = write_unique_png("tty-graphics-protocol-query-");
        query_with_png_file(&mut handler, KittyTransmission::TempFile, &path);
        let reply = sole_reply(&rx);
        let survived = path.exists();
        let _ = std::fs::remove_file(&path);

        assert!(reply.contains("i=31;OK"), "{reply:?}");
        assert!(
            !survived,
            "a marked t=t file is consumed by a query as by a transmit"
        );
        assert_only_image_31_untouched(&handler);
    }

    #[test]
    fn query_through_a_refused_file_does_not_delete_a_marked_temp_file() {
        let (mut handler, rx) = kitty_handler();

        let path = write_unique_png("tty-graphics-protocol-refused-query-");
        query_with_png_file(&mut handler, KittyTransmission::TempFile, &path);
        let reply = sole_reply(&rx);
        let survived = path.exists();
        let _ = std::fs::remove_file(&path);

        assert!(reply.contains(KITTY_FILE_ERROR_RESPONSE), "{reply:?}");
        assert!(survived, "a refused query must not delete the file");
    }

    /// Send `a=q i=31 f=100` with the given file `medium` naming `path`.
    fn query_with_png_file(
        handler: &mut TerminalHandler,
        medium: KittyTransmission,
        path: &std::path::Path,
    ) {
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                format: Some(KittyFormat::Png),
                transmission: Some(medium),
                image_id: Some(31),
                ..KittyControlData::default()
            },
            payload: path.to_str().expect("utf-8").as_bytes().to_vec(),
        });
    }

    #[test]
    fn chunked_query_loads_once_on_the_final_chunk() {
        let (mut handler, rx) = kitty_handler();
        store_image_31(&mut handler, &rx);

        // A 2x1 RGBA query split across a first chunk and an `a=q` repeat.
        let first = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(1),
                image_id: Some(31),
                more_data: true,
                ..KittyControlData::default()
            },
            payload: vec![1, 2, 3, 4],
        };
        handler.handle_kitty_graphics(first);
        assert!(kitty_receiving(&handler));
        assert_eq!(drain_pty_text(&rx), Vec::<String>::new(), "no early reply");

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                ..KittyControlData::default()
            },
            payload: vec![5, 6, 7, 8],
        });

        assert!(kitty_idle(&handler));
        assert!(sole_reply(&rx).contains("i=31;OK"));
        assert_only_image_31_untouched(&handler);
    }

    #[test]
    fn chunked_query_with_short_data_answers_enodata() {
        let (mut handler, rx) = kitty_handler();

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(1),
                image_id: Some(31),
                more_data: true,
                ..KittyControlData::default()
            },
            payload: vec![1, 2, 3, 4],
        });
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData::default(),
            payload: vec![5, 6],
        });

        assert!(kitty_idle(&handler));
        assert!(sole_reply(&rx).contains("i=31;ENODATA:insufficient image data"));
    }

    /// A transmit-only first chunk of a 2x1 RGBA image `i=51`.
    fn first_chunk_of_a_2x1_transmit() -> KittyGraphicsCommand {
        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(1),
                image_id: Some(51),
                more_data: true,
                ..KittyControlData::default()
            },
            payload: vec![1, 2, 3, 4],
        }
    }

    #[test]
    fn a_continuation_repeating_the_transfer_action_continues_it() {
        let (mut handler, rx) = kitty_handler();

        handler.handle_kitty_graphics(first_chunk_of_a_2x1_transmit());
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                ..KittyControlData::default()
            },
            payload: vec![5, 6, 7, 8],
        });

        assert!(kitty_idle(&handler));
        assert_eq!(handler.buffer().image_store().len(), 1);
        let image = handler
            .buffer()
            .image_store()
            .get(51)
            .expect("the transfer completed as one image");
        assert_eq!(&image.pixels[..], &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(sole_reply(&rx).contains("i=51;OK"));
    }

    #[test]
    fn a_continuation_naming_a_different_action_discards_the_transfer() {
        let (mut handler, _rx) = kitty_handler();

        handler.handle_kitty_graphics(first_chunk_of_a_2x1_transmit());
        assert!(kitty_receiving(&handler));

        // `a=T` is a new command, not the transfer's `a=t`.
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(52),
                ..KittyControlData::default()
            },
            payload: vec![5, 6, 7, 8],
        });

        assert!(kitty_idle(&handler));
        assert!(
            handler.buffer().image_store().get(51).is_none(),
            "the discarded transfer must not complete"
        );
        assert!(handler.buffer().image_store().get(52).is_some());
    }

    #[test]
    fn a_query_discards_a_transmit_transfer_in_progress() {
        let (mut handler, rx) = kitty_handler();

        handler.handle_kitty_graphics(first_chunk_of_a_2x1_transmit());
        query_with_payload(&mut handler, KittyTransmission::Direct, vec![1, 2, 3, 4], 0);

        assert!(kitty_idle(&handler));
        assert!(sole_reply(&rx).contains("i=31;OK"));
        assert!(handler.buffer().image_store().is_empty());
    }

    #[test]
    fn refusal_honours_quiet_like_a_failed_open() {
        let (mut handler, rx) = kitty_handler();
        let path = write_unique_png("freminal_gate_quiet_");
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Png),
                transmission: Some(KittyTransmission::File),
                image_id: Some(7),
                quiet: 2,
                ..KittyControlData::default()
            },
            payload: path.to_str().expect("utf-8").as_bytes().to_vec(),
        });
        let _ = std::fs::remove_file(&path);
        assert!(drain_pty_text(&rx).is_empty(), "q=2 suppresses errors");
    }

    #[test]
    fn allowed_file_failures_after_the_read_all_reply_identically() {
        use freminal_common::buffer_states::kitty_graphics::KittyCompression;

        let (mut handler, rx) = kitty_handler_allowing_files();
        let reference = missing_file_reply(&mut handler, &rx);

        // Sanity: the medium really is enabled, so the failures below happen
        // after the read rather than at the gate.
        let valid = write_unique_png("freminal_gate_valid_");
        transmit_kitty_file(
            &mut handler,
            KittyTransmission::File,
            8,
            valid.to_str().expect("utf-8").as_bytes().to_vec(),
        );
        let _ = std::fs::remove_file(&valid);
        assert!(handler.buffer().image_store().get(8).is_some());
        drain_pty_text(&rx);

        let wrong_size = write_unique_bytes("freminal_gate_size_", &[0_u8; 4]);
        let not_a_png = write_unique_bytes("freminal_gate_png_", b"definitely not a PNG");
        let not_zlib = write_unique_bytes("freminal_gate_zlib_", b"definitely not zlib");
        let empty = write_unique_bytes("freminal_gate_empty_", &[]);

        // The file holds 4 bytes; a 2x2 RGBA image needs 16.
        let size_mismatch = send_file_with(
            &mut handler,
            &rx,
            &KittyControlData {
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                ..KittyControlData::default()
            },
            &wrong_size,
        );
        let png_failure = send_file_with(
            &mut handler,
            &rx,
            &KittyControlData {
                format: Some(KittyFormat::Png),
                ..KittyControlData::default()
            },
            &not_a_png,
        );
        let rgb_mismatch = send_file_with(
            &mut handler,
            &rx,
            &KittyControlData {
                format: Some(KittyFormat::Rgb),
                src_width: Some(2),
                src_height: Some(2),
                ..KittyControlData::default()
            },
            &wrong_size,
        );
        // A readable file with no dimensions given: still the same reply, so
        // the absence of an error about `s=` cannot confirm the read worked.
        let missing_dimensions = send_file_with(
            &mut handler,
            &rx,
            &KittyControlData {
                format: Some(KittyFormat::Rgba),
                ..KittyControlData::default()
            },
            &wrong_size,
        );
        let zlib_failure = send_file_with(
            &mut handler,
            &rx,
            &KittyControlData {
                format: Some(KittyFormat::Rgba),
                compression: Some(KittyCompression::Zlib),
                src_width: Some(1),
                src_height: Some(1),
                ..KittyControlData::default()
            },
            &not_zlib,
        );
        // A zero-sized RGBA image from an empty file.
        let zero_dimension = send_file_with(
            &mut handler,
            &rx,
            &KittyControlData {
                format: Some(KittyFormat::Rgba),
                src_width: Some(0),
                src_height: Some(0),
                ..KittyControlData::default()
            },
            &empty,
        );

        for path in [&wrong_size, &not_a_png, &not_zlib, &empty] {
            let _ = std::fs::remove_file(path);
        }

        assert!(reference.contains(KITTY_FILE_ERROR_RESPONSE));
        for (what, reply) in [
            ("RGBA size mismatch", size_mismatch),
            ("PNG decode failure", png_failure),
            ("RGB size mismatch", rgb_mismatch),
            ("missing dimensions", missing_dimensions),
            ("zlib failure", zlib_failure),
            ("zero dimension", zero_dimension),
        ] {
            assert_eq!(reply, reference, "{what}");
        }
        assert!(handler.buffer().image_store().get(7).is_none());
    }

    #[test]
    fn direct_transmission_keeps_its_detailed_failure_replies() {
        // The gate and the uniform reply are for host-reading media only.
        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Png),
                image_id: Some(7),
                ..KittyControlData::default()
            },
            payload: b"definitely not a PNG".to_vec(),
        });
        assert!(sole_reply(&rx).contains("EBADPNG:PNG decode failed"));
    }

    #[test]
    fn kitty_temp_file_transmission_reads_and_deletes() {
        use freminal_common::buffer_states::kitty_graphics::KittyTransmission;

        let (mut handler, _rx) = kitty_handler_allowing_files();

        let path = write_unique_png("tty-graphics-protocol-");
        let payload = path
            .to_str()
            .expect("non-UTF-8 temp path")
            .as_bytes()
            .to_vec();

        transmit_kitty_file(&mut handler, KittyTransmission::TempFile, 998, payload);

        assert!(
            handler.buffer().image_store().get(998).is_some(),
            "Expected image id=998 in the store after t=t transmission"
        );
        assert!(
            !path.exists(),
            "tty-graphics-protocol temp file should be deleted after t=t transmission"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn kitty_temp_file_without_marker_is_read_but_not_deleted() {
        use freminal_common::buffer_states::kitty_graphics::KittyTransmission;

        let (mut handler, _rx) = kitty_handler_allowing_files();

        let path = write_unique_png("freminal_unmarked_");
        let payload = path
            .to_str()
            .expect("non-UTF-8 temp path")
            .as_bytes()
            .to_vec();

        transmit_kitty_file(&mut handler, KittyTransmission::TempFile, 990, payload);

        let stored = handler.buffer().image_store().get(990).is_some();
        let survived = path.exists();
        let _ = std::fs::remove_file(&path);

        assert!(stored, "file should still be read for t=t");
        assert!(survived, "t=t must not delete a file lacking the marker");
    }

    #[test]
    #[cfg(unix)]
    fn kitty_temp_file_symlink_reads_target_and_spares_unmarked_target() {
        use freminal_common::buffer_states::kitty_graphics::KittyTransmission;

        let (mut handler, _rx) = kitty_handler_allowing_files();

        // The target has no marker; only the symlink's name does. The path
        // is canonicalised first, so the read follows the link and the
        // deletion gate sees the (unmarked) target path.
        let target = write_unique_png("freminal_symlink_target_");
        let link = std::env::temp_dir().join(format!(
            "tty-graphics-protocol-link-{}",
            target
                .file_name()
                .expect("file name")
                .to_str()
                .expect("utf-8")
        ));
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        let payload = link.to_str().expect("utf-8").as_bytes().to_vec();

        transmit_kitty_file(&mut handler, KittyTransmission::TempFile, 985, payload);

        let stored = handler.buffer().image_store().get(985).is_some();
        let target_survived = target.exists();
        let link_survived = link.symlink_metadata().is_ok();
        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_file(&target);

        assert!(stored, "the symlink's target should be read");
        assert!(target_survived, "an unmarked target must not be deleted");
        assert!(link_survived, "the symlink itself must not be deleted");
    }

    #[test]
    #[cfg(unix)]
    fn kitty_open_refuses_symlink_final_component() {
        let target = write_unique_png("freminal_nofollow_target_");
        let link = std::env::temp_dir().join(format!(
            "freminal_nofollow_link_{}",
            target
                .file_name()
                .expect("file name")
                .to_str()
                .expect("utf-8")
        ));
        std::os::unix::fs::symlink(&target, &link).expect("symlink");

        let result = open_regular_kitty_file(&link);
        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_file(&target);

        assert!(
            matches!(result, Err(HostFileError::Open(_))),
            "O_NOFOLLOW must refuse a symlink as the final component"
        );
    }

    #[test]
    fn kitty_windows_guard_allows_only_local_drive_paths() {
        for allowed in [r"C:\img\x.png", "c:/img/x.png"] {
            assert!(kitty_path_allowed_on_windows(allowed), "{allowed:?}");
        }
        for refused in [
            r"\\host\share\x.png",
            "//host/share/x.png",
            r"\\?\C:\x.png",
            r"\\?\UNC\host\share\x.png",
            r"\\.\pipe\x",
            "C:x.png",
            "C:",
            r"\x.png",
            "x.png",
            "",
        ] {
            assert!(!kitty_path_allowed_on_windows(refused), "{refused:?}");
        }
    }

    #[test]
    fn kitty_file_fate_deletes_only_a_consumed_marked_temp_file() {
        use super::{KittyFileFate, KittyFileUse, kitty_file_fate};

        let marked = write_unique_png("tty-graphics-protocol-fate-");
        let unmarked = write_unique_png("freminal_fate_unmarked_");
        let marked_canonical = std::fs::canonicalize(&marked).expect("canonicalise");
        let unmarked_canonical = std::fs::canonicalize(&unmarked).expect("canonicalise");
        let outside = std::path::Path::new("/nonexistent/tty-graphics-protocol/x.png");
        let _ = std::fs::remove_file(&marked);
        let _ = std::fs::remove_file(&unmarked);

        assert_eq!(
            kitty_file_fate(KittyFileUse::Consume, &marked_canonical),
            KittyFileFate::Delete
        );
        assert_eq!(
            kitty_file_fate(KittyFileUse::Read, &marked_canonical),
            KittyFileFate::Keep,
            "t=f never deletes"
        );
        assert_eq!(
            kitty_file_fate(KittyFileUse::Consume, &unmarked_canonical),
            KittyFileFate::Keep,
            "a file without the marker is kept"
        );
        assert_eq!(
            kitty_file_fate(KittyFileUse::Consume, outside),
            KittyFileFate::Keep,
            "a marked file outside a temporary directory is kept"
        );
    }

    #[test]
    #[cfg(windows)]
    fn kitty_load_consume_deletes_the_file_by_handle() {
        let path = write_unique_png("tty-graphics-protocol-handle-");

        let loaded = load_kitty_file(
            path.to_str().expect("utf-8").as_bytes(),
            KittyFileUse::Consume,
            FileWindow::default(),
        )
        .expect("load");
        let gone = !path.exists();
        let confirmed = delete_kitty_temp_file(&loaded);
        let _ = std::fs::remove_file(&path);

        assert!(!loaded.data.is_empty(), "the file was read");
        assert!(gone, "the handle that read the file deleted it on close");
        assert!(confirmed.is_ok(), "{confirmed:?}");
    }

    #[test]
    #[cfg(windows)]
    fn kitty_load_read_leaves_the_file_in_place() {
        let path = write_unique_png("tty-graphics-protocol-keep-");

        let loaded = load_kitty_file(
            path.to_str().expect("utf-8").as_bytes(),
            KittyFileUse::Read,
            FileWindow::default(),
        )
        .expect("load");
        let survived = path.exists();
        let _ = std::fs::remove_file(&path);

        assert!(!loaded.data.is_empty(), "the file was read");
        assert!(survived, "t=f must not delete the file");
    }

    #[test]
    #[cfg(windows)]
    fn kitty_load_consume_deletes_a_file_another_handle_holds_open() {
        let path = write_unique_png("tty-graphics-protocol-shared-");
        let other = std::fs::File::open(&path).expect("open the file as another reader");

        let loaded = load_kitty_file(
            path.to_str().expect("utf-8").as_bytes(),
            KittyFileUse::Consume,
            FileWindow::default(),
        );
        drop(other);
        let gone = !path.exists();
        let _ = std::fs::remove_file(&path);

        assert!(
            loaded.is_ok(),
            "the share mode must admit another reader: {:?}",
            loaded.err()
        );
        assert!(gone, "the file goes once the last handle closes");
    }

    #[test]
    fn kitty_delete_open_refusal_falls_back_only_for_sharing_and_access_errors() {
        for code in [WIN32_ERROR_SHARING_VIOLATION, WIN32_ERROR_ACCESS_DENIED] {
            assert!(
                delete_open_refusal_allows_plain_read(&std::io::Error::from_raw_os_error(code)),
                "os error {code} falls back to a plain read"
            );
        }
        for code in [2, 3, 123] {
            assert!(
                !delete_open_refusal_allows_plain_read(&std::io::Error::from_raw_os_error(code)),
                "os error {code} does not fall back"
            );
        }
        assert!(
            !delete_open_refusal_allows_plain_read(&std::io::Error::other("no os error")),
            "an error without an OS code does not fall back"
        );
    }

    #[test]
    fn kitty_reparse_point_attribute_is_detected() {
        assert!(is_reparse_point_attributes(0x0000_0400));
        assert!(is_reparse_point_attributes(0x0000_0420));
        assert!(!is_reparse_point_attributes(0x0000_0020));
        assert!(!is_reparse_point_attributes(0));
    }

    #[test]
    fn kitty_handle_path_check_is_an_exact_comparison() {
        use std::ffi::OsStr;
        use std::path::Path;

        let canonical = Path::new(r"\\?\C:\Temp\tty-graphics-protocol-x.png");
        assert_eq!(
            check_handle_path(
                OsStr::new(r"\\?\C:\Temp\tty-graphics-protocol-x.png"),
                canonical
            ),
            HandlePathCheck::Matched
        );
        for different in [
            r"\\?\C:\Temp\tty-graphics-protocol-y.png",
            r"\\?\C:\Temp\TTY-GRAPHICS-PROTOCOL-X.PNG",
            r"\\?\D:\Temp\tty-graphics-protocol-x.png",
            r"C:\Temp\tty-graphics-protocol-x.png",
            "",
        ] {
            assert_eq!(
                check_handle_path(OsStr::new(different), canonical),
                HandlePathCheck::Mismatched,
                "{different:?}"
            );
        }
    }

    #[test]
    fn kitty_final_path_step_bounds_the_retry() {
        // Failure and a missing length.
        assert_eq!(final_path_step(0, 1024), FinalPathStep::Failed);
        // A path that fits, with room for the NUL.
        assert_eq!(final_path_step(1, 1024), FinalPathStep::Complete(1));
        assert_eq!(final_path_step(1023, 1024), FinalPathStep::Complete(1023));
        // A path that needs a larger buffer: the reported size includes the NUL.
        assert_eq!(final_path_step(1025, 1024), FinalPathStep::Retry(1025));
        assert_eq!(
            final_path_step(u32::try_from(MAX_FINAL_PATH_UNITS).unwrap(), 1024),
            FinalPathStep::Retry(MAX_FINAL_PATH_UNITS)
        );
        // Beyond the extended-length path limit nothing is allocated.
        assert_eq!(
            final_path_step(u32::try_from(MAX_FINAL_PATH_UNITS + 1).unwrap(), 1024),
            FinalPathStep::Failed
        );
        assert_eq!(final_path_step(u32::MAX, 1024), FinalPathStep::Failed);
        // An answer that does not grow the buffer cannot make progress.
        assert_eq!(final_path_step(1024, 1024), FinalPathStep::Failed);
    }

    #[test]
    #[cfg(windows)]
    fn kitty_windows_reparse_attribute_constant_matches_windows_sys() {
        assert_eq!(
            WIN32_FILE_ATTRIBUTE_REPARSE_POINT,
            windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
        );
    }

    #[test]
    #[cfg(windows)]
    fn kitty_load_consume_falls_back_when_another_handle_forbids_delete() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

        let path = write_unique_png("tty-graphics-protocol-nodelete-");
        let other = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&path)
            .expect("open the file without FILE_SHARE_DELETE");

        let loaded = load_kitty_file(
            path.to_str().expect("utf-8").as_bytes(),
            KittyFileUse::Consume,
            FileWindow::default(),
        );
        drop(other);
        let survived = path.exists();
        let _ = std::fs::remove_file(&path);

        let loaded = loaded.expect("the image still loads");
        assert!(!loaded.data.is_empty(), "the file was read");
        assert_eq!(loaded.fate, KittyFileFate::Keep, "deletion was skipped");
        assert!(survived, "the file is left in place");
    }

    #[test]
    #[cfg(windows)]
    fn kitty_delete_open_rejects_a_link_without_touching_its_target() {
        let target = write_unique_png("tty-graphics-protocol-target-");
        let link = target.with_file_name(format!(
            "tty-graphics-protocol-link-{}.png",
            target
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("link")
        ));
        if let Err(e) = std::os::windows::fs::symlink_file(&target, &link) {
            eprintln!("skipping: cannot create a symlink without privilege: {e}");
            let _ = std::fs::remove_file(&target);
            return;
        }

        let result = open_regular_kitty_file_for_delete(&link);
        let target_survived = target.exists();
        let link_survived = link.symlink_metadata().is_ok();
        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_file(&target);

        assert!(
            matches!(result, Err(KittyFileError::NotRegularFile)),
            "a link must be rejected, got {:?}",
            result.map(|_| ())
        );
        assert!(target_survived, "the link's target must not be deleted");
        assert!(link_survived, "the link itself must not be deleted");
    }

    #[test]
    #[cfg(windows)]
    fn kitty_load_refuses_unc_path_before_touching_the_filesystem() {
        let result = load_kitty_file(
            b"\\\\host\\share\\x.png",
            KittyFileUse::Read,
            FileWindow::default(),
        );
        assert!(
            matches!(result, Err(KittyFileError::NotLocalPath)),
            "a UNC path must be refused without resolving it"
        );
    }

    #[test]
    #[cfg(unix)]
    fn kitty_verify_opened_file_rejects_path_naming_another_file() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let a = std::fs::canonicalize(dir.path())
            .expect("canonical dir")
            .join("a");
        let b = a.with_file_name("b");
        std::fs::write(&a, b"a").expect("write a");
        std::fs::write(&b, b"b").expect("write b");

        let opened_a = std::fs::File::open(&a).expect("open a");

        assert!(
            verify_opened_kitty_file(&opened_a, &a, &a).is_ok(),
            "handle and path agree"
        );
        // The handle is `a`, but the (re-resolved) path names `b`.
        assert!(matches!(
            verify_opened_kitty_file(&opened_a, &b, &b),
            Err(KittyFileError::ChangedDuringOpen)
        ));
        // The path now resolves somewhere other than the first canonical path.
        assert!(matches!(
            verify_opened_kitty_file(&opened_a, &b, &a),
            Err(KittyFileError::ChangedDuringOpen)
        ));
    }

    #[test]
    #[cfg(unix)]
    fn kitty_delete_refuses_entry_replaced_after_load() {
        let path = write_unique_png("tty-graphics-protocol-swap-");
        let loaded = load_kitty_file(
            path.to_str().expect("utf-8").as_bytes(),
            KittyFileUse::Consume,
            FileWindow::default(),
        )
        .expect("load");

        // Replace the entry with a different file. The replacement is created
        // while the original still exists so it cannot reuse its inode.
        let replacement = path.with_extension("replacement");
        std::fs::write(&replacement, b"replacement").expect("write replacement");
        std::fs::rename(&replacement, &path).expect("swap entry");

        let result = delete_kitty_temp_file(&loaded);
        let survived = path.exists();
        let content = std::fs::read(&path).ok();
        let _ = std::fs::remove_file(&path);

        assert!(
            matches!(result, Err(KittyFileError::DeleteTargetChanged)),
            "a swapped entry must not be deleted: {result:?}"
        );
        assert!(survived, "the replacement file must survive");
        assert_eq!(content.as_deref(), Some(&b"replacement"[..]));
    }

    #[test]
    #[cfg(unix)]
    fn kitty_delete_removes_the_file_that_was_read() {
        let path = write_unique_png("tty-graphics-protocol-direct-");
        let loaded = load_kitty_file(
            path.to_str().expect("utf-8").as_bytes(),
            KittyFileUse::Consume,
            FileWindow::default(),
        )
        .expect("load");

        let result = delete_kitty_temp_file(&loaded);
        let gone = !path.exists();
        let _ = std::fs::remove_file(&path);

        assert!(result.is_ok(), "{result:?}");
        assert!(gone, "the verified file should be unlinked");
    }

    /// The production file-size cap, as the `u64` the window reader takes.
    fn test_file_cap() -> u64 {
        u64::try_from(super::MAX_KITTY_FILE_BYTES).unwrap()
    }

    /// [`super::read_file_window`] with the production cap.
    fn read_file_window(
        file: std::fs::File,
        window: FileWindow,
    ) -> Result<Vec<u8>, KittyFileError> {
        super::read_file_window(file, window, test_file_cap())
    }

    /// A window starting past the end of a one-pixel PNG, so the read finds
    /// nothing after a successful open.
    #[cfg(unix)]
    const WINDOW_PAST_EOF: FileWindow = FileWindow {
        offset: 1 << 20,
        length: None,
        format_cap: None,
    };

    #[test]
    #[cfg(unix)]
    fn kitty_failed_read_deletes_a_marked_consumed_file() {
        let path = write_unique_png("tty-graphics-protocol-failed-read-");

        let result = load_kitty_file(
            path.to_str().expect("utf-8").as_bytes(),
            KittyFileUse::Consume,
            WINDOW_PAST_EOF,
        );
        let gone = !path.exists();
        let _ = std::fs::remove_file(&path);

        assert!(
            matches!(result, Err(KittyFileError::ShortRead)),
            "the read must fail: {:?}",
            result.map(|loaded| loaded.data.len())
        );
        assert!(gone, "a marked t=t file is deleted when the read fails");
    }

    #[test]
    #[cfg(unix)]
    fn kitty_failed_read_keeps_a_file_the_policy_does_not_delete() {
        let unmarked = write_unique_png("freminal_failed_read_unmarked_");
        let marked_read = write_unique_png("tty-graphics-protocol-failed-read-t-f-");

        let unmarked_result = load_kitty_file(
            unmarked.to_str().expect("utf-8").as_bytes(),
            KittyFileUse::Consume,
            WINDOW_PAST_EOF,
        );
        let marked_read_result = load_kitty_file(
            marked_read.to_str().expect("utf-8").as_bytes(),
            KittyFileUse::Read,
            WINDOW_PAST_EOF,
        );
        let unmarked_survived = unmarked.exists();
        let marked_read_survived = marked_read.exists();
        let _ = std::fs::remove_file(&unmarked);
        let _ = std::fs::remove_file(&marked_read);

        assert!(matches!(unmarked_result, Err(KittyFileError::ShortRead)));
        assert!(matches!(marked_read_result, Err(KittyFileError::ShortRead)));
        assert!(
            unmarked_survived,
            "a file without the marker is never deleted"
        );
        assert!(marked_read_survived, "t=f never deletes");
    }

    #[test]
    #[cfg(unix)]
    fn kitty_failed_read_of_a_file_with_fate_keep_deletes_nothing() {
        // The deletion policy refuses a marked file outside a temporary
        // directory (see the fate test above); whatever the read then does,
        // a `Keep` file is left alone.
        let path = write_unique_png("tty-graphics-protocol-keep-on-failure-");
        let canonical = std::fs::canonicalize(&path).expect("canonicalise");

        let result = super::read_vetted_kitty_file(
            &canonical,
            canonical.clone(),
            super::KittyFileFate::Keep,
            WINDOW_PAST_EOF,
            test_file_cap(),
        );
        let survived = path.exists();
        let _ = std::fs::remove_file(&path);

        assert!(matches!(result, Err(KittyFileError::ShortRead)));
        assert!(survived, "a Keep file is not deleted when its read fails");
    }

    #[test]
    #[cfg(unix)]
    fn kitty_consume_of_a_fifo_is_refused_and_not_deleted() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let fifo = dir.path().join("tty-graphics-protocol-fifo");
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).expect("mkfifo");

        let result = load_kitty_file(
            fifo.to_str().expect("utf-8").as_bytes(),
            KittyFileUse::Consume,
            FileWindow::default(),
        );

        assert!(matches!(result, Err(KittyFileError::NotRegularFile)));
        assert!(fifo.exists(), "a file that is not regular is not deleted");
    }

    #[test]
    #[cfg(unix)]
    fn kitty_too_large_file_is_deleted_only_when_marked() {
        const CAP: u64 = 16;
        let contents = [7u8; 64];
        let marked = write_unique_bytes("tty-graphics-protocol-too-large-", &contents);
        let unmarked = write_unique_bytes("freminal_too_large_unmarked_", &contents);
        let exact = write_unique_bytes("tty-graphics-protocol-exact-cap-", &contents[..16]);

        let read = |path: &std::path::Path, cap: u64| {
            let canonical = std::fs::canonicalize(path).expect("canonicalise");
            let fate = super::kitty_file_fate(KittyFileUse::Consume, &canonical);
            super::read_vetted_kitty_file(
                &canonical,
                canonical.clone(),
                fate,
                FileWindow::default(),
                cap,
            )
        };
        let marked_result = read(&marked, CAP);
        let unmarked_result = read(&unmarked, CAP);
        let exact_result = read(&exact, CAP);
        let marked_survived = marked.exists();
        let unmarked_survived = unmarked.exists();
        let exact_survived = exact.exists();
        for path in [&marked, &unmarked, &exact] {
            let _ = std::fs::remove_file(path);
        }

        assert!(matches!(marked_result, Err(KittyFileError::TooLarge)));
        assert!(!marked_survived, "a marked file over the cap is deleted");
        assert!(matches!(unmarked_result, Err(KittyFileError::TooLarge)));
        assert!(unmarked_survived, "an unmarked file over the cap is kept");
        assert_eq!(exact_result.map(|loaded| loaded.data.len()).ok(), Some(16));
        assert!(
            exact_survived,
            "a file exactly at the cap is read, and the caller deletes it afterwards"
        );
    }

    #[test]
    #[cfg(unix)]
    fn kitty_failed_open_verification_does_not_delete_a_swapped_entry() {
        let path = write_unique_png("tty-graphics-protocol-swapped-");
        let canonical = std::fs::canonicalize(&path).expect("canonicalise");
        let opened = open_regular_kitty_file(&canonical).expect("open");

        // Replace the entry after the open. The replacement is created while
        // the original still exists so it cannot reuse its inode.
        let replacement = path.with_extension("replacement");
        std::fs::write(&replacement, b"replacement").expect("write replacement");
        std::fs::rename(&replacement, &path).expect("swap entry");

        let result = super::read_opened_kitty_file(
            opened,
            &path,
            canonical,
            super::KittyFileFate::Delete,
            FileWindow::default(),
            test_file_cap(),
        );
        let content = std::fs::read(&path).ok();
        let _ = std::fs::remove_file(&path);

        assert!(
            matches!(result, Err(KittyFileError::ChangedDuringOpen)),
            "the swapped entry must fail verification: {:?}",
            result.map(|loaded| loaded.data.len())
        );
        assert_eq!(
            content.as_deref(),
            Some(&b"replacement"[..]),
            "the deletion is bound to the opened file, so the replacement survives"
        );
    }

    #[test]
    #[cfg(unix)]
    fn kitty_failed_open_verification_deletes_the_opened_file_when_it_is_still_there() {
        // The path resolves to a different file than the one recorded at
        // canonicalisation, but the entry at the canonical path is still the
        // opened file: it is a marked temp file and is deleted.
        let path = write_unique_png("tty-graphics-protocol-moved-");
        let canonical = std::fs::canonicalize(&path).expect("canonicalise");
        let other = write_unique_png("freminal_moved_other_");
        let opened = open_regular_kitty_file(&canonical).expect("open");

        let result = super::read_opened_kitty_file(
            opened,
            &other,
            canonical,
            super::KittyFileFate::Delete,
            FileWindow::default(),
            test_file_cap(),
        );
        let gone = !path.exists();
        let other_survived = other.exists();
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&other);

        assert!(matches!(result, Err(KittyFileError::ChangedDuringOpen)));
        assert!(gone, "the opened marked file is deleted");
        assert!(other_survived, "the file the path now names is not touched");
    }

    #[test]
    #[cfg(unix)]
    fn kitty_failed_read_of_a_marked_file_replies_the_uniform_error() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat, KittyTransmission,
        };

        let (mut handler, rx) = kitty_handler_allowing_files();
        let path = write_unique_png("tty-graphics-protocol-reply-");

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Png),
                transmission: Some(KittyTransmission::TempFile),
                image_id: Some(984),
                data_offset: Some(1 << 20),
                ..KittyControlData::default()
            },
            payload: path.to_str().expect("utf-8").as_bytes().to_vec(),
        });
        let gone = !path.exists();
        let _ = std::fs::remove_file(&path);

        assert_file_refused(&handler, &rx, 984);
        assert!(gone, "the marked file is deleted although its read failed");
    }

    #[test]
    fn kitty_file_directory_path_refused() {
        use freminal_common::buffer_states::kitty_graphics::KittyTransmission;

        let (mut handler, rx) = kitty_handler_allowing_files();
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let payload = dir.path().to_str().expect("utf-8").as_bytes().to_vec();

        transmit_kitty_file(&mut handler, KittyTransmission::File, 989, payload);

        assert_file_refused(&handler, &rx, 989);
    }

    #[test]
    #[cfg(unix)]
    fn kitty_file_fifo_refused_without_blocking() {
        use freminal_common::buffer_states::kitty_graphics::KittyTransmission;

        let (mut handler, rx) = kitty_handler_allowing_files();
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let fifo = dir.path().join("fifo");
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).expect("mkfifo");
        let payload = fifo.to_str().expect("utf-8").as_bytes().to_vec();

        transmit_kitty_file(&mut handler, KittyTransmission::File, 988, payload);

        assert_file_refused(&handler, &rx, 988);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn kitty_file_proc_path_refused() {
        use freminal_common::buffer_states::kitty_graphics::KittyTransmission;

        let (mut handler, rx) = kitty_handler_allowing_files();

        transmit_kitty_file(
            &mut handler,
            KittyTransmission::File,
            987,
            b"/proc/self/status".to_vec(),
        );

        assert_file_refused(&handler, &rx, 987);
    }

    #[test]
    fn kitty_read_capped_accepts_exactly_cap_and_rejects_more() {
        let exact = read_capped(&[7u8; 8][..], 8).expect("exactly cap is allowed");
        assert_eq!(exact.len(), 8);

        let under = read_capped(&[7u8; 3][..], 8).expect("under cap is allowed");
        assert_eq!(under.len(), 3);

        assert!(matches!(
            read_capped(&[7u8; 9][..], 8),
            Err(KittyFileError::TooLarge)
        ));
    }

    #[test]
    fn kitty_file_transmission_nonexistent_file_sends_error() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat, KittyTransmission,
        };

        let (mut handler, rx) = kitty_handler_allowing_files();

        // Build a platform-appropriate *absolute* path that does not exist.
        // A hardcoded `/tmp/...` string is not absolute on Windows (no drive
        // letter), so `read_kitty_file`'s absolute-path guard would reject it
        // before ever attempting the read — deriving from `temp_dir()` yields
        // a real absolute path on every platform, so the open is attempted
        // and fails as intended.
        let missing = std::env::temp_dir().join("freminal_this_file_does_not_exist_12345.png");
        let payload = missing
            .to_str()
            .expect("temp path is not UTF-8")
            .as_bytes()
            .to_vec();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Png),
                transmission: Some(KittyTransmission::File),
                image_id: Some(997),
                ..KittyControlData::default()
            },
            payload,
        };

        handler.handle_kitty_graphics(cmd);

        // Should NOT be in the store.
        assert!(
            handler.buffer().image_store().get(997).is_none(),
            "No image should be stored for a nonexistent file"
        );

        // An error response should have been sent.
        // Every failure of a file-backed medium replies identically; the
        // detailed ENOENT reason is logged, never sent.
        assert_file_refused(&handler, &rx, 995);
    }

    #[test]
    #[cfg(windows)]
    fn kitty_shared_memory_missing_data_size_rejected_windows() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat, KittyTransmission,
        };

        let (mut handler, rx) = kitty_handler_allowing_files();

        // No `S=` (`data_size`) supplied — Windows has no equivalent to
        // POSIX `fstat` to learn the object's size, so this must be
        // rejected before any `OpenFileMappingW` call.
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                transmission: Some(KittyTransmission::SharedMemory),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(995),
                ..KittyControlData::default()
            },
            payload: b"/kitty_shm_missing_size".to_vec(),
        };

        handler.handle_kitty_graphics(cmd);

        assert!(
            handler.buffer().image_store().get(995).is_none(),
            "No image should be stored when S= is missing on Windows"
        );

        // Every failure of a file-backed medium replies identically; the
        // detailed EINVAL reason is logged, never sent.
        assert_file_refused(&handler, &rx, 995);
    }

    #[test]
    #[cfg(windows)]
    fn kitty_shared_memory_unsafe_name_rejected_windows() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat, KittyTransmission,
        };

        for bad_name in ["/foo/bar", "/../etc/passwd"] {
            let (mut handler, rx) = kitty_handler_allowing_files();

            let cmd = KittyGraphicsCommand {
                control: KittyControlData {
                    action: Some(KittyAction::TransmitAndDisplay),
                    format: Some(KittyFormat::Rgba),
                    transmission: Some(KittyTransmission::SharedMemory),
                    src_width: Some(1),
                    src_height: Some(1),
                    data_size: Some(4),
                    image_id: Some(995),
                    ..KittyControlData::default()
                },
                payload: bad_name.as_bytes().to_vec(),
            };

            handler.handle_kitty_graphics(cmd);

            assert!(
                handler.buffer().image_store().get(995).is_none(),
                "No image should be stored for unsafe shared memory name {bad_name:?}"
            );

            // Every failure of a file-backed medium replies identically; the
            // detailed EPERM reason is logged, never sent.
            assert_file_refused(&handler, &rx, 995);
        }
    }

    /// Create a Windows named file-mapping object of `data.len().max(1)`
    /// bytes containing `data`, returning its name and the creating
    /// handle. Test-only helper for the `t=s` round-trip test below.
    ///
    /// The returned handle **must** be kept alive (not closed) until after
    /// the code under test has had a chance to `OpenFileMappingW` its own
    /// handle — Windows destroys a named mapping once every handle to it
    /// is closed, and this test is the only thing creating (and thus
    /// keeping alive) the object.
    #[cfg(windows)]
    fn create_test_shm_object_windows(
        data: &[u8],
    ) -> (String, windows_sys::Win32::Foundation::HANDLE) {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
        };

        let name = unique_shm_name();
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let size = u32::try_from(data.len().max(1)).expect("test data length fits in u32");

        // SAFETY: FFI call; `wide` is a NUL-terminated UTF-16 string that
        // lives for the duration of this call. `INVALID_HANDLE_VALUE`
        // backs the mapping with the system paging file rather than a
        // real file, per the Win32 API contract for `CreateFileMappingW`.
        let handle = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                PAGE_READWRITE,
                0,
                size,
                wide.as_ptr(),
            )
        };
        assert!(
            !handle.is_null(),
            "CreateFileMappingW should succeed in test"
        );

        if !data.is_empty() {
            // SAFETY: FFI call; `handle` was just created above with
            // capacity `size` (== `data.len()`).
            let view = unsafe { MapViewOfFile(handle, FILE_MAP_WRITE, 0, 0, data.len()) };
            let base = view.Value;
            assert!(
                !base.is_null(),
                "MapViewOfFile (write) should succeed in test"
            );
            // SAFETY: `base` is valid for `data.len()` writable bytes (the
            // mapping length just requested above).
            unsafe {
                std::ptr::copy_nonoverlapping(data.as_ptr(), base.cast::<u8>(), data.len());
            }
            // SAFETY: `view` is exactly the address returned by the
            // matching `MapViewOfFile` call above and has not been
            // unmapped yet.
            unsafe { UnmapViewOfFile(view) };
        }

        (name, handle)
    }

    #[test]
    #[cfg(windows)]
    fn kitty_shared_memory_transmission_round_trip_windows() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat, KittyTransmission,
        };
        use windows_sys::Win32::Foundation::CloseHandle;

        // 2x1 RGBA image: red pixel, green pixel.
        let pixels: Vec<u8> = vec![255, 0, 0, 255, 0, 255, 0, 255];
        let (name, creator_handle) = create_test_shm_object_windows(&pixels);

        let (mut handler, rx) = kitty_handler_allowing_files();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                transmission: Some(KittyTransmission::SharedMemory),
                src_width: Some(2),
                src_height: Some(1),
                data_size: Some(u32::try_from(pixels.len()).unwrap()),
                image_id: Some(993),
                ..KittyControlData::default()
            },
            payload: name.into_bytes(),
        };

        handler.handle_kitty_graphics(cmd);

        // Only close the creating handle *after* the code under test has
        // opened (and closed) its own handle — see the doc comment on
        // `create_test_shm_object_windows`.
        //
        // SAFETY: `creator_handle` is exactly the handle returned by the
        // matching `CreateFileMappingW` call above and has not been
        // closed yet.
        unsafe { CloseHandle(creator_handle) };

        let stored = handler
            .buffer()
            .image_store()
            .get(993)
            .expect("image should be stored from shared memory transmission");
        assert_eq!(*stored.pixels, pixels);
        assert_eq!(stored.width_px, 2);
        assert_eq!(stored.height_px, 1);

        // Only the success reply may have been sent.
        let responses = drain_pty_text(&rx);
        assert!(
            responses.iter().all(|r| r.contains(";OK")),
            "expected only an OK reply for a valid t=s transmission on Windows, got {responses:?}"
        );
    }

    #[test]
    #[cfg(unix)]
    fn kitty_shared_memory_unsafe_name_rejected() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat, KittyTransmission,
        };

        for bad_name in ["/foo/bar", "/../etc/passwd", "/proc/self/mem"] {
            let (mut handler, rx) = kitty_handler_allowing_files();

            let cmd = KittyGraphicsCommand {
                control: KittyControlData {
                    action: Some(KittyAction::TransmitAndDisplay),
                    format: Some(KittyFormat::Rgba),
                    transmission: Some(KittyTransmission::SharedMemory),
                    src_width: Some(1),
                    src_height: Some(1),
                    image_id: Some(995),
                    ..KittyControlData::default()
                },
                payload: bad_name.as_bytes().to_vec(),
            };

            handler.handle_kitty_graphics(cmd);

            assert!(
                handler.buffer().image_store().get(995).is_none(),
                "No image should be stored for unsafe shared memory name {bad_name:?}"
            );

            // Every failure of a file-backed medium replies identically; the
            // detailed EPERM reason is logged, never sent.
            assert_file_refused(&handler, &rx, 995);
        }
    }

    /// Create a POSIX shm object of `len` bytes (sparse: nothing is
    /// written), returning its unique name and the creating (read-write)
    /// descriptor.
    #[cfg(unix)]
    fn create_test_shm_sized(len: u64) -> (String, std::fs::File) {
        use nix::fcntl::OFlag;
        use nix::sys::mman::shm_open;
        use nix::sys::stat::Mode;
        use nix::unistd::ftruncate;

        let name = unique_shm_name();
        let fd = shm_open(
            name.as_str(),
            OFlag::O_CREAT | OFlag::O_RDWR,
            Mode::S_IRUSR | Mode::S_IWUSR,
        )
        .expect("shm_open (create) should succeed in test");

        let len = i64::try_from(len).expect("test length fits in i64");
        ftruncate(&fd, len).expect("ftruncate should succeed in test");
        (name, std::fs::File::from(fd))
    }

    /// Unlinks a POSIX shm object when dropped, ignoring errors, so a test
    /// whose assertion fails before its cleanup does not leak the object into
    /// `/dev/shm`. Objects the code under test already unlinked are fine: the
    /// failed `shm_unlink` is ignored.
    #[cfg(unix)]
    struct ShmGuard(String);

    #[cfg(unix)]
    impl Drop for ShmGuard {
        fn drop(&mut self) {
            let _ = nix::sys::mman::shm_unlink(self.0.as_str());
        }
    }

    /// Create a POSIX shm object of `data.len()` bytes containing `data`,
    /// returning its unique name. Test-only helper for the `t=s` round-trip
    /// tests below.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn create_test_shm_object(data: &[u8]) -> String {
        use std::os::unix::fs::FileExt as _;

        let (name, file) = create_test_shm_sized(u64::try_from(data.len()).expect("fits in u64"));
        file.write_all_at(data, 0)
            .expect("writing the test shm object should succeed");
        name
    }

    /// macOS variant: XNU shared-memory objects cannot be written with
    /// `write` / `pwrite`, only through a mapping.
    #[cfg(target_os = "macos")]
    fn create_test_shm_object(data: &[u8]) -> String {
        use nix::sys::mman::{MapFlags, ProtFlags, mmap, munmap};

        let (name, file) = create_test_shm_sized(u64::try_from(data.len()).expect("fits in u64"));
        let Some(len) = std::num::NonZeroUsize::new(data.len()) else {
            return name;
        };
        // SAFETY: the object was just sized to `data.len()` bytes; the
        // writable mapping covers exactly that and is unmapped below.
        unsafe {
            let ptr = mmap(
                None,
                len,
                ProtFlags::PROT_READ | ProtFlags::PROT_WRITE,
                MapFlags::MAP_SHARED,
                &file,
                0,
            )
            .expect("mapping the test shm object should succeed");
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.as_ptr().cast::<u8>(), data.len());
            munmap(ptr, len.get()).expect("unmapping the test shm object should succeed");
        }
        name
    }

    #[test]
    fn shm_read_bounds_table() {
        const CAP: u64 = 400 * 1024 * 1024;

        // Within the cap, S= given.
        assert_eq!(shm_read_bounds(100, 10, Some(20), None), Ok((10, 20)));
        // Without S=: read to the end of the object from the offset.
        assert_eq!(shm_read_bounds(100, 10, None, None), Ok((10, 90)));
        // Empty read at the very end is in bounds.
        assert_eq!(shm_read_bounds(100, 100, None, None), Ok((100, 0)));
        // Exactly at the cap, via S= and via the object length.
        assert_eq!(shm_read_bounds(CAP, 0, Some(CAP), None), Ok((0, CAP)));
        assert_eq!(shm_read_bounds(CAP, 0, None, None), Ok((0, CAP)));
        // Offset leaves exactly the cap remaining in a larger object.
        assert_eq!(shm_read_bounds(CAP + 7, 7, None, None), Ok((7, CAP)));
        // One past the cap via S=, even though the object is large enough.
        assert_eq!(
            shm_read_bounds(CAP + 1, 0, Some(CAP + 1), None),
            Err(ShmBoundsError::TooLarge)
        );
        // One past the cap via the object length, no S=.
        assert_eq!(
            shm_read_bounds(CAP + 1, 0, None, None),
            Err(ShmBoundsError::TooLarge)
        );
        // The cap is applied before the bounds check: an oversize S= on a
        // small object is TooLarge, never out of bounds.
        assert_eq!(
            shm_read_bounds(10, 0, Some(u64::from(u32::MAX)), None),
            Err(ShmBoundsError::TooLarge)
        );
        // The Windows shape (object_len == u64::MAX): S= above the cap.
        assert_eq!(
            shm_read_bounds(u64::MAX, 0, Some(u64::from(u32::MAX)), None),
            Err(ShmBoundsError::TooLarge)
        );
        // ... and below the cap.
        assert_eq!(shm_read_bounds(u64::MAX, 5, Some(16), None), Ok((5, 16)));
        // Range past the end of the object.
        assert_eq!(
            shm_read_bounds(100, 90, Some(11), None),
            Err(ShmBoundsError::OutOfBounds)
        );
        assert_eq!(
            shm_read_bounds(100, 101, None, None),
            Err(ShmBoundsError::OutOfBounds)
        );
        // offset + length overflows u64.
        assert_eq!(
            shm_read_bounds(u64::MAX, u64::MAX, Some(1), None),
            Err(ShmBoundsError::OutOfBounds)
        );
    }

    #[test]
    fn shm_read_bounds_clamps_to_the_format_cap() {
        const CAP: u64 = 400 * 1024 * 1024;

        // An object longer than the format needs is read only that far.
        assert_eq!(shm_read_bounds(100, 0, None, Some(40)), Ok((0, 40)));
        assert_eq!(shm_read_bounds(100, 10, None, Some(40)), Ok((10, 40)));
        // An S= past the format's size is clamped, not refused.
        assert_eq!(shm_read_bounds(100, 0, Some(80), Some(40)), Ok((0, 40)));
        // A shorter S= is kept.
        assert_eq!(shm_read_bounds(100, 0, Some(8), Some(40)), Ok((0, 8)));
        // An object shorter than the format is read whole, to be rejected
        // later as too little data.
        assert_eq!(shm_read_bounds(30, 0, None, Some(40)), Ok((0, 30)));
        // The clamp precedes the data-size cap: an oversize S= over a small
        // format is clamped rather than refused as too large ...
        assert_eq!(
            shm_read_bounds(CAP + 1, 0, Some(CAP + 1), Some(16)),
            Ok((0, 16))
        );
        // ... and a format cap above the data-size cap still hits the latter.
        assert_eq!(
            shm_read_bounds(CAP + 1, 0, None, Some(CAP + 1)),
            Err(ShmBoundsError::TooLarge)
        );
        // The range must still fit: clamped, but past the end of the object.
        assert_eq!(
            shm_read_bounds(100, 90, Some(20), Some(15)),
            Err(ShmBoundsError::OutOfBounds)
        );
    }

    #[test]
    #[cfg(unix)]
    fn shm_unlink_decision_table() {
        assert_eq!(shm_unlink_decision(1000, 1000), ShmUnlinkDecision::Unlink);
        assert_eq!(shm_unlink_decision(0, 0), ShmUnlinkDecision::Unlink);
        assert_eq!(
            shm_unlink_decision(0, 1000),
            ShmUnlinkDecision::SkipForeignOwner
        );
        assert_eq!(
            shm_unlink_decision(1001, 1000),
            ShmUnlinkDecision::SkipForeignOwner
        );
    }

    /// Removes a test fixture planted in `/dev/shm` (a FIFO or a directory)
    /// when dropped, ignoring errors.
    #[cfg(target_os = "linux")]
    struct PlantedShmPath(std::path::PathBuf);

    #[cfg(target_os = "linux")]
    impl Drop for PlantedShmPath {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    /// The `/dev/shm` path glibc and musl map the shm name `name` to.
    #[cfg(target_os = "linux")]
    fn dev_shm_path(name: &str) -> std::path::PathBuf {
        std::path::Path::new("/dev/shm").join(name.trim_start_matches('/'))
    }

    /// What a `t=s` transmission run by [`transmit_t_s_with_watchdog`] left
    /// behind: whether an image was stored, the replies sent, and the text of
    /// every warn-level log line.
    #[cfg(target_os = "linux")]
    struct TsOutcome {
        stored: bool,
        replies: Vec<String>,
        warnings: Vec<String>,
    }

    /// Run `work` on a separate thread and return its result, failing the
    /// test if it does not finish within a few seconds.
    ///
    /// The bound is a hang detector, not a timing assertion: a regression
    /// that blocks in `open` on a FIFO would otherwise hang the whole test
    /// run. On timeout the planted FIFO at `fifo` (if any) is opened for
    /// writing, which releases the blocked reader, before the test fails.
    #[cfg(target_os = "linux")]
    fn with_fifo_watchdog<T: Send + 'static>(
        fifo: Option<&std::path::Path>,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        const WATCHDOG: std::time::Duration = std::time::Duration::from_secs(10);

        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _ = done_tx.send(work());
        });

        match done_rx.recv_timeout(WATCHDOG) {
            Ok(result) => {
                worker.join().expect("watchdog worker thread");
                result
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if let Some(fifo) = fifo {
                    use nix::fcntl::OFlag;
                    use std::os::unix::fs::OpenOptionsExt as _;
                    let _ = std::fs::OpenOptions::new()
                        .write(true)
                        .custom_flags(OFlag::O_NONBLOCK.bits())
                        .open(fifo);
                }
                panic!("did not return within {WATCHDOG:?}: the open blocked");
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => match worker.join() {
                Err(panic) => std::panic::resume_unwind(panic),
                Ok(()) => panic!("watchdog worker ended without a result"),
            },
        }
    }

    /// Transmit `t=s` naming `name` (image 31) on a fresh handler, under
    /// [`with_fifo_watchdog`].
    #[cfg(target_os = "linux")]
    fn transmit_t_s_with_watchdog(name: &str, fifo: Option<&std::path::Path>) -> TsOutcome {
        use crate::log_capture::{capture, warnings};

        let payload = name.as_bytes().to_vec();
        with_fifo_watchdog(fifo, move || {
            let (mut handler, rx) = kitty_handler_allowing_files();
            let mut control = limit_control(KittyFormat::Rgba);
            control.transmission = Some(KittyTransmission::SharedMemory);
            control.src_width = Some(1);
            control.src_height = Some(1);
            let events = capture(|| {
                handler.handle_kitty_graphics(KittyGraphicsCommand { control, payload });
            });
            TsOutcome {
                stored: handler.buffer().image_store().get(31).is_some(),
                replies: drain_pty_text(&rx),
                warnings: warnings(&events)
                    .into_iter()
                    .map(|(_, text)| text.clone())
                    .collect(),
            }
        })
    }

    /// Whether `outcome` logged the refusal of a name that is not a
    /// shared-memory object (a line only the type check emits).
    #[cfg(target_os = "linux")]
    fn refused_as_not_shared_memory(outcome: &TsOutcome) -> bool {
        outcome
            .warnings
            .iter()
            .any(|text| text.contains("does not refer to a shared memory object"))
    }

    /// A FIFO planted under the shm name is refused at once with the uniform
    /// reply, and is neither read nor unlinked. Before the fix the read-only
    /// open blocked the PTY thread forever (no writer), and a FIFO the user
    /// owned was then unlinked.
    #[test]
    #[cfg(target_os = "linux")]
    fn t_s_naming_a_fifo_is_refused_without_blocking_or_unlinking() {
        use std::os::unix::fs::FileTypeExt as _;

        let name = unique_shm_name();
        let path = dev_shm_path(&name);
        nix::unistd::mkfifo(&path, nix::sys::stat::Mode::S_IRWXU).expect("mkfifo in /dev/shm");
        let _cleanup = PlantedShmPath(path.clone());

        let outcome = transmit_t_s_with_watchdog(&name, Some(&path));

        assert!(!outcome.stored, "nothing may be stored from a FIFO");
        assert_eq!(outcome.replies.len(), 1, "replies: {:?}", outcome.replies);
        assert!(
            outcome.replies[0].contains(KITTY_FILE_ERROR_RESPONSE),
            "unexpected reply: {:?}",
            outcome.replies[0]
        );
        let kind = std::fs::symlink_metadata(&path)
            .expect("the FIFO must not be unlinked")
            .file_type();
        assert!(kind.is_fifo(), "the FIFO must be left as it was");
        assert!(
            refused_as_not_shared_memory(&outcome),
            "the type check must refuse it: {:?}",
            outcome.warnings
        );
    }

    /// A directory under the shm name opens read-only without blocking, but is
    /// not a shared-memory object: refused by the type check (not merely by a
    /// failing read, which would send the same reply) and left in place.
    #[test]
    #[cfg(target_os = "linux")]
    fn t_s_naming_a_directory_is_refused_and_left_in_place() {
        let name = unique_shm_name();
        let path = dev_shm_path(&name);
        std::fs::create_dir(&path).expect("mkdir in /dev/shm");
        let _cleanup = PlantedShmPath(path.clone());

        let outcome = transmit_t_s_with_watchdog(&name, None);

        assert!(!outcome.stored);
        assert_eq!(outcome.replies.len(), 1, "replies: {:?}", outcome.replies);
        assert!(
            outcome.replies[0].contains(KITTY_FILE_ERROR_RESPONSE),
            "unexpected reply: {:?}",
            outcome.replies[0]
        );
        assert!(
            refused_as_not_shared_memory(&outcome),
            "the type check must refuse it: {:?}",
            outcome.warnings
        );
        assert!(path.is_dir(), "the directory must be left in place");
    }

    /// The open itself refuses a FIFO and a directory, and accepts a genuine
    /// object; the FIFO case is bounded by the same watchdog.
    #[test]
    #[cfg(target_os = "linux")]
    fn open_kitty_shm_object_accepts_only_shm_objects() {
        let fifo_name = unique_shm_name();
        let fifo = dev_shm_path(&fifo_name);
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).expect("mkfifo in /dev/shm");
        let _fifo_cleanup = PlantedShmPath(fifo.clone());
        let refused = with_fifo_watchdog(Some(&fifo), move || {
            matches!(
                open_kitty_shm_object(&fifo_name),
                Err(KittyShmOpenError::NotSharedMemory)
            )
        });
        assert!(refused, "a FIFO is not a shared-memory object");

        let dir_name = unique_shm_name();
        let dir = dev_shm_path(&dir_name);
        std::fs::create_dir(&dir).expect("mkdir in /dev/shm");
        let _dir_cleanup = PlantedShmPath(dir);
        assert!(matches!(
            open_kitty_shm_object(&dir_name),
            Err(KittyShmOpenError::NotSharedMemory)
        ));

        assert!(matches!(
            open_kitty_shm_object(&unique_shm_name()),
            Err(KittyShmOpenError::Open(nix::errno::Errno::ENOENT))
        ));

        let genuine = create_test_shm_object(&[1, 2, 3, 4]);
        let _genuine_cleanup = ShmGuard(genuine.clone());
        let (_file, meta) = open_kitty_shm_object(&genuine).expect("a genuine object opens");
        assert_eq!(meta.len(), 4);
    }

    /// OpenBSD: `t=s` is refused with the uniform reply without opening the
    /// object, which is left in place.
    #[test]
    #[cfg(target_os = "openbsd")]
    fn t_s_is_refused_on_openbsd_without_opening() {
        let pixels = vec![0u8, 255, 0, 255];
        let name = create_test_shm_object(&pixels);
        let _cleanup = ShmGuard(name.clone());

        let (mut handler, rx) = kitty_handler_allowing_files();
        let mut control = limit_control(KittyFormat::Rgba);
        control.transmission = Some(KittyTransmission::SharedMemory);
        control.src_width = Some(1);
        control.src_height = Some(1);
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control,
            payload: name.clone().into_bytes(),
        });

        assert_file_refused(&handler, &rx, 31);
        assert!(
            nix::sys::mman::shm_open(
                name.as_str(),
                nix::fcntl::OFlag::O_RDONLY,
                nix::sys::stat::Mode::empty()
            )
            .is_ok(),
            "a refused t=s must not unlink the object"
        );
    }

    /// An object one byte over the cap is refused before anything is read or
    /// allocated (it is sparse, so even a wrongly-attempted read would be
    /// observable only as a 400 MiB allocation), and is still unlinked
    /// because the test process owns it. The transmission is compressed, so
    /// no pixel-size cap shortens the read.
    #[test]
    #[cfg(all(unix, not(target_os = "openbsd")))]
    fn kitty_shared_memory_oversize_object_rejected_with_efbig() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyCompression, KittyControlData, KittyFormat, KittyTransmission,
        };
        use nix::fcntl::OFlag;
        use nix::sys::mman::shm_open;
        use nix::sys::stat::Mode;

        let over_cap = u64::try_from(MAX_KITTY_DATA_BYTES).unwrap() + 1;
        let (name, _creator) = create_test_shm_sized(over_cap);
        let _cleanup = ShmGuard(name.clone());

        let (mut handler, rx) = kitty_handler_allowing_files();
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                transmission: Some(KittyTransmission::SharedMemory),
                compression: Some(KittyCompression::Zlib),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(996),
                ..KittyControlData::default()
            },
            payload: name.clone().into_bytes(),
        };
        handler.handle_kitty_graphics(cmd);

        assert!(handler.buffer().image_store().get(996).is_none());

        // Every failure of a file-backed medium replies identically; the
        // detailed EFBIG reason is logged, never sent.
        assert_file_refused(&handler, &rx, 996);

        assert!(
            shm_open(name.as_str(), OFlag::O_RDONLY, Mode::empty()).is_err(),
            "an own-uid object is unlinked even when the read is refused"
        );
    }

    /// The shrink-after-`fstat` race, made deterministic: the read range is
    /// derived from a stale (pre-truncation) object length, then the object
    /// is truncated, then the read runs. The previous `mmap` implementation
    /// raised SIGBUS here; the positioned read reports an error instead.
    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn kitty_shared_memory_truncated_after_size_is_an_error_not_sigbus() {
        use nix::fcntl::OFlag;
        use nix::sys::mman::shm_open;
        use nix::sys::stat::Mode;
        use std::os::unix::fs::MetadataExt as _;

        let data = vec![0xABu8; 3 * 4096];
        let name = create_test_shm_object(&data);
        let _cleanup = ShmGuard(name.clone());
        let reader = std::fs::File::from(
            shm_open(name.as_str(), OFlag::O_RDONLY, Mode::empty()).expect("open reader"),
        );
        let stale_len = reader.metadata().expect("fstat").size();
        assert_eq!(stale_len, u64::try_from(data.len()).unwrap());

        // The sender shrinks the object after we sized the read.
        let creator = std::fs::File::from(
            shm_open(name.as_str(), OFlag::O_RDWR, Mode::empty()).expect("open writer"),
        );
        creator.set_len(100).expect("truncate");

        let result = read_kitty_shm_object(&reader, Some(stale_len), FileWindow::default());
        assert!(
            matches!(result, Err(KittyShmError::Truncated)),
            "expected Truncated, got {result:?}"
        );
        let result = read_kitty_shm_range(&reader, 4096, 4096);
        assert!(matches!(result, Err(KittyShmError::Truncated)));

        // A range that still fits after the shrink reads fine.
        assert_eq!(
            read_kitty_shm_range(&reader, 0, 100).expect("range within the new length"),
            vec![0xABu8; 100]
        );
    }

    /// A read spanning several internal chunks returns the exact bytes, at an
    /// offset that is not chunk-aligned, and an object that ends inside a
    /// later chunk is reported as truncated.
    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn kitty_shared_memory_read_spans_chunks() {
        let total = KITTY_SHM_READ_CHUNK * 2 + 12_345;
        let data: Vec<u8> = (0..total).map(|i| u8::try_from(i % 251).unwrap()).collect();
        let name = create_test_shm_object(&data);
        let _cleanup = ShmGuard(name.clone());
        let reader = std::fs::File::from(
            nix::sys::mman::shm_open(
                name.as_str(),
                nix::fcntl::OFlag::O_RDONLY,
                nix::sys::stat::Mode::empty(),
            )
            .expect("open reader"),
        );

        let offset = 777usize;
        let read_len = total - offset;
        let got = read_kitty_shm_range(
            &reader,
            u64::try_from(offset).unwrap(),
            u64::try_from(read_len).unwrap(),
        )
        .expect("multi-chunk read");
        assert_eq!(got, data[offset..]);

        // Asking for more than the object holds fails in a later chunk.
        let result = read_kitty_shm_range(&reader, 0, u64::try_from(total + 1).unwrap());
        assert!(matches!(result, Err(KittyShmError::Truncated)));
    }

    #[test]
    #[cfg(all(unix, not(target_os = "openbsd")))]
    fn kitty_shared_memory_transmission_round_trip() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat, KittyTransmission,
        };
        use nix::fcntl::OFlag;
        use nix::sys::mman::shm_open;
        use nix::sys::stat::Mode;

        // 2x1 RGBA image: red pixel, green pixel.
        let pixels: Vec<u8> = vec![255, 0, 0, 255, 0, 255, 0, 255];
        let name = create_test_shm_object(&pixels);
        let _cleanup = ShmGuard(name.clone());

        let (mut handler, rx) = kitty_handler_allowing_files();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                transmission: Some(KittyTransmission::SharedMemory),
                src_width: Some(2),
                src_height: Some(1),
                data_size: Some(u32::try_from(pixels.len()).unwrap()),
                image_id: Some(994),
                ..KittyControlData::default()
            },
            payload: name.clone().into_bytes(),
        };

        handler.handle_kitty_graphics(cmd);

        let stored = handler
            .buffer()
            .image_store()
            .get(994)
            .expect("image should be stored from shared memory transmission");
        assert_eq!(*stored.pixels, pixels);
        assert_eq!(stored.width_px, 2);
        assert_eq!(stored.height_px, 1);

        // The object must have been unlinked after reading (spec mandate).
        let reopened = shm_open(name.as_str(), OFlag::O_RDONLY, Mode::empty());
        assert!(
            reopened.is_err(),
            "shared memory object should have been unlinked after reading"
        );

        // No error response should have been sent.
        let mut found_error = false;
        while let Ok(msg) = rx.try_recv() {
            if let PtyWrite::Write(bytes) = msg {
                let text = String::from_utf8_lossy(&bytes);
                if !text.contains("OK") {
                    found_error = true;
                }
            }
        }
        assert!(
            !found_error,
            "Expected no error response for a valid t=s transmission"
        );
    }

    #[test]
    #[cfg(all(unix, not(target_os = "openbsd")))]
    fn kitty_shared_memory_transmission_with_offset() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat, KittyTransmission,
        };

        // 4-byte header (ignored) followed by a 1x1 RGBA pixel.
        let header = [0xAAu8, 0xBB, 0xCC, 0xDD];
        let pixel: [u8; 4] = [10, 20, 30, 40];
        let mut object = Vec::new();
        object.extend_from_slice(&header);
        object.extend_from_slice(&pixel);

        let name = create_test_shm_object(&object);
        let _cleanup = ShmGuard(name.clone());

        let (mut handler, _rx) = kitty_handler_allowing_files();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                transmission: Some(KittyTransmission::SharedMemory),
                src_width: Some(1),
                src_height: Some(1),
                data_offset: Some(u32::try_from(header.len()).unwrap()),
                data_size: Some(u32::try_from(pixel.len()).unwrap()),
                image_id: Some(993),
                ..KittyControlData::default()
            },
            payload: name.into_bytes(),
        };

        handler.handle_kitty_graphics(cmd);

        let stored = handler
            .buffer()
            .image_store()
            .get(993)
            .expect("image should be stored from shared memory transmission with offset");
        assert_eq!(*stored.pixels, pixel);
    }

    #[test]
    fn kitty_direct_transmission_still_works() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat, KittyTransmission,
        };

        let (mut handler, _rx) = kitty_handler();

        // 1x1 RGBA = 4 bytes, explicit t=d.
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                transmission: Some(KittyTransmission::Direct),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(994),
                ..KittyControlData::default()
            },
            payload: vec![255, 0, 0, 255],
        };

        handler.handle_kitty_graphics(cmd);

        assert!(
            handler.buffer().image_store().get(994).is_some(),
            "Expected image id=994 in the store with explicit t=d"
        );
    }

    /// Compress `data` as an RFC 1950 zlib stream (kitty `o=z`).
    fn zlib_compress(data: &[u8]) -> Vec<u8> {
        use std::io::Write as _;
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder
            .write_all(data)
            .expect("zlib compression should succeed in test");
        encoder
            .finish()
            .expect("zlib finish should succeed in test")
    }

    #[test]
    fn kitty_zlib_compressed_rgba_round_trip() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyCompression, KittyControlData, KittyFormat, KittyTransmission,
        };

        let (mut handler, _rx) = kitty_handler();

        // 2x1 RGBA: red, green.
        let pixels: Vec<u8> = vec![255, 0, 0, 255, 0, 255, 0, 255];
        let compressed = zlib_compress(&pixels);

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                transmission: Some(KittyTransmission::Direct),
                compression: Some(KittyCompression::Zlib),
                src_width: Some(2),
                src_height: Some(1),
                image_id: Some(992),
                ..KittyControlData::default()
            },
            payload: compressed,
        };

        handler.handle_kitty_graphics(cmd);

        let stored = handler
            .buffer()
            .image_store()
            .get(992)
            .expect("image should be stored from o=z decompressed RGBA payload");
        assert_eq!(*stored.pixels, pixels);
        assert_eq!(stored.width_px, 2);
        assert_eq!(stored.height_px, 1);
    }

    #[test]
    fn kitty_zlib_compressed_rgb_round_trip() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyCompression, KittyControlData, KittyFormat, KittyTransmission,
        };

        let (mut handler, _rx) = kitty_handler();

        // 1x1 RGB (3 bytes), expected to be widened to RGBA after decoding.
        let rgb: Vec<u8> = vec![10, 20, 30];
        let compressed = zlib_compress(&rgb);

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgb),
                transmission: Some(KittyTransmission::Direct),
                compression: Some(KittyCompression::Zlib),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(991),
                ..KittyControlData::default()
            },
            payload: compressed,
        };

        handler.handle_kitty_graphics(cmd);

        let stored = handler
            .buffer()
            .image_store()
            .get(991)
            .expect("image should be stored from o=z decompressed RGB payload");
        assert_eq!(*stored.pixels, vec![10, 20, 30, 255]);
    }

    #[test]
    fn kitty_zlib_compressed_png_round_trip() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyCompression, KittyControlData, KittyFormat, KittyTransmission,
        };

        let (mut handler, _rx) = kitty_handler();

        let png_data = make_test_png(); // 2x2 red PNG.
        let compressed = zlib_compress(&png_data);

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Png),
                transmission: Some(KittyTransmission::Direct),
                compression: Some(KittyCompression::Zlib),
                image_id: Some(990),
                ..KittyControlData::default()
            },
            payload: compressed,
        };

        handler.handle_kitty_graphics(cmd);

        let stored = handler
            .buffer()
            .image_store()
            .get(990)
            .expect("image should be stored from o=z decompressed PNG payload");
        assert_eq!(stored.width_px, 2);
        assert_eq!(stored.height_px, 2);
        assert_eq!(&stored.pixels[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn kitty_zlib_malformed_data_sends_error() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyCompression, KittyControlData, KittyFormat, KittyTransmission,
        };

        let (mut handler, rx) = kitty_handler();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                transmission: Some(KittyTransmission::Direct),
                compression: Some(KittyCompression::Zlib),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(989),
                ..KittyControlData::default()
            },
            payload: vec![0xDE, 0xAD, 0xBE, 0xEF], // not a valid zlib stream
        };

        handler.handle_kitty_graphics(cmd);

        assert!(
            handler.buffer().image_store().get(989).is_none(),
            "No image should be stored for malformed zlib data"
        );

        let mut found_error = false;
        while let Ok(msg) = rx.try_recv() {
            if let PtyWrite::Write(bytes) = msg {
                let text = String::from_utf8_lossy(&bytes);
                if text.contains("EINVAL") && text.contains("zlib") {
                    found_error = true;
                }
            }
        }
        assert!(
            found_error,
            "Expected an EINVAL zlib decompression error response"
        );
    }

    #[test]
    fn inflate_zlib_enforces_its_limit() {
        use super::inflate_zlib;

        let zeros = |n: usize| zlib_compress(&vec![0u8; n]);

        // A 64 KiB run of zeros compresses to a few dozen bytes.
        let bomb = zeros(64 * 1024);
        assert!(bomb.len() < 1024);
        assert!(inflate_zlib(&bomb, 1024).is_err());

        // Exactly at the limit is accepted; one over is not.
        assert_eq!(inflate_zlib(&zeros(1024), 1024).unwrap().len(), 1024);
        assert!(inflate_zlib(&zeros(1025), 1024).is_err());
        assert_eq!(inflate_zlib(&zeros(0), 0).unwrap().len(), 0);
        assert!(inflate_zlib(&zeros(1), 0).is_err());
    }

    #[test]
    fn kitty_zlib_over_limit_is_rejected_like_a_corrupt_stream() {
        use crate::log_capture::{capture, warnings};
        use freminal_common::buffer_states::kitty_graphics::{
            KittyCompression, KittyFormat, KittyTransmission,
        };

        let (mut handler, rx) = kitty_handler();
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                transmission: Some(KittyTransmission::Direct),
                compression: Some(KittyCompression::Zlib),
                src_width: Some(128),
                src_height: Some(128),
                image_id: Some(970),
                ..KittyControlData::default()
            },
            payload: zlib_compress(&vec![0u8; 64 * 1024]),
        };

        // Under a generous limit the payload inflates.
        assert_eq!(
            handler
                .resolve_and_decompress_kitty_payload(
                    &cmd,
                    KittyResponseId {
                        image_id: 970,
                        ..KittyResponseId::default()
                    },
                    0,
                    PayloadLimits::raw(64 * 1024)
                )
                .map(|data| data.len()),
            Some(64 * 1024)
        );
        assert!(rx.try_recv().is_err());

        // One byte under the decompressed size it is refused.
        let mut result = Some(Vec::new());
        let events = capture(|| {
            result = handler.resolve_and_decompress_kitty_payload(
                &cmd,
                KittyResponseId {
                    image_id: 970,
                    ..KittyResponseId::default()
                },
                0,
                PayloadLimits::raw(64 * 1024 - 1),
            );
        });
        assert!(result.is_none());

        let warns = warnings(&events);
        assert_eq!(warns.len(), 1);
        assert!(
            warns[0].1.contains("zlib decompression failed") && !warns[0].1.contains("65535"),
            "warn is the corrupt-stream warn and carries no sizes: {:?}",
            warns[0].1
        );

        let Ok(PtyWrite::Write(bytes)) = rx.try_recv() else {
            panic!("expected a reply");
        };
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            text.contains("EINVAL:zlib decompression failed"),
            "same reply as a corrupt stream, got: {text}"
        );
    }

    #[test]
    #[cfg(unix)]
    fn kitty_shared_memory_missing_object_warn_omits_the_name() {
        use crate::log_capture::{capture, warnings};
        use freminal_common::buffer_states::kitty_graphics::{KittyFormat, KittyTransmission};

        let (mut handler, _rx) = kitty_handler_allowing_files();
        let name = format!("/freminal-test-SECRETNAME-{}", std::process::id());
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                transmission: Some(KittyTransmission::SharedMemory),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(971),
                ..KittyControlData::default()
            },
            payload: name.into_bytes(),
        };

        let events = capture(|| handler.handle_kitty_graphics(cmd));

        let warns = warnings(&events);
        assert!(!warns.is_empty(), "a missing object must warn");
        for (_, text) in warns {
            assert!(
                !text.contains("SECRETNAME"),
                "the sender-supplied name must not reach a warn: {text}"
            );
        }
    }

    #[test]
    fn kitty_file_invalid_utf8_path_sends_error() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat, KittyTransmission,
        };

        let (mut handler, rx) = kitty_handler_allowing_files();

        // Invalid UTF-8 bytes.
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Png),
                transmission: Some(KittyTransmission::File),
                image_id: Some(993),
                ..KittyControlData::default()
            },
            payload: vec![0xFF, 0xFE, 0x80, 0x00],
        };

        handler.handle_kitty_graphics(cmd);

        assert!(
            handler.buffer().image_store().get(993).is_none(),
            "No image should be stored for invalid UTF-8 path"
        );

        let mut found_error = false;
        while let Ok(msg) = rx.try_recv() {
            if let PtyWrite::Write(bytes) = msg {
                let text = String::from_utf8_lossy(&bytes);
                if text.contains("EBADF:Failed to read image file") {
                    found_error = true;
                }
            }
        }
        assert!(
            found_error,
            "Expected an EBADF error response for invalid UTF-8 path"
        );
    }

    // -----------------------------------------------------------------------
    // Kitty `a=p` (Put) tests — transmit then place by image ID
    // -----------------------------------------------------------------------

    #[test]
    fn kitty_put_places_previously_transmitted_image() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, _rx) = kitty_handler();

        // Step 1: Transmit a 2x2 RGBA image (store only, no display).
        let transmit_cmd = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        handler.handle_kitty_graphics(transmit_cmd);

        // Image should be in the store but not placed.
        assert!(handler.buffer().image_store().get(42).is_some());
        let has_image_before = has_any_placement(&handler);
        assert!(
            !has_image_before,
            "Transmit-only should not place image cells"
        );

        // Step 2: Put (display the previously transmitted image).
        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                ..KittyControlData::default()
            },
            payload: Vec::new(), // Put has no payload — references by ID.
        };
        handler.handle_kitty_graphics(put_cmd);

        // Image should now be placed in buffer cells.
        let has_image_after = has_any_placement(&handler);
        assert!(
            has_image_after,
            "Put should place previously transmitted image into cells"
        );
    }

    #[test]
    fn kitty_put_with_display_size_overrides() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, _rx) = kitty_handler();

        // Transmit a 2x2 RGBA image.
        let transmit_cmd = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        handler.handle_kitty_graphics(transmit_cmd);

        // Put with display size overrides: c=10 columns, r=5 rows.
        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                display_cols: Some(10),
                display_rows: Some(5),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        // The placement carries the overridden size; the stored image is
        // still the 2x2 pixel image that was transmitted.
        let size = only_placement_size(&handler);
        assert_eq!((size.cols, size.rows), (10, 5));
        let img = handler.buffer().image_store().get(42).unwrap();
        assert_eq!((img.width_px, img.height_px), (2, 2));

        // Verify image cells were placed.
        let has_image = has_any_placement(&handler);
        assert!(has_image, "Put with overrides should place image cells");
    }

    #[test]
    fn kitty_put_with_no_cursor_movement() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, _rx) = kitty_handler();

        // Transmit a 2x2 RGBA image.
        let transmit_cmd = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        handler.handle_kitty_graphics(transmit_cmd);

        // Move cursor to a known position.
        handler.buffer_mut().set_cursor_pos(Some(5), Some(3));
        let cursor_before = handler.cursor_pos();

        // Put with C=1 (no cursor movement).
        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                no_cursor_movement: true,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        let cursor_after = handler.cursor_pos();
        assert_eq!(
            cursor_before, cursor_after,
            "Cursor should not move when C=1 is set on Put"
        );
    }

    /// At scrollback capacity, `C=1` makes no room: an image reaching past the
    /// bottom is clipped there, no row is appended or evicted, and the cursor
    /// stays on the image's origin cell.
    #[test]
    fn kitty_put_c1_at_scrollback_capacity_evicts_nothing_and_keeps_the_cursor() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let mut handler = TerminalHandler::new(80, 4).with_scrollback_limit(4);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        handler.handle_kitty_graphics(kitty_rgba_2x2_cmd(KittyAction::Transmit));

        for _ in 0..20 {
            handler.handle_data(b"pad");
            handler.handle_newline();
            handler.handle_carriage_return();
        }
        handler.handle_data(b"ab");
        let base_before = handler.buffer().row_base();
        let rows_before = handler.buffer().rows().len();
        let pos_before = handler.buffer().cursor().pos;

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                display_cols: Some(2),
                display_rows: Some(2),
                no_cursor_movement: true,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });

        assert_eq!(handler.buffer().row_base(), base_before, "nothing evicted");
        assert_eq!(handler.buffer().rows().len(), rows_before, "nothing added");
        let pos = handler.buffer().cursor().pos;
        assert_eq!(pos, pos_before, "C=1 leaves the cursor alone");
        let stored = handler
            .buffer()
            .placements()
            .iter()
            .next()
            .expect("the placement is recorded");
        assert_eq!(stored.size.rows, 2, "with its full size");
    }

    /// An image taller than the space below the cursor with `C=1` scrolls
    /// nothing: the cursor does not move, the screen keeps its height, and the
    /// placement is recorded at the cursor's row with its full size (the
    /// handler no longer holds `r=` to the screen's height), clipped when drawn.
    #[test]
    fn kitty_put_c1_with_an_image_taller_than_the_space_below_scrolls_nothing() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let mut handler = TerminalHandler::new(80, 4);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        handler.handle_kitty_graphics(kitty_rgba_2x2_cmd(KittyAction::Transmit));
        handler.handle_newline();
        handler.handle_newline();
        handler.handle_data(b"ab");
        let pos_before = handler.buffer().cursor().pos;
        let origin = handler.buffer().cursor_row_number();
        assert_eq!(pos_before.y, 2, "setup: two rows below the cursor");

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                display_cols: Some(2),
                display_rows: Some(9),
                no_cursor_movement: true,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });

        assert_eq!(handler.buffer().cursor().pos, pos_before);
        assert!(
            handler.buffer().rows().len() <= 4,
            "no row went into scrollback"
        );
        let stored = handler
            .buffer()
            .placements()
            .iter()
            .next()
            .expect("the placement is recorded");
        assert_eq!(
            stored.size.rows, 9,
            "the whole of r=9, past the 2 rows left"
        );
        assert_eq!(
            stored.anchor,
            freminal_buffer::placement_store::PlacementAnchor::Absolute {
                origin_row: origin,
                origin_col: 2,
            }
        );
    }

    /// Same for `a=T` (transmit-and-display) with `C=1`: nothing is evicted
    /// and the cursor stays on the image origin.
    #[test]
    fn kitty_transmit_and_display_c1_at_scrollback_capacity_evicts_nothing_and_keeps_the_cursor() {
        use freminal_common::buffer_states::kitty_graphics::KittyAction;

        let mut handler = TerminalHandler::new(80, 4).with_scrollback_limit(4);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        for _ in 0..20 {
            handler.handle_data(b"pad");
            handler.handle_newline();
            handler.handle_carriage_return();
        }
        let base_before = handler.buffer().row_base();
        let rows_before = handler.buffer().rows().len();
        let pos_before = handler.buffer().cursor().pos;

        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd.control.display_cols = Some(2);
        cmd.control.display_rows = Some(2);
        cmd.control.no_cursor_movement = true;
        handler.handle_kitty_graphics(cmd);

        assert_eq!(handler.buffer().row_base(), base_before);
        assert_eq!(handler.buffer().rows().len(), rows_before);
        let pos = handler.buffer().cursor().pos;
        assert_eq!(pos, pos_before);
        let stored = handler
            .buffer()
            .placements()
            .iter()
            .next()
            .expect("the placement is recorded");
        assert_eq!(
            absolute_origin(stored),
            (handler.buffer().cursor_row_number(), pos.x),
            "the placement sits on the cell the cursor stayed on"
        );
    }

    #[test]
    fn kitty_put_nonexistent_image_sends_error() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, rx) = kitty_handler();

        // Put for an image ID that was never transmitted.
        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(999),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        // No image cells should be placed.
        assert!(
            !has_any_placement(&handler),
            "Put for nonexistent image should not place cells"
        );

        // An error response should be sent.
        let mut found_error = false;
        while let Ok(msg) = rx.try_recv() {
            if let PtyWrite::Write(bytes) = msg {
                let text = String::from_utf8_lossy(&bytes);
                if text.contains("ENOENT") {
                    found_error = true;
                }
            }
        }
        assert!(
            found_error,
            "Expected ENOENT error for Put with nonexistent image ID"
        );
    }

    #[test]
    fn kitty_put_quiet_2_suppresses_error_for_missing_image() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, rx) = kitty_handler();

        // Put for nonexistent image with q=2 (suppress all responses).
        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(999),
                quiet: 2,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        // With q=2, no error response should be sent.
        let has_response = rx.try_recv().is_ok();
        assert!(
            !has_response,
            "q=2 should suppress all responses including errors"
        );
    }

    #[test]
    fn kitty_put_default_action_is_transmit_not_put() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        // When `a=` is not specified, default is Transmit (not Put).
        // This means a command with no `a=` parameter and image data
        // should store but not display.
        let (mut handler, _rx) = kitty_handler();

        let cmd = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        // Re-create with action=None to simulate missing `a=` parameter.
        let cmd_no_action = KittyGraphicsCommand {
            control: KittyControlData {
                action: None,
                ..cmd.control
            },
            payload: cmd.payload,
        };
        handler.handle_kitty_graphics(cmd_no_action);

        // Should be stored.
        assert!(handler.buffer().image_store().get(42).is_some());

        // Should NOT be placed.
        assert!(
            !has_any_placement(&handler),
            "Default action (None → Transmit) should not place image cells"
        );
    }

    // ------------------------------------------------------------------
    // Additional coverage tests
    // ------------------------------------------------------------------

    #[test]
    fn kitty_animation_commands_on_nonexistent_image_send_enoent() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        for action in [KittyAction::AnimationFrame, KittyAction::AnimationCompose] {
            let (mut handler, rx) = kitty_handler();
            let cmd = KittyGraphicsCommand {
                control: KittyControlData {
                    action: Some(action),
                    format: Some(KittyFormat::Rgba),
                    src_width: Some(2),
                    src_height: Some(2),
                    image_id: Some(100),
                    ..KittyControlData::default()
                },
                payload: vec![0; 16],
            };
            handler.handle_kitty_graphics(cmd);

            let response = rx.try_recv().expect("expected an error response");
            match response {
                PtyWrite::Write(bytes) => {
                    let s = String::from_utf8_lossy(&bytes);
                    assert!(
                        s.contains("ENOENT"),
                        "expected ENOENT for {action:?}, got: {s}"
                    );
                }
                PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                    panic!("Expected PtyWrite::Write")
                }
            }
        }

        // `a=a` is silent by convention on success, but still surfaces errors.
        let (mut handler, rx) = kitty_handler();
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationControl),
                image_id: Some(100),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(cmd);
        let response = rx.try_recv().expect("expected an error response");
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(s.contains("ENOENT"), "expected ENOENT, got: {s}");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_stale_chunked_transfer_discarded_on_new_command() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        // Start a chunked transfer (more_data=true)
        let chunk1 = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(200),
                more_data: true,
                ..KittyControlData::default()
            },
            payload: vec![255, 0, 0, 255, 0, 255, 0, 255],
        };
        handler.handle_kitty_graphics(chunk1);
        assert!(
            kitty_receiving(&handler),
            "Chunked transfer should be in progress"
        );

        // Now send a NEW command with explicit action → discards the stale accumulator
        let new_cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(new_cmd);

        // Stale chunked transfer should be gone
        assert!(
            kitty_idle(&handler),
            "Stale chunked transfer should be discarded"
        );
        // New image should be stored
        assert!(handler.buffer().image_store().get(42).is_some());
    }

    #[test]
    fn kitty_query_with_default_format_and_quiet_1_is_silent() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, rx) = kitty_handler();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                // The default format (RGBA) loads fine, so the reply would
                // be OK and `q=1` drops it.
                format: None,
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(1),
                quiet: 1, // suppress OK response
                ..KittyControlData::default()
            },
            payload: vec![1, 2, 3, 4],
        };
        handler.handle_kitty_graphics(cmd);

        // quiet=1 with a supported format → OK suppressed
        assert!(
            rx.try_recv().is_err(),
            "quiet=1 should suppress OK response for supported query"
        );
    }

    #[test]
    fn kitty_query_quiet_2_suppresses_all() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, rx) = kitty_handler();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                format: None,
                image_id: Some(1),
                quiet: 2, // suppress all responses
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(cmd);

        assert!(
            rx.try_recv().is_err(),
            "quiet=2 should suppress all query responses"
        );
    }

    #[test]
    fn kitty_chunk_with_no_active_transfer_ignored() {
        use freminal_common::buffer_states::kitty_graphics::{KittyControlData, KittyFormat};

        let (mut handler, _rx) = kitty_handler();

        // Send a continuation chunk (no explicit action) with no active transfer
        let chunk = KittyGraphicsCommand {
            control: KittyControlData {
                action: None, // continuation chunk
                format: Some(KittyFormat::Rgba),
                more_data: true,
                ..KittyControlData::default()
            },
            payload: vec![0; 8],
        };
        // Should not panic or crash
        handler.handle_kitty_graphics(chunk);
    }

    #[test]
    fn kitty_chunked_transfer_final_chunk_completes() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        // First chunk (more_data=true)
        let chunk1 = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(300),
                more_data: true,
                ..KittyControlData::default()
            },
            payload: vec![255, 0, 0, 255, 0, 255, 0, 255],
        };
        handler.handle_kitty_graphics(chunk1);
        assert!(kitty_receiving(&handler));

        // Second chunk (continuation, more_data=true)
        let chunk2 = KittyGraphicsCommand {
            control: KittyControlData {
                action: None, // continuation
                more_data: true,
                ..KittyControlData::default()
            },
            payload: vec![0, 0, 255, 255, 255, 255, 0, 255],
        };
        handler.handle_kitty_graphics(chunk2);
        assert!(kitty_receiving(&handler));

        // Final chunk (more_data=false)
        let chunk3 = KittyGraphicsCommand {
            control: KittyControlData {
                action: None,     // continuation
                more_data: false, // final
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(chunk3);
        assert!(kitty_idle(&handler), "Chunked transfer should be complete");
        assert!(handler.buffer().image_store().get(300).is_some());
    }

    /// Chunk caps small enough to cross in a test without allocating hundreds
    /// of MiB.
    const SMALL_KITTY_LIMITS: super::ChunkLimits = super::ChunkLimits {
        max_chunk_bytes: 8,
        max_total_bytes: 12,
    };

    /// A first chunk (`m=1`) of an RGBA 2x2 transmit-and-display with `id`.
    fn kitty_chunk_first(id: u32, payload: Vec<u8>) -> KittyGraphicsCommand {
        use freminal_common::buffer_states::kitty_graphics::KittyFormat;
        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(id),
                more_data: true,
                ..KittyControlData::default()
            },
            payload,
        }
    }

    /// Whether a continuation chunk is followed by more chunks (`m=1`) or is
    /// the final one (`m=0`).
    #[derive(Clone, Copy)]
    enum More {
        Yes,
        No,
    }

    /// True while a chunked transfer is being accumulated.
    fn kitty_receiving(handler: &TerminalHandler) -> bool {
        matches!(handler.kitty_transfer, KittyTransfer::Receiving(_))
    }

    /// True when no chunked transfer is in progress and none is being discarded.
    fn kitty_idle(handler: &TerminalHandler) -> bool {
        matches!(handler.kitty_transfer, KittyTransfer::Idle)
    }

    /// True while the tail of an abandoned transfer is being swallowed.
    fn kitty_discarding(handler: &TerminalHandler) -> bool {
        matches!(handler.kitty_transfer, KittyTransfer::Discarding(_))
    }

    /// The action of the abandoned transfer being swallowed, if any.
    fn kitty_discarded_action(handler: &TerminalHandler) -> Option<KittyAction> {
        match handler.kitty_transfer {
            KittyTransfer::Discarding(action) => Some(action),
            KittyTransfer::Idle | KittyTransfer::Receiving(_) => None,
        }
    }

    /// The live transfer state; panics if no transfer is being received.
    fn kitty_receiving_mut(handler: &mut TerminalHandler) -> &mut KittyImageState {
        match &mut handler.kitty_transfer {
            KittyTransfer::Receiving(state) => state,
            other => panic!("transfer in progress expected, got {other:?}"),
        }
    }

    /// Shared-reference form of [`kitty_receiving_mut`].
    fn kitty_receiving_ref(handler: &TerminalHandler) -> &KittyImageState {
        match &handler.kitty_transfer {
            KittyTransfer::Receiving(state) => state,
            other => panic!("transfer in progress expected, got {other:?}"),
        }
    }

    /// The reply to a chunked transfer that outgrew a cap, for image `id`.
    fn chunk_overflow_reply(id: u32) -> String {
        format!("\x1b_Gi={id};EFBIG:chunked transfer exceeds the size limit\x1b\\")
    }

    /// A continuation chunk (no explicit action) with the given `m` value.
    fn kitty_chunk_next(more: More, payload: Vec<u8>) -> KittyGraphicsCommand {
        KittyGraphicsCommand {
            control: KittyControlData {
                action: None,
                more_data: matches!(more, More::Yes),
                ..KittyControlData::default()
            },
            payload,
        }
    }

    /// Complete a whole 2x2 RGBA chunked transfer with `id` and assert the
    /// image was stored: proof the handler is usable after an abandonment.
    fn assert_chunked_transfer_works(handler: &mut TerminalHandler, id: u32) {
        handler.handle_kitty_graphics(kitty_chunk_first(id, vec![255, 0, 0, 255, 0, 255, 0, 255]));
        handler.handle_kitty_graphics(kitty_chunk_next(
            More::No,
            vec![0, 0, 255, 255, 255, 255, 0, 255],
        ));
        assert!(kitty_idle(handler));
        assert!(handler.buffer().image_store().get(u64::from(id)).is_some());
    }

    #[test]
    fn kitty_chunked_transfer_over_total_cap_replies_efbig_once() {
        let (mut handler, rx) = kitty_handler();

        // Start through the real path, then swap the assembler for one with
        // small limits so the cap can be crossed cheaply.
        handler.handle_kitty_graphics(kitty_chunk_first(400, vec![0; 8]));
        let state = kitty_receiving_mut(&mut handler);
        let mut small = super::BoundedChunkAssembler::new(SMALL_KITTY_LIMITS);
        small.push(&[0; 8], super::ChunkEncoding::Raw).unwrap();
        state.data = small;

        // 8 + 8 = 16 > 12: over the total cap.
        handler.handle_kitty_graphics(kitty_chunk_next(More::Yes, vec![0; 8]));

        assert!(kitty_discarding(&handler), "transfer must be abandoned");
        assert!(handler.buffer().image_store().get(400).is_none());
        assert!(!has_any_placement(&handler));
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(400)]);

        assert_chunked_transfer_works(&mut handler, 401);
    }

    #[test]
    fn kitty_chunked_transfer_at_total_cap_is_accepted() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_chunk_first(410, vec![0; 8]));
        let state = kitty_receiving_mut(&mut handler);
        let mut small = super::BoundedChunkAssembler::new(SMALL_KITTY_LIMITS);
        small.push(&[0; 8], super::ChunkEncoding::Raw).unwrap();
        state.data = small;

        // 8 + 4 = 12 == cap: still accepted.
        handler.handle_kitty_graphics(kitty_chunk_next(More::Yes, vec![0; 4]));
        assert!(kitty_receiving(&handler));
    }

    #[test]
    fn kitty_first_chunk_over_apc_cap_replies_efbig_once() {
        let (mut handler, rx) = kitty_handler();

        handler.handle_kitty_graphics(kitty_chunk_first(
            420,
            vec![0; crate::ansi_components::apc::MAX_APC_BYTES + 1],
        ));

        assert!(kitty_discarding(&handler));
        assert!(!has_any_placement(&handler));
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(420)]);

        assert_chunked_transfer_works(&mut handler, 421);
    }

    #[test]
    fn kitty_continuation_chunk_over_apc_cap_replies_efbig_once() {
        let (mut handler, rx) = kitty_handler();

        // A chunk of exactly the cap is accepted.
        handler.handle_kitty_graphics(kitty_chunk_first(
            430,
            vec![0; crate::ansi_components::apc::MAX_APC_BYTES],
        ));
        assert!(kitty_receiving(&handler));

        // One byte over is not.
        handler.handle_kitty_graphics(kitty_chunk_next(
            More::Yes,
            vec![0; crate::ansi_components::apc::MAX_APC_BYTES + 1],
        ));
        assert!(kitty_discarding(&handler));
        assert!(!has_any_placement(&handler));
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(430)]);

        assert_chunked_transfer_works(&mut handler, 431);
    }

    /// Swap the live transfer's assembler for a small-limit one holding 8 bytes.
    fn shrink_kitty_limits(handler: &mut TerminalHandler) {
        let state = kitty_receiving_mut(handler);
        let mut small = super::BoundedChunkAssembler::new(SMALL_KITTY_LIMITS);
        small.push(&[0; 8], super::ChunkEncoding::Raw).unwrap();
        state.data = small;
    }

    #[test]
    fn kitty_tail_chunks_after_total_cap_abandonment_are_dropped_silently() {
        let (mut handler, rx) = kitty_handler();

        handler.handle_kitty_graphics(kitty_chunk_first(450, vec![0; 8]));
        shrink_kitty_limits(&mut handler);

        // 8 + 8 = 16 > 12: abandoned, but more chunks are still coming.
        handler.handle_kitty_graphics(kitty_chunk_next(More::Yes, vec![0; 8]));
        assert!(kitty_discarding(&handler));
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(450)]);

        // Further `m=1` tail chunks must not start a new transfer.
        handler.handle_kitty_graphics(kitty_chunk_next(More::Yes, vec![1; 8]));
        handler.handle_kitty_graphics(kitty_chunk_next(More::Yes, vec![2; 8]));
        assert!(kitty_discarding(&handler));

        // The final `m=0` chunk must not be dispatched as a transmit either.
        handler.handle_kitty_graphics(kitty_chunk_next(More::No, vec![3; 4]));

        assert!(kitty_idle(&handler), "final chunk returns to Idle");
        assert!(handler.buffer().image_store().get(450).is_none());
        assert!(!has_any_placement(&handler));
        assert!(rx.try_recv().is_err(), "no reply may be written");

        assert_chunked_transfer_works(&mut handler, 451);
    }

    #[test]
    fn kitty_tail_chunks_after_first_chunk_over_apc_cap_are_dropped_silently() {
        let (mut handler, rx) = kitty_handler();

        handler.handle_kitty_graphics(kitty_chunk_first(
            460,
            vec![0; crate::ansi_components::apc::MAX_APC_BYTES + 1],
        ));
        assert!(kitty_discarding(&handler));
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(460)]);

        handler.handle_kitty_graphics(kitty_chunk_next(More::Yes, vec![0; 8]));
        handler.handle_kitty_graphics(kitty_chunk_next(More::Yes, vec![0; 8]));
        assert!(kitty_discarding(&handler));
        handler.handle_kitty_graphics(kitty_chunk_next(More::No, vec![0; 8]));

        assert!(kitty_idle(&handler));
        assert!(!has_any_placement(&handler));
        assert!(rx.try_recv().is_err(), "no reply may be written");

        assert_chunked_transfer_works(&mut handler, 461);
    }

    #[test]
    fn kitty_final_chunk_over_cap_replies_efbig_and_returns_to_idle() {
        let (mut handler, rx) = kitty_handler();

        handler.handle_kitty_graphics(kitty_chunk_first(470, vec![0; 8]));
        shrink_kitty_limits(&mut handler);

        // The abandoning chunk is itself the last one: nothing left to swallow.
        handler.handle_kitty_graphics(kitty_chunk_next(More::No, vec![0; 8]));

        assert!(kitty_idle(&handler));
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(470)]);
    }

    #[test]
    fn kitty_explicit_action_while_discarding_is_processed_normally() {
        let (mut handler, rx) = kitty_handler();

        handler.handle_kitty_graphics(kitty_chunk_first(
            480,
            vec![0; crate::ansi_components::apc::MAX_APC_BYTES + 1],
        ));
        assert!(kitty_discarding(&handler));
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(480)]);

        // A query with an explicit action gets its normal reply.
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(481),
                ..KittyControlData::default()
            },
            payload: vec![1, 2, 3, 4],
        });
        assert!(kitty_idle(&handler));
        match rx.try_recv().expect("query must be answered") {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(s.contains("i=481") && s.contains("OK"), "got: {s}");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_fresh_transfer_while_discarding_completes() {
        let (mut handler, _rx) = kitty_handler();

        handler.handle_kitty_graphics(kitty_chunk_first(
            490,
            vec![0; crate::ansi_components::apc::MAX_APC_BYTES + 1],
        ));
        assert!(kitty_discarding(&handler));

        // A new transfer (explicit action) abandons the discard and runs.
        assert_chunked_transfer_works(&mut handler, 491);
    }

    /// An actionless single-chunk transmit (`a=t` is the default action) of a
    /// 2x2 RGBA image with `id`; it carries `i=`/`f=`/`s=`/`v=` and `m=0`.
    fn kitty_actionless_transmit(id: u32, more: More) -> KittyGraphicsCommand {
        use freminal_common::buffer_states::kitty_graphics::KittyFormat;
        KittyGraphicsCommand {
            control: KittyControlData {
                action: None,
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(id),
                more_data: matches!(more, More::Yes),
                ..KittyControlData::default()
            },
            payload: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
            ],
        }
    }

    /// Put the handler in `Discarding` by overflowing the first chunk's APC cap.
    fn kitty_start_discarding(handler: &mut TerminalHandler, id: u32) {
        handler.handle_kitty_graphics(kitty_chunk_first(
            id,
            vec![0; crate::ansi_components::apc::MAX_APC_BYTES + 1],
        ));
        assert!(kitty_discarding(handler));
    }

    #[test]
    fn kitty_actionless_single_chunk_transmit_after_abandonment_is_processed() {
        let (mut handler, _rx) = kitty_handler();
        kitty_start_discarding(&mut handler, 500);

        // The abandoned transfer's `m=0` never came; this is a new command.
        handler.handle_kitty_graphics(kitty_actionless_transmit(501, More::No));

        assert!(kitty_idle(&handler));
        assert!(
            handler.buffer().image_store().get(501).is_some(),
            "an actionless command carrying i=/f=/s=/v= is not a continuation"
        );
    }

    #[test]
    fn kitty_actionless_first_chunk_after_abandonment_starts_a_new_transfer() {
        let (mut handler, _rx) = kitty_handler();
        kitty_start_discarding(&mut handler, 510);

        let full = kitty_actionless_transmit(511, More::No).payload;
        let (head, tail) = full.split_at(8);
        let mut first = kitty_actionless_transmit(511, More::Yes);
        first.payload = head.to_vec();
        handler.handle_kitty_graphics(first);
        assert!(
            kitty_receiving(&handler),
            "the actionless first chunk starts a transfer"
        );

        handler.handle_kitty_graphics(kitty_chunk_next(More::No, tail.to_vec()));
        assert!(kitty_idle(&handler));
        assert!(handler.buffer().image_store().get(511).is_some());
    }

    #[test]
    fn kitty_bare_continuation_chunks_are_still_swallowed_while_discarding() {
        let (mut handler, rx) = kitty_handler();
        kitty_start_discarding(&mut handler, 520);
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(520)]);

        // Bare `m=1`.
        handler.handle_kitty_graphics(kitty_chunk_next(More::Yes, vec![1; 8]));
        assert!(kitty_discarding(&handler));

        // `m=0,q=2`: the final chunk may carry `q`.
        let mut last = kitty_chunk_next(More::No, vec![2; 8]);
        last.control.quiet = 2;
        handler.handle_kitty_graphics(last);

        assert!(kitty_idle(&handler));
        assert!(!has_any_placement(&handler));
        assert!(rx.try_recv().is_err(), "no reply may be written");
    }

    #[test]
    fn is_bare_continuation_accepts_only_more_and_quiet() {
        use super::is_bare_continuation;

        assert!(is_bare_continuation(&KittyControlData::default()));
        assert!(is_bare_continuation(&KittyControlData {
            more_data: true,
            quiet: 2,
            ..KittyControlData::default()
        }));
        assert!(!is_bare_continuation(&KittyControlData {
            image_id: Some(1),
            ..KittyControlData::default()
        }));
        assert!(!is_bare_continuation(&KittyControlData {
            src_width: Some(2),
            ..KittyControlData::default()
        }));
    }

    /// A first chunk (`m=1`) of `action` whose payload overflows the APC cap.
    fn kitty_overflowing_first_chunk(action: KittyAction, id: u32) -> KittyGraphicsCommand {
        let mut chunk =
            kitty_chunk_first(id, vec![0; crate::ansi_components::apc::MAX_APC_BYTES + 1]);
        chunk.control.action = Some(action);
        chunk
    }

    /// A continuation chunk that repeats the transfer's `a=` on top of `m`.
    fn kitty_chunk_repeating_action(
        action: KittyAction,
        more: More,
        payload: Vec<u8>,
    ) -> KittyGraphicsCommand {
        let mut chunk = kitty_chunk_next(more, payload);
        chunk.control.action = Some(action);
        chunk
    }

    #[test]
    fn kitty_abandoned_transfer_remembers_its_action() {
        let (mut handler, _rx) = kitty_handler();

        // An actionless first chunk is a transmit.
        let mut actionless = kitty_overflowing_first_chunk(KittyAction::Transmit, 600);
        actionless.control.action = None;
        handler.handle_kitty_graphics(actionless);
        assert_eq!(
            kitty_discarded_action(&handler),
            Some(KittyAction::Transmit)
        );

        // An abandonment of a live transfer keeps that transfer's action, even
        // when the offending chunk does not repeat it.
        handler.handle_kitty_graphics(kitty_chunk_first(601, vec![0; 8]));
        shrink_kitty_limits(&mut handler);
        handler.handle_kitty_graphics(kitty_chunk_next(More::Yes, vec![0; 8]));
        assert_eq!(
            kitty_discarded_action(&handler),
            Some(KittyAction::TransmitAndDisplay)
        );

        // A command naming both `i=` and `I=` is rejected and, when it announces
        // more data, its tail is swallowed as that command's action.
        let mut both = kitty_chunk_first(602, vec![0; 8]);
        both.control.action = Some(KittyAction::AnimationFrame);
        both.control.image_number = Some(3);
        handler.handle_kitty_graphics(both);
        assert_eq!(
            kitty_discarded_action(&handler),
            Some(KittyAction::AnimationFrame)
        );
    }

    #[test]
    fn kitty_frame_tail_chunks_repeating_the_action_are_dropped_after_abandonment() {
        let (mut handler, rx) = kitty_handler_with_black_2x2_base(610);

        handler.handle_kitty_graphics(kitty_overflowing_first_chunk(
            KittyAction::AnimationFrame,
            610,
        ));
        assert_eq!(
            kitty_discarded_action(&handler),
            Some(KittyAction::AnimationFrame)
        );
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(610)]);

        // The tail repeats `a=f` on every chunk, as the spec shows for frames.
        handler.handle_kitty_graphics(kitty_chunk_repeating_action(
            KittyAction::AnimationFrame,
            More::Yes,
            vec![1; 16],
        ));
        assert!(kitty_discarding(&handler));
        handler.handle_kitty_graphics(kitty_chunk_repeating_action(
            KittyAction::AnimationFrame,
            More::No,
            vec![2; 16],
        ));

        assert!(kitty_idle(&handler), "the final tail chunk returns to Idle");
        assert!(rx.try_recv().is_err(), "no reply may be written");
        assert_eq!(
            handler
                .buffer()
                .image_store()
                .get(610)
                .expect("base image exists")
                .frame_count(),
            1,
            "a partial frame must not be stored"
        );

        assert_chunked_transfer_works(&mut handler, 611);
    }

    #[test]
    fn kitty_transmit_tail_chunks_repeating_the_action_are_dropped_after_abandonment() {
        let (mut handler, rx) = kitty_handler();

        handler.handle_kitty_graphics(kitty_overflowing_first_chunk(KittyAction::Transmit, 620));
        assert_eq!(
            kitty_discarded_action(&handler),
            Some(KittyAction::Transmit)
        );
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(620)]);

        handler.handle_kitty_graphics(kitty_chunk_repeating_action(
            KittyAction::Transmit,
            More::Yes,
            vec![1; 16],
        ));
        assert!(kitty_discarding(&handler));
        handler.handle_kitty_graphics(kitty_chunk_repeating_action(
            KittyAction::Transmit,
            More::No,
            vec![2; 16],
        ));

        assert!(kitty_idle(&handler));
        assert!(rx.try_recv().is_err(), "no reply may be written");
        assert_eq!(
            handler.buffer().image_store().len(),
            0,
            "a partial image must not be stored"
        );

        assert_chunked_transfer_works(&mut handler, 621);
    }

    #[test]
    fn kitty_other_action_tail_chunk_ends_the_discard_and_is_processed() {
        let (mut handler, rx) = kitty_handler();

        handler.handle_kitty_graphics(kitty_overflowing_first_chunk(
            KittyAction::AnimationFrame,
            630,
        ));
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(630)]);

        // `a=t` is not the abandoned transfer's `a=f`: a new command, so it
        // starts a transfer of its own instead of being swallowed.
        handler.handle_kitty_graphics(kitty_chunk_repeating_action(
            KittyAction::Transmit,
            More::Yes,
            vec![1; 16],
        ));

        assert!(
            kitty_receiving(&handler),
            "the transmit must be processed as a new command"
        );
        assert!(rx.try_recv().is_err(), "starting a transfer sends no reply");
    }

    #[test]
    fn kitty_tail_chunk_with_extra_keys_ends_the_discard_and_is_processed() {
        use freminal_common::buffer_states::kitty_graphics::KittyFormat;

        let (mut handler, rx) = kitty_handler_with_black_2x2_base(640);

        handler.handle_kitty_graphics(kitty_overflowing_first_chunk(
            KittyAction::AnimationFrame,
            640,
        ));
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(640)]);

        // Same action, but it names an image and its geometry: a complete frame
        // command, not a continuation.
        let mut frame = kitty_chunk_repeating_action(
            KittyAction::AnimationFrame,
            More::No,
            [9, 9, 9, 255].repeat(4),
        );
        frame.control.image_id = Some(640);
        frame.control.format = Some(KittyFormat::Rgba);
        frame.control.src_width = Some(2);
        frame.control.src_height = Some(2);
        handler.handle_kitty_graphics(frame);

        assert!(kitty_idle(&handler));
        assert_eq!(
            handler
                .buffer()
                .image_store()
                .get(640)
                .expect("base image exists")
                .frame_count(),
            2,
            "the keyed frame command must be processed"
        );
    }

    #[test]
    fn continues_discarded_transfer_matches_bare_or_same_action_chunks_only() {
        use super::continues_discarded_transfer;

        let bare = KittyControlData {
            more_data: true,
            quiet: 2,
            ..KittyControlData::default()
        };
        assert!(continues_discarded_transfer(KittyAction::Put, &bare));

        let same = KittyControlData {
            action: Some(KittyAction::AnimationFrame),
            ..bare
        };
        assert!(continues_discarded_transfer(
            KittyAction::AnimationFrame,
            &same
        ));
        assert!(!continues_discarded_transfer(KittyAction::Transmit, &same));

        let keyed = KittyControlData {
            image_id: Some(5),
            ..same
        };
        assert!(!continues_discarded_transfer(
            KittyAction::AnimationFrame,
            &keyed
        ));
    }

    #[test]
    fn kitty_chunk_limits_are_the_documented_values() {
        use super::{
            ChunkLimits, KITTY_CHUNK_LIMITS, MAX_APC_BYTES, MAX_KITTY_DATA_BYTES,
            MAX_KITTY_FILE_BYTES,
        };

        assert_eq!(
            KITTY_CHUNK_LIMITS,
            ChunkLimits {
                max_chunk_bytes: MAX_APC_BYTES,
                max_total_bytes: 400 * 1024 * 1024,
            }
        );
        assert_eq!(MAX_KITTY_FILE_BYTES, MAX_KITTY_DATA_BYTES);
    }

    #[test]
    fn kitty_put_unknown_id_logs_a_bounded_debug_message() {
        use crate::log_capture::{capture, warnings};

        let (mut handler, _rx) = kitty_handler();
        for id in 1..=20 {
            handler.handle_kitty_graphics(kitty_actionless_transmit(id, More::No));
        }
        assert_eq!(handler.buffer().image_store().len(), 20);

        let events = capture(|| {
            handler.handle_kitty_graphics(KittyGraphicsCommand {
                control: KittyControlData {
                    action: Some(KittyAction::Put),
                    image_id: Some(9999),
                    ..KittyControlData::default()
                },
                payload: Vec::new(),
            });
        });

        // The client already gets ENOENT on the wire, so a client probing an
        // unknown id every frame must not fill the log above debug level.
        let warns = warnings(&events);
        assert!(warns.is_empty(), "unknown-id a=p must not warn: {warns:?}");
        let summary = events
            .iter()
            .find(|(level, text)| *level == tracing::Level::DEBUG && text.contains("unknown"))
            .map(|(_, text)| text.as_str())
            .expect("a debug line reports the unknown id");
        assert!(
            summary.contains("9999"),
            "debug names the requested id: {summary}"
        );
        assert!(
            summary.contains("20"),
            "debug carries the store size: {summary}"
        );
        assert!(
            !summary.contains('[') && !summary.contains("stored image ids"),
            "summary must not list the stored ids: {summary}"
        );

        let debug = events
            .iter()
            .find(|(_, text)| text.contains("stored image ids"))
            .map(|(_, text)| text.as_str())
            .expect("a debug line lists the stored ids");
        let list = debug
            .split_once('[')
            .and_then(|(_, rest)| rest.split_once(']'))
            .map(|(list, _)| list)
            .expect("a bracketed id list");
        assert_eq!(list.split(',').count(), 16, "at most 16 ids: {debug}");
        assert!(
            debug.trim_end_matches('"').ends_with("(4 more)"),
            "debug line reports the omitted ids: {debug}"
        );
    }

    #[test]
    fn kitty_huge_declared_size_does_not_preallocate() {
        let (mut handler, _rx) = kitty_handler();

        let mut first = kitty_chunk_first(440, Vec::new());
        first.control.data_size = Some(u32::MAX);
        handler.handle_kitty_graphics(first);

        let state = kitty_receiving_ref(&handler);
        assert_eq!(state.data.len(), 0);
        assert_eq!(state.data.capacity(), 0, "S= must not size an allocation");
    }

    #[test]
    fn kitty_rgb_payload_size_mismatch_sends_error() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, rx) = kitty_handler();

        // Says 2x2 RGB (expects 12 bytes) but payload is only 6 bytes.
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgb),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(400),
                ..KittyControlData::default()
            },
            payload: vec![0; 6], // too small for 2x2 RGB
        };

        handler.handle_kitty_graphics(cmd);

        assert!(handler.buffer().image_store().get(400).is_none());

        let response = rx.try_recv().unwrap();
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert_eq!(s, "\x1b_Gi=400;ENODATA:insufficient image data\x1b\\");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_png_decode_failure_sends_error() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, rx) = kitty_handler();

        // Invalid PNG data
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Png),
                image_id: Some(500),
                ..KittyControlData::default()
            },
            payload: vec![0xFF, 0xFF, 0xFF, 0xFF], // not valid PNG
        };

        handler.handle_kitty_graphics(cmd);

        let response = rx.try_recv().unwrap();
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert_eq!(s, "\x1b_Gi=500;EBADPNG:PNG decode failed\x1b\\");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_delete_by_number() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget,
        };

        let (mut handler, _rx) = kitty_handler();

        // Place an image
        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd);

        // Delete by number (this exercises the ByNumber arm)
        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::ByNumber),
                image_number: Some(1),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);
    }

    #[test]
    fn kitty_delete_by_number_lowercase_keeps_data_uppercase_frees() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget,
        };

        let (mut handler, rx) = kitty_handler();

        // Transmitted by number alone: `i=` and `I=` together are refused.
        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd.control.image_id = None;
        cmd.control.image_number = Some(7);
        handler.handle_kitty_graphics(cmd);
        let _ = rx.try_recv();
        let image_id = handler
            .buffer()
            .image_store()
            .newest_id_for_number(7)
            .expect("the transmit by number stored an image");

        // Lowercase `n` — keeps data.
        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::ByNumber),
                image_number: Some(7),
                delete_free_data: false,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);
        assert!(
            handler.buffer().image_store().get(image_id).is_some(),
            "lowercase 'n' must keep the image data"
        );

        // Uppercase `N` — frees the now-unreferenced data.
        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::ByNumber),
                image_number: Some(7),
                delete_free_data: true,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);
        assert!(
            handler.buffer().image_store().get(image_id).is_none(),
            "uppercase 'N' must free the unreferenced image data"
        );
    }

    #[test]
    fn kitty_delete_at_cursor() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget,
        };

        let (mut handler, _rx) = kitty_handler();

        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd);

        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::AtCursor),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);
    }

    #[test]
    fn kitty_delete_at_cell() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget,
        };

        let (mut handler, _rx) = kitty_handler();

        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd);

        // Delete at specific cell
        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::AtCell),
                src_x: Some(1),
                src_y: Some(1),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);
    }

    /// A 80x4 handler with scrollback, scrolled so the live window starts well
    /// below buffer row 0: screen row `n` is buffer row `n + start`.
    fn kitty_handler_with_scrollback() -> (TerminalHandler, crossbeam_channel::Receiver<PtyWrite>) {
        let mut handler = TerminalHandler::new(80, 4).with_scrollback_limit(20);
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        for _ in 0..10 {
            handler.handle_data(b"pad");
            handler.handle_newline();
            handler.handle_carriage_return();
        }
        assert!(
            handler.buffer().rows().len() > 4 + 3,
            "setup: the live window must start below buffer row 3"
        );
        (handler, rx)
    }

    /// Display a 1x1-cell image (id 42, `z`) with its top-left at screen
    /// cell `(col, row)`, with `C=1` so the cursor stays there.
    fn place_kitty_image_at_screen(handler: &mut TerminalHandler, col: usize, row: usize, z: i32) {
        place_kitty_image_sized(handler, col, row, 1, z);
    }

    /// As [`place_kitty_image_at_screen`], but `cols` cells wide (one row).
    fn place_kitty_image_sized(
        handler: &mut TerminalHandler,
        col: usize,
        row: usize,
        cols: u32,
        z: i32,
    ) {
        use freminal_common::buffer_states::kitty_graphics::KittyAction;

        handler.buffer_mut().set_cursor_pos(Some(col), Some(row));
        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd.control.display_cols = Some(cols);
        cmd.control.display_rows = Some(1);
        cmd.control.no_cursor_movement = true;
        cmd.control.z_index = Some(z);
        handler.handle_kitty_graphics(cmd);
        assert!(has_any_placement(handler), "setup: image placed");
    }

    fn kitty_delete_cmd(
        target: freminal_common::buffer_states::kitty_graphics::KittyDeleteTarget,
        x: Option<u32>,
        y: Option<u32>,
        z: Option<i32>,
        free_data: ImageDataDisposition,
    ) -> KittyGraphicsCommand {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(target),
                src_x: x,
                src_y: y,
                z_index: z,
                delete_free_data: free_data.frees_data(),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        }
    }

    /// Kitty spec, "Deleting images": "The values of the x and y keys are the
    /// same as cursor positions (i.e. x=1, y=1 is the top left cell)." With
    /// scrollback, screen row `y-1` is not buffer row `y-1`.
    #[test]
    fn kitty_delete_at_cell_maps_one_based_screen_coordinates_with_scrollback() {
        use freminal_common::buffer_states::kitty_graphics::KittyDeleteTarget::AtCell;

        let (mut handler, _rx) = kitty_handler_with_scrollback();
        // Screen cell (col 3, row 2) -> 1-based x=4, y=3.
        place_kitty_image_at_screen(&mut handler, 3, 2, 0);

        // The old physical-row reading would have matched buffer row 3 (or
        // 2); neither is the image. Neighbouring cells must not match.
        for (x, y) in [(3, 3), (4, 2), (4, 4), (3, 2), (1, 1)] {
            handler.handle_kitty_graphics(kitty_delete_cmd(
                AtCell,
                Some(x),
                Some(y),
                None,
                ImageDataDisposition::Keep,
            ));
            assert!(
                has_any_placement(&handler),
                "x={x},y={y} is not the image's cell"
            );
        }

        handler.handle_kitty_graphics(kitty_delete_cmd(
            AtCell,
            Some(4),
            Some(3),
            None,
            ImageDataDisposition::Keep,
        ));
        assert!(
            !has_any_placement(&handler),
            "x=4,y=3 is screen cell (3,2), where the image is"
        );
        assert!(
            handler.buffer().image_store().get(42).is_some(),
            "lowercase d=p keeps the image data"
        );
    }

    #[test]
    fn kitty_delete_at_cell_uppercase_frees_data_with_scrollback() {
        use freminal_common::buffer_states::kitty_graphics::KittyDeleteTarget::AtCell;

        let (mut handler, _rx) = kitty_handler_with_scrollback();
        place_kitty_image_at_screen(&mut handler, 3, 2, 0);

        handler.handle_kitty_graphics(kitty_delete_cmd(
            AtCell,
            Some(4),
            Some(3),
            None,
            ImageDataDisposition::Free,
        ));

        assert!(!has_any_placement(&handler));
        assert!(handler.buffer().image_store().get(42).is_none());
    }

    #[test]
    fn kitty_delete_at_cell_zero_or_off_screen_coordinates_match_nothing() {
        use freminal_common::buffer_states::kitty_graphics::KittyDeleteTarget::AtCell;

        let (mut handler, _rx) = kitty_handler_with_scrollback();
        place_kitty_image_at_screen(&mut handler, 0, 0, 0);

        // x=0 / y=0 name no cell (1-based); y=5 is below the 4-row screen.
        for (x, y) in [(0, 1), (1, 0), (1, 5), (0, 0)] {
            handler.handle_kitty_graphics(kitty_delete_cmd(
                AtCell,
                Some(x),
                Some(y),
                None,
                ImageDataDisposition::Keep,
            ));
            assert!(
                has_any_placement(&handler),
                "x={x},y={y} must delete nothing"
            );
        }

        handler.handle_kitty_graphics(kitty_delete_cmd(
            AtCell,
            Some(1),
            Some(1),
            None,
            ImageDataDisposition::Keep,
        ));
        assert!(!has_any_placement(&handler), "x=1,y=1 is top-left");
    }

    #[test]
    fn kitty_delete_at_cell_defaults_to_the_cursor_screen_cell_with_scrollback() {
        use freminal_common::buffer_states::kitty_graphics::KittyDeleteTarget::AtCell;

        let (mut handler, _rx) = kitty_handler_with_scrollback();
        // C=1 leaves the cursor on the image's cell.
        place_kitty_image_at_screen(&mut handler, 3, 2, 0);

        handler.handle_kitty_graphics(kitty_delete_cmd(
            AtCell,
            None,
            None,
            None,
            ImageDataDisposition::Keep,
        ));

        assert!(!has_any_placement(&handler));
    }

    #[test]
    fn kitty_delete_at_cell_z_index_maps_screen_coordinates_with_scrollback() {
        use freminal_common::buffer_states::kitty_graphics::KittyDeleteTarget::AtCellZIndex;

        let (mut handler, _rx) = kitty_handler_with_scrollback();
        place_kitty_image_at_screen(&mut handler, 3, 2, 5);

        // Right cell, wrong z: nothing. Wrong cell, right z: nothing.
        handler.handle_kitty_graphics(kitty_delete_cmd(
            AtCellZIndex,
            Some(4),
            Some(3),
            Some(0),
            ImageDataDisposition::Keep,
        ));
        handler.handle_kitty_graphics(kitty_delete_cmd(
            AtCellZIndex,
            Some(3),
            Some(2),
            Some(5),
            ImageDataDisposition::Keep,
        ));
        assert!(has_any_placement(&handler));

        handler.handle_kitty_graphics(kitty_delete_cmd(
            AtCellZIndex,
            Some(4),
            Some(3),
            Some(5),
            ImageDataDisposition::Keep,
        ));
        assert!(!has_any_placement(&handler));
    }

    /// Kitty graphics spec, "Deleting images": `x` or `X` is "Delete all
    /// placements that intersect the specified column, specified using the x
    /// key", and x is 1-based like a cursor position.
    #[test]
    fn kitty_delete_in_column_uses_a_one_based_column() {
        use freminal_common::buffer_states::kitty_graphics::KittyDeleteTarget::InColumn;

        let (mut handler, _rx) = kitty_handler_with_scrollback();
        place_kitty_image_at_screen(&mut handler, 3, 2, 0);

        // Column index 3 is x=4; the neighbours and the invalid x=0 miss.
        for x in [3, 5, 1, 0] {
            handler.handle_kitty_graphics(kitty_delete_cmd(
                InColumn,
                Some(x),
                None,
                None,
                ImageDataDisposition::Keep,
            ));
            assert!(has_any_placement(&handler), "x={x} misses");
        }

        handler.handle_kitty_graphics(kitty_delete_cmd(
            InColumn,
            Some(4),
            None,
            None,
            ImageDataDisposition::Keep,
        ));
        assert!(!has_any_placement(&handler));
        assert!(handler.buffer().image_store().get(42).is_some());
    }

    #[test]
    fn kitty_delete_in_column_uppercase_frees_data() {
        use freminal_common::buffer_states::kitty_graphics::KittyDeleteTarget::InColumn;

        let (mut handler, _rx) = kitty_handler_with_scrollback();
        place_kitty_image_at_screen(&mut handler, 3, 2, 0);

        handler.handle_kitty_graphics(kitty_delete_cmd(
            InColumn,
            Some(4),
            None,
            None,
            ImageDataDisposition::Free,
        ));

        assert!(!has_any_placement(&handler));
        assert!(handler.buffer().image_store().get(42).is_none());
    }

    /// Kitty graphics spec: `y` or `Y` is "Delete all placements that
    /// intersect the specified row, specified using the y key". y is a
    /// 1-based SCREEN row, so with scrollback it is not a buffer index.
    #[test]
    fn kitty_delete_in_row_maps_a_one_based_screen_row_with_scrollback() {
        use freminal_common::buffer_states::kitty_graphics::KittyDeleteTarget::InRow;

        let (mut handler, _rx) = kitty_handler_with_scrollback();
        place_kitty_image_at_screen(&mut handler, 3, 2, 0);

        // Screen row 2 is y=3. Neighbouring rows, y=0 and a row below the
        // 4-row screen all miss.
        for y in [2, 4, 1, 0, 5] {
            handler.handle_kitty_graphics(kitty_delete_cmd(
                InRow,
                None,
                Some(y),
                None,
                ImageDataDisposition::Keep,
            ));
            assert!(has_any_placement(&handler), "y={y} misses");
        }

        handler.handle_kitty_graphics(kitty_delete_cmd(
            InRow,
            None,
            Some(3),
            None,
            ImageDataDisposition::Keep,
        ));
        assert!(!has_any_placement(&handler));
        assert!(handler.buffer().image_store().get(42).is_some());
    }

    #[test]
    fn kitty_delete_in_row_uppercase_frees_data_with_scrollback() {
        use freminal_common::buffer_states::kitty_graphics::KittyDeleteTarget::InRow;

        let (mut handler, _rx) = kitty_handler_with_scrollback();
        place_kitty_image_at_screen(&mut handler, 3, 2, 0);

        handler.handle_kitty_graphics(kitty_delete_cmd(
            InRow,
            None,
            Some(3),
            None,
            ImageDataDisposition::Free,
        ));

        assert!(!has_any_placement(&handler));
        assert!(handler.buffer().image_store().get(42).is_none());
    }

    #[test]
    fn kitty_delete_in_row_defaults_to_the_cursor_screen_row_with_scrollback() {
        use freminal_common::buffer_states::kitty_graphics::KittyDeleteTarget::InRow;

        let (mut handler, _rx) = kitty_handler_with_scrollback();
        // C=1 leaves the cursor on screen row 2.
        place_kitty_image_at_screen(&mut handler, 3, 2, 0);

        handler.handle_kitty_graphics(kitty_delete_cmd(
            InRow,
            None,
            None,
            None,
            ImageDataDisposition::Keep,
        ));

        assert!(!has_any_placement(&handler));
    }

    /// Kitty graphics spec: `c` or `C` is "Delete all placements that
    /// intersect with the current cursor position" -- the cursor CELL, not
    /// its row. kitty's `graphics.c` uses a point filter on
    /// `(c->x + 1, c->y + 1)`.
    #[test]
    fn kitty_delete_at_cursor_clears_only_a_placement_covering_the_cursor_cell() {
        use freminal_common::buffer_states::kitty_graphics::KittyDeleteTarget::AtCursor;

        let (mut handler, _rx) = kitty_handler_with_scrollback();
        // A 3-cell-wide image at screen columns 2..=4 of row 2.
        place_kitty_image_sized(&mut handler, 2, 2, 3, 0);

        // Same row, but outside the image: nothing intersects the cursor cell.
        for (col, row) in [(1, 2), (5, 2), (3, 1), (3, 3)] {
            handler.buffer_mut().set_cursor_pos(Some(col), Some(row));
            handler.handle_kitty_graphics(kitty_delete_cmd(
                AtCursor,
                None,
                None,
                None,
                ImageDataDisposition::Keep,
            ));
            assert!(
                has_any_placement(&handler),
                "cursor at ({col},{row}) is not on the image"
            );
        }

        // A cell in the middle of the image deletes the whole placement.
        handler.buffer_mut().set_cursor_pos(Some(3), Some(2));
        handler.handle_kitty_graphics(kitty_delete_cmd(
            AtCursor,
            None,
            None,
            None,
            ImageDataDisposition::Keep,
        ));
        assert!(!has_any_placement(&handler));
        assert!(handler.buffer().image_store().get(42).is_some());
    }

    #[test]
    fn kitty_delete_at_cursor_ignores_other_images_on_the_cursor_row() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget::AtCursor, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler_with_scrollback();
        place_kitty_image_at_screen(&mut handler, 3, 2, 0); // image 42
        // A second image (id 99) on the same screen row, away from the cursor.
        handler.buffer_mut().set_cursor_pos(Some(8), Some(2));
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(99),
                display_cols: Some(1),
                display_rows: Some(1),
                no_cursor_movement: true,
                ..KittyControlData::default()
            },
            payload: [0, 0, 0, 255].repeat(4),
        });

        handler.buffer_mut().set_cursor_pos(Some(3), Some(2));
        handler.handle_kitty_graphics(kitty_delete_cmd(
            AtCursor,
            None,
            None,
            None,
            ImageDataDisposition::Free,
        ));

        assert!(handler.buffer().image_store().get(42).is_none());
        assert!(
            handler.buffer().image_store().get(99).is_some(),
            "image 99 does not cover the cursor cell"
        );
        assert!(has_any_placement(&handler));
    }

    #[test]
    fn kitty_delete_at_cell_z_index_only_clears_matching_z() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget,
        };

        let (mut handler, rx) = kitty_handler();

        // Image A (id=42) at (0,0), z=0.
        let cmd_a = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd_a);
        let _ = rx.try_recv();

        // Image B (id=99) placed at the SAME cell (0,0), z=5.
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));
        let cmd_b = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(freminal_common::buffer_states::kitty_graphics::KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(99),
                z_index: Some(5),
                ..KittyControlData::default()
            },
            payload: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
            ],
        };
        handler.handle_kitty_graphics(cmd_b);
        let _ = rx.try_recv();

        // Delete at cell x=1,y=1 (1-based: the top-left cell, where both
        // images sit) with z=5 — should only clear image B.
        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::AtCellZIndex),
                src_x: Some(1),
                src_y: Some(1),
                z_index: Some(5),
                delete_free_data: true,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);

        assert!(
            handler.buffer().image_store().get(99).is_none(),
            "z=5 placement (image 99) should be cleared and freed"
        );
        assert!(
            handler.buffer().image_store().get(42).is_some(),
            "z=0 placement (image 42) should be unaffected"
        );
    }

    #[test]
    fn kitty_delete_in_column() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget,
        };

        let (mut handler, _rx) = kitty_handler();

        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd);

        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::InColumn),
                src_x: Some(1),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);
    }

    #[test]
    fn kitty_delete_in_row() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget,
        };

        let (mut handler, _rx) = kitty_handler();

        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd);

        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::InRow),
                src_y: Some(1),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);
    }

    #[test]
    fn kitty_delete_at_z_index() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget,
        };

        let (mut handler, _rx) = kitty_handler();

        let cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        handler.handle_kitty_graphics(cmd);

        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::AtZIndex),
                z_index: Some(0),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);
    }

    #[test]
    fn kitty_delete_id_range_removes_only_ids_in_bounds() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyDeleteTarget, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        for id in [5u32, 6, 7] {
            let cmd = KittyGraphicsCommand {
                control: KittyControlData {
                    action: Some(KittyAction::Transmit),
                    format: Some(KittyFormat::Rgba),
                    src_width: Some(2),
                    src_height: Some(2),
                    image_id: Some(id),
                    ..KittyControlData::default()
                },
                payload: vec![
                    255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
                ],
            };
            handler.handle_kitty_graphics(cmd);
        }
        assert!(handler.buffer().image_store().get(5).is_some());
        assert!(handler.buffer().image_store().get(6).is_some());
        assert!(handler.buffer().image_store().get(7).is_some());

        // d=R with x=5 (low), y=6 (high) — free_data — removes 5 and 6.
        let delete_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::IdRange),
                src_x: Some(5),
                src_y: Some(6),
                delete_free_data: true,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(delete_cmd);

        assert!(
            handler.buffer().image_store().get(5).is_none(),
            "id 5 in range must be removed"
        );
        assert!(
            handler.buffer().image_store().get(6).is_none(),
            "id 6 in range must be removed"
        );
        assert!(
            handler.buffer().image_store().get(7).is_some(),
            "id 7 out of range must survive"
        );
    }

    /// Transmit image 42 (2x2, root pixel byte 255) and append one extra
    /// frame per `(fill, gap_ms)` entry. Frame `k + 2` is filled with `fill`
    /// bytes, so every frame is told apart by its first pixel byte. The
    /// transmit reply is drained so a later `rx.try_recv()` sees only what a
    /// delete wrote.
    fn animated_handler(
        action: KittyAction,
        extra_frames: &[(u8, u32)],
    ) -> (TerminalHandler, crossbeam_channel::Receiver<PtyWrite>) {
        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_rgba_2x2_cmd(action));
        let mut image = handler
            .buffer()
            .image_store()
            .get(42)
            .expect("image 42 is stored")
            .clone();
        for &(fill, gap_ms) in extra_frames {
            image.push_frame(std::sync::Arc::from(vec![fill; 16]), gap_ms);
        }
        handler.buffer_mut().insert_image(image);
        while rx.try_recv().is_ok() {}
        (handler, rx)
    }

    /// Build an `a=d,d=f` / `d=F` command for image id `image_id` (`i=`),
    /// image number `image_number` (`I=`) and frame `frame` (`r=`).
    fn delete_frames_cmd(
        image_id: Option<u32>,
        image_number: Option<u32>,
        frame: Option<u32>,
        free_data: ImageDataDisposition,
    ) -> KittyGraphicsCommand {
        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::Frames),
                image_id,
                image_number,
                display_rows: frame,
                delete_free_data: free_data.frees_data(),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        }
    }

    /// The first pixel byte of every frame of image 42, in frame order.
    fn frame_fills(handler: &TerminalHandler) -> Vec<u8> {
        let image = handler
            .buffer()
            .image_store()
            .get(42)
            .expect("image 42 is stored");
        (1..=image.frame_count())
            .map(|n| {
                let n = u32::try_from(n).expect("small frame count");
                image.frame_pixels(n).expect("frame exists")[0]
            })
            .collect()
    }

    /// Replace image 42's stored animation state / root gap through `edit`.
    fn edit_image_42(
        handler: &mut TerminalHandler,
        edit: impl FnOnce(&mut freminal_buffer::image_store::InlineImage),
    ) {
        let mut image = handler
            .buffer()
            .image_store()
            .get(42)
            .expect("image 42 is stored")
            .clone();
        edit(&mut image);
        handler.buffer_mut().insert_image(image);
    }

    #[test]
    fn kitty_delete_frames_removes_only_the_named_middle_frame_and_renumbers() {
        // Frames 1..5: root (255), then 10, 20, 30, 40.
        let (mut handler, rx) = animated_handler(
            KittyAction::Transmit,
            &[(10, 100), (20, 200), (30, 300), (40, 400)],
        );

        handler.handle_kitty_graphics(delete_frames_cmd(
            Some(42),
            None,
            Some(3),
            ImageDataDisposition::Keep,
        ));

        assert_eq!(
            frame_fills(&handler),
            vec![255, 10, 30, 40],
            "only frame 3 is gone; old frame 4 is now frame 3"
        );
        let image = handler
            .buffer()
            .image_store()
            .get(42)
            .expect("image survives");
        let gaps: Vec<u32> = image.frames.iter().map(|f| f.gap_ms).collect();
        assert_eq!(gaps, vec![100, 300, 400], "each frame keeps its own gap");
        assert!(rx.try_recv().is_err(), "a delete never replies");
    }

    #[test]
    fn kitty_delete_frames_without_r_deletes_the_root_and_promotes_frame_two() {
        let (mut handler, rx) = animated_handler(KittyAction::Transmit, &[(10, 200), (20, 300)]);
        edit_image_42(&mut handler, |image| image.root_gap_ms = 7);

        handler.handle_kitty_graphics(delete_frames_cmd(
            Some(42),
            None,
            None,
            ImageDataDisposition::Keep,
        ));

        assert_eq!(frame_fills(&handler), vec![10, 20]);
        let image = handler.buffer().image_store().get(42).expect("image 42");
        assert_eq!(
            image.root_gap_ms, 200,
            "the promoted frame keeps its own gap, not the old root's"
        );
        assert_eq!(image.frames[0].gap_ms, 300);
        assert!(rx.try_recv().is_err(), "a delete never replies");
    }

    #[test]
    fn kitty_delete_frames_with_r_zero_names_the_root() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 0), (20, 0)]);

        handler.handle_kitty_graphics(delete_frames_cmd(
            Some(42),
            None,
            Some(0),
            ImageDataDisposition::Keep,
        ));

        assert_eq!(frame_fills(&handler), vec![10, 20]);
    }

    #[test]
    fn kitty_delete_frames_with_r_past_the_end_deletes_the_last_frame() {
        let (mut handler, _rx) =
            animated_handler(KittyAction::Transmit, &[(10, 0), (20, 0), (30, 0)]);

        handler.handle_kitty_graphics(delete_frames_cmd(
            Some(42),
            None,
            Some(99),
            ImageDataDisposition::Keep,
        ));

        assert_eq!(frame_fills(&handler), vec![255, 10, 20]);
    }

    #[test]
    fn kitty_delete_frames_down_to_the_root_leaves_a_still_image() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 0)]);

        handler.handle_kitty_graphics(delete_frames_cmd(
            Some(42),
            None,
            Some(2),
            ImageDataDisposition::Keep,
        ));

        let image = handler.buffer().image_store().get(42).expect("image 42");
        assert!(!image.is_animated());
        assert_eq!(frame_fills(&handler), vec![255]);
    }

    #[test]
    fn kitty_delete_frames_publishes_the_deleted_frame_for_the_gui_clock() {
        // (r sent, deleted frame the event names) on a 4-frame image.
        let cases: [(Option<u32>, u32); 5] = [
            (Some(2), 2),
            (Some(4), 4),
            (Some(9), 4), // past the end: clamped to the last frame
            (Some(0), 1), // zero names the root
            (None, 1),    // absent names the root
        ];
        for (sent, deleted) in cases {
            let (mut handler, _rx) =
                animated_handler(KittyAction::Transmit, &[(10, 0), (20, 0), (30, 0)]);
            edit_image_42(&mut handler, |image| {
                image.animation.seek.generation = 6;
                image.animation.seek.frame = 3;
            });

            handler.handle_kitty_graphics(delete_frames_cmd(
                Some(42),
                None,
                sent,
                ImageDataDisposition::Keep,
            ));

            let animation = handler
                .buffer()
                .image_store()
                .get(42)
                .expect("image 42")
                .animation;
            assert_eq!(animation.deletion.generation, 1, "r={sent:?}");
            assert_eq!(animation.deletion.frame, deleted, "r={sent:?}");
            assert_eq!(
                animation.deletion.seek_generation, 6,
                "the event records the seek generation it followed"
            );
            assert_eq!(
                animation.seek.generation, 6,
                "a delete neither consumes nor rewrites a seek"
            );
        }
    }

    #[test]
    fn kitty_delete_frames_bumps_the_deletion_generation_each_time() {
        let (mut handler, _rx) =
            animated_handler(KittyAction::Transmit, &[(10, 0), (20, 0), (30, 0)]);
        for expected in 1..=2 {
            handler.handle_kitty_graphics(delete_frames_cmd(
                Some(42),
                None,
                Some(2),
                ImageDataDisposition::Keep,
            ));
            let generation = handler
                .buffer()
                .image_store()
                .get(42)
                .expect("image 42")
                .animation
                .deletion
                .generation;
            assert_eq!(generation, expected);
        }
    }

    #[test]
    fn kitty_delete_frames_keeps_the_recent_deletions_for_a_slow_clock() {
        let (mut handler, _rx) = animated_handler(
            KittyAction::Transmit,
            &[(10, 0), (20, 0), (30, 0), (40, 0), (50, 0)],
        );
        for frame in [4, 2, 1] {
            handler.handle_kitty_graphics(delete_frames_cmd(
                Some(42),
                None,
                Some(frame),
                ImageDataDisposition::Keep,
            ));
        }

        let animation = handler
            .buffer()
            .image_store()
            .get(42)
            .expect("image 42")
            .animation;
        let pending = animation
            .pending_deletions(0)
            .expect("three deletions are within the window");
        let seen: Vec<(u32, u32)> = pending
            .as_slice()
            .iter()
            .map(|deletion| (deletion.generation, deletion.frame))
            .collect();
        assert_eq!(
            seen,
            vec![(1, 4), (2, 2), (3, 1)],
            "every deletion is kept, in the order it happened"
        );
    }

    #[test]
    fn kitty_delete_frames_that_changes_nothing_publishes_no_event() {
        // A lowercase d=f on a single-frame image does nothing at all.
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[]);
        handler.handle_kitty_graphics(delete_frames_cmd(
            Some(42),
            None,
            Some(1),
            ImageDataDisposition::Keep,
        ));
        let image = handler.buffer().image_store().get(42).expect("image 42");
        assert_eq!(image.animation.deletion.generation, 0);
    }

    #[test]
    fn kitty_delete_frames_keeps_run_mode_and_loop_count() {
        use freminal_buffer::image_store::AnimationRunMode;

        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 0), (20, 0)]);
        edit_image_42(&mut handler, |image| {
            image.animation.run_mode = AnimationRunMode::Running;
            image.animation.loop_count = 5;
        });

        handler.handle_kitty_graphics(delete_frames_cmd(
            Some(42),
            None,
            Some(2),
            ImageDataDisposition::Keep,
        ));

        let animation = handler
            .buffer()
            .image_store()
            .get(42)
            .expect("image 42")
            .animation;
        assert_eq!(animation.run_mode, AnimationRunMode::Running);
        assert_eq!(animation.loop_count, 5);
    }

    #[test]
    fn kitty_delete_frames_uppercase_with_extra_frames_keeps_image_and_placements() {
        let (mut handler, rx) =
            animated_handler(KittyAction::TransmitAndDisplay, &[(10, 0), (20, 0)]);
        assert!(has_any_placement(&handler));

        handler.handle_kitty_graphics(delete_frames_cmd(
            Some(42),
            None,
            Some(2),
            ImageDataDisposition::Free,
        ));

        assert_eq!(
            frame_fills(&handler),
            vec![255, 20],
            "case makes no difference while extra frames exist"
        );
        assert!(
            has_any_placement(&handler),
            "frame deletion leaves the placements alone"
        );
        assert!(rx.try_recv().is_err(), "a delete never replies");
    }

    #[test]
    fn kitty_delete_frames_lowercase_leaves_placements_alone() {
        let (mut handler, _rx) =
            animated_handler(KittyAction::TransmitAndDisplay, &[(10, 0), (20, 0)]);

        handler.handle_kitty_graphics(delete_frames_cmd(
            Some(42),
            None,
            Some(2),
            ImageDataDisposition::Keep,
        ));

        assert!(has_any_placement(&handler));
        assert!(handler.buffer().image_store().get(42).is_some());
    }

    #[test]
    fn kitty_delete_frames_uppercase_on_a_single_frame_image_deletes_image_and_cells() {
        let (mut handler, rx) = animated_handler(KittyAction::TransmitAndDisplay, &[]);
        assert!(has_any_placement(&handler));

        handler.handle_kitty_graphics(delete_frames_cmd(
            Some(42),
            None,
            None,
            ImageDataDisposition::Free,
        ));

        assert!(
            handler.buffer().image_store().get(42).is_none(),
            "the image is freed"
        );
        assert!(
            !has_any_placement(&handler),
            "its placements are cleared too"
        );
        assert!(rx.try_recv().is_err(), "a delete never replies");
    }

    #[test]
    fn kitty_delete_frames_lowercase_on_a_single_frame_image_does_nothing() {
        let (mut handler, rx) = animated_handler(KittyAction::TransmitAndDisplay, &[]);

        handler.handle_kitty_graphics(delete_frames_cmd(
            Some(42),
            None,
            None,
            ImageDataDisposition::Keep,
        ));

        assert_eq!(frame_fills(&handler), vec![255], "the root frame survives");
        assert!(has_any_placement(&handler));
        assert!(rx.try_recv().is_err(), "a delete never replies");
    }

    #[test]
    fn kitty_delete_frames_addresses_the_image_by_number() {
        let (mut handler, rx) = kitty_handler();
        let mut transmit = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        transmit.control = KittyControlData {
            image_id: None,
            image_number: Some(7),
            quiet: 2,
            ..transmit.control
        };
        handler.handle_kitty_graphics(transmit);
        let id = handler
            .buffer()
            .image_store()
            .newest_id_for_number(7)
            .expect("image number 7 resolves");
        let mut image = handler
            .buffer()
            .image_store()
            .get(id)
            .expect("image stored")
            .clone();
        image.push_frame(std::sync::Arc::from(vec![10; 16]), 0);
        image.push_frame(std::sync::Arc::from(vec![20; 16]), 0);
        handler.buffer_mut().insert_image(image);
        while rx.try_recv().is_ok() {}

        handler.handle_kitty_graphics(delete_frames_cmd(
            None,
            Some(7),
            Some(2),
            ImageDataDisposition::Keep,
        ));

        let image = handler
            .buffer()
            .image_store()
            .get(id)
            .expect("image stored");
        assert_eq!(image.frame_count(), 2);
        assert_eq!(image.frame_pixels(2).expect("frame 2")[0], 20);
        assert!(rx.try_recv().is_err(), "a delete never replies");
    }

    #[test]
    fn kitty_delete_frames_unknown_or_missing_image_does_nothing_and_stays_silent() {
        let (mut handler, rx) = animated_handler(KittyAction::Transmit, &[(10, 0), (20, 0)]);

        for cmd in [
            delete_frames_cmd(Some(999), None, Some(2), ImageDataDisposition::Free),
            delete_frames_cmd(None, Some(55), Some(2), ImageDataDisposition::Free),
            delete_frames_cmd(None, None, Some(2), ImageDataDisposition::Free),
        ] {
            handler.handle_kitty_graphics(cmd);
        }

        assert_eq!(frame_fills(&handler), vec![255, 10, 20], "nothing changed");
        assert!(rx.try_recv().is_err(), "no reply for an unknown image");
    }

    #[test]
    fn kitty_put_missing_image_sends_enoent() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, rx) = kitty_handler();

        // Try to put an image that doesn't exist
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(999),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(cmd);

        let response = rx.try_recv().unwrap();
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(s.contains("ENOENT"), "Expected ENOENT error, got: {s}");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_put_existing_image_places_it() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, _rx) = kitty_handler();

        // First transmit (store only)
        let cmd = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        handler.handle_kitty_graphics(cmd);
        assert!(handler.buffer().image_store().get(42).is_some());

        // Now put it
        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        // Image cells should now be placed
        let has_image = has_any_placement(&handler);
        assert!(
            has_image,
            "Put should place the previously transmitted image"
        );
    }

    #[test]
    fn kitty_place_image_zero_dimension() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, rx) = kitty_handler();

        // Transmit with width=0 (zero dimension) — should get error
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(0),
                src_height: Some(2),
                image_id: Some(600),
                ..KittyControlData::default()
            },
            payload: Vec::new(), // Empty payload triggers ENODATA first
        };
        handler.handle_kitty_graphics(cmd);

        // Check we got an error
        let response = rx.try_recv().unwrap();
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(
                    s.contains("ENODATA") || s.contains("EINVAL"),
                    "Expected error response, got: {s}"
                );
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_missing_height_dimension_sends_error() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, rx) = kitty_handler();

        // Has width but missing height
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: None, // missing height
                image_id: Some(601),
                ..KittyControlData::default()
            },
            payload: vec![0; 16],
        };
        handler.handle_kitty_graphics(cmd);

        let response = rx.try_recv().unwrap();
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(
                    s.contains("EINVAL"),
                    "Expected EINVAL error for missing height, got: {s}"
                );
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    // ── Coverage-gap tests ──────────────────────────────────────────────

    #[test]
    fn kitty_zero_width_rgba_sends_enodata_for_empty_payload() {
        // RGBA with width=0 requires empty payload to match expected=0 bytes,
        // but empty payload triggers ENODATA before decode. This test verifies
        // the ENODATA error path.
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, rx) = kitty_handler();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(0),
                src_height: Some(2),
                image_id: Some(700),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(cmd);

        let response = rx.try_recv().unwrap();
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(s.contains("ENODATA"), "Expected ENODATA error, got: {s}");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_zero_width_or_height_rgba_with_payload_sends_einval() {
        // A zero dimension is refused before the data length is compared, so
        // a non-empty payload is never answered with a length error.
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        for (format, width, height, image_id) in [
            (KittyFormat::Rgba, 0, 2, 701),
            (KittyFormat::Rgba, 2, 0, 702),
            (KittyFormat::Rgb, 0, 2, 703),
            (KittyFormat::Rgb, 2, 0, 704),
        ] {
            let (mut handler, rx) = kitty_handler();
            handler.handle_kitty_graphics(KittyGraphicsCommand {
                control: KittyControlData {
                    action: Some(KittyAction::TransmitAndDisplay),
                    format: Some(format),
                    src_width: Some(width),
                    src_height: Some(height),
                    image_id: Some(image_id),
                    ..KittyControlData::default()
                },
                payload: vec![255; 4],
            });
            assert_eq!(
                drain_pty_text(&rx),
                vec![format!("\x1b_Gi={image_id};EINVAL:zero dimension\x1b\\")],
                "{format:?} {width}x{height}"
            );
            assert!(handler.buffer().image_store().is_empty());
        }
    }

    #[test]
    fn kitty_transmit_and_display_with_unicode_placeholder() {
        // TransmitAndDisplay with unicode_placeholder=true should create a
        // VirtualPlacement instead of placing the image in the buffer.
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        // 2x2 RGBA = 16 bytes
        let rgba_data: Vec<u8> = vec![255; 16];
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(800),
                unicode_placeholder: true,
                placement_id: Some(5),
                ..KittyControlData::default()
            },
            payload: rgba_data,
        };
        handler.handle_kitty_graphics(cmd);

        // Should have a virtual placement registered
        assert!(
            handler.buffer().has_virtual_placements(),
            "Expected virtual placement to be created"
        );
    }

    #[test]
    fn kitty_put_with_unicode_placeholder_creates_virtual_placement() {
        // First transmit an image, then Put with unicode_placeholder=true.
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        // Step 1: Transmit image (a=t)
        let rgba_data: Vec<u8> = vec![255; 16]; // 2x2 RGBA
        let transmit_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(810),
                ..KittyControlData::default()
            },
            payload: rgba_data,
        };
        handler.handle_kitty_graphics(transmit_cmd);

        // Step 2: Put with unicode_placeholder
        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(810),
                unicode_placeholder: true,
                placement_id: Some(3),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        assert!(
            handler.buffer().has_virtual_placements(),
            "Expected virtual placement from Put"
        );
    }

    #[test]
    fn kitty_put_with_no_cursor_movement_preserves_position() {
        // Put with C=1 (no_cursor_movement) should restore cursor position after placement.
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        // Step 1: Transmit image
        let rgba_data: Vec<u8> = vec![255; 16]; // 2x2 RGBA
        let transmit_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(820),
                ..KittyControlData::default()
            },
            payload: rgba_data,
        };
        handler.handle_kitty_graphics(transmit_cmd);

        // Record cursor before Put
        let cursor_before = handler.buffer.cursor().pos;

        // Step 2: Put with C=1
        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(820),
                no_cursor_movement: true,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        // Cursor should be restored to original position
        let cursor_after = handler.buffer.cursor().pos;
        assert_eq!(
            cursor_before, cursor_after,
            "Cursor should not move with C=1"
        );
    }

    /// Regression test: `place_kitty_image`'s `a=T`/Put display
    /// branch used to call `Buffer::place_image`
    /// without ever checking `control.no_cursor_movement` — only the `a=p`
    /// path (`stamp_kitty_put`) implemented the C=1 save/restore. This test
    /// previously passed for the WRONG reason: with a 1-row image, the old
    /// `place_image` (which then parked the cursor back on the image's own
    /// single row) happened to coincide with `cursor_before` in a
    /// fresh single-row buffer, masking the missing C=1 handling entirely.
    ///
    /// Using an explicit `r=2` (2-row) image makes that coincidental clamp
    /// impossible: without a genuine save/restore, the cursor would land
    /// either on the image's second row or on the fresh blank row
    /// `place_image` appends below it — never back at
    /// `cursor_before` — so this can only pass if `place_kitty_image`
    /// actually saves and restores the cursor for C=1.
    #[test]
    fn kitty_transmit_and_display_with_no_cursor_movement() {
        // TransmitAndDisplay with C=1 should place image but keep cursor at original position.
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        let cursor_before = handler.buffer.cursor().pos;

        let rgba_data: Vec<u8> = vec![255; 16]; // 2x2 RGBA
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                display_cols: Some(2),
                display_rows: Some(2),
                image_id: Some(830),
                no_cursor_movement: true,
                ..KittyControlData::default()
            },
            payload: rgba_data,
        };
        handler.handle_kitty_graphics(cmd);

        let cursor_after = handler.buffer.cursor().pos;
        assert_eq!(
            cursor_before, cursor_after,
            "Cursor should not move with C=1 on TransmitAndDisplay"
        );

        // Ground truth: C=1 only preserves the cursor, it must not skip
        // placement — the image must still have been stamped into cells.
        assert!(
            has_any_placement(&handler),
            "C=1 must still place the image; only the cursor is preserved"
        );
    }

    /// Companion to `kitty_transmit_and_display_with_no_cursor_movement`:
    /// locks in the other half of that behavior. Without `C=1`,
    /// `a=T`/Put moves the cursor right by the placement's columns and down
    /// by its rows, so it lands just past the rectangle's bottom-right corner.
    #[test]
    fn kitty_transmit_and_display_without_no_cursor_movement_moves_cursor_past_the_rectangle() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        let cursor_before = handler.buffer.cursor().pos;

        let rgba_data: Vec<u8> = vec![255; 16]; // 2x2 RGBA
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                display_cols: Some(2),
                display_rows: Some(2),
                image_id: Some(831),
                no_cursor_movement: false,
                ..KittyControlData::default()
            },
            payload: rgba_data,
        };
        handler.handle_kitty_graphics(cmd);

        let cursor_after = handler.buffer.cursor().pos;
        assert_eq!(
            (cursor_after.x, cursor_after.y),
            (cursor_before.x + 2, cursor_before.y + 2),
            "right by the 2 columns, down by the 2 rows"
        );
    }

    #[test]
    fn kitty_chunked_transfer_new_command_discards_stale_state() {
        // Start a chunked transfer, then send a new command with a=t.
        // The stale chunk state should be discarded.
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, _rx) = kitty_handler();

        // Start a chunked transfer (more_data=true)
        let chunk1 = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(900),
                more_data: true,
                ..KittyControlData::default()
            },
            payload: vec![255; 8], // partial chunk
        };
        handler.handle_kitty_graphics(chunk1);
        assert!(
            kitty_receiving(&handler),
            "Should have in-progress chunked state"
        );

        // Send a brand-new command with explicit action → discards stale state
        let new_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(901),
                ..KittyControlData::default()
            },
            payload: vec![255; 16],
        };
        handler.handle_kitty_graphics(new_cmd);
        assert!(
            kitty_idle(&handler),
            "Stale state should have been discarded"
        );
    }

    #[test]
    fn kitty_query_quiet_2_suppresses_all_responses() {
        // a=q with quiet=2 should produce no response at all.
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, rx) = kitty_handler();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                image_id: Some(1),
                quiet: 2,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(cmd);

        // No response should be sent
        assert!(
            rx.try_recv().is_err(),
            "quiet=2 should suppress all responses"
        );
    }

    #[test]
    fn kitty_query_quiet_1_suppresses_ok_response() {
        // a=q with quiet=1 should suppress OK (supported format) but still send errors.
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, rx) = kitty_handler();

        // Default format with a valid 1x1 payload and quiet=1
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(1),
                quiet: 1,
                ..KittyControlData::default()
            },
            payload: vec![1, 2, 3, 4],
        };
        handler.handle_kitty_graphics(cmd);

        assert!(
            rx.try_recv().is_err(),
            "quiet=1 should suppress OK for a successful load"
        );

        // The same query with data that cannot load still reports its error.
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(1),
                quiet: 1,
                ..KittyControlData::default()
            },
            payload: vec![1, 2],
        };
        handler.handle_kitty_graphics(cmd);
        let PtyWrite::Write(bytes) = rx.try_recv().expect("an error reply") else {
            panic!("Expected PtyWrite::Write");
        };
        assert!(
            String::from_utf8_lossy(&bytes).contains("ENODATA"),
            "q=1 must not suppress errors"
        );
    }

    // ------------------------------------------------------------------
    // Kitty animation tests: a=f, a=a, a=c
    // ------------------------------------------------------------------

    /// Transmit a 2x2 opaque-black RGBA base image (store only) with the
    /// given id and return the handler + receiver.
    fn kitty_handler_with_black_2x2_base(
        id: u32,
    ) -> (TerminalHandler, crossbeam_channel::Receiver<PtyWrite>) {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, rx) = kitty_handler();
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(id),
                ..KittyControlData::default()
            },
            payload: [0, 0, 0, 255].repeat(4), // 4 opaque-black pixels
        };
        handler.handle_kitty_graphics(cmd);
        // Drain the OK response from the transmit so later assertions on
        // `rx` only see animation-command responses.
        let _ = rx.try_recv();
        (handler, rx)
    }

    /// Named parameters for [`kitty_animation_frame_cmd`], grouped into a
    /// struct so the test helper doesn't trip `too_many_arguments` /
    /// `many_single_char_names`.
    #[derive(Default, Clone, Copy)]
    struct AnimationFrameCmdParams {
        rect_width: Option<u32>,
        rect_height: Option<u32>,
        dest_x: Option<u32>,
        dest_y: Option<u32>,
        base_frame: Option<u32>,
        edit_frame: Option<u32>,
        gap_ms: Option<i32>,
        overwrite: bool,
    }

    fn kitty_animation_frame_cmd(
        image_id: u32,
        payload: Vec<u8>,
        params: AnimationFrameCmdParams,
    ) -> KittyGraphicsCommand {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationFrame),
                format: Some(KittyFormat::Rgba),
                src_width: params.rect_width,
                src_height: params.rect_height,
                src_x: params.dest_x,
                src_y: params.dest_y,
                display_cols: params.base_frame,
                display_rows: params.edit_frame,
                z_index: params.gap_ms,
                cell_x_offset: if params.overwrite { Some(1) } else { None },
                image_id: Some(image_id),
                ..KittyControlData::default()
            },
            payload,
        }
    }

    #[test]
    fn kitty_animation_frame_creates_new_frame() {
        let (mut handler, _rx) = kitty_handler_with_black_2x2_base(60);

        let payload: Vec<u8> = vec![
            255, 0, 0, 255, // red
            0, 255, 0, 255, // green
            0, 0, 255, 255, // blue
            255, 255, 0, 255, // yellow
        ];
        let cmd = kitty_animation_frame_cmd(
            60,
            payload.clone(),
            AnimationFrameCmdParams {
                rect_width: Some(2),
                rect_height: Some(2),
                ..Default::default()
            },
        );
        handler.handle_kitty_graphics(cmd);

        let img = handler
            .buffer()
            .image_store()
            .get(60)
            .expect("image should still exist");
        assert_eq!(img.frame_count(), 2, "root frame + 1 new frame");
        assert_eq!(
            img.frame_pixels(2).expect("frame 2 should exist").as_ref(),
            &payload,
            "opaque payload alpha-blended over a transparent canvas equals the payload"
        );
    }

    #[test]
    fn kitty_animation_frame_edits_existing_frame_in_place() {
        let (mut handler, _rx) = kitty_handler_with_black_2x2_base(61);

        // First, create frame 2 via a=f (no r=).
        let first_payload: Vec<u8> = vec![1u8; 16];
        let create_cmd = kitty_animation_frame_cmd(
            61,
            first_payload,
            AnimationFrameCmdParams {
                rect_width: Some(2),
                rect_height: Some(2),
                ..Default::default()
            },
        );
        handler.handle_kitty_graphics(create_cmd);
        assert_eq!(
            handler
                .buffer()
                .image_store()
                .get(61)
                .expect("image exists")
                .frame_count(),
            2
        );

        // Now edit frame 2 in place (r=2).
        let edit_payload: Vec<u8> = vec![2u8; 16];
        let edit_cmd = kitty_animation_frame_cmd(
            61,
            edit_payload.clone(),
            AnimationFrameCmdParams {
                rect_width: Some(2),
                rect_height: Some(2),
                edit_frame: Some(2),
                overwrite: true, // so blend math doesn't obscure the assertion
                ..Default::default()
            },
        );
        handler.handle_kitty_graphics(edit_cmd);

        let img = handler
            .buffer()
            .image_store()
            .get(61)
            .expect("image exists");
        assert_eq!(
            img.frame_count(),
            2,
            "editing in place must not add a frame"
        );
        assert_eq!(
            img.frame_pixels(2).expect("frame 2 exists").as_ref(),
            &edit_payload
        );
    }

    #[test]
    fn kitty_animation_frame_partial_rect_overwrite() {
        let (mut handler, _rx) = kitty_handler_with_black_2x2_base(62);

        // Base canvas seeded from root (c=1); overwrite only the pixel at
        // (x=1, y=0) with a distinct color.
        let rect_payload: Vec<u8> = vec![10, 20, 30, 40];
        let cmd = kitty_animation_frame_cmd(
            62,
            rect_payload.clone(),
            AnimationFrameCmdParams {
                rect_width: Some(1),
                rect_height: Some(1),
                dest_x: Some(1),
                dest_y: Some(0),
                base_frame: Some(1), // c=1: base canvas = root frame
                overwrite: true,     // X=1: overwrite
                ..Default::default()
            },
        );
        handler.handle_kitty_graphics(cmd);

        let img = handler
            .buffer()
            .image_store()
            .get(62)
            .expect("image exists");
        let frame = img
            .frame_pixels(2)
            .expect("new frame should exist")
            .as_ref();

        // (0,0) and row 1 unchanged from the black base.
        assert_eq!(&frame[0..4], &[0, 0, 0, 255], "pixel (0,0) unchanged");
        assert_eq!(
            &frame[8..16],
            &[0, 0, 0, 255, 0, 0, 0, 255],
            "row 1 unchanged"
        );
        // (1,0) overwritten with the rect payload.
        assert_eq!(
            &frame[4..8],
            rect_payload.as_slice(),
            "pixel (1,0) overwritten"
        );
    }

    #[test]
    fn kitty_animation_frame_gap_ms_set_on_new_frame() {
        let (mut handler, _rx) = kitty_handler_with_black_2x2_base(63);

        let cmd = kitty_animation_frame_cmd(
            63,
            vec![0u8; 16],
            AnimationFrameCmdParams {
                rect_width: Some(2),
                rect_height: Some(2),
                gap_ms: Some(100),
                ..Default::default()
            },
        );
        handler.handle_kitty_graphics(cmd);

        let img = handler
            .buffer()
            .image_store()
            .get(63)
            .expect("image exists");
        assert_eq!(img.frames[0].gap_ms, 100);
    }

    #[test]
    fn kitty_animation_frame_missing_image_sends_enoent() {
        let (mut handler, rx) = kitty_handler();
        let cmd = kitty_animation_frame_cmd(
            9999,
            vec![0u8; 16],
            AnimationFrameCmdParams {
                rect_width: Some(2),
                rect_height: Some(2),
                ..Default::default()
            },
        );
        handler.handle_kitty_graphics(cmd);

        let response = rx.try_recv().expect("expected an error response");
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(s.contains("ENOENT"), "expected ENOENT, got: {s}");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    /// Send an animation frame in two chunks, the second carrying
    /// `continuation_action`, and assert it lands as one new frame holding the
    /// concatenated payload.
    fn assert_animation_frame_chunks_reassemble(continuation_action: Option<KittyAction>) {
        let (mut handler, _rx) = kitty_handler_with_black_2x2_base(64);

        let full_payload: Vec<u8> = vec![9, 9, 9, 255, 8, 8, 8, 255, 7, 7, 7, 255, 6, 6, 6, 255];

        let chunk1 = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationFrame),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(64),
                more_data: true,
                ..KittyControlData::default()
            },
            payload: full_payload[..8].to_vec(),
        };
        let chunk2 = KittyGraphicsCommand {
            control: KittyControlData {
                action: continuation_action,
                more_data: false,
                ..KittyControlData::default()
            },
            payload: full_payload[8..].to_vec(),
        };

        handler.handle_kitty_graphics(chunk1);
        assert_eq!(
            handler
                .buffer()
                .image_store()
                .get(64)
                .expect("image exists")
                .frame_count(),
            1,
            "frame should not appear until the final chunk"
        );

        handler.handle_kitty_graphics(chunk2);
        let img = handler
            .buffer()
            .image_store()
            .get(64)
            .expect("image exists");
        assert_eq!(
            img.frame_count(),
            2,
            "frame should appear after final chunk"
        );
        assert_eq!(
            img.frame_pixels(2).expect("frame 2 exists").as_ref(),
            &full_payload
        );
    }

    #[test]
    fn kitty_animation_frame_chunked_transfer_reassembles() {
        // The continuation chunk repeats `a=f`, as the protocol examples show.
        assert_animation_frame_chunks_reassemble(Some(KittyAction::AnimationFrame));
    }

    #[test]
    fn kitty_animation_frame_chunked_transfer_accepts_actionless_continuation() {
        assert_animation_frame_chunks_reassemble(None);
    }

    #[test]
    fn kitty_animation_control_updates_run_mode_loop_count_seek_and_gap() {
        use freminal_buffer::image_store::AnimationRunMode;
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, _rx) = kitty_handler_with_black_2x2_base(65);
        // A second frame, so that `c=2` names a frame that exists.
        handler.handle_kitty_graphics(kitty_animation_frame_cmd(
            65,
            vec![0u8; 16],
            AnimationFrameCmdParams {
                rect_width: Some(2),
                rect_height: Some(2),
                ..Default::default()
            },
        ));

        // v=3 sets loop_count.
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationControl),
                image_id: Some(65),
                src_height: Some(3), // v=
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });
        assert_eq!(
            handler
                .buffer()
                .image_store()
                .get(65)
                .expect("image exists")
                .animation
                .loop_count,
            3
        );

        // s=3 sets run_mode = Running.
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationControl),
                image_id: Some(65),
                src_width: Some(3), // s=
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });
        assert_eq!(
            handler
                .buffer()
                .image_store()
                .get(65)
                .expect("image exists")
                .animation
                .run_mode,
            AnimationRunMode::Running
        );

        // c=2 requests a seek to frame 2.
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationControl),
                image_id: Some(65),
                display_cols: Some(2), // c=
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });
        assert_eq!(
            handler
                .buffer()
                .image_store()
                .get(65)
                .expect("image exists")
                .animation
                .seek,
            freminal_buffer::image_store::FrameSeek {
                generation: 1,
                frame: 2
            }
        );

        // r=1,z=50 sets the root frame's gap.
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationControl),
                image_id: Some(65),
                display_rows: Some(1), // r=
                z_index: Some(50),     // z=
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });
        assert_eq!(
            handler
                .buffer()
                .image_store()
                .get(65)
                .expect("image exists")
                .root_gap_ms,
            50
        );

        // Loop count and run mode from earlier commands must have persisted
        // (each a=a call re-reads then re-stores the image).
        let img = handler
            .buffer()
            .image_store()
            .get(65)
            .expect("image exists");
        assert_eq!(img.animation.loop_count, 3);
        assert_eq!(img.animation.run_mode, AnimationRunMode::Running);
        assert_eq!(img.animation.seek.frame, 2);
    }

    #[test]
    fn kitty_animation_control_is_silent_on_success() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, rx) = kitty_handler_with_black_2x2_base(66);

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationControl),
                image_id: Some(66),
                src_width: Some(3),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });

        assert!(
            rx.try_recv().is_err(),
            "a=a must not send an OK response even when quiet=0"
        );
    }

    #[test]
    fn kitty_animation_control_missing_image_sends_enoent() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationControl),
                image_id: Some(9998),
                src_width: Some(3),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });

        let response = rx.try_recv().expect("expected an error response");
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(s.contains("ENOENT"), "expected ENOENT, got: {s}");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    // ── Animation parity: frame edits, gaps, control, pool ─────────────

    use freminal_buffer::image_store::AnimationRunMode;

    /// An `a=a` command from `control` (the action is filled in).
    fn animation_control_cmd(control: &KittyControlData) -> KittyGraphicsCommand {
        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationControl),
                ..control.clone()
            },
            payload: Vec::new(),
        }
    }

    /// An `a=c` command composing frame `src` (`r=`) onto frame `dest` (`c=`)
    /// of the image `control` names.
    fn animation_compose_cmd(
        control: &KittyControlData,
        src: u32,
        dest: u32,
    ) -> KittyGraphicsCommand {
        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationCompose),
                display_rows: Some(src),
                display_cols: Some(dest),
                ..control.clone()
            },
            payload: Vec::new(),
        }
    }

    /// Image 42 as the store holds it.
    fn stored_42(handler: &TerminalHandler) -> &freminal_buffer::image_store::InlineImage {
        handler
            .buffer()
            .image_store()
            .get(42)
            .expect("image 42 is stored")
    }

    /// An `a=f` command for image 42: a 1x1 pixel `pixel` at (`x`, 0).
    fn pixel_frame_cmd(
        pixel: [u8; 4],
        x: u32,
        edit_frame: Option<u32>,
        overwrite: bool,
    ) -> KittyGraphicsCommand {
        kitty_animation_frame_cmd(
            42,
            pixel.to_vec(),
            AnimationFrameCmdParams {
                rect_width: Some(1),
                rect_height: Some(1),
                dest_x: Some(x),
                dest_y: Some(0),
                edit_frame,
                overwrite,
                ..Default::default()
            },
        )
    }

    #[test]
    fn kitty_animation_frame_edit_composes_onto_the_frame_itself() {
        let (mut handler, _rx) =
            animated_handler(KittyAction::Transmit, &[(10, 40), (20, 40), (30, 40)]);
        // `c=3` and `Y=` name a different base and a background: an edit uses
        // neither, the canvas is frame 2 itself.
        let mut cmd = pixel_frame_cmd([1, 2, 3, 255], 1, Some(2), true);
        cmd.control.display_cols = Some(3);
        cmd.control.cell_y_offset = Some(0xFF00_00FF);

        handler.handle_kitty_graphics(cmd);

        let frame = stored_42(&handler)
            .frame_pixels(2)
            .expect("frame 2")
            .to_vec();
        let mut expected = vec![10u8; 16];
        expected[4..8].copy_from_slice(&[1, 2, 3, 255]);
        assert_eq!(frame, expected, "only the transmitted pixel changes");
        assert_eq!(stored_42(&handler).frame_count(), 4, "no frame is added");
    }

    #[test]
    fn kitty_animation_frame_edit_alpha_blends_over_the_frame_itself() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);

        // A fully transparent pixel blended over frame 2 leaves frame 2 as
        // it was; over a transparent canvas it would have blanked the pixel.
        handler.handle_kitty_graphics(pixel_frame_cmd([0, 0, 0, 0], 0, Some(2), false));

        assert_eq!(
            stored_42(&handler)
                .frame_pixels(2)
                .expect("frame 2")
                .as_ref(),
            &vec![10u8; 16]
        );
    }

    #[test]
    fn kitty_animation_frame_edit_of_one_edits_the_root() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);

        handler.handle_kitty_graphics(pixel_frame_cmd([7, 8, 9, 255], 0, Some(1), true));

        let image = stored_42(&handler);
        assert_eq!(image.frame_count(), 2);
        assert_eq!(&image.pixels[0..4], &[7, 8, 9, 255]);
        assert_eq!(
            &image.pixels[4..8],
            &[0, 255, 0, 255],
            "the rest of the root is its own pixels, not a blank canvas"
        );
    }

    #[test]
    fn kitty_animation_frame_with_r_past_the_end_appends() {
        let (mut handler, rx) = animated_handler(KittyAction::Transmit, &[(10, 40), (20, 40)]);

        // Three frames exist: r=4 (count + 1) and r=9 both append.
        handler.handle_kitty_graphics(pixel_frame_cmd([1, 1, 1, 255], 0, Some(4), true));
        assert_eq!(drain_pty_text(&rx), vec![apc("i=42,r=4;OK")]);
        handler.handle_kitty_graphics(pixel_frame_cmd([2, 2, 2, 255], 0, Some(9), true));
        assert_eq!(drain_pty_text(&rx), vec![apc("i=42,r=5;OK")]);

        assert_eq!(stored_42(&handler).frame_count(), 5);
    }

    #[test]
    fn kitty_animation_frame_new_frame_still_uses_c_as_its_base() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40), (20, 40)]);
        let mut cmd = pixel_frame_cmd([1, 2, 3, 255], 0, None, true);
        cmd.control.display_cols = Some(3);

        handler.handle_kitty_graphics(cmd);

        let frame = stored_42(&handler)
            .frame_pixels(4)
            .expect("new frame")
            .to_vec();
        assert_eq!(&frame[0..4], &[1, 2, 3, 255]);
        assert_eq!(&frame[4..8], &[20; 4], "the rest comes from frame 3");
    }

    #[test]
    fn kitty_animation_new_frame_gap_follows_z() {
        // (z sent, stored gap): absent and 0 take the 40 ms default, a
        // positive z is taken as is, a negative z is gapless.
        let cases: [(Option<i32>, u32); 5] = [
            (None, 40),
            (Some(0), 40),
            (Some(25), 25),
            (Some(-1), 0),
            (Some(-300), 0),
        ];
        for (z, expected) in cases {
            let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[]);
            let mut cmd = pixel_frame_cmd([1, 1, 1, 255], 0, None, true);
            cmd.control.z_index = z;

            handler.handle_kitty_graphics(cmd);

            assert_eq!(stored_42(&handler).frames[0].gap_ms, expected, "z={z:?}");
        }
    }

    #[test]
    fn kitty_animation_edit_gap_follows_z_and_zero_leaves_it_alone() {
        // (z sent, gap afterwards) for an edit of a frame whose gap is 70.
        let cases: [(Option<i32>, u32); 4] =
            [(None, 70), (Some(0), 70), (Some(15), 15), (Some(-3), 0)];
        for (z, expected) in cases {
            let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 70)]);
            let mut cmd = pixel_frame_cmd([1, 1, 1, 255], 0, Some(2), true);
            cmd.control.z_index = z;

            handler.handle_kitty_graphics(cmd);

            assert_eq!(stored_42(&handler).frames[0].gap_ms, expected, "z={z:?}");
        }
    }

    #[test]
    fn kitty_transmitted_image_root_is_gapless_by_default() {
        let (handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);

        assert_eq!(stored_42(&handler).root_gap_ms, 0);
    }

    #[test]
    fn kitty_animation_control_gap_follows_z_and_zero_leaves_it_alone() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 70)]);
        let set = |handler: &mut TerminalHandler, frame: u32, z: Option<i32>| {
            handler.handle_kitty_graphics(animation_control_cmd(&KittyControlData {
                image_id: Some(42),
                display_rows: Some(frame),
                z_index: z,
                ..KittyControlData::default()
            }));
        };

        set(&mut handler, 1, Some(50));
        assert_eq!(stored_42(&handler).root_gap_ms, 50);
        set(&mut handler, 1, Some(0));
        assert_eq!(stored_42(&handler).root_gap_ms, 50, "z=0 leaves the gap");
        set(&mut handler, 1, None);
        assert_eq!(stored_42(&handler).root_gap_ms, 50, "no z leaves the gap");
        set(&mut handler, 2, Some(-1));
        assert_eq!(stored_42(&handler).frames[0].gap_ms, 0, "z<0 is gapless");
        set(&mut handler, 1, Some(-9));
        assert_eq!(stored_42(&handler).root_gap_ms, 0);
    }

    #[test]
    fn kitty_animation_control_seek_is_a_one_shot_generation() {
        let (mut handler, rx) = animated_handler(KittyAction::Transmit, &[(10, 40), (20, 40)]);
        let seek = |handler: &mut TerminalHandler, frame: u32| {
            handler.handle_kitty_graphics(animation_control_cmd(&KittyControlData {
                image_id: Some(42),
                display_cols: Some(frame),
                ..KittyControlData::default()
            }));
        };

        seek(&mut handler, 3);
        assert_eq!(
            stored_42(&handler).animation.seek,
            freminal_buffer::image_store::FrameSeek {
                generation: 1,
                frame: 3
            }
        );
        seek(&mut handler, 2);
        assert_eq!(
            stored_42(&handler).animation.seek,
            freminal_buffer::image_store::FrameSeek {
                generation: 2,
                frame: 2
            }
        );

        // Frames that do not exist (0, past the end) are not sought.
        seek(&mut handler, 0);
        seek(&mut handler, 4);
        assert_eq!(stored_42(&handler).animation.seek.generation, 2);
        assert_eq!(stored_42(&handler).animation.seek.frame, 2);
        assert!(rx.try_recv().is_err(), "a=a stays silent");
    }

    #[test]
    fn kitty_animation_control_applies_the_gap_before_the_seek() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);

        // One command: set frame 2's gap (r, z), seek to it (c), run it (s).
        handler.handle_kitty_graphics(animation_control_cmd(&KittyControlData {
            image_id: Some(42),
            display_rows: Some(2),
            z_index: Some(90),
            display_cols: Some(2),
            src_width: Some(3),
            ..KittyControlData::default()
        }));

        let image = stored_42(&handler);
        assert_eq!(image.frames[0].gap_ms, 90);
        assert_eq!(image.animation.seek.frame, 2);
        assert_eq!(image.animation.run_mode, AnimationRunMode::Running);
    }

    #[test]
    fn kitty_animation_control_any_nonzero_s_resets_the_loop_counter() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);
        let send_s = |handler: &mut TerminalHandler, s: Option<u32>| {
            handler.handle_kitty_graphics(animation_control_cmd(&KittyControlData {
                image_id: Some(42),
                src_width: s,
                ..KittyControlData::default()
            }));
        };

        // s=1 stops without moving the frame, and still restarts the loops.
        send_s(&mut handler, Some(1));
        assert_eq!(stored_42(&handler).animation.loop_reset_generation, 1);
        assert_eq!(
            stored_42(&handler).animation.run_mode,
            AnimationRunMode::Stopped
        );
        assert_eq!(stored_42(&handler).animation.seek.generation, 0, "no seek");

        send_s(&mut handler, Some(2));
        assert_eq!(stored_42(&handler).animation.loop_reset_generation, 2);
        assert_eq!(
            stored_42(&handler).animation.run_mode,
            AnimationRunMode::RunLoading
        );

        send_s(&mut handler, Some(3));
        assert_eq!(stored_42(&handler).animation.loop_reset_generation, 3);
        assert_eq!(
            stored_42(&handler).animation.run_mode,
            AnimationRunMode::Running
        );

        // s absent and s=0 are not a request.
        send_s(&mut handler, None);
        send_s(&mut handler, Some(0));
        assert_eq!(stored_42(&handler).animation.loop_reset_generation, 3);
        assert_eq!(
            stored_42(&handler).animation.run_mode,
            AnimationRunMode::Running
        );
    }

    #[test]
    fn kitty_animation_control_v_zero_is_ignored_and_one_is_infinite() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);
        let send_v = |handler: &mut TerminalHandler, v: u32| {
            handler.handle_kitty_graphics(animation_control_cmd(&KittyControlData {
                image_id: Some(42),
                src_height: Some(v),
                ..KittyControlData::default()
            }));
        };

        send_v(&mut handler, 4);
        assert_eq!(stored_42(&handler).animation.loop_count, 4);
        send_v(&mut handler, 0);
        assert_eq!(
            stored_42(&handler).animation.loop_count,
            4,
            "v=0 is ignored"
        );
        send_v(&mut handler, 1);
        assert_eq!(
            stored_42(&handler).animation.loop_count,
            1,
            "v=1 is infinite"
        );
    }

    /// Transmit a 2x2 image numbered `number` (no `i=`) and give it two more
    /// frames. Returns the handler, the reply receiver and the id the
    /// terminal assigned.
    fn numbered_animated_handler(
        number: u32,
    ) -> (TerminalHandler, crossbeam_channel::Receiver<PtyWrite>, u64) {
        let (mut handler, rx) = kitty_handler();
        let mut transmit = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        transmit.control.image_id = None;
        transmit.control.image_number = Some(number);
        handler.handle_kitty_graphics(transmit);
        let id = extract_assigned_id(&rx);
        let mut image = handler
            .buffer()
            .image_store()
            .get(id)
            .expect("assigned image")
            .clone();
        image.push_frame(std::sync::Arc::from(vec![10; 16]), 40);
        image.push_frame(std::sync::Arc::from(vec![20; 16]), 40);
        assert!(handler.buffer_mut().image_store_mut().replace_image(image));
        while rx.try_recv().is_ok() {}
        (handler, rx, id)
    }

    #[test]
    fn kitty_animation_control_resolves_an_image_number() {
        let (mut handler, rx, id) = numbered_animated_handler(13);

        handler.handle_kitty_graphics(animation_control_cmd(&KittyControlData {
            image_number: Some(13),
            src_width: Some(3),
            display_cols: Some(2),
            ..KittyControlData::default()
        }));

        let image = handler.buffer().image_store().get(id).expect("image");
        assert_eq!(image.animation.run_mode, AnimationRunMode::Running);
        assert_eq!(image.animation.seek.frame, 2);
        assert!(rx.try_recv().is_err(), "a=a stays silent on success");
    }

    #[test]
    fn kitty_animation_control_unknown_image_number_replies_enoent_without_i() {
        let (mut handler, rx, _id) = numbered_animated_handler(13);

        handler.handle_kitty_graphics(animation_control_cmd(&KittyControlData {
            image_number: Some(99),
            src_width: Some(3),
            ..KittyControlData::default()
        }));

        assert_eq!(
            drain_pty_text(&rx),
            vec![apc("I=99;ENOENT:image not found")]
        );
    }

    #[test]
    fn kitty_animation_compose_resolves_an_image_number() {
        let (mut handler, rx, id) = numbered_animated_handler(13);

        // Blend the opaque root over frame 2: frame 2 becomes the root.
        handler.handle_kitty_graphics(animation_compose_cmd(
            &KittyControlData {
                image_number: Some(13),
                ..KittyControlData::default()
            },
            1,
            2,
        ));

        let image = handler.buffer().image_store().get(id).expect("image");
        assert_eq!(
            image.frame_pixels(2).expect("frame 2").as_ref(),
            image.frame_pixels(1).expect("root").as_ref()
        );
        assert_eq!(drain_pty_text(&rx), vec![apc("I=13;OK")]);
    }

    #[test]
    fn kitty_animation_compose_unknown_image_number_replies_enoent_without_i() {
        let (mut handler, rx, _id) = numbered_animated_handler(13);

        handler.handle_kitty_graphics(animation_compose_cmd(
            &KittyControlData {
                image_number: Some(99),
                ..KittyControlData::default()
            },
            1,
            2,
        ));

        assert_eq!(
            drain_pty_text(&rx),
            vec![apc("I=99;ENOENT:image not found")]
        );
    }

    /// Give image 42 the animation pool budget `cap` bytes.
    fn set_pool_cap(handler: &mut TerminalHandler, cap: usize) {
        handler
            .buffer_mut()
            .image_store_mut()
            .set_animation_pool_cap(cap);
    }

    /// Store a copy of image 42 under `id`, a bystander the pool must not
    /// evict.
    fn add_bystander(handler: &mut TerminalHandler, id: u64) {
        let mut copy = stored_42(handler).clone();
        copy.id = id;
        copy.frames.clear();
        handler.buffer_mut().insert_image(copy);
    }

    // ------------------------------------------------------------------
    // Usage hint (`N=`): transient image and frame data
    // ------------------------------------------------------------------

    /// Mark frame `frame` (1-based) of image 42 transient.
    fn make_frame_transient(handler: &mut TerminalHandler, frame: u32) {
        edit_image_42(handler, |image| {
            assert!(image.set_frame_usage_hint(frame, ImageUsageHint::Transient));
        });
    }

    /// The usage hint of every frame of image 42, in frame order.
    fn frame_hints(handler: &TerminalHandler) -> Vec<ImageUsageHint> {
        let image = stored_42(handler);
        (1..=image.frame_count())
            .map(|n| {
                let n = u32::try_from(n).expect("small frame count");
                image.frame_usage_hint(n).expect("frame exists")
            })
            .collect()
    }

    #[test]
    fn kitty_transmit_with_transient_hint_stores_the_image_as_transient() {
        for action in [KittyAction::Transmit, KittyAction::TransmitAndDisplay] {
            let (mut handler, rx) = kitty_handler();
            let mut cmd = kitty_rgba_2x2_cmd(action);
            cmd.control.usage_hint = ImageUsageHint::Transient;

            handler.handle_kitty_graphics(cmd);

            assert_eq!(stored_42(&handler).usage_hint, ImageUsageHint::Transient);
            assert_eq!(
                drain_pty_text(&rx),
                vec![apc("i=42;OK")],
                "a transient image is still stored and acknowledged"
            );
        }
    }

    #[test]
    fn kitty_transmit_without_a_hint_stores_the_image_as_persistent() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_rgba_2x2_cmd(KittyAction::Transmit));
        assert_eq!(stored_42(&handler).usage_hint, ImageUsageHint::Persistent);
    }

    #[test]
    fn kitty_transmit_with_hint_zero_stores_the_image_as_persistent() {
        let (mut handler, _rx) = kitty_handler();
        // `N=0` on the wire: the whole path from the APC bytes.
        handler.handle_application_program_command(b"_Ga=t,i=42,f=32,s=1,v=1,N=0;AAAAAA==\x1b\\");
        assert_eq!(stored_42(&handler).usage_hint, ImageUsageHint::Persistent);
    }

    #[test]
    fn kitty_transmit_with_hint_one_on_the_wire_is_transient() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_application_program_command(b"_Ga=t,i=42,f=32,s=1,v=1,N=1;AAAAAA==\x1b\\");
        assert_eq!(stored_42(&handler).usage_hint, ImageUsageHint::Transient);
    }

    #[test]
    fn kitty_transmit_with_non_numeric_hint_is_dropped_silently() {
        let (mut handler, rx) = kitty_handler();
        handler.handle_application_program_command(b"_Ga=t,i=42,f=32,s=1,v=1,N=x;AAAAAA==\x1b\\");

        assert!(
            handler.buffer().image_store().is_empty(),
            "a bad `N` is a parse error: nothing is stored"
        );
        assert_eq!(drain_pty_text(&rx), Vec::<String>::new(), "and no reply");
    }

    #[test]
    fn kitty_put_ignores_the_usage_hint() {
        // A persistent image placed with `N=1` stays persistent...
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_rgba_2x2_cmd(KittyAction::Transmit));
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(42),
            usage_hint: ImageUsageHint::Transient,
            ..KittyControlData::default()
        }));
        assert_eq!(stored_42(&handler).usage_hint, ImageUsageHint::Persistent);

        // ...and a transient image placed without one stays transient.
        let (mut handler, _rx) = kitty_handler();
        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        cmd.control.usage_hint = ImageUsageHint::Transient;
        handler.handle_kitty_graphics(cmd);
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(42),
            ..KittyControlData::default()
        }));
        assert_eq!(stored_42(&handler).usage_hint, ImageUsageHint::Transient);
    }

    #[test]
    fn kitty_animation_frame_takes_the_hint_it_was_transmitted_with() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[]);
        let mut transient = pixel_frame_cmd([1, 1, 1, 255], 0, None, true);
        transient.control.usage_hint = ImageUsageHint::Transient;
        handler.handle_kitty_graphics(transient);
        handler.handle_kitty_graphics(pixel_frame_cmd([2, 2, 2, 255], 0, None, true));

        assert_eq!(
            frame_hints(&handler),
            [
                ImageUsageHint::Persistent,
                ImageUsageHint::Transient,
                ImageUsageHint::Persistent
            ]
        );
    }

    #[test]
    fn kitty_animation_frame_on_a_transient_base_frame_is_transient() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);
        make_frame_transient(&mut handler, 2);

        // A new frame composited onto frame 2 (`c=2`), with no `N` of its own.
        let mut cmd = pixel_frame_cmd([1, 1, 1, 255], 0, None, true);
        cmd.control.display_cols = Some(2);
        handler.handle_kitty_graphics(cmd);

        assert_eq!(
            frame_hints(&handler),
            [
                ImageUsageHint::Persistent,
                ImageUsageHint::Transient,
                ImageUsageHint::Transient
            ]
        );
    }

    #[test]
    fn kitty_animation_frame_on_a_persistent_base_frame_is_persistent() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);
        make_frame_transient(&mut handler, 2);

        // The base frame is the persistent root; frame 2 is not involved.
        let mut cmd = pixel_frame_cmd([1, 1, 1, 255], 0, None, true);
        cmd.control.display_cols = Some(1);
        handler.handle_kitty_graphics(cmd);

        assert_eq!(
            frame_hints(&handler),
            [
                ImageUsageHint::Persistent,
                ImageUsageHint::Transient,
                ImageUsageHint::Persistent
            ]
        );
    }

    #[test]
    fn kitty_animation_frame_edit_of_a_transient_frame_stays_transient() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);
        make_frame_transient(&mut handler, 2);

        // The edit carries no `N`, but it composes onto a transient frame.
        handler.handle_kitty_graphics(pixel_frame_cmd([1, 1, 1, 255], 0, Some(2), true));

        assert_eq!(
            frame_hints(&handler),
            [ImageUsageHint::Persistent, ImageUsageHint::Transient]
        );
    }

    #[test]
    fn kitty_animation_frame_edit_with_a_transient_hint_makes_the_frame_transient() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);

        let mut cmd = pixel_frame_cmd([1, 1, 1, 255], 0, Some(2), true);
        cmd.control.usage_hint = ImageUsageHint::Transient;
        handler.handle_kitty_graphics(cmd);

        assert_eq!(
            frame_hints(&handler),
            [ImageUsageHint::Persistent, ImageUsageHint::Transient]
        );
    }

    #[test]
    fn kitty_animation_frame_edit_of_a_transient_root_keeps_the_root_transient() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);
        make_frame_transient(&mut handler, 1);

        handler.handle_kitty_graphics(pixel_frame_cmd([1, 1, 1, 255], 0, Some(1), true));

        assert_eq!(
            frame_hints(&handler),
            [ImageUsageHint::Transient, ImageUsageHint::Persistent]
        );
    }

    #[test]
    fn kitty_animation_compose_from_a_transient_source_makes_the_destination_transient() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40), (20, 40)]);
        make_frame_transient(&mut handler, 2);

        handler.handle_kitty_graphics(animation_compose_cmd(
            &KittyControlData {
                image_id: Some(42),
                ..KittyControlData::default()
            },
            2,
            3,
        ));

        assert_eq!(
            frame_hints(&handler),
            [
                ImageUsageHint::Persistent,
                ImageUsageHint::Transient,
                ImageUsageHint::Transient
            ]
        );
    }

    #[test]
    fn kitty_animation_compose_onto_a_transient_destination_keeps_it_transient() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40), (20, 40)]);
        make_frame_transient(&mut handler, 3);

        handler.handle_kitty_graphics(animation_compose_cmd(
            &KittyControlData {
                image_id: Some(42),
                ..KittyControlData::default()
            },
            2,
            3,
        ));

        assert_eq!(
            frame_hints(&handler),
            [
                ImageUsageHint::Persistent,
                ImageUsageHint::Persistent,
                ImageUsageHint::Transient
            ]
        );
    }

    #[test]
    fn kitty_animation_compose_between_persistent_frames_stays_persistent() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40), (20, 40)]);

        handler.handle_kitty_graphics(animation_compose_cmd(
            &KittyControlData {
                image_id: Some(42),
                ..KittyControlData::default()
            },
            2,
            3,
        ));

        assert_eq!(
            frame_hints(&handler),
            [ImageUsageHint::Persistent; 3],
            "`N` on a compose is not a transmission and changes nothing"
        );
    }

    #[test]
    fn kitty_animation_frame_hint_does_not_bypass_the_frame_pool() {
        let (mut handler, rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);
        // 16 stored + 16 new = 32 bytes against a pool of 31.
        set_pool_cap(&mut handler, 31);

        let mut cmd = pixel_frame_cmd([1, 1, 1, 255], 0, None, true);
        cmd.control.usage_hint = ImageUsageHint::Transient;
        handler.handle_kitty_graphics(cmd);

        assert_eq!(stored_42(&handler).frame_count(), 2, "nothing was stored");
        assert_eq!(
            drain_pty_text(&rx),
            vec![apc("i=42;ENOSPC:animation frame storage is full")]
        );
    }

    #[test]
    fn kitty_animation_frame_composed_from_a_transient_frame_is_enospc_over_the_pool() {
        let (mut handler, rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);
        make_frame_transient(&mut handler, 2);
        set_pool_cap(&mut handler, 31);

        let mut cmd = pixel_frame_cmd([1, 1, 1, 255], 0, None, true);
        cmd.control.display_cols = Some(2);
        handler.handle_kitty_graphics(cmd);

        assert_eq!(stored_42(&handler).frame_count(), 2);
        assert_eq!(
            drain_pty_text(&rx),
            vec![apc("i=42;ENOSPC:animation frame storage is full")]
        );
    }

    #[test]
    fn kitty_delete_of_the_root_frame_promotes_the_next_frames_hint() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);
        make_frame_transient(&mut handler, 2);

        handler.handle_kitty_graphics(delete_frames_cmd(
            Some(42),
            None,
            Some(1),
            ImageDataDisposition::Keep,
        ));

        assert_eq!(frame_fills(&handler), [10]);
        assert_eq!(
            stored_42(&handler).usage_hint,
            ImageUsageHint::Transient,
            "the promoted frame brings its hint with it"
        );
    }

    #[test]
    fn kitty_animation_frame_that_exactly_fills_the_pool_is_stored() {
        // One 16-byte frame is stored; the pool holds exactly two.
        let (mut handler, rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);
        set_pool_cap(&mut handler, 32);

        handler.handle_kitty_graphics(pixel_frame_cmd([1, 1, 1, 255], 0, None, true));

        assert_eq!(stored_42(&handler).frame_count(), 3);
        assert_eq!(drain_pty_text(&rx), vec![apc("i=42,r=3;OK")]);
    }

    #[test]
    fn kitty_animation_frame_one_byte_over_the_pool_is_enospc_and_evicts_nothing() {
        let (mut handler, rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);
        add_bystander(&mut handler, 43);
        // 16 stored + 16 new = 32 bytes against a pool of 31.
        set_pool_cap(&mut handler, 31);

        handler.handle_kitty_graphics(pixel_frame_cmd([1, 1, 1, 255], 0, None, true));

        assert_eq!(stored_42(&handler).frame_count(), 2, "nothing was stored");
        assert!(
            handler.buffer().image_store().contains(43),
            "another image is not evicted to make room for frame data"
        );
        assert_eq!(handler.buffer().image_store().len(), 2);
        assert_eq!(
            drain_pty_text(&rx),
            vec![apc("i=42;ENOSPC:animation frame storage is full")]
        );
    }

    #[test]
    fn kitty_animation_frame_pool_counts_every_image() {
        let (mut handler, rx) = animated_handler(KittyAction::Transmit, &[(10, 40)]);
        // A second animated image holds 16 pool bytes of its own.
        add_bystander(&mut handler, 43);
        let mut other = handler.buffer().image_store().get(43).expect("43").clone();
        other.push_frame(std::sync::Arc::from(vec![5; 16]), 40);
        assert!(handler.buffer_mut().image_store_mut().replace_image(other));
        set_pool_cap(&mut handler, 47);

        // 16 + 16 stored; one more frame makes 48 > 47.
        handler.handle_kitty_graphics(pixel_frame_cmd([1, 1, 1, 255], 0, None, true));

        assert_eq!(stored_42(&handler).frame_count(), 2);
        assert_eq!(
            drain_pty_text(&rx),
            vec![apc("i=42;ENOSPC:animation frame storage is full")]
        );
    }

    #[test]
    fn kitty_animation_edits_in_a_full_pool_are_stored_and_evict_nothing() {
        let (mut handler, rx) = animated_handler(KittyAction::Transmit, &[(10, 40), (20, 40)]);
        add_bystander(&mut handler, 43);
        // The pool is exactly full, then below what is stored: an edit and a
        // compose replace a frame with one of the same size, so neither
        // grows the pool, and neither may be refused.
        for cap in [32, 1] {
            set_pool_cap(&mut handler, cap);

            handler.handle_kitty_graphics(pixel_frame_cmd([9, 9, 9, 255], 0, Some(2), true));
            handler.handle_kitty_graphics(animation_compose_cmd(
                &KittyControlData {
                    image_id: Some(42),
                    ..KittyControlData::default()
                },
                1,
                3,
            ));

            assert_eq!(
                drain_pty_text(&rx),
                vec![apc("i=42,r=2;OK"), apc("i=42;OK")],
                "pool cap {cap}"
            );
            assert!(handler.buffer().image_store().contains(43));
            assert_eq!(stored_42(&handler).frame_count(), 3);
        }
        assert_eq!(
            &stored_42(&handler).frame_pixels(2).expect("frame 2")[0..4],
            &[9, 9, 9, 255]
        );
    }

    #[test]
    fn kitty_animation_control_and_delete_never_evict_or_refuse() {
        let (mut handler, _rx) = animated_handler(KittyAction::Transmit, &[(10, 40), (20, 40)]);
        add_bystander(&mut handler, 43);
        set_pool_cap(&mut handler, 1);

        handler.handle_kitty_graphics(animation_control_cmd(&KittyControlData {
            image_id: Some(42),
            src_width: Some(3),
            ..KittyControlData::default()
        }));
        handler.handle_kitty_graphics(delete_frames_cmd(
            Some(42),
            None,
            Some(2),
            ImageDataDisposition::Keep,
        ));

        assert_eq!(
            stored_42(&handler).animation.run_mode,
            AnimationRunMode::Running
        );
        assert_eq!(stored_42(&handler).frame_count(), 2);
        assert!(handler.buffer().image_store().contains(43));
    }

    #[test]
    fn kitty_animation_compose_overwrites_dest_rect_from_source_frame() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, _rx) = kitty_handler_with_black_2x2_base(70);

        // Create frame 2 (all-white) via a=f.
        let white_payload: Vec<u8> = vec![255u8; 16];
        handler.handle_kitty_graphics(kitty_animation_frame_cmd(
            70,
            white_payload,
            AnimationFrameCmdParams {
                rect_width: Some(2),
                rect_height: Some(2),
                overwrite: true,
                ..Default::default()
            },
        ));
        assert_eq!(
            handler
                .buffer()
                .image_store()
                .get(70)
                .expect("image exists")
                .frame_count(),
            2
        );

        // Compose: copy pixel (0,0) from source frame 1 (root, black) onto
        // destination frame 2 (white) at (0,0), overwrite mode.
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationCompose),
                image_id: Some(70),
                display_rows: Some(1), // r= source frame
                display_cols: Some(2), // c= destination frame
                src_x: Some(0),
                src_y: Some(0),
                cell_x_offset: Some(0), // X= source rect x
                cell_y_offset: Some(0), // Y= source rect y
                src_rect_width: Some(1),
                src_rect_height: Some(1),
                no_cursor_movement: true, // C=1: overwrite
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });

        let img = handler
            .buffer()
            .image_store()
            .get(70)
            .expect("image exists");
        let dest = img.frame_pixels(2).expect("dest frame exists").as_ref();
        assert_eq!(
            &dest[0..4],
            &[0, 0, 0, 255],
            "composed pixel from black source"
        );
        assert_eq!(
            &dest[4..16],
            &[255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
            "rest of dest frame unchanged"
        );
    }

    #[test]
    fn kitty_animation_compose_out_of_bounds_rect_sends_einval() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, rx) = kitty_handler_with_black_2x2_base(71);

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationCompose),
                image_id: Some(71),
                display_rows: Some(1),
                display_cols: Some(1),
                src_x: Some(0),
                src_y: Some(0),
                cell_x_offset: Some(0),
                cell_y_offset: Some(0),
                src_rect_width: Some(10), // out of bounds for a 2x2 image
                src_rect_height: Some(10),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });

        let response = rx.try_recv().expect("expected an error response");
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(s.contains("EINVAL"), "expected EINVAL, got: {s}");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_animation_compose_missing_frame_sends_enoent() {
        use freminal_common::buffer_states::kitty_graphics::{KittyAction, KittyControlData};

        let (mut handler, rx) = kitty_handler_with_black_2x2_base(72);

        // Only frame 1 (root) exists — frame 2 does not.
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationCompose),
                image_id: Some(72),
                display_rows: Some(1),
                display_cols: Some(2), // frame 2 does not exist
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });

        let response = rx.try_recv().expect("expected an error response");
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(s.contains("ENOENT"), "expected ENOENT, got: {s}");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    // -----------------------------------------------------------------------
    // Kitty image number (`I=`) reference-by-number tests
    // -----------------------------------------------------------------------

    /// Parse the `i=<id>` field out of the next queued kitty graphics
    /// response and return it. Panics if no response is queued or it cannot
    /// be parsed as a `u64`.
    fn extract_assigned_id(rx: &crossbeam_channel::Receiver<PtyWrite>) -> u64 {
        let response = rx.try_recv().expect("expected a response");
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes).into_owned();
                let id_part = s
                    .split("i=")
                    .nth(1)
                    .and_then(|rest| rest.split(',').next())
                    .expect("response should contain i=<id>");
                id_part.parse().expect("id should be numeric")
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_transmit_with_image_number_echoes_i_and_associates() {
        use freminal_common::buffer_states::kitty_graphics::{KittyControlData, KittyFormat};

        let (mut handler, rx) = kitty_handler();

        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_number: Some(13),
                ..KittyControlData::default()
            },
            payload: vec![0u8; 16],
        };
        handler.handle_kitty_graphics(cmd);

        let response = rx.try_recv().expect("expected an OK response");
        let assigned_id = match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes).into_owned();
                assert!(s.contains("I=13"), "expected I=13 in response, got: {s}");
                assert!(s.contains("OK"), "expected OK, got: {s}");
                let id_part = s
                    .split("i=")
                    .nth(1)
                    .and_then(|rest| rest.split(',').next())
                    .expect("response should contain i=<id>");
                id_part.parse::<u64>().expect("id should be numeric")
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        };

        assert_eq!(
            handler.buffer().image_store().newest_id_for_number(13),
            Some(assigned_id),
            "newest_id_for_number(13) should resolve to the assigned id"
        );
    }

    #[test]
    fn kitty_put_by_image_number_resolves_to_newest_image() {
        use freminal_common::buffer_states::kitty_graphics::{KittyControlData, KittyFormat};

        let (mut handler, rx) = kitty_handler();

        let transmit_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_number: Some(13),
                ..KittyControlData::default()
            },
            payload: vec![0u8; 16],
        };
        handler.handle_kitty_graphics(transmit_cmd);
        let assigned_id = extract_assigned_id(&rx);

        assert!(
            !has_any_placement(&handler),
            "transmit-only should not place cells"
        );

        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_number: Some(13),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        assert!(
            has_any_placement(&handler),
            "put by I= should resolve to the transmitted image and place cells"
        );

        let response = rx.try_recv().expect("expected a Put OK response");
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(s.contains("OK"), "expected OK, got: {s}");
                assert!(s.contains("I=13"), "expected I=13 echoed, got: {s}");
                assert!(
                    s.contains(&format!("i={assigned_id}")),
                    "expected the resolved id echoed, got: {s}"
                );
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_put_unknown_image_number_sends_enoent() {
        use freminal_common::buffer_states::kitty_graphics::KittyControlData;

        let (mut handler, rx) = kitty_handler();

        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_number: Some(99),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        let response = rx.try_recv().expect("expected an error response");
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(s.contains("ENOENT"), "expected ENOENT, got: {s}");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_transmit_twice_same_number_newest_id_wins() {
        use freminal_common::buffer_states::kitty_graphics::{KittyControlData, KittyFormat};

        let (mut handler, rx) = kitty_handler();

        let make_transmit = |fill: u8| KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_number: Some(5),
                ..KittyControlData::default()
            },
            payload: vec![fill; 16],
        };

        handler.handle_kitty_graphics(make_transmit(1));
        let first_id = extract_assigned_id(&rx);

        handler.handle_kitty_graphics(make_transmit(2));
        let second_id = extract_assigned_id(&rx);

        assert_ne!(first_id, second_id, "each I= transmit gets a fresh id");
        assert_eq!(
            handler.buffer().image_store().newest_id_for_number(5),
            Some(second_id),
            "newest_id_for_number should follow the most recent transmit"
        );

        // A put by number should target the newest (second) image.
        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_number: Some(5),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);
        let response = rx.try_recv().expect("expected a Put OK response");
        match response {
            PtyWrite::Write(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                assert!(
                    s.contains(&format!("i={second_id}")),
                    "put by number should target the newest image, got: {s}"
                );
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => {
                panic!("Expected PtyWrite::Write")
            }
        }
    }

    #[test]
    fn kitty_animation_frame_by_image_number_targets_resolved_image() {
        use freminal_common::buffer_states::kitty_graphics::{KittyControlData, KittyFormat};

        let (mut handler, rx) = kitty_handler();

        let transmit_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_number: Some(13),
                ..KittyControlData::default()
            },
            payload: vec![0u8; 16],
        };
        handler.handle_kitty_graphics(transmit_cmd);
        let assigned_id = extract_assigned_id(&rx);

        let frame_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationFrame),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_number: Some(13),
                ..KittyControlData::default()
            },
            payload: vec![1u8; 16],
        };
        handler.handle_kitty_graphics(frame_cmd);

        let img = handler
            .buffer()
            .image_store()
            .get(assigned_id)
            .expect("resolved image should still exist");
        assert_eq!(
            img.frame_count(),
            2,
            "a=f,I= should add a frame to the resolved image"
        );
    }

    /// Transmit a 2x2 image by number alone as a virtual placement named
    /// `placement_id`, and return the id the terminal assigned.
    fn transmit_numbered_virtual(
        handler: &mut TerminalHandler,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
        number: u32,
        placement_id: u32,
    ) -> u64 {
        use freminal_common::buffer_states::kitty_graphics::{KittyControlData, KittyFormat};

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_number: Some(number),
                placement_id: Some(placement_id),
                unicode_placeholder: true,
                ..KittyControlData::default()
            },
            payload: vec![0u8; 16],
        });
        extract_assigned_id(rx)
    }

    fn delete_by_number_cmd(number: u32, placement_id: Option<u32>) -> KittyGraphicsCommand {
        use freminal_common::buffer_states::kitty_graphics::{KittyControlData, KittyDeleteTarget};

        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::ByNumber),
                image_number: Some(number),
                placement_id,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        }
    }

    /// `d=n` takes the placements of the newest image with the number, virtual
    /// ones included, and leaves an older image with the same number alone.
    #[test]
    fn kitty_delete_by_number_prunes_virtual_placement() {
        let (mut handler, rx) = kitty_handler();
        let older = transmit_numbered_virtual(&mut handler, &rx, 13, 1);
        let newer = transmit_numbered_virtual(&mut handler, &rx, 13, 1);
        assert_ne!(older, newer);
        assert!(handler.buffer().virtual_placement_for(older, 1).is_some());
        assert!(handler.buffer().virtual_placement_for(newer, 1).is_some());

        handler.handle_kitty_graphics(delete_by_number_cmd(13, None));

        assert!(
            handler.buffer().virtual_placement_for(newer, 1).is_none(),
            "d=n prunes the virtual placement of the newest image with the number"
        );
        assert!(
            handler.buffer().virtual_placement_for(older, 1).is_some(),
            "an older image with the same number is not touched"
        );
    }

    /// `d=n` with `p=` names one placement of the newest image, real or
    /// virtual.
    #[test]
    fn kitty_delete_by_number_honours_the_placement_id() {
        let (mut handler, rx) = kitty_handler();
        let id = transmit_numbered_virtual(&mut handler, &rx, 13, 3);
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(u32::try_from(id).unwrap()),
            placement_id: Some(4),
            unicode_placeholder: true,
            ..KittyControlData::default()
        }));
        assert!(handler.buffer().virtual_placement_for(id, 3).is_some());
        assert!(handler.buffer().virtual_placement_for(id, 4).is_some());

        handler.handle_kitty_graphics(delete_by_number_cmd(13, Some(3)));

        assert!(handler.buffer().virtual_placement_for(id, 3).is_none());
        assert!(
            handler.buffer().virtual_placement_for(id, 4).is_some(),
            "p=3 names exactly one placement"
        );
    }

    /// Deleting the newest image with a number never makes an older image
    /// with the same number unreachable: `a=p,I=` places the older one.
    #[test]
    fn deleting_the_newest_image_with_a_number_leaves_the_older_one_addressable() {
        use freminal_common::buffer_states::kitty_graphics::KittyFormat;

        let (mut handler, rx) = kitty_handler();
        let transmit = |handler: &mut TerminalHandler| {
            handler.handle_kitty_graphics(KittyGraphicsCommand {
                control: KittyControlData {
                    action: Some(KittyAction::Transmit),
                    format: Some(KittyFormat::Rgba),
                    src_width: Some(2),
                    src_height: Some(2),
                    image_number: Some(7),
                    ..KittyControlData::default()
                },
                payload: vec![0u8; 16],
            });
            extract_assigned_id(&rx)
        };
        let older = transmit(&mut handler);
        let newer = transmit(&mut handler);
        assert_ne!(older, newer);

        // `d=N` frees the newest (it has no placement left).
        let mut delete = delete_by_number_cmd(7, None);
        delete.control.delete_free_data = true;
        handler.handle_kitty_graphics(delete);
        assert!(!handler.buffer().image_store().contains(newer));
        assert_eq!(
            handler.buffer().image_store().newest_id_for_number(7),
            Some(older)
        );

        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_number: Some(7),
            ..KittyControlData::default()
        }));
        let reply = recv_response(&rx);
        assert!(
            reply.contains("OK") && reply.contains(&format!("i={older}")),
            "a=p,I=7 places the older image, got: {reply}"
        );
        assert!(
            handler
                .buffer()
                .placements()
                .iter()
                .any(|p| p.key.image_id == older)
        );
    }

    // ------------------------------------------------------------------
    // Source-crop (`a=p`/`a=T` x/y/w/h)
    // ------------------------------------------------------------------

    /// Transmit (store-only, no display) a 10x10 opaque-black RGBA base
    /// image with the given id and return the handler + receiver, for
    /// source-crop tests that need a non-trivial pixel size.
    fn kitty_handler_with_black_10x10_base(
        id: u32,
    ) -> (TerminalHandler, crossbeam_channel::Receiver<PtyWrite>) {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        let (mut handler, rx) = kitty_handler();
        let cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(10),
                src_height: Some(10),
                image_id: Some(id),
                ..KittyControlData::default()
            },
            payload: vec![0u8; 10 * 10 * 4],
        };
        handler.handle_kitty_graphics(cmd);
        // Drain the OK response from the transmit so later assertions on
        // `rx` only see the Put command's response.
        let _ = rx.try_recv();
        (handler, rx)
    }

    /// `a=p,x=,y=,w=,h=` on a stored image must record the resolved
    /// [`SourceCrop`] on the placement.
    #[test]
    fn kitty_put_with_source_crop_records_the_resolved_crop() {
        let (mut handler, _rx) = kitty_handler_with_black_10x10_base(42);
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));

        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                src_x: Some(2),
                src_y: Some(3),
                src_rect_width: Some(4),
                src_rect_height: Some(5),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        let expected = SourceCrop {
            x: 2,
            y: 3,
            width: 4,
            height: 5,
        };
        let placed = stored_placement(&handler, 42).expect("a=p should store a placement");
        assert_eq!(
            placed.source_crop,
            Some(expected),
            "a=p x/y/w/h should record the resolved SourceCrop"
        );
    }

    /// `a=p` with no `x=`/`y=`/`w=`/`h=` keys must leave `source_crop` as
    /// `None` (display the full image).
    #[test]
    fn kitty_put_without_crop_keys_yields_full_image_none() {
        let (mut handler, _rx) = kitty_handler_with_black_10x10_base(42);
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));

        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        let placed = stored_placement(&handler, 42).expect("a=p should store a placement");
        assert_eq!(
            placed.source_crop, None,
            "a=p with no crop keys should display the full image (None)"
        );
    }

    /// `a=p,X=,Y=` must record the resolved [`SubCellOffset`] on the
    /// placement.
    #[test]
    fn kitty_put_with_subcell_offset_records_the_resolved_offset() {
        use freminal_buffer::image_store::SubCellOffset;

        let (mut handler, _rx) = kitty_handler_with_black_10x10_base(42);
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));

        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                cell_x_offset: Some(3),
                cell_y_offset: Some(5),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        let placed = stored_placement(&handler, 42).expect("a=p should store a placement");
        assert_eq!(
            placed.subcell_offset,
            Some(SubCellOffset { x: 3, y: 5 }),
            "a=p X/Y should record the resolved SubCellOffset"
        );
    }

    /// `X=`/`Y=` at or beyond the cell's pixel dimensions must be clamped
    /// to strictly less than the cell size — the default
    /// handler cell size is 8x16px, so `X=100` clamps to 7 and `Y=100`
    /// clamps to 15.
    #[test]
    fn kitty_put_with_subcell_offset_beyond_cell_size_is_clamped() {
        use freminal_buffer::image_store::SubCellOffset;

        let (mut handler, _rx) = kitty_handler_with_black_10x10_base(42);
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));

        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                cell_x_offset: Some(100),
                cell_y_offset: Some(100),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        let placed = stored_placement(&handler, 42).expect("a=p should store a placement");
        assert_eq!(
            placed.subcell_offset,
            Some(SubCellOffset { x: 7, y: 15 }),
            "an offset at/beyond the cell size must clamp to cell_size - 1"
        );
    }

    /// `a=p` with no `X=`/`Y=` keys must leave `subcell_offset` as `None`.
    #[test]
    fn kitty_put_without_subcell_offset_keys_yields_none() {
        let (mut handler, _rx) = kitty_handler_with_black_10x10_base(42);
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));

        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        let placed = stored_placement(&handler, 42).expect("a=p should store a placement");
        assert_eq!(
            placed.subcell_offset, None,
            "a=p with no X/Y keys should have no sub-cell offset"
        );
    }

    /// `w=0` (explicitly zero) must be treated the same as absent — "full
    /// width from `x`" — matching the same 0/absent idiom as
    /// `resolve_compose_rect`.
    #[test]
    fn kitty_put_with_zero_width_uses_full_width_from_x() {
        let (mut handler, _rx) = kitty_handler_with_black_10x10_base(42);
        handler.buffer_mut().set_cursor_pos(Some(0), Some(0));

        let put_cmd = KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(42),
                src_x: Some(3),
                src_rect_width: Some(0),
                src_rect_height: Some(4),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        };
        handler.handle_kitty_graphics(put_cmd);

        let expected = SourceCrop {
            x: 3,
            y: 0,
            width: 7, // 10 (image width) - 3 (x) = 7, the rest from x
            height: 4,
        };
        let placed = stored_placement(&handler, 42).expect("a=p should store a placement");
        assert_eq!(
            placed.source_crop,
            Some(expected),
            "w=0 should default to the full remaining width from x"
        );
    }

    /// A bare `a=q,i=31` query command: the simplest reply-producing request.
    fn kitty_query_command() -> KittyGraphicsCommand {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat,
        };

        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Query),
                format: Some(KittyFormat::Rgb),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(31),
                ..KittyControlData::default()
            },
            payload: vec![0, 0, 0],
        }
    }

    #[test]
    fn kitty_query_reply_seven_bit_framing_is_esc_underscore_esc_backslash() {
        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_query_command());

        let PtyWrite::Write(bytes) = rx.try_recv().unwrap() else {
            panic!("expected PtyWrite::Write");
        };
        assert_eq!(bytes, b"\x1b_Gi=31;OK\x1b\\".to_vec());
    }

    #[test]
    fn kitty_query_reply_eight_bit_framing_is_c1_apc_and_st() {
        use freminal_common::buffer_states::modes::s8c1t::S8c1t;

        let (mut handler, rx) = kitty_handler();
        handler.set_s8c1t_mode(S8c1t::EightBit);
        handler.handle_kitty_graphics(kitty_query_command());

        let PtyWrite::Write(bytes) = rx.try_recv().unwrap() else {
            panic!("expected PtyWrite::Write");
        };
        assert_eq!(bytes, b"\x9fGi=31;OK\x9c".to_vec());
        assert!(!bytes.contains(&0x1b), "8-bit reply must carry no ESC");
    }

    #[test]
    fn kitty_query_inside_tmux_is_queued_for_the_real_parser_and_not_answered_here() {
        // The handler no longer dispatches tmux payloads itself, and replies
        // are never tmux-wrapped, so a kitty query arriving inside a tmux DCS
        // produces no reply at this level.  It is queued, un-doubled, for
        // `TerminalState` (the unwrapped reply is asserted in
        // `tests/tmux_passthrough.rs`).
        let (mut handler, rx) = kitty_handler();
        handler.handle_device_control_string(b"Ptmux;\x1b\x1b_Ga=q,i=31;\x1b\x1b\\\x1b\\");

        assert!(
            rx.try_recv().is_err(),
            "the handler must not answer a tmux payload itself"
        );
        assert_eq!(
            handler.take_tmux_passthrough_queue(),
            vec![b"\x1b_Ga=q,i=31;\x1b\\".to_vec()]
        );
    }

    #[test]
    fn kitty_error_reply_eight_bit_framing_is_c1_apc_and_st() {
        use freminal_common::buffer_states::modes::s8c1t::S8c1t;

        let (mut handler, rx) = kitty_handler();
        handler.set_s8c1t_mode(S8c1t::EightBit);
        handler.send_kitty_error(bare_reply_id(), 0, KittyGraphicsError::ImageNotFound);

        let PtyWrite::Write(bytes) = rx.try_recv().unwrap() else {
            panic!("expected PtyWrite::Write");
        };
        assert_eq!(bytes, b"\x9fGi=7;ENOENT:image not found\x9c".to_vec());
    }

    // -----------------------------------------------------------------------
    // Reply path: typed errors and the quiet policy
    // -----------------------------------------------------------------------

    /// Reply ids for image 7 with nothing else echoed.
    const fn bare_reply_id() -> KittyResponseId {
        KittyResponseId {
            image_id: 7,
            image_number: None,
            placement_id: None,
            frame_number: None,
        }
    }

    /// Run `outcome` through `send_kitty_reply` at `quiet`, returning every
    /// reply written to the PTY.
    fn reply_with(quiet: u8, outcome: Result<(), KittyGraphicsError>) -> Vec<String> {
        let (handler, rx) = kitty_handler();
        handler.send_kitty_reply(bare_reply_id(), quiet, outcome);
        drain_pty_text(&rx)
    }

    #[test]
    fn reply_ok_is_sent_only_when_quiet_is_zero() {
        assert_eq!(reply_with(0, Ok(())), vec!["\x1b_Gi=7;OK\x1b\\".to_owned()]);
        assert_eq!(reply_with(1, Ok(())), Vec::<String>::new(), "q=1 drops OK");
        assert_eq!(reply_with(2, Ok(())), Vec::<String>::new(), "q=2 drops OK");
    }

    #[test]
    fn reply_error_is_sent_unless_quiet_is_two() {
        let error = KittyGraphicsError::NoPayload;
        let expected = vec!["\x1b_Gi=7;ENODATA:no payload\x1b\\".to_owned()];
        assert_eq!(reply_with(0, Err(error)), expected);
        assert_eq!(reply_with(1, Err(error)), expected, "q=1 keeps errors");
        assert_eq!(
            reply_with(2, Err(error)),
            Vec::<String>::new(),
            "q=2 drops errors"
        );
    }

    #[test]
    fn reply_echoes_image_number_placement_and_frame_in_order() {
        let (handler, rx) = kitty_handler();
        handler.send_kitty_reply(
            KittyResponseId {
                image_id: 9,
                image_number: Some(2),
                placement_id: Some(4),
                frame_number: Some(3),
            },
            0,
            Err(KittyGraphicsError::ImageNotFound),
        );
        assert_eq!(
            drain_pty_text(&rx),
            vec!["\x1b_Gi=9,I=2,p=4,r=3;ENOENT:image not found\x1b\\".to_owned()]
        );
    }

    #[test]
    fn every_error_reply_body_is_the_variant_display() {
        let (handler, rx) = kitty_handler();
        handler.send_kitty_error(bare_reply_id(), 0, KittyGraphicsError::InsufficientData);
        handler.send_kitty_error(bare_reply_id(), 0, KittyGraphicsError::RectOutOfBounds);
        assert_eq!(
            drain_pty_text(&rx),
            vec![
                "\x1b_Gi=7;ENODATA:insufficient image data\x1b\\".to_owned(),
                "\x1b_Gi=7;EINVAL:rect out of bounds\x1b\\".to_owned(),
            ]
        );
    }

    #[test]
    fn medium_error_collapses_to_one_host_reply_for_host_media() {
        let (handler, rx) = kitty_handler();
        for medium in [
            KittyTransmission::File,
            KittyTransmission::TempFile,
            KittyTransmission::SharedMemory,
        ] {
            handler.send_kitty_medium_error(
                medium,
                bare_reply_id(),
                0,
                KittyGraphicsError::PngDecodeFailed,
            );
        }
        handler.send_kitty_medium_error(
            KittyTransmission::Direct,
            bare_reply_id(),
            0,
            KittyGraphicsError::PngDecodeFailed,
        );
        let uniform = format!("\x1b_Gi=7;{KITTY_FILE_ERROR_RESPONSE}\x1b\\");
        assert_eq!(
            drain_pty_text(&rx),
            vec![
                uniform.clone(),
                uniform.clone(),
                uniform,
                "\x1b_Gi=7;EBADPNG:PNG decode failed\x1b\\".to_owned(),
            ]
        );
    }

    /// An `a=q i=31` query at `quiet`, with the given transmission medium,
    /// against a handler that refuses host files (the default).
    fn query_replies(quiet: u8, medium: KittyTransmission) -> Vec<String> {
        let (mut handler, rx) = kitty_handler();
        // Valid 1x1 RGBA data for a direct load; a path for a host medium.
        let payload = if super::medium_reads_host(medium) {
            b"/nonexistent".to_vec()
        } else {
            vec![1, 2, 3, 4]
        };
        query_with_payload(&mut handler, medium, payload, quiet);
        drain_pty_text(&rx)
    }

    #[test]
    fn query_quiet_rule_for_a_supported_format() {
        assert_eq!(
            query_replies(0, KittyTransmission::Direct),
            vec!["\x1b_Gi=31;OK\x1b\\".to_owned()]
        );
        assert_eq!(
            query_replies(1, KittyTransmission::Direct),
            Vec::<String>::new()
        );
        assert_eq!(
            query_replies(2, KittyTransmission::Direct),
            Vec::<String>::new()
        );
    }

    #[test]
    fn query_quiet_rule_for_a_refused_host_medium() {
        let refused = vec![format!("\x1b_Gi=31;{KITTY_FILE_ERROR_RESPONSE}\x1b\\")];
        assert_eq!(query_replies(0, KittyTransmission::File), refused);
        assert_eq!(
            query_replies(1, KittyTransmission::File),
            refused,
            "q=1 drops OK only, so the refusal is still sent"
        );
        assert_eq!(
            query_replies(2, KittyTransmission::File),
            Vec::<String>::new()
        );
    }

    // -----------------------------------------------------------------------
    // Response policy: which commands are answered, and how
    // -----------------------------------------------------------------------

    /// A full APC reply for `body` (the part after `G`), 7-bit framed.
    fn apc(body: &str) -> String {
        format!("\x1b_G{body}\x1b\\")
    }

    /// A valid 2x2 RGBA command for `action` that names no image at all.
    fn idless_cmd(action: KittyAction) -> KittyGraphicsCommand {
        let mut cmd = kitty_rgba_2x2_cmd(action);
        cmd.control.image_id = None;
        cmd
    }

    /// Run `commands` against a fresh handler and return every reply written.
    fn replies_to(commands: Vec<KittyGraphicsCommand>) -> Vec<String> {
        let (mut handler, rx) = kitty_handler();
        for cmd in commands {
            handler.handle_kitty_graphics(cmd);
        }
        drain_pty_text(&rx)
    }

    /// A command with only `action` and the given image id / number set.
    fn addressed_cmd(
        action: KittyAction,
        image_id: Option<u32>,
        image_number: Option<u32>,
    ) -> KittyGraphicsCommand {
        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(action),
                image_id,
                image_number,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        }
    }

    #[test]
    fn commands_without_an_image_id_or_number_are_never_answered() {
        let mut bad_png = idless_cmd(KittyAction::TransmitAndDisplay);
        bad_png.control.format = Some(KittyFormat::Png);
        bad_png.payload = b"not a png".to_vec();

        let mut bad_size = idless_cmd(KittyAction::Transmit);
        bad_size.payload = vec![0; 4];

        let mut frame = idless_cmd(KittyAction::AnimationFrame);
        frame.control.display_rows = Some(2);

        let table = [
            ("a=t ok", idless_cmd(KittyAction::Transmit)),
            ("a=T ok", idless_cmd(KittyAction::TransmitAndDisplay)),
            ("a=t error", bad_size),
            ("a=T decode error", bad_png),
            ("a=p miss", addressed_cmd(KittyAction::Put, None, None)),
            ("a=q", addressed_cmd(KittyAction::Query, None, None)),
            ("a=f miss", frame),
            (
                "a=c miss",
                addressed_cmd(KittyAction::AnimationCompose, None, None),
            ),
            (
                "a=a miss",
                addressed_cmd(KittyAction::AnimationControl, None, None),
            ),
            ("a=d", addressed_cmd(KittyAction::Delete, None, None)),
        ];
        for (what, cmd) in table {
            assert_eq!(replies_to(vec![cmd]), Vec::<String>::new(), "{what}");
        }
    }

    #[test]
    fn an_idless_transmit_still_stores_the_image() {
        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(idless_cmd(KittyAction::Transmit));
        assert_eq!(drain_pty_text(&rx), Vec::<String>::new());
        assert!(!handler.buffer().image_store().is_empty());
    }

    #[test]
    fn a_number_only_transmit_replies_with_the_assigned_id_and_the_number() {
        let (mut handler, rx) = kitty_handler();
        let mut cmd = idless_cmd(KittyAction::Transmit);
        cmd.control.image_number = Some(7);
        handler.handle_kitty_graphics(cmd);

        let assigned = handler
            .buffer()
            .image_store()
            .newest_id_for_number(7)
            .expect("the transmit stored an image under number 7");
        assert_eq!(
            drain_pty_text(&rx),
            vec![apc(&format!("i={assigned},I=7;OK"))]
        );
    }

    #[test]
    fn an_id_transmit_replies_with_the_id_and_placement() {
        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        cmd.control.placement_id = Some(3);
        assert_eq!(replies_to(vec![cmd]), vec![apc("i=42,p=3;OK")]);
    }

    #[test]
    fn a_number_only_put_miss_echoes_the_number_without_a_leading_comma() {
        assert_eq!(
            replies_to(vec![addressed_cmd(KittyAction::Put, None, Some(94))]),
            vec![apc("I=94;ENOENT:image not found")]
        );
    }

    #[test]
    fn a_put_reply_echoes_id_and_placement_in_order() {
        let mut put = addressed_cmd(KittyAction::Put, Some(42), None);
        put.control.placement_id = Some(3);
        assert_eq!(
            replies_to(vec![kitty_rgba_2x2_cmd(KittyAction::Transmit), put]),
            vec![apc("i=42;OK"), apc("i=42,p=3;OK")]
        );
    }

    #[test]
    fn a_put_by_number_replies_with_the_resolved_id_and_the_number() {
        let (mut handler, rx) = kitty_handler();
        let mut transmit = idless_cmd(KittyAction::Transmit);
        transmit.control.image_number = Some(5);
        handler.handle_kitty_graphics(transmit);
        let _ = drain_pty_text(&rx);
        let assigned = handler
            .buffer()
            .image_store()
            .newest_id_for_number(5)
            .expect("stored under number 5");

        handler.handle_kitty_graphics(addressed_cmd(KittyAction::Put, None, Some(5)));
        assert_eq!(
            drain_pty_text(&rx),
            vec![apc(&format!("i={assigned},I=5;OK"))]
        );
    }

    #[test]
    fn a_query_is_answered_only_with_an_image_id_and_echoes_only_it() {
        let mut with_id = addressed_cmd(KittyAction::Query, Some(31), None);
        with_id.control.placement_id = Some(4);
        with_id.control.src_width = Some(1);
        with_id.control.src_height = Some(1);
        with_id.payload = vec![1, 2, 3, 4];
        assert_eq!(replies_to(vec![with_id]), vec![apc("i=31;OK")]);

        let number_only = addressed_cmd(KittyAction::Query, None, Some(3));
        assert_eq!(replies_to(vec![number_only]), Vec::<String>::new());
    }

    // -- both `i` and `I` ----------------------------------------------------

    #[test]
    fn both_id_and_number_is_refused_on_every_action() {
        let expected = vec![apc("i=5,I=9;EINVAL:image id and image number both given")];
        for action in [
            KittyAction::Transmit,
            KittyAction::TransmitAndDisplay,
            KittyAction::Put,
            KittyAction::Query,
            KittyAction::Delete,
            KittyAction::AnimationFrame,
            KittyAction::AnimationControl,
            KittyAction::AnimationCompose,
        ] {
            let mut cmd = kitty_rgba_2x2_cmd(action);
            cmd.control.image_id = Some(5);
            cmd.control.image_number = Some(9);
            assert_eq!(replies_to(vec![cmd]), expected, "{action:?}");
        }
    }

    #[test]
    fn both_id_and_number_stores_nothing_and_echoes_the_placement() {
        let (mut handler, rx) = kitty_handler();
        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd.control.image_id = Some(5);
        cmd.control.image_number = Some(9);
        cmd.control.placement_id = Some(3);
        handler.handle_kitty_graphics(cmd);

        assert_eq!(
            drain_pty_text(&rx),
            vec![apc(
                "i=5,I=9,p=3;EINVAL:image id and image number both given"
            )]
        );
        assert!(handler.buffer().image_store().is_empty());
        assert!(!has_any_placement(&handler));
    }

    #[test]
    fn both_id_and_number_error_is_dropped_by_q2_only() {
        for (quiet, expect_reply) in [(0, true), (1, true), (2, false)] {
            let mut cmd = addressed_cmd(KittyAction::Query, Some(5), Some(9));
            cmd.control.quiet = quiet;
            let replies = replies_to(vec![cmd]);
            assert_eq!(!replies.is_empty(), expect_reply, "q={quiet}");
        }
    }

    #[test]
    fn both_id_and_number_on_a_continuation_chunk_ends_the_transfer() {
        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_chunk_first(5, vec![0; 8]));
        assert!(kitty_receiving(&handler));

        let mut chunk = kitty_chunk_next(More::Yes, vec![0; 8]);
        chunk.control.image_id = Some(5);
        chunk.control.image_number = Some(9);
        handler.handle_kitty_graphics(chunk);

        assert_eq!(
            drain_pty_text(&rx),
            vec![apc("i=5,I=9;EINVAL:image id and image number both given")]
        );
        assert!(
            kitty_discarding(&handler),
            "the rest of the transfer is swallowed"
        );

        handler.handle_kitty_graphics(kitty_chunk_next(More::No, vec![0; 8]));
        assert!(kitty_idle(&handler));
        assert_eq!(drain_pty_text(&rx), Vec::<String>::new());
        assert!(handler.buffer().image_store().is_empty());
    }

    // -- animation frames ----------------------------------------------------

    #[test]
    fn an_animation_frame_reply_names_the_frame_that_was_written() {
        let (mut handler, rx) = kitty_handler_with_black_2x2_base(64);
        let params = |edit_frame| AnimationFrameCmdParams {
            rect_width: Some(2),
            rect_height: Some(2),
            edit_frame,
            ..Default::default()
        };
        // Two appended frames are numbered 2 and 3 (the root is 1); edits
        // report the frame they patched, root included.
        for (edit_frame, expected) in [
            (None, "i=64,r=2;OK"),
            (None, "i=64,r=3;OK"),
            (Some(2), "i=64,r=2;OK"),
            (Some(1), "i=64,r=1;OK"),
        ] {
            handler.handle_kitty_graphics(kitty_animation_frame_cmd(
                64,
                vec![9; 16],
                params(edit_frame),
            ));
            assert_eq!(drain_pty_text(&rx), vec![apc(expected)], "{edit_frame:?}");
        }
    }

    #[test]
    fn an_animation_frame_error_does_not_echo_a_frame_number() {
        let (mut handler, rx) = kitty_handler_with_black_2x2_base(65);
        handler.handle_kitty_graphics(kitty_animation_frame_cmd(
            65,
            vec![9; 16],
            AnimationFrameCmdParams {
                rect_width: Some(2),
                rect_height: Some(2),
                edit_frame: Some(9),
                base_frame: Some(9),
                ..Default::default()
            },
        ));
        // `r=9` is past the end, so it appends, and the missing base `c=9`
        // fails it; the reply carries no frame number.
        assert_eq!(
            drain_pty_text(&rx),
            vec![apc("i=65;ENOENT:base frame not found")]
        );
    }

    #[test]
    fn animation_control_never_replies_ok_and_its_miss_echoes_the_frame() {
        let (mut handler, rx) = kitty_handler_with_black_2x2_base(66);

        // `a=a` on a stored image: silent.
        let mut control = addressed_cmd(KittyAction::AnimationControl, Some(66), None);
        control.control.src_width = Some(3);
        handler.handle_kitty_graphics(control);
        assert_eq!(drain_pty_text(&rx), Vec::<String>::new());

        // A miss echoes `i` and `r`.
        let mut miss = addressed_cmd(KittyAction::AnimationControl, Some(999), None);
        miss.control.display_rows = Some(3);
        handler.handle_kitty_graphics(miss);
        assert_eq!(
            drain_pty_text(&rx),
            vec![apc("i=999,r=3;ENOENT:image not found")]
        );

        // With `I` instead of `i`, the number is echoed with `r`.
        let mut number_miss = addressed_cmd(KittyAction::AnimationControl, None, Some(7));
        number_miss.control.display_rows = Some(2);
        handler.handle_kitty_graphics(number_miss);
        assert_eq!(
            drain_pty_text(&rx),
            vec![apc("I=7,r=2;ENOENT:image not found")]
        );
    }

    #[test]
    fn a_compose_reply_echoes_the_id_and_never_the_source_frame() {
        let (mut handler, rx) = kitty_handler_with_black_2x2_base(67);
        handler.handle_kitty_graphics(kitty_animation_frame_cmd(
            67,
            vec![255; 16],
            AnimationFrameCmdParams {
                rect_width: Some(2),
                rect_height: Some(2),
                ..Default::default()
            },
        ));
        let _ = drain_pty_text(&rx);

        let mut compose = addressed_cmd(KittyAction::AnimationCompose, Some(67), None);
        compose.control.display_rows = Some(1); // source frame
        compose.control.display_cols = Some(2); // destination frame
        compose.control.src_rect_width = Some(1);
        compose.control.src_rect_height = Some(1);
        handler.handle_kitty_graphics(compose);
        assert_eq!(drain_pty_text(&rx), vec![apc("i=67;OK")]);

        // A compose that names its image by number echoes the number.
        let mut by_number = addressed_cmd(KittyAction::AnimationCompose, None, Some(4));
        by_number.control.display_rows = Some(1);
        by_number.control.display_cols = Some(2);
        handler.handle_kitty_graphics(by_number);
        assert_eq!(drain_pty_text(&rx), vec![apc("I=4;ENOENT:image not found")]);
    }

    #[test]
    fn delete_never_replies() {
        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay));
        let _ = drain_pty_text(&rx);
        for (target, image_id) in [
            (KittyDeleteTarget::ById, Some(42)),
            (KittyDeleteTarget::ById, Some(777)),
            (KittyDeleteTarget::All, None),
        ] {
            let mut delete = addressed_cmd(KittyAction::Delete, image_id, None);
            delete.control.delete_target = Some(target);
            handler.handle_kitty_graphics(delete);
        }
        assert_eq!(drain_pty_text(&rx), Vec::<String>::new());
    }

    // -- transmit-and-display ------------------------------------------------

    #[test]
    fn a_failed_relative_placement_after_transmit_is_not_reported() {
        let mut display = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        display.control.parent_image_id = Some(99);
        assert_eq!(
            replies_to(vec![display]),
            vec![apc("i=42;OK")],
            "a=T replies with the transmit result only"
        );

        // `a=p` does report the same failure.
        let mut put = addressed_cmd(KittyAction::Put, Some(42), None);
        put.control.parent_image_id = Some(99);
        assert_eq!(
            replies_to(vec![kitty_rgba_2x2_cmd(KittyAction::Transmit), put]),
            vec![
                apc("i=42;OK"),
                apc("i=42;ENOPARENT:parent placement not found")
            ]
        );
    }

    // -- chunked transfers ---------------------------------------------------

    /// A chunked 2x2 RGBA transmit of `i=id`: a first chunk with `first_q` and
    /// a final chunk with `last_q`, the whole payload split in two. The first
    /// chunk carries `payload_len` bytes in total across both chunks.
    fn chunked_transmit(
        id: u32,
        first_q: u8,
        last_q: u8,
        payload_len: usize,
    ) -> Vec<KittyGraphicsCommand> {
        let mut first = kitty_chunk_first(id, vec![0; payload_len / 2]);
        first.control.action = Some(KittyAction::Transmit);
        first.control.quiet = first_q;
        first.control.placement_id = Some(3);
        let mut last = kitty_chunk_next(More::No, vec![0; payload_len - payload_len / 2]);
        last.control.quiet = last_q;
        vec![first, last]
    }

    #[test]
    fn chunked_reply_ids_come_from_the_first_chunk() {
        assert_eq!(
            replies_to(chunked_transmit(5, 0, 0, 16)),
            vec![apc("i=5,p=3;OK")]
        );
    }

    #[test]
    fn chunked_quiet_follows_the_last_chunk_when_it_is_non_zero() {
        // first q=1, last q=0: the first chunk's q=1 stands, OK is dropped.
        assert_eq!(
            replies_to(chunked_transmit(5, 1, 0, 16)),
            Vec::<String>::new()
        );
        // first q=0, last q=1: the last chunk's q=1 replaces it.
        assert_eq!(
            replies_to(chunked_transmit(5, 0, 1, 16)),
            Vec::<String>::new()
        );
        // first q=0, last q=0: verbose.
        assert_eq!(replies_to(chunked_transmit(5, 0, 0, 16)).len(), 1);
    }

    #[test]
    fn chunked_error_is_dropped_only_when_the_governing_quiet_is_two() {
        let error = vec![apc("i=5,p=3;ENODATA:insufficient image data")];
        // 8 bytes where a 2x2 RGBA image needs 16.
        assert_eq!(replies_to(chunked_transmit(5, 0, 0, 8)), error);
        // first q=0, last q=2: silent.
        assert_eq!(
            replies_to(chunked_transmit(5, 0, 2, 8)),
            Vec::<String>::new()
        );
        // first q=2, last q=1: the last chunk's q=1 replaces it, so the error
        // is sent.
        assert_eq!(replies_to(chunked_transmit(5, 2, 1, 8)), error);
        // first q=2, last q=0: q=2 stands.
        assert_eq!(
            replies_to(chunked_transmit(5, 2, 0, 8)),
            Vec::<String>::new()
        );
    }

    #[test]
    fn chunk_overflow_reply_obeys_the_governing_quiet() {
        // Overflow on the final chunk: its q counts when non-zero.
        let (mut handler, rx) = kitty_handler();
        let mut first = kitty_chunk_first(450, vec![0; 8]);
        first.control.quiet = 0;
        handler.handle_kitty_graphics(first);
        shrink_kitty_limits(&mut handler);
        let mut last = kitty_chunk_next(More::No, vec![0; 8]);
        last.control.quiet = 2;
        handler.handle_kitty_graphics(last);
        assert_eq!(drain_pty_text(&rx), Vec::<String>::new());

        // Overflow on an intermediate chunk: only the first chunk's q counts,
        // whatever the overflowing chunk carries.
        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_chunk_first(451, vec![0; 8]));
        shrink_kitty_limits(&mut handler);
        let mut middle = kitty_chunk_next(More::Yes, vec![0; 8]);
        middle.control.quiet = 2;
        handler.handle_kitty_graphics(middle);
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(451)]);

        // First chunk q=2: silent.
        let (mut handler, rx) = kitty_handler();
        let mut first = kitty_chunk_first(452, vec![0; 8]);
        first.control.quiet = 2;
        handler.handle_kitty_graphics(first);
        shrink_kitty_limits(&mut handler);
        handler.handle_kitty_graphics(kitty_chunk_next(More::Yes, vec![0; 8]));
        assert_eq!(drain_pty_text(&rx), Vec::<String>::new());
    }

    #[test]
    fn chunk_overflow_of_an_idless_transfer_is_silent() {
        let (mut handler, rx) = kitty_handler();
        let mut first = kitty_chunk_first(1, vec![0; 8]);
        first.control.image_id = None;
        handler.handle_kitty_graphics(first);
        shrink_kitty_limits(&mut handler);
        handler.handle_kitty_graphics(kitty_chunk_next(More::Yes, vec![0; 8]));
        assert!(kitty_discarding(&handler));
        assert_eq!(drain_pty_text(&rx), Vec::<String>::new());
    }

    /// Both ways a chunked transfer of `action` for the image named by `id`
    /// and `number`, which also sent placement id 3, can overflow a cap at the
    /// handler: on its first chunk and on a later one. Returns what was
    /// written to the PTY at each.
    fn chunk_overflow_replies(
        action: KittyAction,
        id: Option<u32>,
        number: Option<u32>,
    ) -> [Vec<String>; 2] {
        let start = || {
            let mut first = kitty_chunk_first(1, vec![0; 8]);
            first.control.action = Some(action);
            first.control.image_id = id;
            first.control.image_number = number;
            first.control.placement_id = Some(3);
            first
        };

        let (mut handler, rx) = kitty_handler();
        let mut first_overflows = start();
        first_overflows.payload = vec![0; crate::ansi_components::apc::MAX_APC_BYTES + 1];
        handler.handle_kitty_graphics(first_overflows);
        let on_first = drain_pty_text(&rx);

        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(start());
        shrink_kitty_limits(&mut handler);
        handler.handle_kitty_graphics(kitty_chunk_next(More::Yes, vec![0; 8]));
        let on_later = drain_pty_text(&rx);

        [on_first, on_later]
    }

    #[test]
    fn chunk_overflow_of_a_query_echoes_only_the_image_id() {
        let [on_first, on_later] = chunk_overflow_replies(KittyAction::Query, Some(5), None);
        assert_eq!(on_first, vec![chunk_overflow_reply(5)]);
        assert_eq!(on_later, vec![chunk_overflow_reply(5)]);
    }

    #[test]
    fn chunk_overflow_of_a_query_with_only_an_image_number_is_silent() {
        let [on_first, on_later] = chunk_overflow_replies(KittyAction::Query, None, Some(5));
        assert_eq!(on_first, Vec::<String>::new());
        assert_eq!(on_later, Vec::<String>::new());
    }

    #[test]
    fn chunk_overflow_of_a_transmit_echoes_every_id() {
        let expected = vec!["\x1b_Gi=5,p=3;EFBIG:chunked transfer exceeds the size limit\x1b\\"];
        let [on_first, on_later] = chunk_overflow_replies(KittyAction::Transmit, Some(5), None);
        assert_eq!(on_first, expected);
        assert_eq!(on_later, expected);
    }

    #[test]
    fn a_chunked_retransmit_frees_the_stored_image_even_if_its_first_chunk_overflows() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_actionless_transmit(700, More::No));
        assert!(handler.buffer().image_store().get(700).is_some());

        handler.handle_kitty_graphics(kitty_overflowing_first_chunk(KittyAction::Transmit, 700));
        assert!(handler.buffer().image_store().get(700).is_none());
    }

    #[test]
    fn a_chunked_query_whose_first_chunk_overflows_keeps_the_stored_image() {
        let (mut handler, _rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_actionless_transmit(701, More::No));

        handler.handle_kitty_graphics(kitty_overflowing_first_chunk(KittyAction::Query, 701));
        assert!(handler.buffer().image_store().get(701).is_some());
    }

    // -- error codes ---------------------------------------------------------

    #[test]
    fn raw_data_too_short_is_enodata_and_too_long_is_efbig() {
        let transmit = |format, width, height, len| {
            let mut cmd = kitty_rgba_2x2_cmd(KittyAction::Transmit);
            cmd.control.format = Some(format);
            cmd.control.src_width = Some(width);
            cmd.control.src_height = Some(height);
            cmd.payload = vec![0; len];
            replies_to(vec![cmd])
        };
        let short = vec![apc("i=42;ENODATA:insufficient image data")];
        let long = vec![apc("i=42;EFBIG:too much image data")];

        assert_eq!(transmit(KittyFormat::Rgba, 2, 2, 15), short);
        assert_eq!(transmit(KittyFormat::Rgba, 2, 2, 17), long);
        assert_eq!(transmit(KittyFormat::Rgb, 2, 2, 11), short);
        assert_eq!(transmit(KittyFormat::Rgb, 2, 2, 13), long);
        assert_eq!(transmit(KittyFormat::Rgba, 2, 2, 16), vec![apc("i=42;OK")]);
    }

    #[test]
    fn a_bad_png_is_ebadpng_when_direct_and_ebadf_through_a_host_medium() {
        let mut direct = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        direct.control.format = Some(KittyFormat::Png);
        direct.payload = b"definitely not a PNG".to_vec();
        assert_eq!(
            replies_to(vec![direct]),
            vec![apc("i=42;EBADPNG:PNG decode failed")]
        );

        let (mut handler, rx) = kitty_handler_allowing_files();
        let path = write_unique_bytes("freminal_not_a_png_", b"definitely not a PNG");
        let mut via_file = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        via_file.control.format = Some(KittyFormat::Png);
        via_file.control.transmission = Some(KittyTransmission::File);
        via_file.payload = path.to_str().expect("utf-8").as_bytes().to_vec();
        handler.handle_kitty_graphics(via_file);
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            drain_pty_text(&rx),
            vec![apc(&format!("i=42;{KITTY_FILE_ERROR_RESPONSE}"))]
        );
    }

    // -----------------------------------------------------------------------
    // Image id allocation and re-transmission
    // -----------------------------------------------------------------------

    /// A command that numbers its image with `I=` and gives no `i=`.
    fn number_only_cmd(action: KittyAction, number: u32) -> KittyGraphicsCommand {
        let mut cmd = kitty_rgba_2x2_cmd(action);
        cmd.control.image_id = None;
        cmd.control.image_number = Some(number);
        cmd
    }

    /// Delete image `id` and free its data (`d=I`).
    fn delete_image_and_data(handler: &mut TerminalHandler, id: u32) {
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Delete),
                delete_target: Some(KittyDeleteTarget::ById),
                image_id: Some(id),
                delete_free_data: true,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });
    }

    /// Number of placements in the active screen's store of image `id`.
    fn placements_showing_image(handler: &TerminalHandler, id: u64) -> usize {
        handler
            .buffer()
            .placements()
            .iter()
            .filter(|p| p.key.image_id == id)
            .count()
    }

    /// Transmit and display a 2x2 image as client id `id` at the home cell.
    fn display_image(handler: &mut TerminalHandler, id: u32) {
        display_image_at_row(handler, id, 0);
    }

    /// Transmit and display a 2x2 image as client id `id` at column 0 of `row`.
    fn display_image_at_row(handler: &mut TerminalHandler, id: u32, row: usize) {
        handler.buffer_mut().set_cursor_pos(Some(0), Some(row));
        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd.control.image_id = Some(id);
        handler.handle_kitty_graphics(cmd);
    }

    #[test]
    fn a_number_only_transmit_takes_the_smallest_free_client_id() {
        let (mut handler, rx) = kitty_handler();
        for id in [1, 2, 4] {
            transmit_only(&mut handler, id);
        }
        let _ = drain_pty_text(&rx);

        handler.handle_kitty_graphics(number_only_cmd(KittyAction::Transmit, 7));
        assert_eq!(drain_pty_text(&rx), vec![apc("i=3,I=7;OK")]);
        assert!(handler.buffer().image_store().contains(3));
        assert_eq!(
            handler.buffer().image_store().newest_id_for_number(7),
            Some(3)
        );

        // 1..=4 are now all in use.
        handler.handle_kitty_graphics(number_only_cmd(KittyAction::Transmit, 8));
        assert_eq!(drain_pty_text(&rx), vec![apc("i=5,I=8;OK")]);
    }

    #[test]
    fn a_number_only_transmit_reuses_a_freed_id() {
        let (mut handler, rx) = kitty_handler();
        for id in [1, 2, 3] {
            transmit_only(&mut handler, id);
        }
        delete_image_and_data(&mut handler, 1);
        let _ = drain_pty_text(&rx);

        handler.handle_kitty_graphics(number_only_cmd(KittyAction::Transmit, 9));
        assert_eq!(drain_pty_text(&rx), vec![apc("i=1,I=9;OK")]);
    }

    #[test]
    fn a_number_only_transmit_never_replaces_an_existing_image() {
        let (mut handler, rx) = kitty_handler();
        display_image(&mut handler, 1);
        let before = placements_showing_image(&handler, 1);
        assert!(before > 0);
        let _ = drain_pty_text(&rx);

        handler.handle_kitty_graphics(number_only_cmd(KittyAction::TransmitAndDisplay, 5));

        assert_eq!(drain_pty_text(&rx), vec![apc("i=2,I=5;OK")]);
        assert_eq!(
            placements_showing_image(&handler, 1),
            before,
            "image 1 and its cells must be untouched by a transmit that was not given i=1"
        );
        assert!(handler.buffer().image_store().contains(2));
    }

    #[test]
    fn an_unnamed_transmit_gets_an_id_no_client_can_address() {
        use freminal_buffer::image_store::FIRST_AUTO_IMAGE_ID;

        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(idless_cmd(KittyAction::TransmitAndDisplay));
        assert_eq!(drain_pty_text(&rx), Vec::<String>::new());

        let ids: Vec<u64> = handler
            .buffer()
            .image_store()
            .iter()
            .map(|(&id, _)| id)
            .collect();
        assert_eq!(ids.len(), 1);
        assert!(ids[0] >= FIRST_AUTO_IMAGE_ID);
        let cells = placements_showing_image(&handler, ids[0]);
        assert!(cells > 0);

        // A client id transmit and a client delete leave it alone.
        display_image_at_row(&mut handler, 1, 10);
        delete_image_and_data(&mut handler, 1);
        assert_eq!(placements_showing_image(&handler, ids[0]), cells);
        assert!(handler.buffer().image_store().contains(ids[0]));
    }

    #[test]
    fn a_client_id_cannot_replace_or_delete_a_sixel_image() {
        use freminal_buffer::image_store::FIRST_AUTO_IMAGE_ID;

        let (mut handler, rx) = kitty_handler();
        handler.handle_device_control_string(b"P0;0;0q#1;2;100;0;0#1~\x1b\\");
        let sixel_id = handler
            .buffer()
            .image_store()
            .iter()
            .map(|(&id, _)| id)
            .next()
            .expect("sixel image stored");
        assert!(sixel_id >= FIRST_AUTO_IMAGE_ID);
        let cells = placements_showing_image(&handler, sixel_id);
        assert!(cells > 0);

        display_image_at_row(&mut handler, 1, 10);
        delete_image_and_data(&mut handler, 1);
        delete_image_and_data(&mut handler, u32::MAX);
        let _ = drain_pty_text(&rx);

        assert!(handler.buffer().image_store().contains(sixel_id));
        assert_eq!(placements_showing_image(&handler, sixel_id), cells);
    }

    #[test]
    fn a_retransmit_clears_the_old_image_cells_and_placements() {
        let (mut handler, rx) = kitty_handler();
        display_image(&mut handler, 5);
        register_virtual(&mut handler, 5, 3);
        let mut with_frame = handler
            .buffer()
            .image_store()
            .get(5)
            .expect("image 5 stored")
            .clone();
        with_frame.push_frame(std::sync::Arc::from(vec![0; 16]), 40);
        handler.buffer_mut().insert_image(with_frame);
        assert!(placements_showing_image(&handler, 5) > 0);
        assert!(stored_placement(&handler, 5).is_some());
        assert!(handler.buffer().virtual_placement_for(5, 3).is_some());
        let _ = drain_pty_text(&rx);

        // Store only (`a=t`) as a 1x1 image: nothing is displayed afterwards, so
        // every trace of the old image has to come from the clear.
        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        cmd.control.image_id = Some(5);
        cmd.control.src_width = Some(1);
        cmd.control.src_height = Some(1);
        cmd.payload = vec![1, 2, 3, 255];
        handler.handle_kitty_graphics(cmd);

        assert_eq!(drain_pty_text(&rx), vec![apc("i=5;OK")]);
        assert_eq!(placements_showing_image(&handler, 5), 0);
        assert!(stored_placement(&handler, 5).is_none());
        assert!(handler.buffer().virtual_placement_for(5, 3).is_none());
        let stored = handler.buffer().image_store().get(5).expect("new image");
        assert_eq!((stored.width_px, stored.height_px), (1, 1));
        assert!(stored.frames.is_empty(), "the old frames must not survive");
    }

    #[test]
    fn a_retransmit_clears_the_relative_children_of_the_old_image() {
        let (mut handler, rx) = kitty_handler();
        display_image(&mut handler, 5);
        transmit_only(&mut handler, 99);
        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(99),
            parent_image_id: Some(5),
            h_offset: Some(1),
            v_offset: Some(1),
            ..KittyControlData::default()
        }));
        let _ = drain_pty_text(&rx);
        assert!(placements_showing_image(&handler, 99) > 0);
        assert!(stored_placement(&handler, 99).is_some());

        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        cmd.control.image_id = Some(5);
        handler.handle_kitty_graphics(cmd);

        assert_eq!(placements_showing_image(&handler, 99), 0);
        assert!(stored_placement(&handler, 99).is_none());
        assert!(
            !handler.buffer().image_store().contains(99),
            "the child's last placement went through the cascade: its image is freed"
        );
    }

    #[test]
    fn a_failed_retransmit_leaves_the_id_gone() {
        let (mut handler, rx) = kitty_handler();
        display_image(&mut handler, 5);
        assert!(placements_showing_image(&handler, 5) > 0);
        let _ = drain_pty_text(&rx);

        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::TransmitAndDisplay);
        cmd.control.image_id = Some(5);
        cmd.payload = vec![0; 15];
        handler.handle_kitty_graphics(cmd);

        assert_eq!(
            drain_pty_text(&rx),
            vec![apc("i=5;ENODATA:insufficient image data")]
        );
        assert!(!handler.buffer().image_store().contains(5));
        assert_eq!(placements_showing_image(&handler, 5), 0);
        assert!(stored_placement(&handler, 5).is_none());
    }

    #[test]
    fn a_first_transmit_of_an_id_does_not_touch_other_images() {
        let (mut handler, rx) = kitty_handler();
        display_image(&mut handler, 6);
        let cells = placements_showing_image(&handler, 6);
        let _ = drain_pty_text(&rx);

        transmit_only(&mut handler, 5);
        assert_eq!(drain_pty_text(&rx), vec![apc("i=5;OK")]);
        assert_eq!(placements_showing_image(&handler, 6), cells);
    }

    #[test]
    fn a_chunked_retransmit_frees_the_old_image_at_its_first_chunk_and_stores_the_new_at_the_last()
    {
        let (mut handler, rx) = kitty_handler();
        display_image(&mut handler, 5);
        assert!(placements_showing_image(&handler, 5) > 0);
        let _ = drain_pty_text(&rx);

        let mut first = kitty_rgba_2x2_cmd(KittyAction::Transmit);
        first.control.image_id = Some(5);
        first.control.more_data = true;
        first.payload = vec![255; 8];
        handler.handle_kitty_graphics(first);
        assert_eq!(
            placements_showing_image(&handler, 5),
            0,
            "the old placements go when the new data starts to arrive"
        );
        assert!(!handler.buffer().image_store().contains(5));
        assert_eq!(drain_pty_text(&rx), Vec::<String>::new());

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData::default(),
            payload: vec![255; 8],
        });
        assert_eq!(drain_pty_text(&rx), vec![apc("i=5;OK")]);
        assert_eq!(placements_showing_image(&handler, 5), 0);
        assert!(
            handler.buffer().image_store().contains(5),
            "the final chunk's own replace step must not free the new image"
        );
    }

    #[test]
    fn a_query_does_not_replace_a_stored_image() {
        let (mut handler, rx) = kitty_handler();
        display_image(&mut handler, 5);
        let cells = placements_showing_image(&handler, 5);
        let _ = drain_pty_text(&rx);

        let mut cmd = kitty_rgba_2x2_cmd(KittyAction::Query);
        cmd.control.image_id = Some(5);
        handler.handle_kitty_graphics(cmd);

        assert_eq!(placements_showing_image(&handler, 5), cells);
        assert!(handler.buffer().image_store().contains(5));
    }

    // ------------------------------------------------------------------
    // Transmission limits: dimensions, `S=` / `O=`, inflation, PNG, shm names
    // ------------------------------------------------------------------

    /// Send `payload` as a direct transmission of image `id` and return the
    /// handler with the one PTY reply the command produced.
    fn transmit_direct(control: KittyControlData, payload: Vec<u8>) -> (TerminalHandler, String) {
        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(KittyGraphicsCommand { control, payload });
        let reply = sole_reply(&rx);
        (handler, reply)
    }

    /// Control data for a transmit-and-display of image 31 in `format`.
    fn limit_control(format: KittyFormat) -> KittyControlData {
        KittyControlData {
            action: Some(KittyAction::TransmitAndDisplay),
            format: Some(format),
            image_id: Some(31),
            ..KittyControlData::default()
        }
    }

    /// A PNG of `width` x `height` all-zero RGBA pixels (a few hundred bytes
    /// for any size, because the pixel data compresses to almost nothing).
    fn blank_png(width: u32, height: u32) -> Vec<u8> {
        use image::ImageEncoder;

        let pixels =
            vec![0u8; usize::try_from(width).unwrap() * usize::try_from(height).unwrap() * 4];
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&pixels, width, height, image::ExtendedColorType::Rgba8)
            .unwrap();
        png
    }

    #[test]
    fn raw_image_dimension_at_the_limit_is_accepted() {
        let width = MAX_KITTY_IMAGE_DIMENSION;
        let mut control = limit_control(KittyFormat::Rgba);
        control.src_width = Some(width);
        control.src_height = Some(1);
        let payload = vec![7u8; usize::try_from(width).unwrap() * 4];

        let (handler, reply) = transmit_direct(control, payload);

        assert_eq!(reply, "\x1b_Gi=31;OK\x1b\\");
        assert_eq!(
            handler.buffer().image_store().get(31).unwrap().width_px,
            width
        );
    }

    #[test]
    fn raw_image_dimension_past_the_limit_is_einval() {
        for format in [KittyFormat::Rgba, KittyFormat::Rgb] {
            for (width, height) in [
                (MAX_KITTY_IMAGE_DIMENSION + 1, 1),
                (1, MAX_KITTY_IMAGE_DIMENSION + 1),
            ] {
                let mut control = limit_control(format);
                control.src_width = Some(width);
                control.src_height = Some(height);

                let (handler, reply) = transmit_direct(control, vec![0u8; 4]);

                assert_eq!(
                    reply, "\x1b_Gi=31;EINVAL:image dimensions too large\x1b\\",
                    "{format:?} {width}x{height}"
                );
                assert!(handler.buffer().image_store().get(31).is_none());
            }
        }
    }

    #[test]
    fn raw_dimension_over_the_limit_on_a_host_medium_is_the_uniform_reply() {
        let (mut handler, rx) = kitty_handler_allowing_files();
        let mut control = limit_control(KittyFormat::Rgba);
        control.transmission = Some(KittyTransmission::File);
        control.src_width = Some(MAX_KITTY_IMAGE_DIMENSION + 1);
        control.src_height = Some(1);
        let missing = std::env::temp_dir().join("freminal_limit_missing_file.raw");

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control,
            payload: missing.to_str().unwrap().as_bytes().to_vec(),
        });

        assert_file_refused(&handler, &rx, 31);
    }

    #[test]
    fn animation_frame_dimension_past_the_limit_is_einval_for_raw_and_png() {
        for format in [KittyFormat::Rgba, KittyFormat::Png] {
            let (mut handler, rx) = kitty_handler();
            handler.handle_kitty_graphics(kitty_rgba_2x2_cmd(KittyAction::Transmit));
            let _ = drain_pty_text(&rx);

            let mut control = limit_control(format);
            control.action = Some(KittyAction::AnimationFrame);
            control.image_id = Some(42);
            control.src_width = Some(MAX_KITTY_IMAGE_DIMENSION + 1);
            control.src_height = Some(1);
            handler.handle_kitty_graphics(KittyGraphicsCommand {
                control,
                payload: vec![0u8; 8],
            });

            assert_eq!(
                sole_reply(&rx),
                "\x1b_Gi=42;EINVAL:image dimensions too large\x1b\\",
                "{format:?}"
            );
        }
    }

    #[test]
    fn png_width_and_height_at_the_limit_decode() {
        for (width, height) in [
            (MAX_KITTY_IMAGE_DIMENSION, 1),
            (1, MAX_KITTY_IMAGE_DIMENSION),
        ] {
            let decoded = decode_png_limited(&blank_png(width, height)).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (width, height));
        }
    }

    #[test]
    fn png_width_or_height_past_the_limit_is_refused_before_decoding() {
        for (width, height) in [
            (MAX_KITTY_IMAGE_DIMENSION + 1, 1),
            (1, MAX_KITTY_IMAGE_DIMENSION + 1),
        ] {
            let png = blank_png(width, height);
            assert!(matches!(
                decode_png_limited(&png),
                Err(super::KittyPngError::OverLimit(_))
            ));

            let (handler, reply) = transmit_direct(limit_control(KittyFormat::Png), png);
            assert_eq!(
                reply, "\x1b_Gi=31;ENOMEM:image too large to decode\x1b\\",
                "{width}x{height}"
            );
            assert!(handler.buffer().image_store().get(31).is_none());
        }
    }

    #[test]
    fn png_past_the_limit_from_a_file_is_the_uniform_reply() {
        let path = write_unique_bytes(
            "freminal_limit_png_",
            &blank_png(MAX_KITTY_IMAGE_DIMENSION + 1, 1),
        );
        let (mut handler, rx) = kitty_handler_allowing_files();

        transmit_kitty_file(
            &mut handler,
            KittyTransmission::File,
            31,
            path.to_str().unwrap().as_bytes().to_vec(),
        );
        let _ = std::fs::remove_file(&path);

        assert_file_refused(&handler, &rx, 31);
    }

    /// A 1x1 GIF, which the `image` crate can decode when asked to sniff.
    const TINY_GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";

    /// A 2x2 JPEG.
    fn tiny_jpeg() -> Vec<u8> {
        let img = image::RgbImage::from_pixel(2, 2, image::Rgb([200, 30, 30]));
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut out)
            .encode_image(&img)
            .unwrap();
        out
    }

    #[test]
    fn a_non_png_payload_sent_as_png_is_refused() {
        for payload in [tiny_jpeg(), TINY_GIF.to_vec()] {
            assert!(
                image::load_from_memory(&payload).is_ok(),
                "precondition: a sniffing decoder would accept this payload"
            );
            assert!(matches!(
                decode_png_limited(&payload),
                Err(super::KittyPngError::Malformed(_))
            ));

            let (handler, reply) = transmit_direct(limit_control(KittyFormat::Png), payload);
            assert_eq!(reply, "\x1b_Gi=31;EBADPNG:PNG decode failed\x1b\\");
            assert!(handler.buffer().image_store().get(31).is_none());
        }
    }

    #[test]
    fn a_non_png_file_sent_as_png_is_the_uniform_reply() {
        let path = write_unique_bytes("freminal_limit_jpeg_", &tiny_jpeg());
        let (mut handler, rx) = kitty_handler_allowing_files();

        transmit_kitty_file(
            &mut handler,
            KittyTransmission::File,
            31,
            path.to_str().unwrap().as_bytes().to_vec(),
        );
        let _ = std::fs::remove_file(&path);

        assert_file_refused(&handler, &rx, 31);
    }

    #[test]
    fn raw_inflation_stops_at_the_pixel_byte_count() {
        use freminal_common::buffer_states::kitty_graphics::KittyCompression;

        // 8 x 8 RGBA is 256 bytes.
        let mut control = limit_control(KittyFormat::Rgba);
        control.compression = Some(KittyCompression::Zlib);
        control.src_width = Some(8);
        control.src_height = Some(8);

        let (handler, reply) = transmit_direct(control.clone(), zlib_compress(&[1u8; 256]));
        assert_eq!(reply, "\x1b_Gi=31;OK\x1b\\", "exactly the size inflates");
        assert!(handler.buffer().image_store().get(31).is_some());

        let (handler, reply) = transmit_direct(control.clone(), zlib_compress(&[1u8; 257]));
        assert_eq!(
            reply, "\x1b_Gi=31;EINVAL:zlib decompression failed\x1b\\",
            "one byte past the size is refused"
        );
        assert!(handler.buffer().image_store().get(31).is_none());

        let (_, reply) = transmit_direct(control, zlib_compress(&[1u8; 255]));
        assert_eq!(
            reply, "\x1b_Gi=31;ENODATA:insufficient image data\x1b\\",
            "a short result is the existing length error"
        );
    }

    #[test]
    fn png_inflation_stops_at_s_and_otherwise_at_the_transfer_cap() {
        use freminal_common::buffer_states::kitty_graphics::KittyCompression;

        let png = blank_png(4, 4);
        let compressed = zlib_compress(&png);
        let mut control = limit_control(KittyFormat::Png);
        control.compression = Some(KittyCompression::Zlib);

        control.data_size = Some(u32::try_from(png.len()).unwrap());
        let (_, reply) = transmit_direct(control.clone(), compressed.clone());
        assert_eq!(
            reply, "\x1b_Gi=31;OK\x1b\\",
            "S equal to the PNG size inflates"
        );

        control.data_size = Some(u32::try_from(png.len()).unwrap() - 1);
        let (handler, reply) = transmit_direct(control.clone(), compressed.clone());
        assert_eq!(
            reply, "\x1b_Gi=31;EINVAL:zlib decompression failed\x1b\\",
            "S one byte short of the PNG size is refused"
        );
        assert!(handler.buffer().image_store().get(31).is_none());

        control.data_size = None;
        let (_, reply) = transmit_direct(control, compressed);
        assert_eq!(
            reply, "\x1b_Gi=31;OK\x1b\\",
            "no S falls back to the transfer cap"
        );
    }

    #[test]
    fn png_payload_limits_cap_inflation_by_s_or_the_transfer_cap() {
        assert_eq!(PayloadLimits::png(Some(100)).max_decompressed, 100);
        assert_eq!(
            PayloadLimits::png(None).max_decompressed,
            super::MAX_KITTY_DATA_BYTES
        );
        assert_eq!(
            PayloadLimits::png(Some(0)).max_decompressed,
            super::MAX_KITTY_DATA_BYTES
        );
        assert_eq!(
            PayloadLimits::raw(96),
            PayloadLimits {
                raw_len: Some(96),
                max_decompressed: 96,
            }
        );
    }

    /// Open `bytes` as a file positioned at the start, for window reads.
    fn window_file(bytes: &[u8]) -> (std::path::PathBuf, std::fs::File) {
        let path = write_unique_bytes("freminal_window_", bytes);
        let file = std::fs::File::open(&path).unwrap();
        (path, file)
    }

    #[test]
    fn file_window_reads_from_the_offset_for_s_bytes() {
        let (path, file) = window_file(b"0123456789");
        let data = read_file_window(
            file,
            FileWindow {
                offset: 2,
                length: Some(5),
                format_cap: None,
            },
        );
        let _ = std::fs::remove_file(&path);
        assert_eq!(data.unwrap(), b"23456");
    }

    #[test]
    fn file_window_without_s_reads_to_the_end_of_the_file() {
        let (path, file) = window_file(b"0123456789");
        let data = read_file_window(
            file,
            FileWindow {
                offset: 7,
                length: None,
                format_cap: None,
            },
        );
        let _ = std::fs::remove_file(&path);
        assert_eq!(data.unwrap(), b"789");
    }

    #[test]
    fn file_window_exactly_to_the_end_is_accepted_and_one_more_is_a_short_read() {
        let (path, file) = window_file(b"0123456789");
        let exact = read_file_window(
            file,
            FileWindow {
                offset: 4,
                length: Some(6),
                format_cap: None,
            },
        );
        assert_eq!(exact.unwrap(), b"456789");

        let file = std::fs::File::open(&path).unwrap();
        let past = read_file_window(
            file,
            FileWindow {
                offset: 4,
                length: Some(7),
                format_cap: None,
            },
        );
        let _ = std::fs::remove_file(&path);
        assert!(matches!(past, Err(KittyFileError::ShortRead)));
    }

    #[test]
    fn file_window_offset_at_or_past_the_end_is_a_short_read() {
        let (path, _) = window_file(b"0123456789");
        for offset in [10, 11, u64::from(u32::MAX)] {
            for length in [None, Some(1)] {
                let file = std::fs::File::open(&path).unwrap();
                let result = read_file_window(
                    file,
                    FileWindow {
                        offset,
                        length,
                        format_cap: None,
                    },
                );
                assert!(
                    matches!(result, Err(KittyFileError::ShortRead)),
                    "offset {offset}, length {length:?}"
                );
            }
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn file_window_huge_s_does_not_allocate_and_is_a_short_read() {
        let (path, file) = window_file(b"0123456789");
        let result = read_file_window(
            file,
            FileWindow {
                offset: 0,
                length: Some(u64::from(u32::MAX)),
                format_cap: None,
            },
        );
        let _ = std::fs::remove_file(&path);
        assert!(matches!(result, Err(KittyFileError::ShortRead)));
    }

    #[test]
    fn file_window_format_cap_reads_that_far_and_no_further() {
        let (path, _) = window_file(b"0123456789");
        let read =
            |window: FileWindow| read_file_window(std::fs::File::open(&path).unwrap(), window);

        // A longer file is truncated to the cap, not refused.
        assert_eq!(
            read(FileWindow {
                offset: 0,
                length: None,
                format_cap: Some(4)
            })
            .unwrap(),
            b"0123"
        );
        // A cap equal to the file reads all of it.
        assert_eq!(
            read(FileWindow {
                offset: 0,
                length: None,
                format_cap: Some(10)
            })
            .unwrap(),
            b"0123456789"
        );
        // A shorter S wins over the cap; a longer S is cut to the cap.
        assert_eq!(
            read(FileWindow {
                offset: 0,
                length: Some(2),
                format_cap: Some(4)
            })
            .unwrap(),
            b"01"
        );
        assert_eq!(
            read(FileWindow {
                offset: 0,
                length: Some(9),
                format_cap: Some(4)
            })
            .unwrap(),
            b"0123"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// Transmit the file at `path` as raw RGBA of `width` x 1 pixels with the
    /// given `S=` / `O=`, returning the handler and the one reply.
    fn transmit_raw_file(
        path: &std::path::Path,
        width: u32,
        data_size: Option<u32>,
        data_offset: Option<u32>,
    ) -> (TerminalHandler, String) {
        let (mut handler, rx) = kitty_handler_allowing_files();
        let mut control = limit_control(KittyFormat::Rgba);
        control.transmission = Some(KittyTransmission::File);
        control.src_width = Some(width);
        control.src_height = Some(1);
        control.data_size = data_size;
        control.data_offset = data_offset;
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control,
            payload: path.to_str().unwrap().as_bytes().to_vec(),
        });
        let reply = sole_reply(&rx);
        (handler, reply)
    }

    #[test]
    fn file_transmission_honours_s_and_o() {
        // 3 junk bytes, one red pixel, then trailing junk.
        let mut bytes = vec![9u8; 3];
        bytes.extend_from_slice(&[255, 0, 0, 255]);
        bytes.extend_from_slice(&[9u8; 5]);
        let path = write_unique_bytes("freminal_limit_so_", &bytes);

        let (handler, reply) = transmit_raw_file(&path, 1, Some(4), Some(3));
        assert_eq!(reply, "\x1b_Gi=31;OK\x1b\\");
        assert_eq!(
            *handler.buffer().image_store().get(31).unwrap().pixels,
            [255, 0, 0, 255]
        );

        // Without S the read stops at the pixel byte count.
        let (handler, reply) = transmit_raw_file(&path, 1, None, Some(3));
        assert_eq!(reply, "\x1b_Gi=31;OK\x1b\\");
        assert_eq!(
            *handler.buffer().image_store().get(31).unwrap().pixels,
            [255, 0, 0, 255]
        );

        // S=0 means to the end of the file, which the pixel count then trims.
        let (_, reply) = transmit_raw_file(&path, 1, Some(0), Some(3));
        assert_eq!(reply, "\x1b_Gi=31;OK\x1b\\");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn file_transmission_short_read_and_offset_past_the_end_are_the_uniform_reply() {
        let path = write_unique_bytes("freminal_limit_short_", &[1u8; 12]);

        // S asks for more than the file holds after O.
        let (handler, reply) = transmit_raw_file(&path, 2, Some(8), Some(8));
        assert!(reply.contains("EBADF:Failed to read image file"), "{reply}");
        assert!(handler.buffer().image_store().get(31).is_none());

        // O at the end of the file.
        let (handler, reply) = transmit_raw_file(&path, 1, None, Some(12));
        assert!(reply.contains("EBADF:Failed to read image file"), "{reply}");
        assert!(handler.buffer().image_store().get(31).is_none());

        // Too little data after O for the pixel count: the collapsed length error.
        let (_, reply) = transmit_raw_file(&path, 2, None, Some(8));
        assert!(reply.contains("EBADF:Failed to read image file"), "{reply}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn shm_names_with_and_without_a_leading_slash_and_with_interior_slashes_are_accepted() {
        for name in [
            "/name",
            "name",
            "group/name",
            "/group/name",
            "a..b",
            "/.hidden",
        ] {
            assert!(shm_name_is_safe(name), "{name:?}");
        }
    }

    #[test]
    fn shm_names_that_are_empty_hold_nul_or_have_a_dotdot_component_are_rejected() {
        for name in [
            "", "/a\0b", "\0", "..", "/..", "../a", "a/../b", "/a/..", "a/..",
        ] {
            assert!(!shm_name_is_safe(name), "{name:?}");
        }
    }

    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn shm_name_limit_is_measured_after_the_leading_slash_on_linux() {
        let at_limit = "a".repeat(MAX_SHM_NAME_BYTES);
        let past_limit = "a".repeat(MAX_SHM_NAME_BYTES + 1);

        assert!(shm_name_is_safe(&at_limit));
        assert!(shm_name_is_safe(&format!("/{at_limit}")));
        assert!(!shm_name_is_safe(&past_limit));
        assert!(!shm_name_is_safe(&format!("/{past_limit}")));
    }

    #[test]
    #[cfg(any(target_os = "macos", windows))]
    fn shm_name_limit_counts_the_whole_name_on_macos_and_windows() {
        let at_limit = "a".repeat(MAX_SHM_NAME_BYTES);

        assert!(shm_name_is_safe(&at_limit));
        assert!(!shm_name_is_safe(&format!("{at_limit}a")));
        assert!(!shm_name_is_safe(&format!("/{at_limit}")));
    }

    #[test]
    fn shm_name_limit_constant_matches_the_platform() {
        #[cfg(target_os = "macos")]
        assert_eq!(MAX_SHM_NAME_BYTES, 31);
        #[cfg(windows)]
        assert_eq!(MAX_SHM_NAME_BYTES, 260);
        #[cfg(all(unix, not(target_os = "macos")))]
        assert_eq!(MAX_SHM_NAME_BYTES, 255);
    }

    #[test]
    #[cfg(unix)]
    fn shm_transmission_with_a_refused_name_is_the_uniform_reply() {
        let over_long = format!("/{}", "a".repeat(MAX_SHM_NAME_BYTES + 1));
        for name in ["a/../b".to_owned(), "..".to_owned(), over_long] {
            let (mut handler, rx) = kitty_handler_allowing_files();
            let mut control = limit_control(KittyFormat::Rgba);
            control.transmission = Some(KittyTransmission::SharedMemory);
            control.src_width = Some(1);
            control.src_height = Some(1);
            handler.handle_kitty_graphics(KittyGraphicsCommand {
                control,
                payload: name.into_bytes(),
            });

            assert_file_refused(&handler, &rx, 31);
        }
    }

    #[test]
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "openbsd"))))]
    fn shm_transmission_accepts_a_name_without_a_leading_slash() {
        let pixels = vec![0u8, 255, 0, 255];
        let slashed = create_test_shm_object(&pixels);
        let _cleanup = ShmGuard(slashed.clone());
        let unslashed = slashed.trim_start_matches('/').to_owned();

        let (mut handler, rx) = kitty_handler_allowing_files();
        let mut control = limit_control(KittyFormat::Rgba);
        control.transmission = Some(KittyTransmission::SharedMemory);
        control.src_width = Some(1);
        control.src_height = Some(1);
        control.data_size = Some(4);
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control,
            payload: unslashed.into_bytes(),
        });

        assert_eq!(sole_reply(&rx), "\x1b_Gi=31;OK\x1b\\");
        assert_eq!(
            *handler.buffer().image_store().get(31).unwrap().pixels,
            pixels
        );
    }

    // ------------------------------------------------------------------
    // Oversize kitty graphics APC dropped by the parser
    // ------------------------------------------------------------------

    /// First chunk (`m=1`) of a 2x2 RGB transmit as image 7, with `quiet`.
    fn wire_chunk_one(quiet: u8) -> Vec<u8> {
        format!("\x1b_Ga=t,f=24,s=2,v=2,i=7,m=1,q={quiet};AAAAAAAA\x1b\\").into_bytes()
    }

    /// A chunk over the APC cap, as it arrives on the wire.
    fn wire_oversize_chunk(more: More) -> Vec<u8> {
        let m = u8::from(matches!(more, More::Yes));
        let mut bytes = format!("\x1b_Gm={m};").into_bytes();
        bytes.extend(std::iter::repeat_n(
            b'A',
            crate::ansi_components::apc::MAX_APC_BYTES + 16,
        ));
        bytes.extend_from_slice(b"\x1b\\");
        bytes
    }

    /// The final chunk (`m=0`) of the transfer started by [`wire_chunk_one`].
    fn wire_final_chunk() -> Vec<u8> {
        b"\x1b_Gm=0;AAAA\x1b\\".to_vec()
    }

    /// A complete single-chunk 1x1 RGB transmit as image 8.
    fn wire_valid_transmit() -> Vec<u8> {
        b"\x1b_Ga=t,f=24,s=1,v=1,i=8;AAAA\x1b\\".to_vec()
    }

    /// Run `bytes` through the real parser and the handler, as a PTY read does.
    fn feed_wire(
        handler: &mut TerminalHandler,
        parser: &mut crate::ansi::FreminalAnsiParser,
        bytes: &[u8],
    ) {
        let outputs = parser.push(bytes);
        handler.process_outputs(&outputs);
    }

    #[test]
    fn dropped_chunk_mid_transfer_replies_efbig_once_and_swallows_the_tail() {
        let (mut handler, rx) = kitty_handler();
        let mut parser = crate::ansi::FreminalAnsiParser::new();

        feed_wire(&mut handler, &mut parser, &wire_chunk_one(0));
        assert!(kitty_receiving(&handler));
        assert!(rx.try_recv().is_err(), "a first chunk is not answered");

        feed_wire(&mut handler, &mut parser, &wire_oversize_chunk(More::Yes));
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(7)]);
        assert!(kitty_discarding(&handler));

        feed_wire(&mut handler, &mut parser, &wire_final_chunk());
        assert!(kitty_idle(&handler));
        assert!(rx.try_recv().is_err(), "the tail is swallowed silently");
        assert!(handler.buffer().image_store().get(7).is_none());
        assert!(!has_any_placement(&handler));

        feed_wire(&mut handler, &mut parser, &wire_valid_transmit());
        assert_eq!(drain_pty_text(&rx), vec!["\x1b_Gi=8;OK\x1b\\".to_string()]);
        assert!(handler.buffer().image_store().get(8).is_some());
    }

    #[test]
    fn dropped_chunk_mid_transfer_is_silent_under_the_first_chunks_q2() {
        let (mut handler, rx) = kitty_handler();
        let mut parser = crate::ansi::FreminalAnsiParser::new();

        feed_wire(&mut handler, &mut parser, &wire_chunk_one(2));
        feed_wire(&mut handler, &mut parser, &wire_oversize_chunk(More::Yes));
        assert!(kitty_discarding(&handler));
        feed_wire(&mut handler, &mut parser, &wire_final_chunk());

        assert!(kitty_idle(&handler));
        assert!(rx.try_recv().is_err(), "q=2 silences the EFBIG reply");
        assert!(handler.buffer().image_store().get(7).is_none());

        feed_wire(&mut handler, &mut parser, &wire_valid_transmit());
        assert!(handler.buffer().image_store().get(8).is_some());
    }

    #[test]
    fn dropped_final_chunk_ends_the_discard_at_the_next_command() {
        let (mut handler, rx) = kitty_handler();
        let mut parser = crate::ansi::FreminalAnsiParser::new();

        feed_wire(&mut handler, &mut parser, &wire_chunk_one(0));
        // The dropped chunk was the final one, but that cannot be known.
        feed_wire(&mut handler, &mut parser, &wire_oversize_chunk(More::No));
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(7)]);
        assert!(kitty_discarding(&handler));

        // A new command is not a continuation chunk: it ends the discard.
        feed_wire(&mut handler, &mut parser, &wire_valid_transmit());
        assert!(kitty_idle(&handler));
        assert!(handler.buffer().image_store().get(8).is_some());
    }

    #[test]
    fn dropped_kitty_command_while_idle_changes_nothing_and_replies_nothing() {
        let (mut handler, rx) = kitty_handler();
        let mut parser = crate::ansi::FreminalAnsiParser::new();

        feed_wire(&mut handler, &mut parser, &wire_oversize_chunk(More::Yes));

        assert!(kitty_idle(&handler));
        assert!(rx.try_recv().is_err());
        assert!(!has_any_placement(&handler));
    }

    #[test]
    fn dropped_kitty_command_while_discarding_keeps_discarding_silently() {
        let (mut handler, rx) = kitty_handler();
        kitty_start_discarding(&mut handler, 530);
        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(530)]);
        let mut parser = crate::ansi::FreminalAnsiParser::new();

        feed_wire(&mut handler, &mut parser, &wire_oversize_chunk(More::Yes));

        assert!(kitty_discarding(&handler));
        assert_eq!(
            kitty_discarded_action(&handler),
            Some(KittyAction::TransmitAndDisplay)
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn dropped_animation_frame_chunk_keeps_the_transfers_action_while_discarding() {
        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_chunk_first(540, vec![0; 8]));
        kitty_receiving_mut(&mut handler).control.action = Some(KittyAction::AnimationFrame);

        handler.process_outputs(&[
            freminal_common::buffer_states::terminal_output::TerminalOutput::KittyGraphicsDropped,
        ]);

        assert_eq!(drain_pty_text(&rx), vec![chunk_overflow_reply(540)]);
        assert_eq!(
            kitty_discarded_action(&handler),
            Some(KittyAction::AnimationFrame)
        );
    }

    // -----------------------------------------------------------------------
    // Indexed colour formats (f=8, f=16)
    // -----------------------------------------------------------------------

    /// Control data for a transmit-and-display of image 31 in the indexed
    /// `format`, `width` x `height` pixels.
    fn indexed_control(format: KittyFormat, width: u32, height: u32) -> KittyControlData {
        KittyControlData {
            src_width: Some(width),
            src_height: Some(height),
            ..limit_control(format)
        }
    }

    /// The `OK` reply for image 31.
    const REPLY_OK_31: &str = "\x1b_Gi=31;OK\x1b\\";

    #[test]
    fn indexed8_keeps_the_indices_and_records_the_format() {
        let payload = vec![0, 1, 2, 255];
        let (handler, reply) = transmit_direct(
            indexed_control(KittyFormat::Indexed8, 2, 2),
            payload.clone(),
        );

        assert_eq!(reply, REPLY_OK_31);
        let stored = handler.buffer().image_store().get(31).unwrap();
        assert_eq!(stored.pixel_format, ImagePixelFormat::Indexed8);
        assert_eq!(*stored.pixels, payload, "indices are stored as sent");
        assert_eq!((stored.width_px, stored.height_px), (2, 2));
        assert!(has_any_placement(&handler));
    }

    #[test]
    fn indexed16_keeps_index_and_alpha_bytes_and_records_the_format() {
        let payload = vec![3, 128, 255, 0];
        let (handler, reply) = transmit_direct(
            indexed_control(KittyFormat::IndexedAlpha16, 2, 1),
            payload.clone(),
        );

        assert_eq!(reply, REPLY_OK_31);
        let stored = handler.buffer().image_store().get(31).unwrap();
        assert_eq!(stored.pixel_format, ImagePixelFormat::IndexedAlpha16);
        assert_eq!(*stored.pixels, payload);
    }

    #[test]
    fn indexed_stored_bytes_are_one_or_two_per_pixel() {
        for (format, bytes_per_pixel) in [
            (KittyFormat::Indexed8, 1),
            (KittyFormat::IndexedAlpha16, 2),
            (KittyFormat::Rgba, 4),
        ] {
            let (handler, reply) = transmit_direct(
                indexed_control(format, 4, 4),
                vec![9u8; 16 * bytes_per_pixel],
            );
            assert_eq!(reply, REPLY_OK_31, "{format:?}");
            let stored = handler.buffer().image_store().get(31).unwrap();
            assert_eq!(stored.pixels.len(), 16 * bytes_per_pixel, "{format:?}");
            assert_eq!(stored.frame_byte_len(), stored.pixels.len(), "{format:?}");
        }
    }

    #[test]
    fn indexed_data_must_be_exactly_width_times_height_times_bytes_per_pixel() {
        for (format, bytes_per_pixel) in [
            (KittyFormat::Indexed8, 1usize),
            (KittyFormat::IndexedAlpha16, 2),
        ] {
            let exact = 3 * 2 * bytes_per_pixel;

            let (handler, reply) =
                transmit_direct(indexed_control(format, 3, 2), vec![1u8; exact - 1]);
            assert_eq!(
                reply, "\x1b_Gi=31;ENODATA:insufficient image data\x1b\\",
                "{format:?} one byte short"
            );
            assert!(handler.buffer().image_store().get(31).is_none());

            let (handler, reply) =
                transmit_direct(indexed_control(format, 3, 2), vec![1u8; exact + 1]);
            assert_eq!(
                reply, "\x1b_Gi=31;EFBIG:too much image data\x1b\\",
                "{format:?} one byte long"
            );
            assert!(handler.buffer().image_store().get(31).is_none());

            let (handler, reply) = transmit_direct(indexed_control(format, 3, 2), vec![1u8; exact]);
            assert_eq!(reply, REPLY_OK_31, "{format:?} exact");
            assert!(handler.buffer().image_store().get(31).is_some());
        }
    }

    #[test]
    fn indexed_formats_require_width_and_height() {
        for format in [KittyFormat::Indexed8, KittyFormat::IndexedAlpha16] {
            let mut control = indexed_control(format, 2, 2);
            control.src_width = None;
            let (handler, reply) = transmit_direct(control, vec![0u8; 8]);
            assert_eq!(
                reply, "\x1b_Gi=31;EINVAL:missing width (s)\x1b\\",
                "{format:?}"
            );
            assert!(handler.buffer().image_store().get(31).is_none());

            let mut control = indexed_control(format, 2, 2);
            control.src_height = None;
            let (handler, reply) = transmit_direct(control, vec![0u8; 8]);
            assert_eq!(
                reply, "\x1b_Gi=31;EINVAL:missing height (v)\x1b\\",
                "{format:?}"
            );
            assert!(handler.buffer().image_store().get(31).is_none());
        }
    }

    #[test]
    fn indexed_dimension_limit_is_enforced_at_and_past_the_cap() {
        for (format, bytes_per_pixel) in [
            (KittyFormat::Indexed8, 1usize),
            (KittyFormat::IndexedAlpha16, 2),
        ] {
            let width = MAX_KITTY_IMAGE_DIMENSION;
            let (handler, reply) = transmit_direct(
                indexed_control(format, width, 1),
                vec![0u8; usize::try_from(width).unwrap() * bytes_per_pixel],
            );
            assert_eq!(reply, REPLY_OK_31, "{format:?} at the limit");
            assert!(handler.buffer().image_store().get(31).is_some());

            for (w, h) in [
                (MAX_KITTY_IMAGE_DIMENSION + 1, 1),
                (1, MAX_KITTY_IMAGE_DIMENSION + 1),
            ] {
                let (handler, reply) = transmit_direct(indexed_control(format, w, h), vec![0u8; 4]);
                assert_eq!(
                    reply, "\x1b_Gi=31;EINVAL:image dimensions too large\x1b\\",
                    "{format:?} {w}x{h}"
                );
                assert!(handler.buffer().image_store().get(31).is_none());
            }
        }
    }

    #[test]
    fn indexed_inflation_stops_at_width_times_height_times_bytes_per_pixel() {
        use freminal_common::buffer_states::kitty_graphics::KittyCompression;

        for (format, bytes_per_pixel) in [
            (KittyFormat::Indexed8, 1usize),
            (KittyFormat::IndexedAlpha16, 2),
        ] {
            let exact = 8 * 8 * bytes_per_pixel;
            let mut control = indexed_control(format, 8, 8);
            control.compression = Some(KittyCompression::Zlib);

            let (handler, reply) =
                transmit_direct(control.clone(), zlib_compress(&vec![1u8; exact]));
            assert_eq!(reply, REPLY_OK_31, "{format:?} exactly the size");
            assert_eq!(
                handler.buffer().image_store().get(31).unwrap().pixel_format,
                if format == KittyFormat::Indexed8 {
                    ImagePixelFormat::Indexed8
                } else {
                    ImagePixelFormat::IndexedAlpha16
                }
            );

            let (handler, reply) =
                transmit_direct(control.clone(), zlib_compress(&vec![1u8; exact + 1]));
            assert_eq!(
                reply, "\x1b_Gi=31;EINVAL:zlib decompression failed\x1b\\",
                "{format:?} one byte past the size"
            );
            assert!(handler.buffer().image_store().get(31).is_none());

            let (_, reply) = transmit_direct(control, zlib_compress(&vec![1u8; exact - 1]));
            assert_eq!(
                reply, "\x1b_Gi=31;ENODATA:insufficient image data\x1b\\",
                "{format:?} one byte short"
            );
        }
    }

    #[test]
    fn indexed_data_is_read_from_a_file_when_the_policy_allows_it() {
        let (mut handler, rx) = kitty_handler_allowing_files();
        let indices = [4u8, 5, 6, 7];
        let path = write_unique_bytes("freminal_indexed_", &indices);

        let mut control = indexed_control(KittyFormat::Indexed8, 2, 2);
        control.transmission = Some(KittyTransmission::File);
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control,
            payload: path.to_str().unwrap().as_bytes().to_vec(),
        });
        let _ = std::fs::remove_file(&path);

        assert_eq!(sole_reply(&rx), REPLY_OK_31);
        let stored = handler.buffer().image_store().get(31).unwrap();
        assert_eq!(stored.pixel_format, ImagePixelFormat::Indexed8);
        assert_eq!(*stored.pixels, indices);
    }

    #[test]
    fn indexed_file_shorter_than_the_pixel_data_is_the_uniform_file_error() {
        for (format, bytes) in [
            (KittyFormat::Indexed8, vec![1u8; 3]),
            (KittyFormat::IndexedAlpha16, vec![1u8; 7]),
        ] {
            let (mut handler, rx) = kitty_handler_allowing_files();
            let path = write_unique_bytes("freminal_indexed_short_", &bytes);

            let mut control = indexed_control(format, 2, 2);
            control.transmission = Some(KittyTransmission::File);
            handler.handle_kitty_graphics(KittyGraphicsCommand {
                control,
                payload: path.to_str().unwrap().as_bytes().to_vec(),
            });
            let _ = std::fs::remove_file(&path);

            assert_file_refused(&handler, &rx, 31);
        }
    }

    #[test]
    fn indexed_file_longer_than_the_pixel_data_is_read_only_that_far() {
        // A file read stops at the byte count the format fixes, as for the
        // raw colour formats; the rest of the file is never read.
        for (format, bytes_per_pixel) in [
            (KittyFormat::Indexed8, 1usize),
            (KittyFormat::IndexedAlpha16, 2),
        ] {
            let (mut handler, rx) = kitty_handler_allowing_files();
            let exact = 4 * bytes_per_pixel;
            let mut bytes = vec![2u8; exact];
            bytes.extend_from_slice(&[9, 9, 9]);
            let path = write_unique_bytes("freminal_indexed_long_", &bytes);

            let mut control = indexed_control(format, 2, 2);
            control.transmission = Some(KittyTransmission::File);
            handler.handle_kitty_graphics(KittyGraphicsCommand {
                control,
                payload: path.to_str().unwrap().as_bytes().to_vec(),
            });
            let _ = std::fs::remove_file(&path);

            assert_eq!(sole_reply(&rx), REPLY_OK_31, "{format:?}");
            let stored = handler.buffer().image_store().get(31).unwrap();
            assert_eq!(*stored.pixels, vec![2u8; exact], "{format:?}");
        }
    }

    #[test]
    fn indexed_data_is_read_from_a_marked_temp_file_and_the_file_is_consumed() {
        let (mut handler, rx) = kitty_handler_allowing_files();
        let path = write_unique_bytes("tty-graphics-protocol-indexed-", &[1, 2, 3, 4, 5, 6, 7, 8]);

        let mut control = indexed_control(KittyFormat::IndexedAlpha16, 2, 2);
        control.transmission = Some(KittyTransmission::TempFile);
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control,
            payload: path.to_str().unwrap().as_bytes().to_vec(),
        });

        assert_eq!(sole_reply(&rx), REPLY_OK_31);
        assert_eq!(
            handler.buffer().image_store().get(31).unwrap().pixel_format,
            ImagePixelFormat::IndexedAlpha16
        );
        assert!(!path.exists(), "a marked t=t file is removed after reading");
    }

    #[test]
    fn indexed_file_is_refused_when_the_policy_forbids_host_media() {
        let (mut handler, rx) = kitty_handler();
        let path = write_unique_bytes("freminal_indexed_refused_", &[1, 2, 3, 4]);

        let mut control = indexed_control(KittyFormat::Indexed8, 2, 2);
        control.transmission = Some(KittyTransmission::File);
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control,
            payload: path.to_str().unwrap().as_bytes().to_vec(),
        });
        let _ = std::fs::remove_file(&path);

        assert_file_refused(&handler, &rx, 31);
    }

    #[test]
    fn query_with_valid_indexed_data_answers_ok_and_stores_nothing() {
        for (format, payload) in [
            (KittyFormat::Indexed8, vec![0u8, 1, 2, 3]),
            (KittyFormat::IndexedAlpha16, vec![0u8, 1, 2, 3, 4, 5, 6, 7]),
        ] {
            let mut control = indexed_control(format, 2, 2);
            control.action = Some(KittyAction::Query);
            let (handler, reply) = transmit_direct(control, payload);

            assert_eq!(reply, REPLY_OK_31, "{format:?}");
            assert!(handler.buffer().image_store().is_empty(), "{format:?}");
            assert!(!has_any_placement(&handler), "{format:?}");
        }
    }

    #[test]
    fn query_with_wrongly_sized_indexed_data_answers_the_transmit_error() {
        let mut control = indexed_control(KittyFormat::Indexed8, 2, 2);
        control.action = Some(KittyAction::Query);
        let (handler, reply) = transmit_direct(control.clone(), vec![0u8; 3]);
        assert_eq!(reply, "\x1b_Gi=31;ENODATA:insufficient image data\x1b\\");
        assert!(handler.buffer().image_store().is_empty());

        let (_, reply) = transmit_direct(control, vec![0u8; 5]);
        assert_eq!(reply, "\x1b_Gi=31;EFBIG:too much image data\x1b\\");
    }

    /// Store image 31 as a 2x2 image in the indexed `format` (transmit only),
    /// and check that the one reply was `OK`.
    fn store_indexed_31(
        handler: &mut TerminalHandler,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
        format: KittyFormat,
    ) {
        let bytes_per_pixel = if format == KittyFormat::Indexed8 {
            1
        } else {
            2
        };
        let mut control = indexed_control(format, 2, 2);
        control.action = Some(KittyAction::Transmit);
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control,
            payload: vec![1u8; 4 * bytes_per_pixel],
        });
        assert_eq!(sole_reply(rx), REPLY_OK_31);
    }

    #[test]
    fn animation_frame_onto_an_indexed_image_is_einval() {
        for stored_format in [KittyFormat::Indexed8, KittyFormat::IndexedAlpha16] {
            let (mut handler, rx) = kitty_handler();
            store_indexed_31(&mut handler, &rx, stored_format);

            let mut control = limit_control(KittyFormat::Rgba);
            control.action = Some(KittyAction::AnimationFrame);
            handler.handle_kitty_graphics(KittyGraphicsCommand {
                control,
                payload: vec![0u8; 16],
            });

            assert_eq!(
                sole_reply(&rx),
                "\x1b_Gi=31;EINVAL:animation is not supported for indexed colour images\x1b\\",
                "{stored_format:?}"
            );
            let stored = handler.buffer().image_store().get(31).unwrap();
            assert!(stored.frames.is_empty(), "no frame may be added");
        }
    }

    #[test]
    fn animation_frame_carrying_indexed_data_is_einval_even_onto_an_rgba_image() {
        for frame_format in [KittyFormat::Indexed8, KittyFormat::IndexedAlpha16] {
            let (mut handler, rx) = kitty_handler();
            handler.handle_kitty_graphics(kitty_rgba_2x2_cmd(KittyAction::Transmit));
            let _ = drain_pty_text(&rx);

            let mut control = indexed_control(frame_format, 2, 2);
            control.action = Some(KittyAction::AnimationFrame);
            control.image_id = Some(42);
            handler.handle_kitty_graphics(KittyGraphicsCommand {
                control,
                payload: vec![0u8; 8],
            });

            assert_eq!(
                sole_reply(&rx),
                "\x1b_Gi=42;EINVAL:animation is not supported for indexed colour images\x1b\\",
                "{frame_format:?}"
            );
            let stored = handler.buffer().image_store().get(42).unwrap();
            assert!(stored.frames.is_empty(), "no frame may be added");
            assert_eq!(stored.pixel_format, ImagePixelFormat::Rgba8);
        }
    }

    #[test]
    fn animation_frame_for_a_missing_image_is_enoent_not_the_indexed_refusal() {
        let (mut handler, rx) = kitty_handler();
        let mut control = indexed_control(KittyFormat::Indexed8, 2, 2);
        control.action = Some(KittyAction::AnimationFrame);
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control,
            payload: vec![0u8; 4],
        });

        assert_eq!(
            sole_reply(&rx),
            "\x1b_Gi=31;ENOENT:image not found\x1b\\",
            "the lookup comes before the format refusal"
        );
    }

    #[test]
    fn compose_on_an_indexed_image_is_einval_after_the_lookup() {
        for stored_format in [KittyFormat::Indexed8, KittyFormat::IndexedAlpha16] {
            let (mut handler, rx) = kitty_handler();
            store_indexed_31(&mut handler, &rx, stored_format);

            let compose = KittyGraphicsCommand {
                control: KittyControlData {
                    action: Some(KittyAction::AnimationCompose),
                    image_id: Some(31),
                    ..KittyControlData::default()
                },
                payload: Vec::new(),
            };
            handler.handle_kitty_graphics(compose);

            assert_eq!(
                sole_reply(&rx),
                "\x1b_Gi=31;EINVAL:composition is not supported for indexed colour images\x1b\\",
                "{stored_format:?}"
            );
        }

        // A missing image is still ENOENT.
        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationCompose),
                image_id: Some(31),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });
        assert_eq!(sole_reply(&rx), "\x1b_Gi=31;ENOENT:image not found\x1b\\");
    }

    #[test]
    fn compose_on_an_rgba_image_is_not_refused_as_indexed() {
        let (mut handler, rx) = kitty_handler();
        handler.handle_kitty_graphics(kitty_rgba_2x2_cmd(KittyAction::Transmit));
        let _ = drain_pty_text(&rx);

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::AnimationCompose),
                image_id: Some(42),
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        });

        // No source frame was given, which is its own error: the point is
        // that an RGBA image does not reach the indexed refusal.
        assert_eq!(
            sole_reply(&rx),
            "\x1b_Gi=42;EINVAL:missing source frame (r)\x1b\\"
        );
    }

    #[test]
    fn retransmitting_an_id_in_another_format_replaces_the_image() {
        let (mut handler, rx) = kitty_handler();

        store_indexed_31(&mut handler, &rx, KittyFormat::Indexed8);
        assert_eq!(
            handler.buffer().image_store().get(31).unwrap().pixel_format,
            ImagePixelFormat::Indexed8
        );

        // Indexed -> RGBA.
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: indexed_control(KittyFormat::Rgba, 2, 2),
            payload: vec![7u8; 16],
        });
        assert_eq!(sole_reply(&rx), REPLY_OK_31);
        let stored = handler.buffer().image_store().get(31).unwrap();
        assert_eq!(stored.pixel_format, ImagePixelFormat::Rgba8);
        assert_eq!(stored.pixels.len(), 16);

        // RGBA -> indexed with alpha.
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: indexed_control(KittyFormat::IndexedAlpha16, 2, 2),
            payload: vec![7u8; 8],
        });
        assert_eq!(sole_reply(&rx), REPLY_OK_31);
        let stored = handler.buffer().image_store().get(31).unwrap();
        assert_eq!(stored.pixel_format, ImagePixelFormat::IndexedAlpha16);
        assert_eq!(stored.pixels.len(), 8);
        assert_eq!(handler.buffer().image_store().len(), 1);
    }

    #[test]
    fn putting_an_indexed_image_keeps_its_format() {
        let (mut handler, rx) = kitty_handler();
        store_indexed_31(&mut handler, &rx, KittyFormat::IndexedAlpha16);

        handler.handle_kitty_graphics(kitty_put_cmd(&KittyControlData {
            image_id: Some(31),
            display_cols: Some(3),
            display_rows: Some(2),
            ..KittyControlData::default()
        }));
        assert_eq!(sole_reply(&rx), REPLY_OK_31);

        assert!(has_any_placement(&handler));
        let stored = handler.buffer().image_store().get(31).unwrap();
        assert_eq!(
            stored.pixel_format,
            ImagePixelFormat::IndexedAlpha16,
            "a put with a display override must not turn the image back into RGBA"
        );
        assert_eq!(stored.pixels.len(), 8);
    }

    #[test]
    fn kitty_format_is_indexed_only_for_f8_and_f16() {
        assert!(KittyFormat::Indexed8.is_indexed());
        assert!(KittyFormat::IndexedAlpha16.is_indexed());
        assert!(!KittyFormat::Rgb.is_indexed());
        assert!(!KittyFormat::Rgba.is_indexed());
        assert!(!KittyFormat::Png.is_indexed());
    }

    #[test]
    fn kitty_transmissions_of_colour_formats_are_stored_as_rgba() {
        for format in [KittyFormat::Rgb, KittyFormat::Rgba] {
            let bytes_per_pixel = if format == KittyFormat::Rgb { 3 } else { 4 };
            let (handler, reply) = transmit_direct(
                indexed_control(format, 2, 2),
                vec![1u8; 4 * bytes_per_pixel],
            );
            assert_eq!(reply, REPLY_OK_31);
            let stored = handler.buffer().image_store().get(31).unwrap();
            assert_eq!(stored.pixel_format, ImagePixelFormat::Rgba8, "{format:?}");
            assert_eq!(stored.pixels.len(), 16, "{format:?}");
        }

        let (handler, reply) = transmit_direct(limit_control(KittyFormat::Png), make_test_png());
        assert_eq!(reply, REPLY_OK_31);
        assert_eq!(
            handler.buffer().image_store().get(31).unwrap().pixel_format,
            ImagePixelFormat::Rgba8
        );
    }
}

/// The size a kitty placement gets from `c`/`r`, the source crop and the
/// `X`/`Y` offset, and that the stored image takes no part in it.
#[cfg(test)]
mod placement_size_tests {
    use std::sync::Arc;

    use freminal_buffer::image_store::ImageSizeMode;
    use freminal_common::pty_write::PtyWrite;

    use super::*;

    /// A 40x20 pixel image (2:1), placed in 8x16 cells: 5x2 cells natively.
    const IMAGE: (u32, u32) = (40, 20);

    fn shape(size: PlacementSize) -> (u32, u32, ImageSizeMode) {
        (size.cols, size.rows, size.mode)
    }

    // ── through the handler ────────────────────────────────────────────────

    fn handler() -> (TerminalHandler, crossbeam_channel::Receiver<PtyWrite>) {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        (handler, rx)
    }

    /// Store (without displaying) a 40x20 RGBA image as image `id`.
    fn transmit(handler: &mut TerminalHandler, id: u32) {
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(IMAGE.0),
                src_height: Some(IMAGE.1),
                image_id: Some(id),
                ..KittyControlData::default()
            },
            payload: vec![0u8; 40 * 20 * 4],
        });
    }

    fn put(handler: &mut TerminalHandler, control: &KittyControlData) {
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                ..control.clone()
            },
            payload: Vec::new(),
        });
    }

    /// The sizes of every placement of `image_id`, in creation order.
    fn sizes_of(handler: &TerminalHandler, image_id: u64) -> Vec<(u32, u32, ImageSizeMode)> {
        handler
            .buffer()
            .placements()
            .iter()
            .filter(|p| p.key.image_id == image_id)
            .map(|p| shape(p.size))
            .collect()
    }

    fn named(placement_id: u32, image_id: u32) -> KittyControlData {
        KittyControlData {
            image_id: Some(image_id),
            placement_id: Some(placement_id),
            ..KittyControlData::default()
        }
    }

    #[test]
    fn two_puts_of_one_image_coexist_with_their_own_sizes() {
        let (mut handler, _rx) = handler();
        transmit(&mut handler, 7);
        let before = handler.buffer().image_store().get(7).cloned().unwrap();

        put(
            &mut handler,
            &KittyControlData {
                image_id: Some(7),
                display_cols: Some(10),
                ..KittyControlData::default()
            },
        );
        put(
            &mut handler,
            &KittyControlData {
                image_id: Some(7),
                display_rows: Some(2),
                ..KittyControlData::default()
            },
        );

        assert_eq!(
            sizes_of(&handler, 7),
            [
                (10, 3, ImageSizeMode::ExplicitColumns),
                (8, 2, ImageSizeMode::ExplicitRows),
            ]
        );
        // Neither put rewrote the stored image.
        let after = handler.buffer().image_store().get(7).unwrap();
        assert_eq!((after.width_px, after.height_px), IMAGE);
        assert!(Arc::ptr_eq(&before.pixels, &after.pixels));
    }

    #[test]
    fn a_reput_of_a_named_placement_changes_only_its_own_size() {
        let (mut handler, _rx) = handler();
        transmit(&mut handler, 7);
        put(
            &mut handler,
            &KittyControlData {
                display_cols: Some(10),
                ..named(1, 7)
            },
        );
        put(
            &mut handler,
            &KittyControlData {
                display_rows: Some(2),
                ..named(2, 7)
            },
        );

        put(
            &mut handler,
            &KittyControlData {
                display_cols: Some(4),
                ..named(1, 7)
            },
        );

        let by_key = |placement_id: u32| {
            handler
                .buffer()
                .placements()
                .iter()
                .find(|p| p.key.placement_id == placement_id)
                .map(|p| shape(p.size))
        };
        assert_eq!(handler.buffer().placements().len(), 2);
        assert_eq!(by_key(1), Some((4, 1, ImageSizeMode::ExplicitColumns)));
        assert_eq!(by_key(2), Some((8, 2, ImageSizeMode::ExplicitRows)));
    }

    #[test]
    fn a_put_derives_its_size_from_the_crop_and_adds_the_offset_to_the_derived_axis() {
        let (mut handler, _rx) = handler();
        transmit(&mut handler, 7);

        // The 10x20 crop is portrait: 2 rows = 32 px tall, 16 px wide, and the
        // 3 px X offset makes 19 px = 3 columns; Y is not added to the rows.
        put(
            &mut handler,
            &KittyControlData {
                image_id: Some(7),
                display_rows: Some(2),
                src_rect_width: Some(10),
                src_rect_height: Some(20),
                cell_x_offset: Some(3),
                cell_y_offset: Some(5),
                ..KittyControlData::default()
            },
        );

        assert_eq!(sizes_of(&handler, 7), [(3, 2, ImageSizeMode::ExplicitRows)]);
    }

    #[test]
    fn a_zero_c_or_r_is_not_specified() {
        let (mut handler, _rx) = handler();
        transmit(&mut handler, 7);

        // `c=0,r=2` derives the columns from the aspect ratio, as `r=2` does.
        put(
            &mut handler,
            &KittyControlData {
                image_id: Some(7),
                display_cols: Some(0),
                display_rows: Some(2),
                ..KittyControlData::default()
            },
        );
        // `c=0,r=0` is native.
        put(
            &mut handler,
            &KittyControlData {
                image_id: Some(7),
                display_cols: Some(0),
                display_rows: Some(0),
                ..KittyControlData::default()
            },
        );

        assert_eq!(
            sizes_of(&handler, 7),
            [
                (8, 2, ImageSizeMode::ExplicitRows),
                (5, 2, ImageSizeMode::NativePixels),
            ]
        );
    }

    #[test]
    fn a_put_with_neither_axis_covers_the_native_footprint_including_the_offset() {
        let (mut handler, _rx) = handler();
        transmit(&mut handler, 7);

        put(
            &mut handler,
            &KittyControlData {
                image_id: Some(7),
                cell_x_offset: Some(7),
                ..KittyControlData::default()
            },
        );

        // 40 + 7 = 47 px = 6 columns; 20 px = 2 rows.
        assert_eq!(sizes_of(&handler, 7), [(6, 2, ImageSizeMode::NativePixels)]);
    }

    #[test]
    fn a_transmit_and_display_sizes_the_placement_and_leaves_the_image_alone() {
        let (mut handler, _rx) = handler();
        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(IMAGE.0),
                src_height: Some(IMAGE.1),
                image_id: Some(9),
                display_cols: Some(10),
                ..KittyControlData::default()
            },
            payload: vec![0u8; 40 * 20 * 4],
        });

        assert_eq!(
            sizes_of(&handler, 9),
            [(10, 3, ImageSizeMode::ExplicitColumns)]
        );
        let stored = handler.buffer().image_store().get(9).unwrap();
        assert_eq!((stored.width_px, stored.height_px), IMAGE);
    }

    #[test]
    fn a_put_records_the_footprint_of_the_size_it_derived() {
        let (mut handler, _rx) = handler();
        transmit(&mut handler, 7);
        put(
            &mut handler,
            &KittyControlData {
                image_id: Some(7),
                display_rows: Some(2),
                ..KittyControlData::default()
            },
        );

        // 8 columns x 2 rows of cells, and no cell is stamped for it.
        let footprints: Vec<(u32, u32)> = handler
            .buffer()
            .placements()
            .iter()
            .map(|p| (p.size.cols, p.size.rows))
            .collect();
        assert_eq!(footprints, [(8, 2)]);
        // The cursor is on the row below the footprint.
        assert_eq!(handler.cursor_pos().y, 2);
    }

    #[test]
    fn a_virtual_placement_with_only_columns_takes_its_rows_from_the_image_height() {
        let (mut handler, _rx) = handler();
        transmit(&mut handler, 7);
        put(
            &mut handler,
            &KittyControlData {
                image_id: Some(7),
                placement_id: Some(3),
                unicode_placeholder: true,
                display_cols: Some(10),
                ..KittyControlData::default()
            },
        );

        let virtual_placement = handler
            .buffer()
            .virtual_placement_for(7, 3)
            .expect("the virtual placement is registered");
        assert_eq!(
            shape(virtual_placement.size),
            (10, 2, ImageSizeMode::ExplicitCells)
        );
    }

    #[test]
    fn a_relative_placement_is_sized_from_its_own_crop() {
        let (mut handler, _rx) = handler();
        transmit(&mut handler, 1);
        put(&mut handler, &named(1, 1));
        transmit(&mut handler, 2);

        // 4 columns = 32 px wide; the 10x20 crop is portrait, so 64 px tall =
        // 4 rows.
        put(
            &mut handler,
            &KittyControlData {
                image_id: Some(2),
                parent_image_id: Some(1),
                display_cols: Some(4),
                src_rect_width: Some(10),
                src_rect_height: Some(20),
                ..KittyControlData::default()
            },
        );

        assert_eq!(
            sizes_of(&handler, 2),
            [(4, 4, ImageSizeMode::ExplicitColumns)]
        );
    }
}

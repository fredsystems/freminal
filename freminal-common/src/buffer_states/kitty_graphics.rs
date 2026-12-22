// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Types for the Kitty graphics protocol (APC `_G` sequences).
//!
//! Reference: <https://sw.kovidgoyal.net/kitty/graphics-protocol/>
//!
//! The protocol uses APC sequences of the form:
//! `ESC _ G <key=value,…> ; <base64-payload> ESC \`
//!
//! Control data keys are single characters; values are integers or single
//! characters depending on the key.

use std::fmt;

use crate::key_value::{KeyValueError, KeyValueItem, KeyValueSeparator, tokenize};

/// Maximum number of `key=value` items accepted in one kitty graphics control
/// data region.
///
/// The protocol defines roughly thirty single-character keys; 64 admits every
/// legitimate command (including a few repeats) while bounding the work a
/// hostile sequence can force. Exceeding it yields
/// [`KittyParseError::TooManyControlItems`].
pub const MAX_KITTY_CONTROL_ITEMS: usize = 64;

/// Action requested by a Kitty graphics command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KittyAction {
    /// `a=q` — Query whether the terminal supports the protocol.
    Query,
    /// `a=t` — Transmit image data (upload only, no display).
    Transmit,
    /// `a=T` — Transmit and display in one step.
    TransmitAndDisplay,
    /// `a=p` — Display a previously transmitted image.
    Put,
    /// `a=d` — Delete image(s).
    Delete,
    /// `a=f` — Transmit an animation frame.
    AnimationFrame,
    /// `a=a` — Control animation.
    AnimationControl,
    /// `a=c` — Compose animation frames.
    AnimationCompose,
}

impl KittyAction {
    /// The `a=` letter that selects this action.
    #[must_use]
    pub const fn letter(self) -> char {
        match self {
            Self::Query => 'q',
            Self::Transmit => 't',
            Self::TransmitAndDisplay => 'T',
            Self::Put => 'p',
            Self::Delete => 'd',
            Self::AnimationFrame => 'f',
            Self::AnimationControl => 'a',
            Self::AnimationCompose => 'c',
        }
    }
}

/// The action a feature query (`a=q` with an `e=` key) asks about.
///
/// `e=` takes an action letter. A letter that is not an action letter is
/// kept as [`Self::Unknown`] rather than rejected, because the protocol
/// answers it (by leaving `e` out of the reply) instead of dropping the
/// command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeatureQueryTarget {
    /// `e=` names one of the protocol's actions.
    Action(KittyAction),
    /// `e=` is an ASCII letter that is not an action letter.
    Unknown(u8),
}

/// Pixel data format.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum KittyFormat {
    /// `f=8` — indexed colour: one palette-index byte per pixel, fully opaque.
    Indexed8,
    /// `f=16` — indexed colour with alpha: a palette-index byte then a
    /// straight alpha byte per pixel.
    IndexedAlpha16,
    /// `f=24` — RGB (3 bytes per pixel).
    Rgb,
    /// `f=32` — RGBA (4 bytes per pixel).
    #[default]
    Rgba,
    /// `f=100` — PNG (compressed).
    Png,
}

impl KittyFormat {
    /// The `f=` value that selects this format.
    #[must_use]
    pub const fn code(self) -> u32 {
        match self {
            Self::Indexed8 => 8,
            Self::IndexedAlpha16 => 16,
            Self::Rgb => 24,
            Self::Rgba => 32,
            Self::Png => 100,
        }
    }

    /// Whether the pixel data holds palette indices (`f=8`, `f=16`) rather
    /// than colours.
    #[must_use]
    pub const fn is_indexed(self) -> bool {
        matches!(self, Self::Indexed8 | Self::IndexedAlpha16)
    }
}

/// Transmission medium.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum KittyTransmission {
    /// `t=d` — Direct (base64 data inline).
    #[default]
    Direct,
    /// `t=f` — File path (base64-encoded path).
    File,
    /// `t=t` — Temporary file (base64-encoded path, deleted after read).
    TempFile,
    /// `t=s` — Shared memory object name.
    SharedMemory,
}

/// Compression type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KittyCompression {
    /// `o=z` — zlib-compressed payload.
    Zlib,
}

/// Delete target specifier.
///
/// The kitty spec's `d=` targets come in lowercase/uppercase pairs where
/// the case does **not** change which placements are targeted — it changes
/// whether the underlying image data is freed once no placement anywhere
/// (including scrollback) still references it. There is no "and-after"
/// concept for any target (a prior misreading in this enum's earlier
/// revision). This type carries only the POSITIONAL target; the
/// data-freeing axis is carried separately by
/// [`KittyControlData::delete_free_data`], set from the case of the `d=`
/// character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KittyDeleteTarget {
    /// `d=a`/`d=A` — placements visible on screen.
    All,
    /// `d=i`/`d=I` — images with id `i=` (optionally placement `p=`).
    ById,
    /// `d=n`/`d=N` — newest image with number `I=` (optionally placement `p=`).
    ByNumber,
    /// `d=c`/`d=C` — placements intersecting the current cursor cell.
    AtCursor,
    /// `d=f`/`d=F` — delete animation frames.
    Frames,
    /// `d=p`/`d=P` — placements intersecting cell `x=`,`y=`.
    AtCell,
    /// `d=q`/`d=Q` — placements intersecting cell `x=`,`y=` with z-index `z=`.
    AtCellZIndex,
    /// `d=r`/`d=R` — images with id in `[x=, y=]` (kitty 0.33.0+).
    IdRange,
    /// `d=x`/`d=X` — placements intersecting column `x=`.
    InColumn,
    /// `d=y`/`d=Y` — placements intersecting row `y=`.
    InRow,
    /// `d=z`/`d=Z` — placements with z-index `z=`.
    AtZIndex,
}

impl KittyDeleteTarget {
    /// The lowercase `d=` letter of this target; the uppercase form is the
    /// same target that also frees image data.
    #[must_use]
    pub const fn letter(self) -> char {
        match self {
            Self::All => 'a',
            Self::ById => 'i',
            Self::ByNumber => 'n',
            Self::AtCursor => 'c',
            Self::Frames => 'f',
            Self::AtCell => 'p',
            Self::AtCellZIndex => 'q',
            Self::IdRange => 'r',
            Self::InColumn => 'x',
            Self::InRow => 'y',
            Self::AtZIndex => 'z',
        }
    }
}

/// The usage hint (`N=`) a client gives when it transmits image or frame data.
///
/// `N` is a bitmask in the protocol. Only the lowest bit is defined: set, the
/// data is *transient* and the client does not expect it to be kept for long,
/// so the terminal evicts it ahead of other images when storage runs short.
/// Every other bit is reserved and ignored.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ImageUsageHint {
    /// `N=0`, or `N` absent: the data is expected to be kept.
    #[default]
    Persistent,
    /// `N` has bit 0 set: the data is short-lived.
    Transient,
}

impl ImageUsageHint {
    /// The hint carried by an `N=` bitmask; undefined bits are ignored.
    #[must_use]
    pub const fn from_mask(mask: u32) -> Self {
        if mask & 1 == 1 {
            Self::Transient
        } else {
            Self::Persistent
        }
    }

    /// Whether the hint is [`Self::Transient`].
    #[must_use]
    pub const fn is_transient(self) -> bool {
        matches!(self, Self::Transient)
    }

    /// The hint of data derived from two sources: transient if either is.
    #[must_use]
    pub const fn merged_with(self, other: Self) -> Self {
        match (self, other) {
            (Self::Persistent, Self::Persistent) => Self::Persistent,
            _ => Self::Transient,
        }
    }
}

/// The exact values a command sent for the keys whose parsed form is coarser
/// than the wire value (`N` and `C`, `U`).
///
/// `N` is a bitmask of which only bit 0 means anything, and `C` and `U` are
/// treated as set by any non-zero value. A feature query reports a value only
/// when it is exactly the one freminal supports, so it needs what was sent. A
/// key the command did not send is `None`. Nothing else reads these fields.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SentFlagValues {
    /// `N` as sent.
    pub usage_hint: Option<u32>,
    /// `C` as sent.
    pub no_cursor_movement: Option<u32>,
    /// `U` as sent.
    pub unicode_placeholder: Option<u32>,
}

/// Parsed control data from a Kitty graphics command.
///
/// All fields are optional; missing keys use protocol defaults.
// This struct mirrors the kitty graphics protocol's key/value control data
// 1:1 — each bool is an independent single-bit protocol key (`m=`, `C=`,
// `U=`, and the `d=` case), not a set of related flags that would be
// clearer as a state machine or enum.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct KittyControlData {
    /// `a` — Action. Defaults to `Transmit`.
    pub action: Option<KittyAction>,

    /// `q` — Quiet mode: 0 = verbose (default), 1 = suppress OK, 2 = suppress all.
    pub quiet: u8,

    /// `f` — Pixel format.
    pub format: Option<KittyFormat>,

    /// `t` — Transmission medium.
    pub transmission: Option<KittyTransmission>,

    /// `o` — Compression.
    pub compression: Option<KittyCompression>,

    /// `s` — Source image width in pixels.
    pub src_width: Option<u32>,

    /// `v` — Source image height in pixels.
    pub src_height: Option<u32>,

    /// `S` — Total data size in bytes (for chunked transfers).
    pub data_size: Option<u32>,

    /// `O` — byte offset to read from a file/shared-memory object.
    pub data_offset: Option<u32>,

    /// `i` — Image ID (1–`u32::MAX`). 0 means auto-assign.
    pub image_id: Option<u32>,

    /// `I` — Image number (client-side reference).
    pub image_number: Option<u32>,

    /// `p` — Placement ID.
    pub placement_id: Option<u32>,

    /// `m` — More data flag: 0 = last chunk (default), 1 = more chunks.
    pub more_data: bool,

    /// `c` — Display width in terminal columns.
    pub display_cols: Option<u32>,

    /// `r` — Display height in terminal rows.
    pub display_rows: Option<u32>,

    /// `x` — Left edge of source rectangle in pixels.
    pub src_x: Option<u32>,

    /// `y` — Top edge of source rectangle in pixels.
    pub src_y: Option<u32>,

    /// `w` — Width of source rectangle in pixels.
    pub src_rect_width: Option<u32>,

    /// `h` — Height of source rectangle in pixels.
    pub src_rect_height: Option<u32>,

    /// `X` — Horizontal pixel offset within the cell.
    pub cell_x_offset: Option<u32>,

    /// `Y` — Vertical pixel offset within the cell.
    pub cell_y_offset: Option<u32>,

    /// `z` — Z-index for layering.
    pub z_index: Option<i32>,

    /// `C` — Cursor movement: 0 = move cursor after image (default), 1 = don't move.
    pub no_cursor_movement: bool,

    // Relative-placement keys.
    /// Parent image id (`P`) — relative placement.
    pub parent_image_id: Option<u32>,
    /// Parent placement id (`Q`) — relative placement.
    pub parent_placement_id: Option<u32>,
    /// Horizontal cell offset from parent (`H`) — relative placement.
    pub h_offset: Option<i32>,
    /// Vertical cell offset from parent (`V`) — relative placement.
    pub v_offset: Option<i32>,

    /// `d` — Delete target (only used when action is `Delete`).
    pub delete_target: Option<KittyDeleteTarget>,

    /// Whether the `d=` value was uppercase — per spec, the uppercase form
    /// of every delete target ALSO frees the underlying image data
    /// (provided it is not referenced elsewhere, e.g. in scrollback),
    /// while the lowercase form only removes placements. Defaults to
    /// `false` (lowercase / data-preserving).
    pub delete_free_data: bool,

    /// `U` — Unicode placeholder mode: 0 = off (default), 1 = on.
    pub unicode_placeholder: bool,

    /// `N` — Usage hint for transmitted image or frame data. Defaults to
    /// [`ImageUsageHint::Persistent`].
    pub usage_hint: ImageUsageHint,

    /// `e` — the action a feature query asks about. Meaningful only on `a=q`;
    /// every other action ignores it.
    pub feature_query: Option<FeatureQueryTarget>,

    /// The exact values sent for `N`, `C` and `U`, for the feature query.
    pub sent_values: SentFlagValues,
}

impl KittyControlData {
    /// The image id (`i=`) the client sent, or `None` when it is absent or `0`.
    ///
    /// `0` means "not given" in the protocol, so it is never a usable id.
    #[must_use]
    pub fn sent_image_id(&self) -> Option<u32> {
        self.image_id.filter(|&id| id != 0)
    }

    /// The image number (`I=`) the client sent, or `None` when it is absent
    /// or `0`.
    #[must_use]
    pub fn sent_image_number(&self) -> Option<u32> {
        self.image_number.filter(|&number| number != 0)
    }

    /// Whether the command names an image by both id (`i=`) and number (`I=`).
    ///
    /// The protocol forbids that combination on every action.
    #[must_use]
    pub fn names_both_image_id_and_number(&self) -> bool {
        self.sent_image_id().is_some() && self.sent_image_number().is_some()
    }
}

/// A fully parsed Kitty graphics command (control data + payload).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KittyGraphicsCommand {
    /// Parsed control-data key/value pairs.
    pub control: KittyControlData,

    /// Base64-decoded payload bytes.
    ///
    /// Empty if no payload was present (e.g., placement or delete commands).
    pub payload: Vec<u8>,
}

/// Error type for Kitty graphics command parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KittyParseError {
    /// The APC data does not start with `_G` (not a Kitty graphics command).
    NotKittyGraphics,
    /// A key=value pair in the control data is malformed.
    InvalidControlPair(String),
    /// An unrecognized action character.
    UnknownAction(u8),
    /// An unrecognized format value.
    UnknownFormat(u32),
    /// An unrecognized transmission type.
    UnknownTransmission(u8),
    /// An unrecognized delete target.
    UnknownDeleteTarget(u8),
    /// An integer value could not be parsed.
    InvalidInteger(String),
    /// An unrecognized compression type.
    UnknownCompression(u8),
    /// The control data held more than [`MAX_KITTY_CONTROL_ITEMS`] items.
    TooManyControlItems {
        /// The item cap that was exceeded.
        max: usize,
    },
}

impl fmt::Display for KittyParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotKittyGraphics => write!(f, "not a Kitty graphics command"),
            Self::InvalidControlPair(s) => write!(f, "invalid control pair: {s}"),
            Self::UnknownAction(c) => write!(f, "unknown action: {}", *c as char),
            Self::UnknownFormat(n) => write!(f, "unknown format: {n}"),
            Self::UnknownTransmission(c) => write!(f, "unknown transmission: {}", *c as char),
            Self::UnknownDeleteTarget(c) => write!(f, "unknown delete target: {}", *c as char),
            Self::InvalidInteger(s) => write!(f, "invalid integer: {s}"),
            Self::UnknownCompression(c) => write!(f, "unknown compression: {}", *c as char),
            Self::TooManyControlItems { max } => {
                write!(f, "more than {max} control data items")
            }
        }
    }
}

/// Parse the action character.
const fn parse_action(c: u8) -> Result<KittyAction, KittyParseError> {
    match c {
        b'q' => Ok(KittyAction::Query),
        b't' => Ok(KittyAction::Transmit),
        b'T' => Ok(KittyAction::TransmitAndDisplay),
        b'p' => Ok(KittyAction::Put),
        b'd' => Ok(KittyAction::Delete),
        b'f' => Ok(KittyAction::AnimationFrame),
        b'a' => Ok(KittyAction::AnimationControl),
        b'c' => Ok(KittyAction::AnimationCompose),
        _ => Err(KittyParseError::UnknownAction(c)),
    }
}

/// Parse the `e=` value: an action letter, or any other ASCII letter.
///
/// A value whose first byte is not an ASCII letter is malformed. The error
/// does not carry the byte, so nothing the sender wrote reaches a log.
fn parse_feature_query_target(c: u8) -> Result<FeatureQueryTarget, KittyParseError> {
    if !c.is_ascii_alphabetic() {
        return Err(KittyParseError::InvalidControlPair(
            "feature query target 'e' is not an ASCII letter".to_owned(),
        ));
    }
    Ok(parse_action(c).map_or(FeatureQueryTarget::Unknown(c), FeatureQueryTarget::Action))
}

/// Parse a `u32` from a byte slice representing an ASCII decimal number.
fn parse_u32(value: &[u8]) -> Result<u32, KittyParseError> {
    let s = std::str::from_utf8(value).map_err(|_| {
        KittyParseError::InvalidInteger(String::from_utf8_lossy(value).into_owned())
    })?;
    s.parse::<u32>()
        .map_err(|_| KittyParseError::InvalidInteger(s.to_owned()))
}

/// Parse an `i32` from a byte slice representing an ASCII decimal number.
fn parse_i32(value: &[u8]) -> Result<i32, KittyParseError> {
    let s = std::str::from_utf8(value).map_err(|_| {
        KittyParseError::InvalidInteger(String::from_utf8_lossy(value).into_owned())
    })?;
    s.parse::<i32>()
        .map_err(|_| KittyParseError::InvalidInteger(s.to_owned()))
}

/// Parse the format value.
fn parse_format(value: &[u8]) -> Result<KittyFormat, KittyParseError> {
    let n = parse_u32(value)?;
    match n {
        8 => Ok(KittyFormat::Indexed8),
        16 => Ok(KittyFormat::IndexedAlpha16),
        24 => Ok(KittyFormat::Rgb),
        32 => Ok(KittyFormat::Rgba),
        100 => Ok(KittyFormat::Png),
        _ => Err(KittyParseError::UnknownFormat(n)),
    }
}

/// Parse the transmission type.
const fn parse_transmission(c: u8) -> Result<KittyTransmission, KittyParseError> {
    match c {
        b'd' => Ok(KittyTransmission::Direct),
        b'f' => Ok(KittyTransmission::File),
        b't' => Ok(KittyTransmission::TempFile),
        b's' => Ok(KittyTransmission::SharedMemory),
        _ => Err(KittyParseError::UnknownTransmission(c)),
    }
}

/// Parse the delete target's POSITIONAL kind, ignoring case — the case
/// (uppercase = also free data) is captured separately by the caller via
/// [`KittyControlData::delete_free_data`].
const fn parse_delete_target(c: u8) -> Result<KittyDeleteTarget, KittyParseError> {
    match c.to_ascii_lowercase() {
        b'a' => Ok(KittyDeleteTarget::All),
        b'i' => Ok(KittyDeleteTarget::ById),
        b'n' => Ok(KittyDeleteTarget::ByNumber),
        b'c' => Ok(KittyDeleteTarget::AtCursor),
        b'f' => Ok(KittyDeleteTarget::Frames),
        b'p' => Ok(KittyDeleteTarget::AtCell),
        b'q' => Ok(KittyDeleteTarget::AtCellZIndex),
        b'r' => Ok(KittyDeleteTarget::IdRange),
        b'x' => Ok(KittyDeleteTarget::InColumn),
        b'y' => Ok(KittyDeleteTarget::InRow),
        b'z' => Ok(KittyDeleteTarget::AtZIndex),
        _ => Err(KittyParseError::UnknownDeleteTarget(c)),
    }
}

/// Parse a single key=value pair and apply it to `ctrl`.
fn apply_control_pair(
    ctrl: &mut KittyControlData,
    key: u8,
    value: &[u8],
) -> Result<(), KittyParseError> {
    if value.is_empty() {
        return Err(KittyParseError::InvalidControlPair(format!(
            "empty value for key '{}'",
            key as char
        )));
    }

    match key {
        b'a' => ctrl.action = Some(parse_action(value[0])?),
        b'q' => ctrl.quiet = parse_u32(value)?.min(2) as u8,
        b'f' => ctrl.format = Some(parse_format(value)?),
        b't' => ctrl.transmission = Some(parse_transmission(value[0])?),
        b'o' => {
            ctrl.compression = Some(match value[0] {
                b'z' => KittyCompression::Zlib,
                c => return Err(KittyParseError::UnknownCompression(c)),
            });
        }
        b's' => ctrl.src_width = Some(parse_u32(value)?),
        b'v' => ctrl.src_height = Some(parse_u32(value)?),
        b'S' => ctrl.data_size = Some(parse_u32(value)?),
        b'O' => ctrl.data_offset = Some(parse_u32(value)?),
        b'i' => ctrl.image_id = Some(parse_u32(value)?),
        b'I' => ctrl.image_number = Some(parse_u32(value)?),
        b'p' => ctrl.placement_id = Some(parse_u32(value)?),
        b'm' => ctrl.more_data = parse_u32(value)? != 0,
        b'c' => ctrl.display_cols = Some(parse_u32(value)?),
        b'r' => ctrl.display_rows = Some(parse_u32(value)?),
        b'x' => ctrl.src_x = Some(parse_u32(value)?),
        b'y' => ctrl.src_y = Some(parse_u32(value)?),
        b'w' => ctrl.src_rect_width = Some(parse_u32(value)?),
        b'h' => ctrl.src_rect_height = Some(parse_u32(value)?),
        b'X' => ctrl.cell_x_offset = Some(parse_u32(value)?),
        b'Y' => ctrl.cell_y_offset = Some(parse_u32(value)?),
        b'z' => ctrl.z_index = Some(parse_i32(value)?),
        b'C' => {
            let sent = parse_u32(value)?;
            ctrl.no_cursor_movement = sent != 0;
            ctrl.sent_values.no_cursor_movement = Some(sent);
        }
        b'd' => {
            ctrl.delete_target = Some(parse_delete_target(value[0])?);
            ctrl.delete_free_data = value[0].is_ascii_uppercase();
        }
        b'U' => {
            let sent = parse_u32(value)?;
            ctrl.unicode_placeholder = sent != 0;
            ctrl.sent_values.unicode_placeholder = Some(sent);
        }
        b'N' => {
            let sent = parse_u32(value)?;
            ctrl.usage_hint = ImageUsageHint::from_mask(sent);
            ctrl.sent_values.usage_hint = Some(sent);
        }
        b'e' => ctrl.feature_query = Some(parse_feature_query_target(value[0])?),
        // Relative-placement keys. P/Q are unsigned; H/V are signed.
        b'P' => ctrl.parent_image_id = Some(parse_u32(value)?),
        b'Q' => ctrl.parent_placement_id = Some(parse_u32(value)?),
        b'H' => ctrl.h_offset = Some(parse_i32(value)?),
        b'V' => ctrl.v_offset = Some(parse_i32(value)?),
        // Unknown keys are silently ignored per the protocol spec.
        _ => {}
    }

    Ok(())
}

/// Parse the control-data portion (before the `;` separator).
fn parse_control_data(data: &[u8]) -> Result<KittyControlData, KittyParseError> {
    let mut ctrl = KittyControlData::default();

    // Empty segments (leading/trailing/doubled commas) are skipped by the
    // tokenizer.
    for item in tokenize(data, KeyValueSeparator::Comma, MAX_KITTY_CONTROL_ITEMS) {
        match item {
            // A pair with no `=` is malformed.
            Ok(KeyValueItem::Bare(pair)) => {
                return Err(KittyParseError::InvalidControlPair(
                    String::from_utf8_lossy(pair).into_owned(),
                ));
            }
            Ok(KeyValueItem::Pair { key, value }) => {
                // An empty key or an empty value is malformed. The key is the
                // first byte only (a wider key is accepted as its first byte;
                // tightening it is a known gap).
                let Some(&key_byte) = key.first().filter(|_| !value.is_empty()) else {
                    let mut pair = Vec::with_capacity(key.len() + 1 + value.len());
                    pair.extend_from_slice(key);
                    pair.push(b'=');
                    pair.extend_from_slice(value);
                    return Err(KittyParseError::InvalidControlPair(
                        String::from_utf8_lossy(&pair).into_owned(),
                    ));
                };
                apply_control_pair(&mut ctrl, key_byte, value)?;
            }
            Err(KeyValueError::TooManyItems { max }) => {
                return Err(KittyParseError::TooManyControlItems { max });
            }
        }
    }

    Ok(ctrl)
}

/// Strip the APC envelope (`_` prefix and `ESC \` suffix) from the raw
/// sequence bytes produced by `StandardParser`.
///
/// Returns the inner content (everything between the `_` and `ESC \`),
/// or the original slice if the envelope is not present.
fn strip_apc_envelope(apc: &[u8]) -> &[u8] {
    let start = usize::from(apc.first() == Some(&b'_'));
    let end = if apc.len() >= 2 && apc[apc.len() - 2] == 0x1b && apc[apc.len() - 1] == b'\\' {
        apc.len() - 2
    } else {
        apc.len()
    };
    if start <= end { &apc[start..end] } else { &[] }
}

/// Parse a raw APC byte sequence into a `KittyGraphicsCommand`.
///
/// The input `apc` is the raw bytes from `TerminalOutput::ApplicationProgramCommand`,
/// which includes the `_` prefix and `ESC \` suffix from `StandardParser`.
///
/// # Errors
///
/// Returns `KittyParseError` if the sequence is not a Kitty graphics command
/// or if the control data is malformed.
pub fn parse_kitty_graphics(apc: &[u8]) -> Result<KittyGraphicsCommand, KittyParseError> {
    let inner = strip_apc_envelope(apc);

    // Must start with 'G'
    if inner.first() != Some(&b'G') {
        return Err(KittyParseError::NotKittyGraphics);
    }

    let content = &inner[1..];

    // Split on first ';' into control data and payload
    let (control_bytes, payload_b64) = content
        .iter()
        .position(|&b| b == b';')
        .map_or((content, &[] as &[u8]), |semi_pos| {
            (&content[..semi_pos], &content[semi_pos + 1..])
        });

    let control = parse_control_data(control_bytes)?;

    // Decode the base64 payload
    let payload = if payload_b64.is_empty() {
        Vec::new()
    } else {
        let b64_str = std::str::from_utf8(payload_b64).map_err(|_| {
            KittyParseError::InvalidControlPair("payload is not valid UTF-8".to_owned())
        })?;
        crate::base64::decode(b64_str.as_bytes())
            .map_err(|e| KittyParseError::InvalidControlPair(format!("base64 decode error: {e}")))?
    };

    Ok(KittyGraphicsCommand { control, payload })
}

/// The image-identity fields echoed in a kitty graphics response.
///
/// A response is addressed to the command's own `i=` / `I=`: a command that
/// sent neither gets no response at all (see [`Self::is_addressed`]). The wire
/// form is `i=<id>`, `,I=<number>`, `,p=<placement>`, `,r=<frame>`, each key
/// only when non-zero.
///
/// Build one with [`Self::for_command`] so the "client sent nothing" case is
/// represented by the all-zero default rather than by an id the terminal
/// assigned itself.
#[derive(Debug, Clone, Copy, Default)]
pub struct KittyResponseId {
    /// The image id echoed as `i=`; `0` omits the key.
    ///
    /// For a command that sent only `I=` this is the id the terminal resolved
    /// or assigned.
    pub image_id: u32,
    /// The image number (`I=`), emitted when `Some` and non-zero.
    pub image_number: Option<u32>,
    /// The placement id (`p=`), emitted when `Some` and non-zero.
    pub placement_id: Option<u32>,
    /// The animation frame number (`r=`), emitted when `Some` and non-zero.
    ///
    /// Set only for replies to frame-addressed commands.
    pub frame_number: Option<u32>,
}

impl KittyResponseId {
    /// The response ids for `control`, echoing `resolved_image_id` as `i=`.
    ///
    /// `resolved_image_id` is the id the command ended up addressing: the
    /// client's own `i=`, or the id resolved from `I=` or assigned to a new
    /// image. It is echoed only when the command sent `i=` or `I=`; with
    /// neither, the result is the all-zero default, which is never answered.
    #[must_use]
    pub fn for_command(control: &KittyControlData, resolved_image_id: u32) -> Self {
        let number = control.sent_image_number();
        if control.sent_image_id().is_none() && number.is_none() {
            return Self::default();
        }
        Self {
            image_id: resolved_image_id,
            image_number: number,
            placement_id: control.placement_id.filter(|&pid| pid != 0),
            frame_number: None,
        }
    }

    /// These ids with the frame number (`r=`) added.
    #[must_use]
    pub const fn with_frame(self, frame_number: u32) -> Self {
        Self {
            frame_number: Some(frame_number),
            ..self
        }
    }

    /// Whether the command sent an image id or number, so that it is answered.
    ///
    /// A command that sent neither is never answered, success or error.
    #[must_use]
    pub fn is_addressed(&self) -> bool {
        self.image_id != 0 || self.image_number.is_some_and(|number| number != 0)
    }
}

/// A failure answered to a kitty graphics command.
///
/// One variant per wire error. `Display` produces the exact text placed after
/// the `;` in the reply: an errno-style code, a colon, then a short message.
/// The code before the colon is what clients match on; the message after it is
/// free-form and may change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KittyGraphicsError {
    /// The command needs a payload and carried none.
    #[error("ENODATA:no payload")]
    NoPayload,
    /// No stored image matches the `i=` / `I=` the command names.
    #[error("ENOENT:image not found")]
    ImageNotFound,
    /// The command named an image by both `i=` and `I=`.
    #[error("EINVAL:image id and image number both given")]
    BothIdAndNumber,
    /// The raw pixel data is shorter than `s=` x `v=` x channels.
    #[error("ENODATA:insufficient image data")]
    InsufficientData,
    /// The raw pixel data is longer than `s=` x `v=` x channels.
    #[error("EFBIG:too much image data")]
    TooMuchData,
    /// A chunked transfer grew past the size limit.
    #[error("EFBIG:chunked transfer exceeds the size limit")]
    ChunkTransferTooLarge,
    /// A PNG decoded to an image with a zero width or height.
    #[error("EINVAL:decoded image has zero dimensions")]
    DecodedZeroDimensions,
    /// The PNG payload could not be decoded.
    #[error("EBADPNG:PNG decode failed")]
    PngDecodeFailed,
    /// The `o=z` payload is not a valid zlib stream, or inflates past the cap.
    #[error("EINVAL:zlib decompression failed")]
    ZlibDecompressionFailed,
    /// The shared-memory object name is not valid UTF-8.
    #[error("EINVAL:invalid shared memory object name")]
    InvalidShmName,
    /// The shared-memory object could not be opened.
    #[error("ENOENT:shared memory object not found")]
    ShmObjectNotFound,
    /// A shared-memory read on Windows needs an explicit `S=` size.
    #[error("EINVAL:shared memory read requires S= on Windows")]
    ShmSizeRequired,
    /// The shared-memory object reports a size that cannot be read.
    #[error("EINVAL:invalid shared memory object size")]
    InvalidShmSize,
    /// The requested shared-memory range does not fit in the object.
    #[error("EINVAL:shared memory read out of bounds")]
    ShmReadOutOfBounds,
    /// The requested shared-memory read exceeds the transfer cap.
    #[error("EFBIG:shared memory read exceeds the size limit")]
    ShmReadTooLarge,
    /// A host file or shared-memory medium could not be turned into an image.
    ///
    /// Every host-medium failure uses this one reply, so a sender cannot probe
    /// which paths exist, how large they are, or whether they hold an image.
    #[error("EBADF:Failed to read image file")]
    HostMediumUnreadable,
    /// A raw-pixel transmission did not give the width (`s=`).
    #[error("EINVAL:missing width (s)")]
    MissingWidth,
    /// A raw-pixel transmission did not give the height (`v=`).
    #[error("EINVAL:missing height (v)")]
    MissingHeight,
    /// The image to place has a zero width or height.
    #[error("EINVAL:zero dimension")]
    ZeroDimension,
    /// `s=` or `v=` exceeds the largest image dimension freminal accepts.
    #[error("EINVAL:image dimensions too large")]
    ImageDimensionsTooLarge,
    /// A PNG's header claims dimensions (or needs a decode buffer) beyond the
    /// limits freminal decodes, so it was refused before any pixel allocation.
    #[error("ENOMEM:image too large to decode")]
    ImageTooLargeToDecode,
    /// A relative placement was also marked virtual (`U=1`).
    #[error("EINVAL:relative placement cannot be virtual")]
    RelativePlacementVirtual,
    /// A relative placement names itself as its own parent.
    #[error("EINVAL:a placement cannot be its own parent")]
    RelativePlacementSelfParent,
    /// The parent placement of a relative placement does not exist.
    #[error("ENOPARENT:parent placement not found")]
    ParentPlacementNotFound,
    /// The relative placement would appear in its own ancestor chain.
    #[error("ECYCLE:relative placement would form a cycle")]
    RelativePlacementCycle,
    /// The relative placement chain would exceed the maximum depth.
    #[error("ETOODEEP:relative placement chain too deep")]
    RelativePlacementTooDeep,
    /// The base frame (`c=`) of an animation-frame transmission is missing.
    #[error("ENOENT:base frame not found")]
    BaseFrameNotFound,
    /// The frame an animation-frame transmission edits (`r=`) is missing.
    #[error("ENOENT:edit frame not found")]
    EditFrameNotFound,
    /// A frame compose did not give the source frame (`r=`).
    #[error("EINVAL:missing source frame (r)")]
    MissingSourceFrame,
    /// A frame compose did not give the destination frame (`c=`).
    #[error("EINVAL:missing destination frame (c)")]
    MissingDestinationFrame,
    /// A frame compose names a frame that does not exist.
    #[error("ENOENT:frame not found")]
    FrameNotFound,
    /// A same-frame compose whose source and destination rectangles overlap.
    #[error("EINVAL:overlapping same-frame rects")]
    OverlappingRects,
    /// The compose source rectangle does not fit in the source frame.
    #[error("EINVAL:source rect out of bounds")]
    SourceRectOutOfBounds,
    /// The compose destination frame is missing at write time.
    #[error("ENOENT:destination frame not found")]
    DestinationFrameNotFound,
    /// A rectangle does not fit in the canvas it is composited onto.
    #[error("EINVAL:rect out of bounds")]
    RectOutOfBounds,
    /// Storing the frame would take the animation-frame pool past its budget.
    #[error("ENOSPC:animation frame storage is full")]
    AnimationFrameStorageFull,
    /// An animation frame was transmitted for, or as, an indexed-colour image.
    #[error("EINVAL:animation is not supported for indexed colour images")]
    IndexedAnimationUnsupported,
    /// A frame compose was requested on an indexed-colour image.
    #[error("EINVAL:composition is not supported for indexed colour images")]
    IndexedCompositionUnsupported,
}

/// Format the body of a Kitty graphics response to be sent back to the PTY.
///
/// The body format is:
/// `G i=<id>[,I=<number>][,p=<placement_id>][,r=<frame>] ; <message>`
///
/// The result carries **no framing**: neither the APC introducer nor the
/// string terminator is included. The caller frames it through
/// `write_apc_response`, which picks the 7-bit or 8-bit (S8C1T) C1 forms.
///
/// A successful `outcome` gives the message `OK`; a failed one gives the
/// error's wire text (its `Display` form, e.g. `ENOENT:image not found`).
///
/// Each key appears only when its value is non-zero, in the fixed order `i`,
/// `I`, `p`, `r`, joined by commas with no leading comma: a reply to a command
/// that sent only `I=` is `GI=<number>;...` (kitty emits a stray `G,I=...`
/// there).
#[must_use]
pub fn format_kitty_response_body(
    id: KittyResponseId,
    outcome: Result<(), KittyGraphicsError>,
) -> String {
    let msg = match outcome {
        Ok(()) => String::from("OK"),
        Err(error) => error.to_string(),
    };
    let keys: Vec<String> = [
        ("i", Some(id.image_id)),
        ("I", id.image_number),
        ("p", id.placement_id),
        ("r", id.frame_number),
    ]
    .into_iter()
    .filter_map(|(key, value)| {
        value
            .filter(|&value| value != 0)
            .map(|value| format!("{key}={value}"))
    })
    .collect();
    format!("G{};{msg}", keys.join(","))
}

/// The keys a feature-query reply can report, in the order it lists them:
/// ASCII order of the key letter, uppercase before lowercase.
///
/// The protocol lets the keys come in any order; a fixed one keeps replies
/// reproducible. `a`, `i`, `I`, `m`, `q` and `e` are never in this list:
/// `i` and `e` are written first, and the others are never echoed.
const FEATURE_REPORT_KEYS: [u8; 25] = *b"CHNOPQSUVXYcdfhoprstvwxyz";

/// Whether `action` reads image data (`t=`, `f=`, `s=`, `v=`, `o=`, `S=`,
/// `O=`, `N=` all apply): a transmission, a query that loads, or a frame.
const fn loads_image_data(action: KittyAction) -> bool {
    matches!(
        action,
        KittyAction::Transmit
            | KittyAction::Query
            | KittyAction::TransmitAndDisplay
            | KittyAction::AnimationFrame
    )
}

/// Whether `action` creates a placement (`a=T`, `a=p`).
const fn creates_placement(action: KittyAction) -> bool {
    matches!(action, KittyAction::TransmitAndDisplay | KittyAction::Put)
}

/// `value` as a feature-query value when it is not the default `0`.
fn nonzero_value(value: Option<u32>) -> Option<String> {
    value.filter(|&n| n != 0).map(|n| n.to_string())
}

/// Like [`nonzero_value`] for a signed key; the sign is echoed as sent.
fn nonzero_signed_value(value: Option<i32>) -> Option<String> {
    value.filter(|&n| n != 0).map(|n| n.to_string())
}

/// Whether a feature-query reply lists the host media (`t=f`, `t=t`, `t=s`)
/// as supported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostMediaOffer {
    /// The reply lists the host media the query asks about.
    Offered,
    /// The reply does not list the host media.
    Withheld,
}

/// The value a feature-query reply reports for `key` when the query names
/// `action`, or `None` when the key is not reported.
///
/// A key is reported when the query sent it with a non-default value that
/// freminal honours for `action`, read as that action reads it (`X` is a
/// pixel offset for a placement but the composition mode of a frame, for
/// instance). `files` says whether the host media (`t=f`, `t=t`, `t=s`) can
/// be used at all: while it cannot, they are not supported.
///
/// Two rules shape what is reported:
///
/// - `z` is reported for a placement (`a=T`, `a=p`) as well as for the other
///   actions that read it: a placement is drawn below cell backgrounds, below
///   text or above text according to its `z`. `z=0` is the default and is
///   never reported.
/// - `N`, `C` and `U` are reported only when the value sent was exactly `1`,
///   the one non-default value each has; `N=3` or `C=2` is not reported.
fn feature_query_value(
    action: KittyAction,
    key: u8,
    control: &KittyControlData,
    files: HostMediaOffer,
) -> Option<String> {
    use KittyAction::{AnimationCompose, AnimationControl, AnimationFrame, Delete};

    let one = || String::from("1");
    match key {
        b'C' if creates_placement(action) || action == AnimationCompose => {
            (control.sent_values.no_cursor_movement == Some(1)).then(one)
        }
        b'H' if creates_placement(action) => nonzero_signed_value(control.h_offset),
        b'V' if creates_placement(action) => nonzero_signed_value(control.v_offset),
        b'N' if loads_image_data(action) => (control.sent_values.usage_hint == Some(1)).then(one),
        b'O' if loads_image_data(action) => nonzero_value(control.data_offset),
        b'P' if creates_placement(action) => nonzero_value(control.parent_image_id),
        b'Q' if creates_placement(action) => nonzero_value(control.parent_placement_id),
        b'S' if loads_image_data(action) => nonzero_value(control.data_size),
        b'U' if creates_placement(action) => {
            (control.sent_values.unicode_placeholder == Some(1)).then(one)
        }
        b'X' if creates_placement(action) || action == AnimationCompose => {
            nonzero_value(control.cell_x_offset)
        }
        // For a frame `X` is the composition mode: only overwrite (`X=1`) is
        // a non-default value.
        b'X' if action == AnimationFrame => (control.cell_x_offset == Some(1)).then(one),
        b'Y' if creates_placement(action)
            || matches!(action, AnimationFrame | AnimationCompose) =>
        {
            nonzero_value(control.cell_y_offset)
        }
        b'c' if creates_placement(action)
            || matches!(action, AnimationFrame | AnimationControl | AnimationCompose) =>
        {
            nonzero_value(control.display_cols)
        }
        b'd' if action == Delete => {
            let target = control.delete_target?;
            let letter = target.letter();
            // `d=a` is the default; its uppercase form frees data and is not.
            match (target, control.delete_free_data) {
                (KittyDeleteTarget::All, false) => None,
                (_, true) => Some(letter.to_ascii_uppercase().to_string()),
                (_, false) => Some(letter.to_string()),
            }
        }
        // `f=32` is the default. Indexed colour has no animation frames.
        b'f' if loads_image_data(action) => match control.format? {
            KittyFormat::Rgba => None,
            KittyFormat::Indexed8 | KittyFormat::IndexedAlpha16 if action == AnimationFrame => None,
            format => Some(format.code().to_string()),
        },
        b'h' if creates_placement(action) || action == AnimationCompose => {
            nonzero_value(control.src_rect_height)
        }
        b'o' if loads_image_data(action) => control
            .compression
            .map(|KittyCompression::Zlib| "z".to_owned()),
        b'p' if creates_placement(action) => nonzero_value(control.placement_id),
        b'r' if creates_placement(action)
            || matches!(action, AnimationFrame | AnimationControl | AnimationCompose) =>
        {
            nonzero_value(control.display_rows)
        }
        b's' if loads_image_data(action) => nonzero_value(control.src_width),
        // For `a=a` `s` is the animation state: 1 (stop), 2 (wait for
        // frames) or 3 (run).
        b's' if action == AnimationControl => control
            .src_width
            .filter(|n| (1..=3).contains(n))
            .map(|n| n.to_string()),
        b't' if loads_image_data(action) && files == HostMediaOffer::Offered => {
            match control.transmission? {
                KittyTransmission::Direct => None,
                KittyTransmission::File => Some("f".to_owned()),
                KittyTransmission::TempFile => Some("t".to_owned()),
                #[cfg(not(target_os = "openbsd"))]
                KittyTransmission::SharedMemory => Some("s".to_owned()),
                // OpenBSD refuses every `t=s` transmission: its libc
                // `shm_open` opens a predictable path under `/tmp` that can
                // be pre-created as a FIFO, and rejects `O_NONBLOCK`, so the
                // open could block forever. A refused medium is not reported.
                #[cfg(target_os = "openbsd")]
                KittyTransmission::SharedMemory => None,
            }
        }
        b'v' if loads_image_data(action) || action == AnimationControl => {
            nonzero_value(control.src_height)
        }
        b'w' if creates_placement(action) || action == AnimationCompose => {
            nonzero_value(control.src_rect_width)
        }
        b'x' if creates_placement(action)
            || matches!(action, AnimationFrame | AnimationCompose | Delete) =>
        {
            nonzero_value(control.src_x)
        }
        b'y' if creates_placement(action)
            || matches!(action, AnimationFrame | AnimationCompose | Delete) =>
        {
            nonzero_value(control.src_y)
        }
        // For a placement `z` is the layer: below backgrounds, below text or
        // above text. For a frame or an animation it is the gap, and for a
        // delete the `z` to match.
        b'z' if creates_placement(action)
            || matches!(action, AnimationFrame | AnimationControl | Delete) =>
        {
            nonzero_signed_value(control.z_index)
        }
        _ => None,
    }
}

/// Format the body of the reply to a feature query (`a=q` with `e=`).
///
/// The result carries no framing, like [`format_kitty_response_body`]. It is
/// `Gi=<image_id>,e=<action>,<key=value,...>;OK`: the image id, then `e` to say
/// the action is supported, then every key of `control` that has a non-default
/// value freminal supports for that action, in `FEATURE_REPORT_KEYS` order.
/// For an `e` that is not an action letter the reply is `Gi=<image_id>;OK`
/// with no `e` and no other keys: the action is not supported.
///
/// The reply is built only from parsed numbers and letters, never from the
/// payload. `files` says whether the host media are offered, consulted by
/// `feature_query_value` for the host-medium `t` values.
#[must_use]
pub fn format_feature_query_reply_body(
    image_id: u32,
    target: FeatureQueryTarget,
    control: &KittyControlData,
    files: HostMediaOffer,
) -> String {
    let mut keys = vec![format!("i={image_id}")];
    if let FeatureQueryTarget::Action(action) = target {
        keys.push(format!("e={}", action.letter()));
        keys.extend(FEATURE_REPORT_KEYS.iter().filter_map(|&key| {
            feature_query_value(action, key, control, files)
                .map(|value| format!("{}={value}", char::from(key)))
        }));
    }
    format!("G{};OK", keys.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper to build a raw APC sequence: `_ G <control> ; <payload_b64> ESC \`
    fn make_apc(control: &str, payload_b64: &str) -> Vec<u8> {
        let mut v = Vec::new();
        v.push(b'_');
        v.push(b'G');
        v.extend_from_slice(control.as_bytes());
        if !payload_b64.is_empty() {
            v.push(b';');
            v.extend_from_slice(payload_b64.as_bytes());
        }
        v.push(0x1b);
        v.push(b'\\');
        v
    }

    #[test]
    fn parse_simple_transmit_and_display() {
        let apc = make_apc("a=T,f=100,s=200,v=100,i=42", "iVBORw");
        let cmd = parse_kitty_graphics(&apc).unwrap();

        assert_eq!(cmd.control.action, Some(KittyAction::TransmitAndDisplay));
        assert_eq!(cmd.control.format, Some(KittyFormat::Png));
        assert_eq!(cmd.control.src_width, Some(200));
        assert_eq!(cmd.control.src_height, Some(100));
        assert_eq!(cmd.control.image_id, Some(42));
        // Payload is base64-decoded
        assert_ne!(cmd.payload.len(), 0);
    }

    #[test]
    fn parse_query() {
        let apc = make_apc("a=q,i=1,s=1,v=1,f=32,t=d", "AAAA");
        let cmd = parse_kitty_graphics(&apc).unwrap();

        assert_eq!(cmd.control.action, Some(KittyAction::Query));
        assert_eq!(cmd.control.image_id, Some(1));
        assert_eq!(cmd.control.format, Some(KittyFormat::Rgba));
        assert_eq!(cmd.control.transmission, Some(KittyTransmission::Direct));
    }

    #[test]
    fn parse_delete_all() {
        let apc = make_apc("a=d,d=a", "");
        let cmd = parse_kitty_graphics(&apc).unwrap();

        assert_eq!(cmd.control.action, Some(KittyAction::Delete));
        assert_eq!(cmd.control.delete_target, Some(KittyDeleteTarget::All));
        assert!(!cmd.control.delete_free_data, "lowercase 'a' keeps data");
        assert_eq!(cmd.payload.len(), 0);
    }

    #[test]
    fn parse_delete_all_uppercase_frees_data() {
        let apc = make_apc("a=d,d=A", "");
        let cmd = parse_kitty_graphics(&apc).unwrap();

        assert_eq!(cmd.control.action, Some(KittyAction::Delete));
        assert_eq!(cmd.control.delete_target, Some(KittyDeleteTarget::All));
        assert!(cmd.control.delete_free_data, "uppercase 'A' frees data");
    }

    #[test]
    fn parse_put() {
        let apc = make_apc("a=p,i=42,c=10,r=5,C=1", "");
        let cmd = parse_kitty_graphics(&apc).unwrap();

        assert_eq!(cmd.control.action, Some(KittyAction::Put));
        assert_eq!(cmd.control.image_id, Some(42));
        assert_eq!(cmd.control.display_cols, Some(10));
        assert_eq!(cmd.control.display_rows, Some(5));
        assert!(cmd.control.no_cursor_movement);
    }

    #[test]
    fn parse_chunked_first() {
        let apc = make_apc("a=t,f=100,i=1,m=1", "AAAA");
        let cmd = parse_kitty_graphics(&apc).unwrap();

        assert_eq!(cmd.control.action, Some(KittyAction::Transmit));
        assert!(cmd.control.more_data);
    }

    #[test]
    fn parse_chunked_last() {
        let apc = make_apc("m=0", "BBBB");
        let cmd = parse_kitty_graphics(&apc).unwrap();

        assert!(!cmd.control.more_data);
    }

    #[test]
    fn parse_with_no_payload() {
        let apc = make_apc("a=d,d=i,i=5", "");
        let cmd = parse_kitty_graphics(&apc).unwrap();

        assert_eq!(cmd.payload.len(), 0);
    }

    #[test]
    fn parse_defaults() {
        let apc = make_apc("i=1", "AAAA");
        let cmd = parse_kitty_graphics(&apc).unwrap();

        // No explicit action → None (caller should default to Transmit)
        assert_eq!(cmd.control.action, None);
        assert_eq!(cmd.control.quiet, 0);
        assert!(!cmd.control.more_data);
        assert!(!cmd.control.no_cursor_movement);
        assert!(!cmd.control.unicode_placeholder);
    }

    #[test]
    fn parse_quiet_mode() {
        let apc = make_apc("a=t,q=2,i=1", "AAAA");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.quiet, 2);
    }

    #[test]
    fn parse_quiet_mode_clamped() {
        let apc = make_apc("a=t,q=99,i=1", "AAAA");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        // Should be clamped to 2
        assert_eq!(cmd.control.quiet, 2);
    }

    #[test]
    fn error_not_kitty_graphics() {
        let apc = b"_Xsomething\x1b\\";
        let err = parse_kitty_graphics(apc).unwrap_err();
        assert_eq!(err, KittyParseError::NotKittyGraphics);
    }

    #[test]
    fn error_unknown_action() {
        let apc = make_apc("a=Z", "");
        let err = parse_kitty_graphics(&apc).unwrap_err();
        assert_eq!(err, KittyParseError::UnknownAction(b'Z'));
    }

    #[test]
    fn error_unknown_format() {
        let apc = make_apc("f=99", "AAAA");
        let err = parse_kitty_graphics(&apc).unwrap_err();
        assert_eq!(err, KittyParseError::UnknownFormat(99));
    }

    #[test]
    fn error_unknown_transmission() {
        let apc = make_apc("t=Z", "AAAA");
        let err = parse_kitty_graphics(&apc).unwrap_err();
        assert_eq!(err, KittyParseError::UnknownTransmission(b'Z'));
    }

    #[test]
    fn error_unknown_delete_target() {
        let apc = make_apc("a=d,d=9", "");
        let err = parse_kitty_graphics(&apc).unwrap_err();
        assert_eq!(err, KittyParseError::UnknownDeleteTarget(b'9'));
    }

    #[test]
    fn error_invalid_integer() {
        let apc = make_apc("i=abc", "AAAA");
        let err = parse_kitty_graphics(&apc).unwrap_err();
        assert!(matches!(err, KittyParseError::InvalidInteger(_)));
    }

    #[test]
    fn error_missing_equals() {
        let apc = make_apc("abc", "AAAA");
        let err = parse_kitty_graphics(&apc).unwrap_err();
        assert!(matches!(err, KittyParseError::InvalidControlPair(_)));
    }

    #[test]
    fn error_empty_value() {
        let apc = make_apc("a=", "AAAA");
        let err = parse_kitty_graphics(&apc).unwrap_err();
        assert!(matches!(err, KittyParseError::InvalidControlPair(_)));
    }

    #[test]
    fn strip_apc_envelope_handles_missing_prefix() {
        let data = b"Ga=q\x1b\\";
        let inner = strip_apc_envelope(data);
        assert_eq!(inner, b"Ga=q");
    }

    #[test]
    fn strip_apc_envelope_handles_missing_suffix() {
        let data = b"_Ga=q";
        let inner = strip_apc_envelope(data);
        assert_eq!(inner, b"Ga=q");
    }

    #[test]
    fn format_response_ok() {
        let resp = format_kitty_response_body(
            KittyResponseId {
                image_id: 42,
                image_number: None,
                placement_id: None,
                frame_number: None,
            },
            Ok(()),
        );
        assert_eq!(resp, "Gi=42;OK");
    }

    #[test]
    fn format_response_error() {
        let resp = format_kitty_response_body(
            KittyResponseId {
                image_id: 42,
                image_number: None,
                placement_id: None,
                frame_number: None,
            },
            Err(KittyGraphicsError::ImageNotFound),
        );
        assert_eq!(resp, "Gi=42;ENOENT:image not found");
    }

    #[test]
    fn format_response_with_nonzero_placement_id_includes_p() {
        let resp = format_kitty_response_body(
            KittyResponseId {
                image_id: 42,
                image_number: None,
                placement_id: Some(7),
                frame_number: None,
            },
            Ok(()),
        );
        assert_eq!(resp, "Gi=42,p=7;OK");
    }

    #[test]
    fn format_response_with_zero_placement_id_omits_p() {
        let resp = format_kitty_response_body(
            KittyResponseId {
                image_id: 42,
                image_number: None,
                placement_id: Some(0),
                frame_number: None,
            },
            Ok(()),
        );
        assert_eq!(resp, "Gi=42;OK");
    }

    #[test]
    fn format_response_with_image_number_includes_i_field() {
        let resp = format_kitty_response_body(
            KittyResponseId {
                image_id: 99,
                image_number: Some(13),
                placement_id: None,
                frame_number: None,
            },
            Ok(()),
        );
        assert_eq!(resp, "Gi=99,I=13;OK");
    }

    #[test]
    fn format_response_with_image_number_and_placement_locks_field_order() {
        let resp = format_kitty_response_body(
            KittyResponseId {
                image_id: 99,
                image_number: Some(13),
                placement_id: Some(7),
                frame_number: None,
            },
            Ok(()),
        );
        assert_eq!(resp, "Gi=99,I=13,p=7;OK");
    }

    #[test]
    fn format_response_with_frame_number_appends_r_after_p() {
        let resp = format_kitty_response_body(
            KittyResponseId {
                image_id: 99,
                image_number: Some(13),
                placement_id: Some(7),
                frame_number: Some(3),
            },
            Ok(()),
        );
        assert_eq!(resp, "Gi=99,I=13,p=7,r=3;OK");
    }

    #[test]
    fn format_response_with_only_an_image_number_has_no_leading_comma() {
        let resp = format_kitty_response_body(
            KittyResponseId {
                image_id: 0,
                image_number: Some(94),
                placement_id: None,
                frame_number: None,
            },
            Err(KittyGraphicsError::ImageNotFound),
        );
        assert_eq!(resp, "GI=94;ENOENT:image not found");
    }

    #[test]
    fn format_response_omits_every_zero_key() {
        let resp = format_kitty_response_body(
            KittyResponseId {
                image_id: 5,
                image_number: Some(0),
                placement_id: Some(3),
                frame_number: Some(0),
            },
            Ok(()),
        );
        assert_eq!(resp, "Gi=5,p=3;OK");
    }

    #[test]
    fn response_id_for_command_echoes_what_the_client_sent() {
        let control = KittyControlData {
            image_id: Some(5),
            placement_id: Some(3),
            ..KittyControlData::default()
        };
        let id = KittyResponseId::for_command(&control, 5);
        assert!(id.is_addressed());
        assert_eq!(format_kitty_response_body(id, Ok(())), "Gi=5,p=3;OK");
    }

    #[test]
    fn response_id_for_number_only_command_echoes_the_resolved_id() {
        let control = KittyControlData {
            image_number: Some(7),
            ..KittyControlData::default()
        };
        let id = KittyResponseId::for_command(&control, 12);
        assert!(id.is_addressed());
        assert_eq!(format_kitty_response_body(id, Ok(())), "Gi=12,I=7;OK");
    }

    #[test]
    fn response_id_for_command_without_ids_is_never_addressed() {
        let control = KittyControlData {
            placement_id: Some(3),
            ..KittyControlData::default()
        };
        // The terminal may have assigned id 40 itself; the client sent none.
        let id = KittyResponseId::for_command(&control, 40);
        assert!(!id.is_addressed());

        let zeros = KittyControlData {
            image_id: Some(0),
            image_number: Some(0),
            ..KittyControlData::default()
        };
        assert!(!KittyResponseId::for_command(&zeros, 40).is_addressed());
    }

    #[test]
    fn response_id_with_frame_appends_r() {
        let control = KittyControlData {
            image_id: Some(5),
            ..KittyControlData::default()
        };
        let id = KittyResponseId::for_command(&control, 5).with_frame(2);
        assert_eq!(format_kitty_response_body(id, Ok(())), "Gi=5,r=2;OK");
    }

    #[test]
    fn both_id_and_number_is_detected_only_for_non_zero_values() {
        let both = KittyControlData {
            image_id: Some(1),
            image_number: Some(2),
            ..KittyControlData::default()
        };
        assert!(both.names_both_image_id_and_number());

        let zero_number = KittyControlData {
            image_id: Some(1),
            image_number: Some(0),
            ..KittyControlData::default()
        };
        assert!(!zero_number.names_both_image_id_and_number());
        assert!(!KittyControlData::default().names_both_image_id_and_number());
    }

    #[test]
    fn graphics_error_display_is_the_exact_wire_text() {
        use KittyGraphicsError as E;

        let table = [
            (E::NoPayload, "ENODATA:no payload"),
            (E::ImageNotFound, "ENOENT:image not found"),
            (
                E::BothIdAndNumber,
                "EINVAL:image id and image number both given",
            ),
            (E::InsufficientData, "ENODATA:insufficient image data"),
            (E::TooMuchData, "EFBIG:too much image data"),
            (
                E::ChunkTransferTooLarge,
                "EFBIG:chunked transfer exceeds the size limit",
            ),
            (
                E::DecodedZeroDimensions,
                "EINVAL:decoded image has zero dimensions",
            ),
            (E::PngDecodeFailed, "EBADPNG:PNG decode failed"),
            (
                E::ZlibDecompressionFailed,
                "EINVAL:zlib decompression failed",
            ),
            (
                E::InvalidShmName,
                "EINVAL:invalid shared memory object name",
            ),
            (
                E::ShmObjectNotFound,
                "ENOENT:shared memory object not found",
            ),
            (
                E::ShmSizeRequired,
                "EINVAL:shared memory read requires S= on Windows",
            ),
            (
                E::InvalidShmSize,
                "EINVAL:invalid shared memory object size",
            ),
            (
                E::ShmReadOutOfBounds,
                "EINVAL:shared memory read out of bounds",
            ),
            (
                E::ShmReadTooLarge,
                "EFBIG:shared memory read exceeds the size limit",
            ),
            (E::HostMediumUnreadable, "EBADF:Failed to read image file"),
            (E::MissingWidth, "EINVAL:missing width (s)"),
            (E::MissingHeight, "EINVAL:missing height (v)"),
            (E::ZeroDimension, "EINVAL:zero dimension"),
            (
                E::ImageDimensionsTooLarge,
                "EINVAL:image dimensions too large",
            ),
            (E::ImageTooLargeToDecode, "ENOMEM:image too large to decode"),
            (
                E::RelativePlacementVirtual,
                "EINVAL:relative placement cannot be virtual",
            ),
            (
                E::RelativePlacementSelfParent,
                "EINVAL:a placement cannot be its own parent",
            ),
            (
                E::ParentPlacementNotFound,
                "ENOPARENT:parent placement not found",
            ),
            (
                E::RelativePlacementCycle,
                "ECYCLE:relative placement would form a cycle",
            ),
            (
                E::RelativePlacementTooDeep,
                "ETOODEEP:relative placement chain too deep",
            ),
            (E::BaseFrameNotFound, "ENOENT:base frame not found"),
            (E::EditFrameNotFound, "ENOENT:edit frame not found"),
            (E::MissingSourceFrame, "EINVAL:missing source frame (r)"),
            (
                E::MissingDestinationFrame,
                "EINVAL:missing destination frame (c)",
            ),
            (E::FrameNotFound, "ENOENT:frame not found"),
            (E::OverlappingRects, "EINVAL:overlapping same-frame rects"),
            (E::SourceRectOutOfBounds, "EINVAL:source rect out of bounds"),
            (
                E::DestinationFrameNotFound,
                "ENOENT:destination frame not found",
            ),
            (E::RectOutOfBounds, "EINVAL:rect out of bounds"),
            (
                E::AnimationFrameStorageFull,
                "ENOSPC:animation frame storage is full",
            ),
        ];
        for (error, wire) in table {
            assert_eq!(error.to_string(), wire, "{error:?}");
        }
    }

    #[test]
    fn a_self_parent_refusal_is_einval_and_distinct_from_the_other_relative_errors() {
        use KittyGraphicsError as E;
        let self_parent = E::RelativePlacementSelfParent.to_string();
        assert!(self_parent.starts_with("EINVAL:"), "{self_parent}");
        for other in [
            E::RelativePlacementVirtual,
            E::ParentPlacementNotFound,
            E::RelativePlacementCycle,
            E::RelativePlacementTooDeep,
        ] {
            assert_ne!(self_parent, other.to_string(), "{other:?}");
        }
    }

    #[test]
    fn indexed_colour_refusals_have_the_exact_wire_text() {
        use KittyGraphicsError as E;
        assert_eq!(
            E::IndexedAnimationUnsupported.to_string(),
            "EINVAL:animation is not supported for indexed colour images"
        );
        assert_eq!(
            E::IndexedCompositionUnsupported.to_string(),
            "EINVAL:composition is not supported for indexed colour images"
        );
    }

    #[test]
    fn graphics_error_reply_body_carries_the_wire_text() {
        let resp = format_kitty_response_body(
            KittyResponseId {
                image_id: 5,
                image_number: None,
                placement_id: None,
                frame_number: None,
            },
            Err(KittyGraphicsError::NoPayload),
        );
        assert_eq!(resp, "Gi=5;ENODATA:no payload");
    }

    #[test]
    fn parse_all_delete_targets() {
        // (char, expected positional target, expected delete_free_data)
        let targets = [
            (b'a', KittyDeleteTarget::All, false),
            (b'A', KittyDeleteTarget::All, true),
            (b'i', KittyDeleteTarget::ById, false),
            (b'I', KittyDeleteTarget::ById, true),
            (b'n', KittyDeleteTarget::ByNumber, false),
            (b'N', KittyDeleteTarget::ByNumber, true),
            (b'c', KittyDeleteTarget::AtCursor, false),
            (b'C', KittyDeleteTarget::AtCursor, true),
            (b'f', KittyDeleteTarget::Frames, false),
            (b'F', KittyDeleteTarget::Frames, true),
            (b'p', KittyDeleteTarget::AtCell, false),
            (b'P', KittyDeleteTarget::AtCell, true),
            (b'q', KittyDeleteTarget::AtCellZIndex, false),
            (b'Q', KittyDeleteTarget::AtCellZIndex, true),
            (b'r', KittyDeleteTarget::IdRange, false),
            (b'R', KittyDeleteTarget::IdRange, true),
            (b'x', KittyDeleteTarget::InColumn, false),
            (b'X', KittyDeleteTarget::InColumn, true),
            (b'y', KittyDeleteTarget::InRow, false),
            (b'Y', KittyDeleteTarget::InRow, true),
            (b'z', KittyDeleteTarget::AtZIndex, false),
            (b'Z', KittyDeleteTarget::AtZIndex, true),
        ];

        for (ch, expected, expected_free_data) in targets {
            let apc = make_apc(&format!("a=d,d={}", ch as char), "");
            let cmd = parse_kitty_graphics(&apc).unwrap();
            assert_eq!(
                cmd.control.delete_target,
                Some(expected),
                "Failed for delete target '{}'",
                ch as char
            );
            assert_eq!(
                cmd.control.delete_free_data, expected_free_data,
                "Failed delete_free_data for delete target '{}'",
                ch as char
            );
        }
    }

    #[test]
    fn parse_all_actions() {
        let actions = [
            (b'q', KittyAction::Query),
            (b't', KittyAction::Transmit),
            (b'T', KittyAction::TransmitAndDisplay),
            (b'p', KittyAction::Put),
            (b'd', KittyAction::Delete),
            (b'f', KittyAction::AnimationFrame),
            (b'a', KittyAction::AnimationControl),
            (b'c', KittyAction::AnimationCompose),
        ];

        for (ch, expected) in actions {
            let apc = make_apc(&format!("a={}", ch as char), "");
            let cmd = parse_kitty_graphics(&apc).unwrap();
            assert_eq!(
                cmd.control.action,
                Some(expected),
                "Failed for action '{}'",
                ch as char
            );
        }
    }

    #[test]
    fn parse_all_formats() {
        let formats = [
            ("8", KittyFormat::Indexed8),
            ("16", KittyFormat::IndexedAlpha16),
            ("24", KittyFormat::Rgb),
            ("32", KittyFormat::Rgba),
            ("100", KittyFormat::Png),
        ];

        for (val, expected) in formats {
            let apc = make_apc(&format!("f={val}"), "AAAA");
            let cmd = parse_kitty_graphics(&apc).unwrap();
            assert_eq!(
                cmd.control.format,
                Some(expected),
                "Failed for format '{val}'"
            );
        }
    }

    #[test]
    fn parse_all_transmissions() {
        let transmissions = [
            (b'd', KittyTransmission::Direct),
            (b'f', KittyTransmission::File),
            (b't', KittyTransmission::TempFile),
            (b's', KittyTransmission::SharedMemory),
        ];

        for (ch, expected) in transmissions {
            let apc = make_apc(&format!("t={}", ch as char), "AAAA");
            let cmd = parse_kitty_graphics(&apc).unwrap();
            assert_eq!(
                cmd.control.transmission,
                Some(expected),
                "Failed for transmission '{}'",
                ch as char
            );
        }
    }

    #[test]
    fn parse_z_index_negative() {
        let apc = make_apc("a=p,i=1,z=-5", "");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.z_index, Some(-5));
    }

    #[test]
    fn parse_compression_zlib() {
        let apc = make_apc("a=t,o=z,i=1", "AAAA");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.compression, Some(KittyCompression::Zlib));
    }

    #[test]
    fn error_unknown_compression() {
        let apc = make_apc("o=x", "AAAA");
        let err = parse_kitty_graphics(&apc).unwrap_err();
        assert_eq!(err, KittyParseError::UnknownCompression(b'x'));
    }

    #[test]
    fn parse_unicode_placeholder() {
        let apc = make_apc("a=T,U=1,i=1", "AAAA");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert!(cmd.control.unicode_placeholder);
    }

    #[test]
    fn usage_hint_defaults_to_persistent_when_absent() {
        let cmd = parse_kitty_graphics(&make_apc("a=t,i=1", "AAAA")).unwrap();
        assert_eq!(cmd.control.usage_hint, ImageUsageHint::Persistent);
    }

    #[test]
    fn usage_hint_one_is_transient() {
        let cmd = parse_kitty_graphics(&make_apc("a=t,i=1,N=1", "AAAA")).unwrap();
        assert_eq!(cmd.control.usage_hint, ImageUsageHint::Transient);
        assert!(cmd.control.usage_hint.is_transient());
    }

    #[test]
    fn usage_hint_zero_is_persistent() {
        let cmd = parse_kitty_graphics(&make_apc("a=t,i=1,N=0", "AAAA")).unwrap();
        assert_eq!(cmd.control.usage_hint, ImageUsageHint::Persistent);
    }

    #[test]
    fn usage_hint_undefined_bits_are_ignored() {
        // Bit 0 decides; every other bit is reserved and parses cleanly.
        let even = parse_kitty_graphics(&make_apc("a=t,i=1,N=2", "AAAA")).unwrap();
        assert_eq!(even.control.usage_hint, ImageUsageHint::Persistent);
        let odd = parse_kitty_graphics(&make_apc("a=t,i=1,N=7", "AAAA")).unwrap();
        assert_eq!(odd.control.usage_hint, ImageUsageHint::Transient);
    }

    #[test]
    fn usage_hint_non_numeric_is_a_parse_error() {
        let err = parse_kitty_graphics(&make_apc("a=t,i=1,N=x", "AAAA")).unwrap_err();
        assert_eq!(err, KittyParseError::InvalidInteger("x".to_owned()));
        assert!(parse_kitty_graphics(&make_apc("a=t,i=1,N=-1", "AAAA")).is_err());
    }

    #[test]
    fn usage_hint_merge_is_transient_if_either_is() {
        use ImageUsageHint::{Persistent, Transient};
        assert_eq!(Persistent.merged_with(Persistent), Persistent);
        assert_eq!(Persistent.merged_with(Transient), Transient);
        assert_eq!(Transient.merged_with(Persistent), Transient);
        assert_eq!(Transient.merged_with(Transient), Transient);
    }

    #[test]
    fn parse_source_rect_and_offsets() {
        let apc = make_apc("a=p,i=1,x=10,y=20,w=100,h=50,X=2,Y=3", "");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.src_x, Some(10));
        assert_eq!(cmd.control.src_y, Some(20));
        assert_eq!(cmd.control.src_rect_width, Some(100));
        assert_eq!(cmd.control.src_rect_height, Some(50));
        assert_eq!(cmd.control.cell_x_offset, Some(2));
        assert_eq!(cmd.control.cell_y_offset, Some(3));
    }

    #[test]
    fn parse_data_size() {
        let apc = make_apc("a=t,S=65536,i=1", "AAAA");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.data_size, Some(65536));
    }

    #[test]
    fn parse_data_offset() {
        let apc = make_apc("a=t,O=123,i=1", "AAAA");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.data_offset, Some(123));
    }

    #[test]
    fn parse_image_number() {
        let apc = make_apc("I=999", "AAAA");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.image_number, Some(999));
    }

    #[test]
    fn parse_placement_id() {
        let apc = make_apc("a=p,i=1,p=7", "");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.placement_id, Some(7));
    }

    #[test]
    fn parse_relative_placement_keys() {
        // P and Q are unsigned (u32); H and V are signed (i32).
        let apc = make_apc("a=p,i=1,P=5,Q=3,H=-2,V=4", "");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.action, Some(KittyAction::Put));
        assert_eq!(cmd.control.image_id, Some(1));
        assert_eq!(cmd.control.parent_image_id, Some(5));
        assert_eq!(cmd.control.parent_placement_id, Some(3));
        assert_eq!(cmd.control.h_offset, Some(-2));
        assert_eq!(cmd.control.v_offset, Some(4));
    }

    #[test]
    fn unknown_keys_are_ignored() {
        // 'Z' is not a known key; should be silently ignored
        let apc = make_apc("a=t,Z=99,i=1", "AAAA");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.action, Some(KittyAction::Transmit));
        assert_eq!(cmd.control.image_id, Some(1));
    }

    // --- Pinned behaviour: must survive the tokenizer migration ---

    #[test]
    fn multi_byte_key_uses_first_byte() {
        // Known quirk: only the key's first byte is used,
        // so `ixyz=7` is read as `i=7`.
        let apc = make_apc("ixyz=7", "");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.image_id, Some(7));
    }

    #[test]
    fn multi_byte_key_abc_is_accepted_as_action_key() {
        // `abc=q` is read as `a=q`.
        let apc = make_apc("abc=q", "");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.action, Some(KittyAction::Query));
    }

    #[test]
    fn multi_char_value_uses_first_byte_for_char_keys() {
        // `a=tXYZ` is accepted as `a=t`.
        let apc = make_apc("a=tXYZ", "");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.action, Some(KittyAction::Transmit));
    }

    #[test]
    fn duplicate_keys_last_wins() {
        let apc = make_apc("i=1,i=2,a=t,a=p", "");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.image_id, Some(2));
        assert_eq!(cmd.control.action, Some(KittyAction::Put));
    }

    #[test]
    fn invalid_control_pair_payloads_carry_the_token() {
        for (control, token) in [
            ("abc", "abc"),
            ("a=", "a="),
            ("=x", "=x"),
            ("=", "="),
            ("a=t,i=", "i="),
        ] {
            let err = parse_control_data(control.as_bytes()).unwrap_err();
            assert_eq!(
                err,
                KittyParseError::InvalidControlPair(token.to_owned()),
                "control {control:?}"
            );
        }
    }

    #[test]
    fn value_may_contain_equals() {
        // Only the first `=` splits; the rest belongs to the value, which
        // `parse_u32` then rejects.
        let err = parse_control_data(b"i=1=2").unwrap_err();
        assert_eq!(err, KittyParseError::InvalidInteger("1=2".to_owned()));
    }

    // --- Control item cap ---

    fn repeated_control(count: usize) -> Vec<u8> {
        vec!["i=1"; count].join(",").into_bytes()
    }

    #[test]
    fn control_data_at_item_cap_is_accepted() {
        let control = repeated_control(MAX_KITTY_CONTROL_ITEMS);
        assert!(parse_control_data(&control).is_ok());
    }

    #[test]
    fn control_data_over_item_cap_is_rejected() {
        let control = repeated_control(MAX_KITTY_CONTROL_ITEMS + 1);
        let err = parse_control_data(&control).unwrap_err();
        assert_eq!(
            err,
            KittyParseError::TooManyControlItems {
                max: MAX_KITTY_CONTROL_ITEMS
            }
        );
    }

    #[test]
    fn empty_segments_do_not_count_toward_control_cap() {
        let control = vec!["i=1"; MAX_KITTY_CONTROL_ITEMS].join(",,").into_bytes();
        assert!(parse_control_data(&control).is_ok());
    }

    #[test]
    fn earlier_malformed_pair_wins_over_cap() {
        let mut control = b"abc,".to_vec();
        control.extend(repeated_control(MAX_KITTY_CONTROL_ITEMS + 1));
        let err = parse_control_data(&control).unwrap_err();
        assert_eq!(err, KittyParseError::InvalidControlPair("abc".to_owned()));
    }

    #[test]
    fn display_all_error_variants() {
        let errors = [
            KittyParseError::NotKittyGraphics,
            KittyParseError::InvalidControlPair("test".into()),
            KittyParseError::UnknownAction(b'Z'),
            KittyParseError::UnknownFormat(99),
            KittyParseError::UnknownTransmission(b'Z'),
            KittyParseError::UnknownDeleteTarget(b'9'),
            KittyParseError::InvalidInteger("abc".into()),
            KittyParseError::UnknownCompression(b'x'),
            KittyParseError::TooManyControlItems { max: 64 },
        ];
        for e in &errors {
            let s = format!("{e}");
            assert_ne!(s, "");
        }
    }

    // --- parse_u32 / parse_i32 with non-UTF-8 bytes ---

    #[test]
    fn parse_u32_non_utf8_bytes() {
        // parse_u32 is private but reachable via apply_control_pair through
        // parse_kitty_graphics. We inject invalid UTF-8 in the value position of
        // a numeric key ('s' = src_width) via a hand-crafted APC.
        // The value bytes \xff\xfe are not valid UTF-8 → InvalidInteger.
        let mut apc = Vec::new();
        apc.push(b'_');
        apc.push(b'G');
        // control data: "s=\xff\xfe"
        apc.extend_from_slice(b"s=");
        apc.push(0xff);
        apc.push(0xfe);
        apc.push(0x1b);
        apc.push(b'\\');
        let err = parse_kitty_graphics(&apc).unwrap_err();
        assert!(matches!(err, KittyParseError::InvalidInteger(_)));
    }

    #[test]
    fn parse_i32_non_utf8_bytes() {
        // Same approach for 'z' (z_index) which uses parse_i32.
        let mut apc = Vec::new();
        apc.push(b'_');
        apc.push(b'G');
        // control data: "z=\xff\xfe"
        apc.extend_from_slice(b"z=");
        apc.push(0xff);
        apc.push(0xfe);
        apc.push(0x1b);
        apc.push(b'\\');
        let err = parse_kitty_graphics(&apc).unwrap_err();
        assert!(matches!(err, KittyParseError::InvalidInteger(_)));
    }

    #[test]
    fn apply_control_pair_empty_value_via_raw_control_data() {
        // Build a sequence where the value is empty AFTER the '=' (i.e. "a=")
        // but a subsequent comma makes the pair non-empty from split perspective.
        // The key 'a' with an empty value must trigger InvalidControlPair from
        // apply_control_pair (line 320), not from the eq_pos check in parse_control_data.
        //
        // To hit apply_control_pair's empty-value check directly we need a pair
        // like "a=," which after splitting on ',' becomes ["a=", ""].
        // For "a=": eq_pos=1, pair.len()=2, eq_pos+1 == pair.len() → hits the
        // parse_control_data guard at line 377, not apply_control_pair.
        //
        // To hit apply_control_pair we need eq_pos+1 < pair.len() but value is
        // still empty — that can't happen with a normal split. Instead we use
        // the fact that `apply_control_pair` checks `value.is_empty()` explicitly.
        // We reach it directly via parse_kitty_graphics with a fabricated key.
        //
        // Craft: "k=x" where k is an unknown key (silently ignored) followed by a
        // leading comma: ",a=t" — the leading comma produces an empty pair which
        // is skipped (the `if pair.is_empty() { continue }` at line 368-370).
        let apc = make_apc(",a=t", "");
        // The leading comma produces an empty pair → continue (no error); "a=t" parses fine.
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.action, Some(KittyAction::Transmit));
    }

    #[test]
    fn parse_control_data_empty_pair_continue() {
        // Trailing comma: ",," in control → two empty pairs, both skipped via `continue`.
        let apc = make_apc("a=t,,i=1", "");
        let cmd = parse_kitty_graphics(&apc).unwrap();
        assert_eq!(cmd.control.action, Some(KittyAction::Transmit));
        assert_eq!(cmd.control.image_id, Some(1));
    }

    #[test]
    fn parse_kitty_graphics_non_utf8_payload() {
        // A payload with non-UTF-8 bytes triggers the UTF-8 check in parse_kitty_graphics.
        let mut apc = Vec::new();
        apc.push(b'_');
        apc.push(b'G');
        apc.extend_from_slice(b"a=t;"); // valid control, then ';' payload separator
        // Non-UTF-8 payload bytes
        apc.push(0xff);
        apc.push(0xfe);
        apc.push(0x1b);
        apc.push(b'\\');
        let err = parse_kitty_graphics(&apc).unwrap_err();
        assert!(matches!(err, KittyParseError::InvalidControlPair(_)));
    }

    // ------------------------------------------------------------------
    // Feature query (`a=q` with `e=`)
    // ------------------------------------------------------------------

    #[test]
    fn parse_feature_query_target_maps_every_action_letter() {
        for (letter, action) in [
            ('q', KittyAction::Query),
            ('t', KittyAction::Transmit),
            ('T', KittyAction::TransmitAndDisplay),
            ('p', KittyAction::Put),
            ('d', KittyAction::Delete),
            ('f', KittyAction::AnimationFrame),
            ('a', KittyAction::AnimationControl),
            ('c', KittyAction::AnimationCompose),
        ] {
            let cmd = parse_kitty_graphics(&make_apc(&format!("a=q,i=1,e={letter}"), "")).unwrap();
            assert_eq!(
                cmd.control.feature_query,
                Some(FeatureQueryTarget::Action(action)),
                "e={letter}"
            );
            assert_eq!(action.letter(), letter, "the letter round-trips");
        }
    }

    #[test]
    fn parse_feature_query_target_keeps_a_non_action_letter() {
        for letter in *b"zZx" {
            let control = format!("a=q,i=1,e={}", char::from(letter));
            let cmd = parse_kitty_graphics(&make_apc(&control, "")).unwrap();
            assert_eq!(
                cmd.control.feature_query,
                Some(FeatureQueryTarget::Unknown(letter))
            );
        }
    }

    #[test]
    fn parse_feature_query_target_rejects_a_non_letter() {
        for value in ["1", "-", "%", "=", "\u{e9}"] {
            let err =
                parse_kitty_graphics(&make_apc(&format!("a=q,i=1,e={value}"), "")).unwrap_err();
            assert!(
                matches!(err, KittyParseError::InvalidControlPair(_)),
                "e={value:?} must be a parse error, got {err:?}"
            );
        }
    }

    #[test]
    fn parse_feature_query_target_error_does_not_echo_the_value() {
        let err = parse_kitty_graphics(&make_apc("a=q,i=1,e=%", "")).unwrap_err();
        assert!(!err.to_string().contains('%'), "{err}");
    }

    #[test]
    fn feature_query_is_absent_by_default() {
        let cmd = parse_kitty_graphics(&make_apc("a=q,i=1", "AAAA")).unwrap();
        assert_eq!(cmd.control.feature_query, None);
    }

    /// The reply body to `a=q,i=31,<query>` from a host that `files` the
    /// file media.
    fn feature_reply_with(query: &str, files: HostMediaOffer) -> String {
        let cmd = parse_kitty_graphics(&make_apc(&format!("a=q,i=31,{query}"), "AAAA")).unwrap();
        let target = cmd.control.feature_query.expect("the query names e=");
        format_feature_query_reply_body(31, target, &cmd.control, files)
    }

    /// [`feature_reply_with`] for a host that refuses file media.
    fn feature_reply(query: &str) -> String {
        feature_reply_with(query, HostMediaOffer::Withheld)
    }

    #[test]
    fn feature_query_spec_example_unicode_placeholder_and_cursor_policy() {
        assert_eq!(feature_reply("e=T,U=1,C=1"), "Gi=31,e=T,C=1,U=1;OK");
    }

    #[test]
    fn feature_query_spec_example_animation_frame_and_overwrite_mode() {
        assert_eq!(feature_reply("e=f,r=1,X=1"), "Gi=31,e=f,X=1,r=1;OK");
    }

    #[test]
    fn feature_query_reports_the_image_id_and_e_first_then_keys_in_ascii_order() {
        assert_eq!(
            feature_reply(
                "e=T,z=3,y=2,x=1,w=5,v=6,s=7,r=8,p=9,o=z,h=4,f=24,c=3,Y=2,X=1,V=-1,U=1,S=9,Q=2,P=1,O=3,N=1,H=-2,C=1"
            ),
            "Gi=31,e=T,C=1,H=-2,N=1,O=3,P=1,Q=2,S=9,U=1,V=-1,X=1,Y=2,c=3,f=24,h=4,o=z,p=9,r=8,s=7,v=6,w=5,x=1,y=2,z=3;OK"
        );
    }

    #[test]
    fn feature_query_without_other_keys_reports_only_e() {
        for letter in ["t", "T", "q", "p", "d", "f", "a", "c"] {
            assert_eq!(
                feature_reply(&format!("e={letter}")),
                format!("Gi=31,e={letter};OK")
            );
        }
    }

    #[test]
    fn feature_query_for_a_non_action_letter_has_no_e_and_no_keys() {
        assert_eq!(feature_reply("e=z,f=24,s=1,U=1"), "Gi=31;OK");
        assert_eq!(feature_reply("e=Z"), "Gi=31;OK");
    }

    #[test]
    fn feature_query_omits_default_valued_keys_even_when_sent() {
        assert_eq!(
            feature_reply_with(
                "e=T,t=d,f=32,x=0,y=0,X=0,s=0,C=0,U=0,p=0,N=0,z=0",
                HostMediaOffer::Offered
            ),
            "Gi=31,e=T;OK"
        );
        assert_eq!(feature_reply("e=d,d=a,x=0,z=0"), "Gi=31,e=d;OK");
    }

    #[test]
    fn feature_query_never_echoes_a_i_i_m_or_q() {
        assert_eq!(feature_reply("e=t,m=1,q=1,I=0"), "Gi=31,e=t;OK");
    }

    #[test]
    fn feature_query_reports_f8_and_f16_for_loads_but_not_for_frames() {
        for load in ["t", "q", "T"] {
            assert_eq!(
                feature_reply(&format!("e={load},f=8")),
                format!("Gi=31,e={load},f=8;OK")
            );
            assert_eq!(
                feature_reply(&format!("e={load},f=16")),
                format!("Gi=31,e={load},f=16;OK")
            );
        }
        assert_eq!(feature_reply("e=f,f=8"), "Gi=31,e=f;OK");
        assert_eq!(feature_reply("e=f,f=16"), "Gi=31,e=f;OK");
        assert_eq!(feature_reply("e=f,f=24"), "Gi=31,e=f,f=24;OK");
        assert_eq!(feature_reply("e=f,f=100"), "Gi=31,e=f,f=100;OK");
    }

    #[test]
    fn feature_query_reports_z_signed_for_frames_animation_placements_and_delete_only() {
        assert_eq!(feature_reply("e=f,z=-1"), "Gi=31,e=f,z=-1;OK");
        assert_eq!(feature_reply("e=a,z=-1"), "Gi=31,e=a,z=-1;OK");
        assert_eq!(feature_reply("e=a,z=40"), "Gi=31,e=a,z=40;OK");
        assert_eq!(feature_reply("e=d,z=-5"), "Gi=31,e=d,z=-5;OK");
        // A placement's `z` picks its layer, so it is supported on both
        // actions that create one, with any sign.
        for placement in ["T", "p"] {
            for z in ["-1073741825", "-5", "3"] {
                assert_eq!(
                    feature_reply(&format!("e={placement},z={z}")),
                    format!("Gi=31,e={placement},z={z};OK"),
                    "z={z} is reported for e={placement}"
                );
            }
        }
        // Actions that do not read `z` never report it.
        for withheld in ["t", "q", "c"] {
            assert_eq!(
                feature_reply(&format!("e={withheld},z=-1")),
                format!("Gi=31,e={withheld};OK"),
                "z is not reported for e={withheld}"
            );
        }
    }

    #[test]
    fn feature_query_does_not_report_a_placement_z_of_zero() {
        for placement in ["T", "p"] {
            assert_eq!(
                feature_reply(&format!("e={placement},z=0")),
                format!("Gi=31,e={placement};OK"),
                "z=0 is the default for e={placement}"
            );
        }
    }

    #[test]
    fn feature_query_host_media_follow_the_file_transmission_policy() {
        for target in ["t", "T", "q", "f"] {
            for (medium, letter) in [("f", "f"), ("t", "t"), ("s", "s")] {
                let query = format!("e={target},t={medium}");
                assert_eq!(
                    feature_reply_with(&query, HostMediaOffer::Withheld),
                    format!("Gi=31,e={target};OK"),
                    "t={medium} is omitted while file media are refused (e={target})"
                );
                // OpenBSD refuses `t=s` whatever the policy says.
                let expected = if cfg!(target_os = "openbsd") && medium == "s" {
                    format!("Gi=31,e={target};OK")
                } else {
                    format!("Gi=31,e={target},t={letter};OK")
                };
                assert_eq!(
                    feature_reply_with(&query, HostMediaOffer::Offered),
                    expected,
                    "t={medium} is reported once file media are allowed (e={target})"
                );
            }
        }
    }

    #[test]
    fn feature_query_ignores_t_for_actions_that_do_not_load() {
        assert_eq!(
            feature_reply_with("e=p,t=f", HostMediaOffer::Offered),
            "Gi=31,e=p;OK"
        );
        assert_eq!(
            feature_reply_with("e=a,t=f", HostMediaOffer::Offered),
            "Gi=31,e=a;OK"
        );
    }

    #[test]
    fn feature_query_usage_hint_is_reported_as_one_for_loads_only() {
        for load in ["t", "T", "q", "f"] {
            assert_eq!(
                feature_reply(&format!("e={load},N=1")),
                format!("Gi=31,e={load},N=1;OK")
            );
            assert_eq!(
                feature_reply(&format!("e={load},N=2")),
                format!("Gi=31,e={load};OK"),
                "N=2 has no defined bit"
            );
        }
        assert_eq!(feature_reply("e=p,N=1"), "Gi=31,e=p;OK");
        assert_eq!(feature_reply("e=a,N=1"), "Gi=31,e=a;OK");
    }

    #[test]
    fn feature_query_flag_keys_are_reported_only_when_sent_as_exactly_one() {
        // N is a bitmask whose bit 0 behaves as transient, and C and U act on
        // any non-zero value; the reply still only claims the value 1.
        assert_eq!(feature_reply("e=T,N=3"), "Gi=31,e=T;OK");
        assert_eq!(feature_reply("e=T,N=1"), "Gi=31,e=T,N=1;OK");
        assert_eq!(feature_reply("e=T,C=2"), "Gi=31,e=T;OK");
        assert_eq!(feature_reply("e=T,C=1"), "Gi=31,e=T,C=1;OK");
        assert_eq!(feature_reply("e=T,U=2"), "Gi=31,e=T;OK");
        assert_eq!(feature_reply("e=T,U=1"), "Gi=31,e=T,U=1;OK");
        assert_eq!(feature_reply("e=p,C=2,U=2"), "Gi=31,e=p;OK");
        assert_eq!(feature_reply("e=c,C=2"), "Gi=31,e=c;OK");
        assert_eq!(feature_reply("e=c,C=1"), "Gi=31,e=c,C=1;OK");
        // The overwrite composition mode of a frame is `X=1` and nothing else.
        assert_eq!(feature_reply("e=f,X=2"), "Gi=31,e=f;OK");
        assert_eq!(feature_reply("e=f,X=1"), "Gi=31,e=f,X=1;OK");
    }

    #[test]
    fn sent_values_keep_the_wire_value_without_changing_the_parsed_flags() {
        let cmd = parse_kitty_graphics(&make_apc("a=T,N=3,C=2,U=5", "")).unwrap();
        assert_eq!(cmd.control.usage_hint, ImageUsageHint::Transient);
        assert!(cmd.control.no_cursor_movement);
        assert!(cmd.control.unicode_placeholder);
        assert_eq!(
            cmd.control.sent_values,
            SentFlagValues {
                usage_hint: Some(3),
                no_cursor_movement: Some(2),
                unicode_placeholder: Some(5),
            }
        );

        let absent = parse_kitty_graphics(&make_apc("a=T", "")).unwrap();
        assert_eq!(absent.control.sent_values, SentFlagValues::default());
    }

    #[test]
    fn feature_query_load_keys_for_transmit_and_query() {
        for target in ["t", "q"] {
            assert_eq!(
                feature_reply(&format!("e={target},f=100,o=z,s=2,v=3,S=40,O=8")),
                format!("Gi=31,e={target},O=8,S=40,f=100,o=z,s=2,v=3;OK")
            );
            // Placement keys do not belong to a plain transmission.
            assert_eq!(
                feature_reply(&format!(
                    "e={target},x=1,y=1,w=1,h=1,X=1,Y=1,C=1,p=1,c=1,r=1,U=1,P=1,Q=1,H=1,V=1"
                )),
                format!("Gi=31,e={target};OK")
            );
        }
    }

    #[test]
    fn feature_query_put_reports_placement_keys_only() {
        assert_eq!(
            feature_reply(
                "e=p,x=1,y=2,w=3,h=4,X=5,Y=6,C=1,p=7,c=8,r=9,U=1,P=2,Q=3,H=-1,V=-2,f=24,s=1,t=f,N=1,z=1"
            ),
            "Gi=31,e=p,C=1,H=-1,P=2,Q=3,U=1,V=-2,X=5,Y=6,c=8,h=4,p=7,r=9,w=3,x=1,y=2,z=1;OK"
        );
    }

    #[test]
    fn feature_query_animation_control_reports_state_frame_gap_and_loops() {
        assert_eq!(
            feature_reply("e=a,s=3,r=2,z=-1,c=4,v=5,x=9,X=1"),
            "Gi=31,e=a,c=4,r=2,s=3,v=5,z=-1;OK"
        );
        assert_eq!(feature_reply("e=a,s=1"), "Gi=31,e=a,s=1;OK");
        assert_eq!(feature_reply("e=a,s=4"), "Gi=31,e=a;OK", "s is a state 1-3");
    }

    #[test]
    fn feature_query_frame_composition_mode_reports_only_overwrite() {
        assert_eq!(feature_reply("e=f,X=1"), "Gi=31,e=f,X=1;OK");
        assert_eq!(feature_reply("e=f,X=2"), "Gi=31,e=f;OK");
        assert_eq!(
            feature_reply("e=f,Y=16777215,x=1,y=2,c=3,r=4"),
            "Gi=31,e=f,Y=16777215,c=3,r=4,x=1,y=2;OK"
        );
    }

    #[test]
    fn feature_query_compose_reports_rects_offsets_and_blend() {
        assert_eq!(
            feature_reply("e=c,r=1,c=2,x=3,y=4,w=5,h=6,X=7,Y=8,C=1"),
            "Gi=31,e=c,C=1,X=7,Y=8,c=2,h=6,r=1,w=5,x=3,y=4;OK"
        );
    }

    #[test]
    fn feature_query_delete_reports_target_case_and_coordinates() {
        assert_eq!(feature_reply("e=d,d=i"), "Gi=31,e=d,d=i;OK");
        assert_eq!(feature_reply("e=d,d=Z,z=-1"), "Gi=31,e=d,d=Z,z=-1;OK");
        assert_eq!(feature_reply("e=d,d=A"), "Gi=31,e=d,d=A;OK");
        assert_eq!(feature_reply("e=d,d=r,x=3,y=9"), "Gi=31,e=d,d=r,x=3,y=9;OK");
        for letter in "ainNcCfFpPqQrRxXyYzZ".chars() {
            assert_eq!(
                feature_reply(&format!("e=d,d={letter}")),
                if letter == 'a' {
                    "Gi=31,e=d;OK".to_owned()
                } else {
                    format!("Gi=31,e=d,d={letter};OK")
                },
                "d={letter}"
            );
        }
    }

    #[test]
    fn feature_query_reply_is_built_from_the_keys_never_the_payload() {
        let cmd = parse_kitty_graphics(&make_apc("a=q,i=31,e=T,s=1", "c2VjcmV0")).unwrap();
        let reply = format_feature_query_reply_body(
            31,
            FeatureQueryTarget::Action(KittyAction::TransmitAndDisplay),
            &cmd.control,
            HostMediaOffer::Withheld,
        );
        assert_eq!(reply, "Gi=31,e=T,s=1;OK");
    }
}

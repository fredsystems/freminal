// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The kitty text sizing protocol (`OSC 66 ; metadata ; text ST`) for
//! [`TerminalHandler`].
//!
//! The text of a sequence is stream content: nothing here logs it, only its
//! length.
//!
//! There are three shapes:
//!
//! - no explicit width, scale 1 and no fraction is ordinary text, segmented on
//!   its own;
//! - no explicit width with a larger scale or a fractional scale makes each
//!   cell of the text its own block, as wide as the cell is naturally, times
//!   the scale, and as many rows tall as the scale;
//! - an explicit width makes all the text one block, that width times the
//!   scale wide and as many rows tall as the scale.
//!
//! An OSC 66 sequence never updates the character REP repeats.

use freminal_buffer::buffer::MulticellBlock;
use freminal_common::buffer_states::{
    cell_width::WidthSource,
    tchar::TChar,
    text_sizing::{TextScale, TextSizing, TextSizingText},
    unicode_cells::{self, Segmenter},
};

use super::TerminalHandler;

impl TerminalHandler {
    /// Draw one validated text sizing sequence at the cursor.
    pub(super) fn handle_text_sizing(&mut self, sizing: TextSizing, text: &TextSizingText) {
        // Only the length is logged: the text is whatever the program sent.
        tracing::debug!("OSC 66 text sizing (text length {})", text.len());

        // Discarded code points are removed, as they are from any other text.
        let decoded = unicode_cells::decode_terminal_text(text.as_str().as_bytes());
        if decoded.is_empty() {
            return;
        }

        if !sizing.width.is_natural() {
            self.insert_explicit_width_block(sizing, &decoded);
        } else if sizing.fractional.is_some() || sizing.scale != TextScale::default() {
            self.insert_natural_width_blocks(sizing, &decoded);
        } else {
            self.insert_unsized_text(sizing, &decoded);
        }
    }

    /// Text with no explicit width and no fraction: ordinary text, except that
    /// it is segmented on its own. A leading zero-width code point is
    /// discarded and never joins the cell before the cursor.
    fn insert_unsized_text(&mut self, sizing: TextSizing, decoded: &str) {
        let segmented =
            Segmenter::segment_scaled(None, sizing.scale, decoded, self.buffer.clusters_mut());
        if segmented.clusters.is_empty() {
            return;
        }
        self.buffer
            .insert_clusters_in_mode(&segmented.clusters, self.insert_mode);
    }

    /// Text with a scale above 1 or a fractional scale, and no explicit width:
    /// each cell the text splits into becomes a block of its own natural width.
    fn insert_natural_width_blocks(&mut self, sizing: TextSizing, decoded: &str) {
        let segmented =
            Segmenter::segment_scaled(None, sizing.scale, decoded, self.buffer.clusters_mut());
        let blocks: Vec<MulticellBlock> = segmented
            .clusters
            .iter()
            .filter_map(|cluster| {
                Some(MulticellBlock {
                    text: cluster.text,
                    width: u8::try_from(cluster.width.columns()).ok()?,
                    source: WidthSource::Natural,
                })
            })
            .collect();
        self.buffer
            .insert_multicells(sizing, &blocks, self.insert_mode);
    }

    /// Text with an explicit width: all of it is one block of that many cells.
    ///
    /// A text the cluster table has no room for still makes the block, with
    /// U+FFFD as its text, so the layout the program asked for is kept. A text
    /// that cannot be a block's at all (over the length cap) discards the
    /// sequence.
    fn insert_explicit_width_block(&mut self, sizing: TextSizing, decoded: &str) {
        let Some(text) = TChar::from_block_text(decoded, self.buffer.clusters_mut()) else {
            tracing::debug!(
                "OSC 66 text sizing discarded: the text cannot be a block's (text length {})",
                decoded.len()
            );
            return;
        };
        let block = MulticellBlock {
            text,
            width: sizing.width.get(),
            source: WidthSource::Explicit,
        };
        self.buffer
            .insert_multicells(sizing, &[block], self.insert_mode);
    }
}

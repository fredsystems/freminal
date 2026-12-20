// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a pane's decoration buffer and atlas hold at the moment a frame is
//! logged, for the per-frame diagnostics of the `frame-profiling` build.
//!
//! The pane's own bookkeeping says what it believes it drew; this reads the
//! geometry that is actually in the buffers the GPU draws from, so a log can
//! show the two disagreeing.

use std::fmt::Write;

use super::RenderState;
use crate::gui::renderer::CURSOR_QUAD_FLOATS;

/// Floats per decoration vertex: `x, y, r, g, b, a`.
const FLOATS_PER_VERTEX: usize = 6;

/// How many cursor-coloured quads a log line lists before it stops.
const LISTED_QUADS: usize = 8;

/// The decoration buffer and the buffers beside it, as one log field.
///
/// Reports the quad count; the floats after the cursor range's start (the part
/// a cursor-only frame rewrites) and the range itself; where each quad of the
/// cursor's colour lies, as `index:(left,top,right,bottom)` in pane pixels
/// with a top-left origin and a `*` for one inside the rewritten part; the
/// foreground and background instance sizes; and the atlas layout epoch and
/// size.
pub(super) fn buffers_summary(rs: &RenderState, cursor_color: [f32; 4]) -> String {
    let range = rs.cursor_vert_range;
    let start = range.map_or(rs.deco_verts.len(), |r| r.start);
    let mut coloured = String::new();
    let mut listed = 0;
    let (quads, _) = rs.deco_verts.as_chunks::<CURSOR_QUAD_FLOATS>();
    for (index, quad) in quads.iter().enumerate() {
        let (vertices, _) = quad.as_chunks::<FLOATS_PER_VERTEX>();
        if !vertices.iter().all(|v| v[2..6] == cursor_color) || LISTED_QUADS <= listed {
            continue;
        }
        let xs = vertices.iter().map(|v| v[0]);
        let ys = vertices.iter().map(|v| v[1]);
        let in_tail = if start <= index * CURSOR_QUAD_FLOATS {
            "*"
        } else {
            ""
        };
        let _ = write!(
            coloured,
            " {index}{in_tail}:({:.1},{:.1},{:.1},{:.1})",
            xs.clone().fold(f32::MAX, f32::min),
            ys.clone().fold(f32::MAX, f32::min),
            xs.fold(f32::MIN, f32::max),
            ys.fold(f32::MIN, f32::max),
        );
        listed += 1;
    }
    format!(
        "deco_quads={} tail_floats={} cursor_range={:?} cursor_coloured=[{}] fg_floats={} bg_floats={} atlas_epoch={} atlas_size={}",
        quads.len(),
        rs.deco_verts.len().saturating_sub(start),
        range.map(|r| (r.start, r.len)),
        coloured.trim_start(),
        rs.fg_instances.len(),
        rs.bg_instances.len(),
        rs.atlas.layout_epoch(),
        rs.atlas.size(),
    )
}

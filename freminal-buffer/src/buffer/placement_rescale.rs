// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Re-deriving the extent of every placement after the cell pixel size
//! changes.
//!
//! A placement's footprint in cells (what damage, the snapshot's placement
//! list, deletes by geometry and the spill row all read) is computed from the
//! cell pixel size when the placement is made. The buffer knows no cell pixel
//! size, so it cannot recompute that footprint itself; the caller that does
//! knows it passes the rule in, and the buffer applies it to the real
//! placements of both screens, the parked one included.

use crate::{
    image_store::ImageStore,
    placement_store::{Placement, PlacementStore},
};

use super::Buffer;

impl Buffer {
    /// Apply `rescale` to every real placement of the active screen and of both
    /// parked screens, and return how many placements it changed.
    ///
    /// `rescale` receives a copy of the placement and the pixel size of the
    /// image it shows. It may change the copy's `size`, `subcell_offset` and
    /// `clip`; changes to anything else are ignored. A change is stored through
    /// [`PlacementStore::update`], so it advances that store's generation and
    /// the placement's revision, which is what makes the snapshot's placement
    /// list and the per-row damage marks follow. A placement left as it was is
    /// not touched, so a rescale that changes nothing leaves every generation
    /// alone.
    ///
    /// Virtual placements are never visited (the placeholder cells that show
    /// them define their extent), and a placement whose image is no longer
    /// stored is skipped.
    ///
    /// Costs O(placements), at most the per-screen placement cap on each
    /// screen.
    pub fn rescale_placements(
        &mut self,
        mut rescale: impl FnMut(&mut Placement, (u32, u32)),
    ) -> usize {
        let mut changed = rescale_store(&self.image_store, &mut self.placements, &mut rescale);
        for parked in [self.parked_primary.as_mut(), self.parked_alternate.as_mut()]
            .into_iter()
            .flatten()
        {
            changed += rescale_store(&parked.image_store, &mut parked.placements, &mut rescale);
        }
        changed
    }
}

/// [`Buffer::rescale_placements`] for one screen's stores.
fn rescale_store(
    images: &ImageStore,
    placements: &mut PlacementStore,
    rescale: &mut impl FnMut(&mut Placement, (u32, u32)),
) -> usize {
    let before: Vec<Placement> = placements.iter().copied().collect();
    let mut changed = 0;
    for old in before {
        let Some(image) = images.get(old.key.image_id) else {
            continue;
        };
        let mut new = old;
        rescale(&mut new, (image.width_px, image.height_px));
        if (new.size, new.subcell_offset, new.clip) == (old.size, old.subcell_offset, old.clip) {
            continue;
        }
        let stored = placements.update(old.instance, |slot| {
            slot.size = new.size;
            slot.subcell_offset = new.subcell_offset;
            slot.clip = new.clip;
        });
        if stored.is_some() {
            changed += 1;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;

    use crate::buffer::images::native_size;
    use crate::buffer::{Buffer, ImagePlacementMode, PlaceImageRequest};
    use crate::image_store::{
        AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, SubCellOffset,
        next_image_id,
    };
    use crate::placement_store::{PlacementKey, PlacementSize, RowClip, VirtualPlacement};

    const IMAGE_PX: (u32, u32) = (16, 32);

    fn image() -> InlineImage {
        InlineImage {
            id: next_image_id(),
            pixels: Arc::from(vec![0u8; 4]),
            pixel_format: ImagePixelFormat::Rgba8,
            width_px: IMAGE_PX.0,
            height_px: IMAGE_PX.1,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        }
    }

    /// Place a native-size kitty image on the active screen, `cols` x `rows`
    /// cells, returning the image id.
    fn place(buf: &mut Buffer, instance: u64, cols: usize, rows: usize) -> u64 {
        let image = image();
        let id = image.id;
        let _ = buf.place_image(
            image,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Kitty,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: instance,
                subcell_offset: Some(SubCellOffset { x: 3, y: 5 }),
                mode: ImagePlacementMode::Inline,
                size: native_size(cols, rows),
            },
        );
        id
    }

    fn only_size(buf: &Buffer) -> PlacementSize {
        buf.placements().iter().next().expect("one placement").size
    }

    fn grow_by_one_row(placement: &mut crate::placement_store::Placement, _px: (u32, u32)) {
        placement.size.rows += 1;
    }

    #[test]
    fn a_changed_size_is_stored_and_advances_the_generation_and_revision() {
        let mut buf = Buffer::new(20, 10);
        place(&mut buf, 1, 2, 2);
        let generation = buf.placements().generation();
        let revision = buf.placements().iter().next().unwrap().revision;

        let changed = buf.rescale_placements(grow_by_one_row);

        assert_eq!(changed, 1);
        assert_eq!(only_size(&buf).rows, 3);
        assert_ne!(buf.placements().generation(), generation);
        assert_ne!(buf.placements().iter().next().unwrap().revision, revision);
    }

    #[test]
    fn a_rescale_that_changes_nothing_leaves_the_generation_alone() {
        let mut buf = Buffer::new(20, 10);
        place(&mut buf, 1, 2, 2);
        let generation = buf.placements().generation();

        let changed = buf.rescale_placements(|_, _| {});

        assert_eq!(changed, 0);
        assert_eq!(buf.placements().generation(), generation);
    }

    #[test]
    fn the_closure_gets_the_pixel_size_of_the_placements_image() {
        let mut buf = Buffer::new(20, 10);
        place(&mut buf, 1, 2, 2);
        let mut seen = Vec::new();

        buf.rescale_placements(|_, px| seen.push(px));

        assert_eq!(seen, vec![IMAGE_PX]);
    }

    #[test]
    fn offset_and_clip_changes_are_stored_and_other_fields_are_ignored() {
        let mut buf = Buffer::new(20, 10);
        place(&mut buf, 1, 2, 4);
        let before = *buf.placements().iter().next().unwrap();

        buf.rescale_placements(|placement, _| {
            placement.subcell_offset = Some(SubCellOffset { x: 1, y: 2 });
            placement.clip = RowClip { top: 1, bottom: 1 };
            placement.z_index = 99;
            placement.key.placement_id = 7;
        });

        let after = *buf.placements().iter().next().unwrap();
        assert_eq!(after.subcell_offset, Some(SubCellOffset { x: 1, y: 2 }));
        assert_eq!(after.clip, RowClip { top: 1, bottom: 1 });
        assert_eq!(after.z_index, before.z_index);
        assert_eq!(after.key, before.key);
        assert_eq!(after.anchor, before.anchor);
        assert_eq!(after.instance, before.instance);
    }

    #[test]
    fn every_placement_of_a_screen_is_visited() {
        let mut buf = Buffer::new(20, 10);
        place(&mut buf, 1, 1, 1);
        place(&mut buf, 2, 1, 1);
        place(&mut buf, 3, 1, 1);

        let changed = buf.rescale_placements(grow_by_one_row);

        assert_eq!(changed, 3);
        assert!(buf.placements().iter().all(|p| p.size.rows == 2));
    }

    #[test]
    fn a_placement_whose_image_is_gone_is_skipped() {
        let mut buf = Buffer::new(20, 10);
        let id = place(&mut buf, 1, 1, 1);
        buf.image_store_mut().remove(id);

        let changed = buf.rescale_placements(grow_by_one_row);

        assert_eq!(changed, 0);
        assert_eq!(only_size(&buf).rows, 1);
    }

    #[test]
    fn virtual_placements_are_not_visited() {
        let mut buf = Buffer::new(20, 10);
        let _ = buf.register_virtual_placement(
            PlacementKey {
                image_id: 77,
                placement_id: 1,
            },
            native_size(3, 3),
            0,
        );
        let mut calls = 0;

        buf.rescale_placements(|_, _| calls += 1);

        assert_eq!(calls, 0);
        let virtual_size = buf
            .placements()
            .virtuals()
            .map(|v: &VirtualPlacement| v.size)
            .next()
            .expect("the virtual placement is still there");
        assert_eq!(virtual_size, native_size(3, 3));
    }

    #[test]
    fn the_parked_screens_are_rescaled_too() {
        let mut buf = Buffer::new(20, 10);
        place(&mut buf, 1, 2, 2);
        buf.switch_to_alternate();
        place(&mut buf, 2, 3, 3);
        buf.switch_to_primary();
        // The alternate screen is parked now, the primary is active.
        assert!(buf.parked_alternate.is_some());
        let parked_generation = buf
            .parked_alternate
            .as_ref()
            .unwrap()
            .placements
            .generation();

        let changed = buf.rescale_placements(grow_by_one_row);

        assert_eq!(changed, 2, "one placement on each screen");
        assert_eq!(only_size(&buf).rows, 3);
        let parked = &buf.parked_alternate.as_ref().unwrap().placements;
        assert_eq!(parked.iter().next().unwrap().size.rows, 4);
        assert_ne!(parked.generation(), parked_generation);
    }

    #[test]
    fn a_parked_primary_is_rescaled_while_the_alternate_is_active() {
        let mut buf = Buffer::new(20, 10);
        place(&mut buf, 1, 2, 2);
        buf.switch_to_alternate();
        assert!(buf.parked_primary.is_some());

        let changed = buf.rescale_placements(grow_by_one_row);

        assert_eq!(changed, 1);
        let parked = &buf.parked_primary.as_ref().unwrap().placements;
        assert_eq!(parked.iter().next().unwrap().size.rows, 3);
    }

    #[test]
    fn the_snapshot_list_follows_the_new_extent() {
        let mut buf = Buffer::new(20, 10);
        place(&mut buf, 1, 2, 2);
        let before = buf.placements_in_window(0, 0);
        assert_eq!(before[0].size.rows, 2);

        buf.rescale_placements(grow_by_one_row);

        let after = buf.placements_in_window(0, 0);
        assert_eq!(after[0].size.rows, 3);
    }
}

// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Selectors of the xterm colour stack (`XTPUSHCOLORS` / `XTPOPCOLORS`).

/// Number of slots in the colour stack.
///
/// This is the depth xterm and kitty use; xterm's control-sequence document
/// limits the slot parameter of `XTPUSHCOLORS` and `XTPOPCOLORS` to `1..=10`.
pub const COLOR_STACK_DEPTH: usize = 10;

/// One slot of the colour stack, numbered `1..=COLOR_STACK_DEPTH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ColorStackSlot(u8);

impl ColorStackSlot {
    /// The slot with the given wire number, or `None` outside
    /// `1..=COLOR_STACK_DEPTH`.
    #[must_use]
    pub fn new(n: u16) -> Option<Self> {
        let n = u8::try_from(n).ok()?;
        if n >= 1 && usize::from(n) <= COLOR_STACK_DEPTH {
            Some(Self(n))
        } else {
            None
        }
    }

    /// The wire number of the slot, `1..=COLOR_STACK_DEPTH`.
    #[must_use]
    pub const fn number(self) -> u8 {
        self.0
    }

    /// The zero-based index of the slot into a stack of `COLOR_STACK_DEPTH`
    /// entries.
    #[must_use]
    pub fn index(self) -> usize {
        // `new` guarantees `self.0 >= 1`.
        usize::from(self.0.saturating_sub(1))
    }
}

/// Which stack position a push or pop addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorStackIndex {
    /// The default (parameter 0 or none): push onto, or pop from, the top of
    /// the stack.
    Top,
    /// Store into, or restore from, this slot without moving the stack pointer.
    Slot(ColorStackSlot),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_accepts_only_one_through_ten() {
        assert_eq!(ColorStackSlot::new(0), None);
        assert_eq!(ColorStackSlot::new(1).map(ColorStackSlot::number), Some(1));
        assert_eq!(
            ColorStackSlot::new(10).map(ColorStackSlot::number),
            Some(10)
        );
        assert_eq!(ColorStackSlot::new(11), None);
        assert_eq!(ColorStackSlot::new(256), None);
        assert_eq!(ColorStackSlot::new(u16::MAX), None);
    }

    #[test]
    fn index_is_zero_based() {
        assert_eq!(ColorStackSlot::new(1).map(ColorStackSlot::index), Some(0));
        assert_eq!(
            ColorStackSlot::new(10).map(ColorStackSlot::index),
            Some(COLOR_STACK_DEPTH - 1)
        );
    }
}

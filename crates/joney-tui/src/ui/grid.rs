//! Where things are: the chats down the left and the conversation beside them, the way
//! WhatsApp Web has it, and one of the two at a time in a window too narrow for both.

/// the narrowest window with two things side by side
const TWO_FROM: u16 = 70;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Grid {
    pub chats: u16,
    pub talk: u16,
}

/// how tall a window is that has rows of air to spare
pub(super) const AIRY: u16 = 24;

/// how many rows the bar over the conversation takes
pub(super) fn title(height: u16) -> u16 {
    if height >= AIRY { 3 } else { 2.min(height) }
}

/// whether the window shows one thing at a time
pub(super) fn single(window: u16) -> bool {
    window < TWO_FROM
}

impl Grid {
    /// `chats` is whether the keys are in the list, which is what a narrow window shows
    pub fn of(window: u16, chats: bool) -> Self {
        if single(window) {
            return if chats { Self { chats: window, talk: 0 } } else { Self { chats: 0, talk: window } };
        }
        let chats = ((u32::from(window) * 31 / 100) as u16).clamp(30, 60);
        Self { chats, talk: window - chats }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_columns_fill_every_window_and_the_words_always_have_room() {
        for window in 1..=600 {
            for chats in [true, false] {
                let grid = Grid::of(window, chats);
                assert_eq!(grid.chats + grid.talk, window, "{grid:?}");
                assert!(single(window) || grid.talk >= 40, "{window}: {grid:?}");
            }
        }
    }
}

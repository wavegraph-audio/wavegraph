//! On VIBE, F5 puts the four FM-1 editor banks after the performance bank.
use wavegraph_hoover::{Patch, controls::EnvelopePage};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Page {
    Main,
    Edit(EnvelopePage),
}

impl Page {
    pub(crate) const ALL: [Self; 5] = [
        Self::Main,
        Self::Edit(EnvelopePage::Times),
        Self::Edit(EnvelopePage::Levels),
        Self::Edit(EnvelopePage::Dco),
        Self::Edit(EnvelopePage::Tone),
    ];

    pub(crate) fn next(self) -> Self {
        match self {
            Self::Main => Self::Edit(EnvelopePage::Times),
            Self::Edit(EnvelopePage::Tone) => Self::Main,
            Self::Edit(bank) => Self::Edit(bank.turn(1)),
        }
    }

    fn controls(self, patch: &mut Patch) -> [(&mut u8, u8); 4] {
        match self {
            Self::Main => patch.performance_knobs(),
            Self::Edit(bank) => bank.knobs(patch),
        }
    }

    pub(crate) fn position(self, mut patch: Patch, i: usize) -> (u8, u8) {
        let (value, max) = &self.controls(&mut patch)[i];
        (**value, *max)
    }

    pub(crate) fn set(self, patch: &mut Patch, i: usize, value: u8) {
        let (dst, max) = &mut self.controls(patch)[i];
        **dst = value.min(*max);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_button_and_touch_use_the_same_detents_for_all_presets() {
        for (_, mut patch) in Patch::PRESETS {
            let mut page = Page::Main;
            for tab in Page::ALL {
                assert_eq!(page, tab);
                for i in 0..4 {
                    let (v, max) = page.position(patch, i);
                    assert!(v <= max);
                    let initial = patch;
                    page.set(&mut patch, i, u8::MAX);
                    assert_eq!(page.position(patch, i), (max, max));
                    page.set(&mut patch, i, v);
                    assert_eq!(patch, initial);
                }
                page = page.next();
            }
            assert_eq!(page, Page::Main);
        }
    }
}

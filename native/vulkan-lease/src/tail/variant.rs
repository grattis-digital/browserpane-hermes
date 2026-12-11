// SPDX-License-Identifier: AGPL-3.0-only
//! The selectable stage lists of the tail. Every variant must produce the
//! same packet bytes for the same frames; they differ only in GPU cost.

/// How many workgroups a stage is dispatched with for a `columns` x `rows`
/// tile grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Groups {
    /// A fixed count in one dimension.
    Fixed(u32),
    /// One workgroup per tile, addressed in two dimensions.
    Grid,
    /// One workgroup per tile, addressed by its index.
    Tiles,
}

impl Groups {
    pub(super) fn count(self, columns: u32, rows: u32) -> (u32, u32) {
        match self {
            Self::Fixed(count) => (count, 1),
            Self::Grid => (columns, rows),
            Self::Tiles => (columns * rows, 1),
        }
    }
}

/// One compute program of a variant and its dispatch.
#[derive(Clone, Copy, Debug)]
pub(super) struct Stage {
    pub(super) name: &'static str,
    pub(super) groups: Groups,
    /// Dispatched only for a difference against an acknowledged frame; a
    /// refresh has nothing to compare.
    pub(super) difference_only: bool,
}

const fn stage(name: &'static str, groups: Groups) -> Stage {
    Stage {
        name,
        groups,
        difference_only: false,
    }
}

const fn difference(name: &'static str, groups: Groups) -> Stage {
    Stage {
        name,
        groups,
        difference_only: true,
    }
}

const BASE: [Stage; 7] = [
    stage("tail-index", Groups::Fixed(129)),
    stage("tail-select", Groups::Fixed(1)),
    stage("tail-analyze", Groups::Grid),
    stage("tail-qoi", Groups::Tiles),
    stage("tail-scan", Groups::Fixed(1)),
    stage("tail-clear", Groups::Fixed(1)),
    stage("tail-pack", Groups::Tiles),
];

const LEAN: [Stage; 6] = [
    stage("tail-motion", Groups::Fixed(1)),
    difference("tail-compare", Groups::Grid),
    stage("tail-classify", Groups::Grid),
    stage("tail-segments", Groups::Grid),
    stage("tail-layout", Groups::Fixed(1)),
    stage("tail-emit", Groups::Grid),
];

const SPLIT: [Stage; 7] = [
    stage("tail-motion", Groups::Fixed(1)),
    difference("tail-compare", Groups::Grid),
    stage("tail-classify", Groups::Grid),
    stage("tail-qoi", Groups::Tiles),
    stage("tail-scan", Groups::Fixed(1)),
    stage("tail-clear", Groups::Fixed(1)),
    stage("tail-pack", Groups::Tiles),
];

const DENSE: [Stage; 6] = [
    stage("tail-motion", Groups::Fixed(1)),
    difference("tail-compare", Groups::Grid),
    stage("tail-digest", Groups::Grid),
    stage("tail-encode", Groups::Grid),
    stage("tail-layout", Groups::Fixed(1)),
    stage("tail-emit", Groups::Grid),
];

/// A stage list of the tail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    /// A lean difference pass before the classification, the motion search
    /// and selection in one workgroup, and the stream written word by word.
    #[default]
    Lean,
    /// The original seven stages.
    Base,
    /// Lean's motion, difference and classification stages with the original
    /// encoding and stream stages, to rank the two halves separately.
    Split,
    /// Lean with the classification and encoding stages reshaped for frames
    /// in which most tiles change.
    Dense,
}

impl Variant {
    /// Every variant, the default first.
    pub const ALL: [Self; 4] = [Self::Lean, Self::Base, Self::Split, Self::Dense];

    /// The name used on the command line, in the environment and in reports.
    pub fn name(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Lean => "lean",
            Self::Split => "split",
            Self::Dense => "dense",
        }
    }

    /// The variant called `name`, if any.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|variant| variant.name() == name)
    }

    pub(super) fn stages(self) -> &'static [Stage] {
        match self {
            Self::Base => &BASE,
            Self::Lean => &LEAN,
            Self::Split => &SPLIT,
            Self::Dense => &DENSE,
        }
    }

    /// The program names of the variant's stages, in dispatch order.
    pub fn stage_names(self) -> impl Iterator<Item = &'static str> {
        self.stages().iter().map(|stage| stage.name)
    }
}

#[cfg(test)]
#[path = "variant_tests.rs"]
mod tests;

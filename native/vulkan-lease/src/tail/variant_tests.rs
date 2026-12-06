// SPDX-License-Identifier: AGPL-3.0-only
//! The variant table: names, defaults and the dispatch of each stage list.

use super::{Groups, Variant};

#[test]
fn the_default_is_lean_and_the_original_stage_list_stays_selectable() {
    assert_eq!(Variant::default(), Variant::Lean);
    assert_eq!(Variant::ALL[0], Variant::Lean);
    assert_eq!(Variant::parse("base"), Some(Variant::Base));
    let names: Vec<&str> = Variant::Base.stage_names().collect();
    assert_eq!(
        names,
        [
            "tail-index",
            "tail-select",
            "tail-analyze",
            "tail-qoi",
            "tail-scan",
            "tail-clear",
            "tail-pack"
        ]
    );
    assert!(
        Variant::Base
            .stages()
            .iter()
            .all(|stage| !stage.difference_only)
    );
}

#[test]
fn names_are_unique_and_parse_back() {
    for (index, variant) in Variant::ALL.into_iter().enumerate() {
        assert_eq!(Variant::parse(variant.name()), Some(variant));
        assert!(
            Variant::ALL[..index]
                .iter()
                .all(|other| other.name() != variant.name())
        );
    }
    for name in ["", "Base", "lean ", "base,lean", "all"] {
        assert_eq!(Variant::parse(name), None, "{name:?}");
    }
}

#[test]
fn every_stage_list_is_nonempty_and_names_tail_programs() {
    for variant in Variant::ALL {
        let names: Vec<&str> = variant.stage_names().collect();
        assert!(!names.is_empty());
        assert!(names.iter().all(|name| name.starts_with("tail-")));
        // A program is dispatched once per packet.
        for (index, name) in names.iter().enumerate() {
            assert!(!names[..index].contains(name), "{name} twice");
        }
    }
}

#[test]
fn only_the_difference_pass_is_skipped_for_a_refresh() {
    for variant in [Variant::Lean, Variant::Split, Variant::Dense] {
        let skipped: Vec<&str> = variant
            .stages()
            .iter()
            .filter(|stage| stage.difference_only)
            .map(|stage| stage.name)
            .collect();
        assert_eq!(skipped, ["tail-compare"]);
        // The stage that follows it defines every verdict on a refresh.
        let names: Vec<&str> = variant.stage_names().collect();
        let compare = names.iter().position(|name| *name == "tail-compare");
        let next = compare.map(|index| names[index + 1]);
        assert!(next == Some("tail-classify") || next == Some("tail-digest"));
    }
}

#[test]
fn split_is_the_lean_front_with_the_original_back() {
    let names = |variant: Variant| variant.stage_names().collect::<Vec<&str>>();
    let (base, lean, split) = (
        names(Variant::Base),
        names(Variant::Lean),
        names(Variant::Split),
    );
    assert_eq!(split[..3], lean[..3]);
    assert_eq!(split[3..], base[3..]);
}

#[test]
fn dense_replaces_two_stages_of_lean_and_keeps_their_dispatch() {
    let (lean, dense) = (Variant::Lean.stages(), Variant::Dense.stages());
    assert_eq!(lean.len(), dense.len());
    let mut replaced = Vec::new();
    for (old, new) in lean.iter().zip(dense) {
        assert_eq!(old.groups, new.groups);
        assert_eq!(old.difference_only, new.difference_only);
        if old.name != new.name {
            replaced.push((old.name, new.name));
        }
    }
    assert_eq!(
        replaced,
        [
            ("tail-classify", "tail-digest"),
            ("tail-segments", "tail-encode")
        ]
    );
}

#[test]
fn group_counts_follow_the_tile_grid() {
    assert_eq!(Groups::Fixed(129).count(20, 12), (129, 1));
    assert_eq!(Groups::Grid.count(20, 12), (20, 12));
    assert_eq!(Groups::Tiles.count(20, 12), (240, 1));
    // The largest supported grid stays within one dispatch dimension.
    assert_eq!(Groups::Tiles.count(30, 17), (510, 1));
}

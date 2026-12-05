// SPDX-License-Identifier: AGPL-3.0-only
//! Synthetic fdinfo text; no V3D device is involved.

use super::{engine_field, leading_number, parse_client};

const V3D: &str = "pos:\t0\nflags:\t02400002\nmnt_id:\t27\nino:\t512\n\
drm-driver:\tv3d\ndrm-client-id:\t42\n\
drm-engine-bin: \t1000 ns\nv3d-jobs-bin: \t1 jobs\n\
drm-engine-render: \t2000 ns\nv3d-jobs-render: \t2 jobs\n\
drm-engine-tfu: \t3000 ns\nv3d-jobs-tfu: \t3 jobs\n\
drm-engine-csd: \t4000 ns\nv3d-jobs-csd: \t4 jobs\n\
drm-engine-cache_clean: \t5000 ns\nv3d-jobs-cache_clean: \t5 jobs\n\
drm-engine-cpu: \t6000 ns\nv3d-jobs-cpu: \t6 jobs\n";

#[test]
fn parses_a_v3d_client() {
    let client = parse_client(V3D).expect("v3d client");
    assert_eq!(client.id, 42);
    assert_eq!(client.ns, [1000, 2000, 3000, 4000, 5000, 6000]);
    assert_eq!(client.jobs, [1, 2, 3, 4, 5, 6]);
}

#[test]
fn ignores_other_descriptors_and_drivers() {
    assert!(parse_client("pos:\t0\nflags:\t0100002\n").is_none());
    assert!(parse_client("drm-driver:\tvc4\ndrm-client-id:\t7\n").is_none());
}

#[test]
fn fields_follow_the_scanf_shapes() {
    assert_eq!(leading_number(" \t17 ns"), Some(17));
    assert_eq!(leading_number("ns"), None);
    assert_eq!(
        engine_field("drm-engine-csd: 9 ns", "drm-engine-"),
        Some((3, 9))
    );
    assert_eq!(
        engine_field("drm-engine-unknown: 9 ns", "drm-engine-"),
        None
    );
    assert_eq!(
        engine_field("drm-engine-capacity-csd: 1", "v3d-jobs-"),
        None
    );
}

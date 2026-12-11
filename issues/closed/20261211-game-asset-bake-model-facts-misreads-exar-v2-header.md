# `game/asset-bake`: `baked_model_facts` and `model_facts` read `EXAR` v1 header offsets on `EXAR` v2 animated models, defeating `FitContract::max_triangles`

**Status:** Closed
**Systems:** game (`game/asset-bake/src/facts.rs`, `game/asset/src/animation.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Branched `baked_model_facts` on `version == 2` to decode animated records via `AnimatedModel::read` and report `anim.geometry.counts()` and `anim.clip_count()`, with regression test `animated_v2_model_facts_reads_embedded_geometry_counts_and_checks_fit_contract` in `game/asset-bake/src/facts.rs`.
**Severity:** P1
**Related:** LLP 1184 (asymmetric pairs, version skew)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

In `game/asset-bake/src/facts.rs:158-182`, `baked_model_facts` / `model_facts` reads header offsets `8..32` as `[vertices, indices, parts, materials, nodes, pictures]` before branching on `version == 2`, and skips `AnimatedModel::read`. For `EXAR` kind 5 version 2 animated/skinned models (`game/asset/src/animation.rs:3-5`), offsets `8..32` actually store `[geometry_bytes, nodes, joints, clips, weight_rows, keys]`.

### Reachable trigger
Call `model_facts` or `baked_model_facts` on any animated/skinned glTF/GLB (`EXAR` kind 5, version 2), e.g., header words `[12345, 30, 12, 4, 999, 777, 50]`.

### Actual vs. expected
- **Actual:** Reports `vertices = 12345` (`geometry_bytes`), `triangles = 10` (`node_count / 3`), `parts = 12` (`joint_count`), `materials = 4` (`clips`), `nodes = 999` (`weight_rows`), `pictures = 777` (`keys`), silently defeating `FitContract::max_triangles` and model budget checks.
- **Expected:** Branch on `version == 2`, decode the embedded geometry section via `AnimatedModel::read` (or parse v2 header + geometry header properly), and report accurate vertex, triangle, part, material, node, and picture counts.

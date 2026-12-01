# Local patches

This directory is the `gpui-pre` 0.3.14 crate from crates.io, vendored so the
line-breaking fix is reproducible on other builds. The original Apache-2.0
license and upstream Cargo metadata are retained.

## Thai and complex-script line breaking

Upstream `src/text_system/line_wrapper.rs` used
`LineSegmenter::new_for_non_complex_scripts`, which intentionally has no Thai
model. ICU4X consequently logged `No segmentation model for complex script:
Thai` and treated each Thai run as unbreakable. The local change caches one
`LineSegmenter::new_auto` instance, which loads ICU4X's bundled Southeast Asian
LSTM models. `Cargo.toml` enables ICU4X's `auto` feature for that API.

The regression test in `app/src/ui/src/thai_segmenter_tests.rs` checks that the
same ICU4X auto model finds an internal Thai word boundary.

When upgrading `gpui-pre`, check whether upstream includes complex-script line
breaking and remove this patch if it is redundant.

#[test]
fn icu_line_breaking_finds_word_boundaries_in_thai() {
    let text = "ภาษาไทยภาษาไทย";
    let boundaries: Vec<_> = icu_segmenter::LineSegmenter::new_auto(Default::default()).segment_str(text).collect();
    assert!(
        boundaries.iter().any(|&index| index > 0 && index < text.len()),
        "Thai text should have an internal word boundary, got {boundaries:?}"
    );
}

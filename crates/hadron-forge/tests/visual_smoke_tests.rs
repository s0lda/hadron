use hadron_forge::visual_smoke::{run_visual_smoke_test, screenshots_dir, VisualSmokeAssert};
use tempfile::tempdir;

#[tokio::test]
async fn test_visual_smoke_reports_unimplemented_without_writing_fake_png() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    let clean_assert = VisualSmokeAssert {
        viewport_width: 1920,
        viewport_height: 1080,
        element_selectors: vec![".chat-container".into(), ".editor-rail".into()],
        expected_no_overflow: true,
    };

    let err = run_visual_smoke_test(root, clean_assert).await.unwrap_err();
    assert!(
        err.to_string().contains("not implemented"),
        "expected unimplemented error, got: {err}"
    );
    assert!(
        !screenshots_dir(root).exists(),
        "unimplemented visual smoke must not write fake screenshots"
    );
}

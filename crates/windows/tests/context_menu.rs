use stashfinder_windows::context_menu::show;
use std::path::PathBuf;

#[test]
fn rejects_invalid_selections_without_tracking_a_popup() {
    for paths in [vec![], vec![PathBuf::from(r"C:\sample"); 257]] {
        assert!(
            show(&paths, 0, 0.0, 0.0, 1.0)
                .unwrap_err()
                .to_string()
                .contains("256")
        );
    }
}

#[test]
fn cross_directory_selections_pass_validation_and_require_an_owner() {
    let paths = [PathBuf::from(r"C:\one\a"), PathBuf::from(r"D:\two\b")];
    assert!(
        show(&paths, 0, 0.0, 0.0, 1.0)
            .unwrap_err()
            .to_string()
            .contains("窗口")
    );
}

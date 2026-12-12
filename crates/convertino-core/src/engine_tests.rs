//! Unit tests for `engine.rs`.

use super::*;

#[test]
fn cancel_token_is_shared() {
    let a = CancelToken::new();
    let b = a.clone();
    assert!(!a.is_cancelled());
    b.cancel();
    assert!(a.is_cancelled());
}

#[test]
fn engine_without_worker_is_not_ready() {
    let e = Engine::new(PathBuf::from("/nonexistent/worker"));
    assert!(!e.sandbox_ready());
    assert_eq!(
        e.preview(Path::new("/nonexistent"), &CancelToken::new()),
        None
    );
    assert_eq!(
        e.selftest(&["confined".into()]),
        Err(ConvertError::SandboxUnavailable)
    );
}

#[test]
fn stale_partials_are_removed() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join(".a.png.convertino-partial-xyz"), b"x").unwrap();
    std::fs::write(d.path().join("keep.txt"), b"x").unwrap();
    Engine::clean_stale(d.path());
    assert!(!d.path().join(".a.png.convertino-partial-xyz").exists());
    assert!(d.path().join("keep.txt").exists());
}

#[test]
fn publishing_errors_are_plain() {
    let e = |k| publish_error(&io::Error::from(k));
    assert_eq!(e(io::ErrorKind::Interrupted), ConvertError::Cancelled);
    assert_eq!(
        e(io::ErrorKind::PermissionDenied),
        ConvertError::FolderNotWritable
    );
    assert_eq!(
        e(io::ErrorKind::ReadOnlyFilesystem),
        ConvertError::FolderNotWritable
    );
    assert_eq!(e(io::ErrorKind::InvalidData), ConvertError::Failed);
    assert_eq!(
        e(io::ErrorKind::StorageFull),
        ConvertError::Io(io::ErrorKind::StorageFull)
    );
    assert_eq!(folder_suffix(Format::Pdf, Format::Png), " pages");
    assert_eq!(folder_suffix(Format::Xlsx, Format::Csv), " sheets");
    assert_eq!(folder_suffix(Format::Docx, Format::Markdown), "");
    assert!(limits_for(Format::Mp4).max_input > limits_for(Format::Png).max_input);
}

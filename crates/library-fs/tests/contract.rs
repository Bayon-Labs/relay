//! Contract tests for the disk Library: what the pipeline core relies on.

use vidpipe_core::LibraryFiles;
use vidpipe_library_fs::DiskLibrary;

#[test]
fn usage_counts_every_file_under_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("111.mp4"), vec![0u8; 3000]).unwrap();
    std::fs::write(dir.path().join("111.jpg"), vec![0u8; 200]).unwrap();
    std::fs::create_dir(dir.path().join(".vidpipe")).unwrap();
    std::fs::write(dir.path().join(".vidpipe/part"), vec![0u8; 40]).unwrap();

    assert_eq!(DiskLibrary::new().usage(dir.path()).unwrap(), 3240);
}

#[test]
fn a_library_that_does_not_exist_yet_is_empty() {
    let dir = tempfile::tempdir().unwrap();

    assert_eq!(
        DiskLibrary::new()
            .usage(&dir.path().join("vidpipe"))
            .unwrap(),
        0
    );
}

#[test]
fn delete_removes_the_file_and_a_missing_one_is_fine() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("111.mp4");
    std::fs::write(&file, vec![0u8; 500]).unwrap();
    let mut library = DiskLibrary::new();
    assert_eq!(library.size(&file), Some(500));

    library.delete(&file).unwrap();

    assert_eq!(library.size(&file), None);
    library.delete(&file).unwrap();
}

#[test]
fn a_failed_delete_keeps_the_raw_error() {
    let dir = tempfile::tempdir().unwrap();
    // A folder can't be deleted as a file.
    let error = DiskLibrary::new().delete(dir.path()).unwrap_err();

    assert!(
        error.details.contains(&dir.path().display().to_string()),
        "{error}"
    );
}

#[test]
fn files_lists_the_files_directly_in_the_folder_sorted() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("222.mp4"), b"v").unwrap();
    std::fs::write(dir.path().join("111.jpg"), b"p").unwrap();
    std::fs::create_dir(dir.path().join(".vidpipe")).unwrap();
    std::fs::write(dir.path().join(".vidpipe/part"), b"x").unwrap();

    let mut library = DiskLibrary::new();
    assert_eq!(
        library.files(dir.path()).unwrap(),
        vec![dir.path().join("111.jpg"), dir.path().join("222.mp4")]
    );
    assert!(
        library
            .files(&dir.path().join("missing"))
            .unwrap()
            .is_empty()
    );
}

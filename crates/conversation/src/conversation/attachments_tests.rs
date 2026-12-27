use super::*;
use std::path::PathBuf;

#[test]
fn uploaded_binary_file_keeps_its_name_and_path_in_the_transcript() {
    let root = if cfg!(windows) {
        r"C:\uploads"
    } else {
        "/uploads"
    };
    let path = PathBuf::from(root).join("upload-trace.zip");
    let message = format!(
        "Inspect the trace\n\nAttached files:\n- [trace.zip](<{}>)",
        path.display()
    );
    let (text, files) = split_prompt_files(&message);
    assert_eq!(text, "Inspect the trace");
    assert_eq!(
        files,
        [FileAttachment {
            name: "trace.zip".into(),
            path,
            metadata: None,
        }]
    );
}

#[test]
fn decodes_attachment_only_and_multiple_pastes() {
    let (text, files) = split_prompt_files(
        "Pasted text files:\n- [one.txt](</tmp/one.txt>)\n- [two.txt](</tmp/two.txt>)",
    );
    assert!(text.is_empty());
    assert_eq!(files.len(), 2);
    assert_eq!(files[1].path, PathBuf::from("/tmp/two.txt"));
}

#[test]
fn leaves_prose_and_malformed_lists_alone() {
    for text in [
        "See [one.txt](</tmp/one.txt>)",
        "Pasted text files:\n- ordinary prose",
        "Pasted text files:\n- [file](<https://example.com>)",
        "Attached files:\n- [file](</tmp/file>) (image/png, unknown bytes)",
        "Attached files:\n- [file](</tmp/file>) (image/png, 1 bytes)\nmore prose",
    ] {
        assert_eq!(split_prompt_files(text), (text, vec![]));
    }
}

#[test]
fn pasted_summary_finds_markers_across_fragment_boundaries() {
    for text in [
        "界\n\n--- BEGIN PASTED FILE f ---\npayload",
        "界\n\n\n--- BEGIN PASTED FILE f ---\npayload",
        "界\n\n--- BEGIN PASTED FILE f ---\n\n--- BEGIN PASTED FILE g ---",
        "界\n\n--- BEGIN PASTED FILX f ---\nordinary",
    ] {
        let expected = (pasted_file_summary(text).len() != text.len())
            .then(|| pasted_file_summary(text).len());
        for split in text
            .char_indices()
            .map(|(index, _)| index)
            .chain([text.len()])
        {
            assert_eq!(
                pasted_file_summary_length([&text[..split], "", &text[split..]].into_iter()),
                expected
            );
        }
    }
}

#[test]
fn embedded_file_resources_keep_their_attachment_path() {
    assert_eq!(
        result_files(
            &serde_json::json!({"content":[{"type":"resource","resource":{"uri":"file:///project/file%20one.txt","mimeType":"text/plain","text":"submitted bytes"}}]})
        ),
        vec![FileAttachment {
            name: "file one.txt".into(),
            path: "/project/file one.txt".into(),
            metadata: None,
        }]
    );
}

#[test]
fn mixed_references_and_inline_text_project_as_files_without_prompt_data() {
    let (body, files) = split_prompt_files(concat!(
        "Inspect\n\nAttached files:\n- [a.jpg](</my files/a.jpg>) (image/jpeg, 42 bytes)",
        "\n- [b.bin](</b.bin>) (application/octet-stream, 0 bytes)",
        "\n\nPasted text files:\n- [log.txt](</log.txt>) (text/plain, 6 bytes)",
        "\n\n--- BEGIN PASTED FILE log.txt ---\nsecret\n--- END PASTED FILE log.txt ---"
    ));
    assert_eq!(body, "Inspect");
    assert_eq!(files.len(), 3);
    let metadata = files[0].metadata.as_ref().expect("image metadata");
    assert_eq!(
        (metadata.media_type.as_str(), metadata.byte_len),
        ("image/jpeg", 42)
    );
    assert_eq!(files[1].metadata.as_ref().map(|m| m.byte_len), Some(0));
    assert_eq!(files[2].name, "log.txt");
}

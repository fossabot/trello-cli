use super::*;
use crate::error::ExitStatus;

fn text(name: &str, value: &str) -> Part {
    Part::Text {
        name: name.to_owned(),
        value: value.to_owned(),
    }
}

#[test]
fn form_entries_parse_text_files_and_escaped_at_signs() {
    assert_eq!(parse_form("name=Card").unwrap(), text("name", "Card"));
    assert_eq!(parse_form("name=").unwrap(), text("name", ""));
    assert_eq!(parse_form("a=b=c").unwrap(), text("a", "b=c"));
    assert_eq!(parse_form("handle=@@me").unwrap(), text("handle", "@me"));
    assert_eq!(parse_form("handle=@@").unwrap(), text("handle", "@"));
    assert_eq!(
        parse_form("file=@dir/photo.png").unwrap(),
        Part::File {
            name: "file".to_owned(),
            path: PathBuf::from("dir/photo.png"),
        }
    );
}

#[test]
fn malformed_and_stdin_form_entries_are_usage_errors() {
    for entry in ["novalue", "=value", "file=@-", "file=@"] {
        let error = parse_form(entry).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Usage, "{entry}");
    }
    assert!(
        parse_form("file=@-")
            .unwrap_err()
            .to_string()
            .contains("stdin")
    );
}

#[test]
fn file_flags_refuse_stdin() {
    assert_eq!(
        file_part("file", "file", "-").unwrap_err().status(),
        ExitStatus::Usage
    );
    assert_eq!(
        file_part("file", "file", "a.png").unwrap(),
        Part::File {
            name: "file".to_owned(),
            path: PathBuf::from("a.png"),
        }
    );
}

/// The body split at its boundary, which the content type names.
fn sections(body: &RequestBody) -> (String, Vec<Vec<u8>>) {
    let boundary = body
        .content_type
        .strip_prefix("multipart/form-data; boundary=")
        .expect("a multipart content type")
        .to_owned();
    let delimiter = format!("--{boundary}");
    let close = format!("{delimiter}--\r\n");
    assert!(body.bytes.ends_with(close.as_bytes()));
    let bytes = &body.bytes[..body.bytes.len() - close.len()];
    let opening = format!("{delimiter}\r\n");
    let mut parts = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        assert!(rest.starts_with(opening.as_bytes()));
        rest = &rest[opening.len()..];
        let end = rest
            .windows(opening.len())
            .position(|window| window == opening.as_bytes())
            .unwrap_or(rest.len());
        parts.push(rest[..end].to_vec());
        rest = &rest[end..];
    }
    (boundary, parts)
}

#[test]
fn multipart_bodies_carry_text_and_file_parts_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("photo.png");
    std::fs::write(&photo, b"\x89PNG\r\n\x00bytes").unwrap();
    let body = encode(&[
        text("name", "Café"),
        Part::File {
            name: "file".to_owned(),
            path: photo,
        },
    ])
    .unwrap();
    let (_, parts) = sections(&body);
    assert_eq!(parts.len(), 2);
    assert_eq!(
        parts[0],
        "Content-Disposition: form-data; name=\"name\"\r\n\r\nCafé\r\n".as_bytes()
    );
    let mut file = b"Content-Disposition: form-data; name=\"file\"; filename=\"photo.png\"\r\n\
        Content-Type: application/octet-stream\r\n\r\n"
        .to_vec();
    file.extend_from_slice(b"\x89PNG\r\n\x00bytes\r\n");
    assert_eq!(parts[1], file);
}

#[test]
fn multipart_names_escape_quotes_and_line_breaks() {
    let body = encode(&[text("a\"b\r\nc", "v")]).unwrap();
    let (_, parts) = sections(&body);
    assert!(
        parts[0].starts_with(b"Content-Disposition: form-data; name=\"a%22b%0D%0Ac\"\r\n"),
        "{}",
        String::from_utf8_lossy(&parts[0])
    );
}

#[test]
fn boundaries_never_occur_in_the_content() {
    let body = encode(&[text("a", "x")]).unwrap();
    let (boundary, _) = sections(&body);
    // Content quoting a boundary forces a different one.
    let content = vec![format!("--{boundary}").into_bytes()];
    let other = super::boundary(&content);
    assert!(!format!("--{boundary}").contains(&other));
    assert_eq!(other.len(), boundary.len());
}

#[test]
fn unreadable_upload_files_are_local_errors() {
    let dir = tempfile::tempdir().unwrap();
    let error = encode(&[Part::File {
        name: "file".to_owned(),
        path: dir.path().join("missing.png"),
    }])
    .unwrap_err();
    assert_eq!(error.status(), ExitStatus::Local);
}

#[test]
fn destinations_parse_and_check() {
    assert_eq!(Destination::parse("-").unwrap(), Destination::Stdout);
    assert_eq!(
        Destination::parse("").unwrap_err().status(),
        ExitStatus::Usage
    );
    assert!(Destination::Stdout.check().is_ok());

    let dir = tempfile::tempdir().unwrap();
    let fresh = Destination::File(dir.path().join("export.json"));
    assert!(fresh.check().is_ok());
    let orphan = Destination::File(dir.path().join("missing/export.json"));
    assert_eq!(orphan.check().unwrap_err().status(), ExitStatus::Local);
    let taken = dir.path().join("taken.json");
    std::fs::write(&taken, b"keep").unwrap();
    let error = Destination::File(taken.clone()).check().unwrap_err();
    assert_eq!(error.status(), ExitStatus::Local);
    assert!(error.to_string().contains("already exists"));
    assert_eq!(std::fs::read(&taken).unwrap(), b"keep");
    // Nothing was created by the checks.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn file_sinks_publish_only_the_last_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("export.json");
    let mut sink = FileSink::create(&path).unwrap();
    sink.write(b"stale partial").unwrap();
    assert!(!path.exists(), "nothing is published before finish");
    sink.restart().unwrap();
    sink.write(b"fresh").unwrap();
    sink.write(b" bytes").unwrap();
    assert_eq!(entries(dir.path()).len(), 1, "one staged file at a time");
    assert_eq!(sink.finish().unwrap(), 11);
    assert_eq!(std::fs::read(&path).unwrap(), b"fresh bytes");
    assert_eq!(entries(dir.path()), ["export.json"]);
}

#[test]
fn dropped_file_sinks_leave_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("export.json");
    let mut sink = FileSink::create(&path).unwrap();
    sink.write(b"partial").unwrap();
    drop(sink);
    assert!(entries(dir.path()).is_empty());
}

#[test]
fn file_sinks_never_overwrite_a_file_that_appears_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("export.json");
    let mut sink = FileSink::create(&path).unwrap();
    sink.write(b"download").unwrap();
    std::fs::write(&path, b"someone else's").unwrap();
    let error = sink.finish().unwrap_err();
    assert_eq!(error.status(), ExitStatus::Local);
    assert_eq!(std::fs::read(&path).unwrap(), b"someone else's");
    assert_eq!(entries(dir.path()), ["export.json"]);
}

#[test]
fn file_sinks_check_the_destination_first() {
    let dir = tempfile::tempdir().unwrap();
    let taken = dir.path().join("taken.json");
    std::fs::write(&taken, b"keep").unwrap();
    assert!(FileSink::create(&taken).is_err());
    assert!(FileSink::create(&dir.path().join("no/such.json")).is_err());
    assert_eq!(entries(dir.path()), ["taken.json"]);
}

#[test]
fn stdout_sinks_restart_only_before_the_first_byte() {
    let mut sink = StdoutSink::new(Vec::new());
    sink.restart().unwrap();
    sink.write(b"").unwrap();
    sink.restart().unwrap();
    sink.write(b"abc").unwrap();
    assert_eq!(sink.restart().unwrap_err(), INCOMPLETE_STDOUT);
    assert_eq!(sink.finish().unwrap(), 3);
}

#[test]
fn sizes_are_described_in_bytes() {
    assert_eq!(describe_size(0), "0 bytes");
    assert_eq!(describe_size(1), "1 byte");
    assert_eq!(describe_size(2048), "2048 bytes");
}

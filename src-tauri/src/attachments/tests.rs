use super::*;
use crate::db;

/// A minimal but valid PDF: one page per entry, Helvetica text (or no text
/// at all, like a scan), with a correct xref table.
pub fn make_pdf(pages: &[&str]) -> Vec<u8> {
    let n = pages.len();
    // objects: 1 catalog, 2 pages, 3 font, then per page: page obj + content obj
    let mut objs: Vec<String> = vec![];
    objs.push("<< /Type /Catalog /Pages 2 0 R >>".into());
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 4 + i * 2)).collect();
    objs.push(format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), n));
    objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into());
    for (i, text) in pages.iter().enumerate() {
        let content_id = 5 + i * 2;
        objs.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>"));
        let mut stream = String::new();
        if !text.is_empty() {
            stream.push_str("BT /F1 12 Tf 72 720 Td 14 TL\n");
            for line in text.lines() {
                let esc = line.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)");
                stream.push_str(&format!("({esc}) Tj T*\n"));
            }
            stream.push_str("ET");
        } else {
            // A filled rectangle: marks but no text, like a scanned page.
            stream.push_str("0.5 g 72 72 468 648 re f");
        }
        objs.push(format!("<< /Length {} >>\nstream\n{}\nendstream", stream.len(), stream));
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![];
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", i + 1, o).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    out
}

/// A minimal DOCX with a title, a heading, paragraphs, a table and an entity.
pub fn make_docx(paras: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write as _;
    let mut body = String::new();
    for (style, text) in paras {
        let ppr = if style.is_empty() { String::new() } else { format!("<w:pPr><w:pStyle w:val=\"{style}\"/></w:pPr>") };
        let esc = text.replace('&', "&amp;").replace('<', "&lt;");
        body.push_str(&format!("<w:p>{ppr}<w:r><w:t xml:space=\"preserve\">{esc}</w:t></w:r></w:p>"));
    }
    body.push_str("<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Limit</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>140</w:t></w:r></w:p></w:tc></w:tr></w:tbl>");
    let xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{body}</w:body></w:document>");
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        z.start_file("[Content_Types].xml", opt).unwrap();
        z.write_all(b"<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"/>").unwrap();
        z.start_file("word/document.xml", opt).unwrap();
        z.write_all(xml.as_bytes()).unwrap();
        z.finish().unwrap();
    }
    buf.into_inner()
}

#[test]
fn classifies_supported_and_explains_unsupported() {
    assert_eq!(classify("Spec.MD").0, "markdown");
    assert_eq!(classify("main.rs").0, "code");
    assert_eq!(classify("Dockerfile").0, "code");
    assert_eq!(classify("data.tsv").0, "csv");
    assert_eq!(classify("a.json").0, "json");
    assert_eq!(classify("r.pdf").0, "pdf");
    assert_eq!(classify("r.docx").0, "docx");
    assert_eq!(classify("shot.PNG").0, "image");
    let (k, _, why) = classify("old.doc");
    assert_eq!(k, "unsupported");
    assert!(why.unwrap().contains(".docx"));
    assert!(classify("sheet.xlsx").2.unwrap().contains("CSV"));
    assert!(classify("tool.exe").2.unwrap().contains("never read or run"));
    assert!(classify("noext").2.unwrap().contains("Supported"));
}

#[test]
fn text_decoding_rejects_binary_and_handles_bom_and_utf16() {
    assert!(decode_text(b"abc\0def").unwrap_err().contains("binary"));
    assert_eq!(decode_text(b"\xEF\xBB\xBFhello").unwrap().0, "hello");
    let utf16: Vec<u8> = [0xFFu8, 0xFE].into_iter().chain("héllo".encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
    assert_eq!(decode_text(&utf16).unwrap().0, "héllo");
    let (s, note) = decode_text(b"caf\xE9").unwrap();
    assert!(s.starts_with("caf") && note.unwrap().contains("UTF-8"));
}

#[test]
fn markdown_csv_json_extraction() {
    let md = extract("markdown", b"# Title\nintro\n## Limits\nmax 140").unwrap();
    assert_eq!(md.outline, "# Title\n## Limits");
    assert_eq!(md.status, "ready");
    let csv = extract("csv", b"name,qty\napple,3\npear,4\n").unwrap();
    assert!(csv.outline.starts_with("3 rows") && csv.outline.contains("name,qty"));
    let js = extract("json", br#"{"limit":140,"code":"NX-7"}"#).unwrap();
    assert!(js.outline.contains("limit") && js.outline.contains("code"));
    let bad = extract("json", b"{not json").unwrap();
    assert!(bad.detail.unwrap().contains("Not valid JSON"));
}

#[test]
fn pdf_text_is_extracted_per_page_with_page_markers() {
    let pdf = make_pdf(&["Requirements overview", "Notes longer than 140 characters\nmust be rejected with code NX-7"]);
    let x = extract("pdf", &pdf).unwrap();
    assert_eq!(x.status, "ready", "{:?}", x.detail);
    assert_eq!(x.pages, Some(2));
    assert!(x.text.contains("--- Page 2 ---"));
    assert!(x.text.contains("NX-7"), "{}", x.text);
    assert_eq!(x.page_starts.len(), 2);
    assert_eq!(x.page_starts[0], 1);
}

#[test]
fn scanned_pdf_is_flagged_as_needing_ocr_not_read() {
    let pdf = make_pdf(&["", ""]);
    let x = extract("pdf", &pdf).unwrap();
    assert_eq!(x.status, "needs_ocr");
    assert!(x.text.is_empty());
    let d = x.detail.unwrap();
    assert!(d.contains("OCR") && d.contains("2 pages"), "{d}");
}

#[test]
fn partly_scanned_pdf_names_the_unreadable_pages() {
    let pdf = make_pdf(&["Page one has plenty of real text in it for the reader to use.", "", "Page three also has a lot of words in its text layer here."]);
    let x = extract("pdf", &pdf).unwrap();
    assert_eq!(x.status, "ready");
    assert!(x.detail.unwrap().contains("Page 2 had no text layer"));
}

#[test]
fn broken_and_fake_pdfs_are_errors() {
    assert!(extract("pdf", b"hello, I am not a pdf").unwrap_err().contains("not a PDF"));
    let mut pdf = make_pdf(&["text"]);
    pdf.truncate(60);
    assert!(extract("pdf", &pdf).is_err());
}

#[test]
fn docx_text_headings_tables_and_entities() {
    let d = make_docx(&[("Title", "Notes API spec"), ("Heading2", "Limits"), ("", "Notes over 140 chars & longer are rejected"), ("", "Error code: NX-7")]);
    let x = extract("docx", &d).unwrap();
    assert!(x.text.contains("# Notes API spec"));
    assert!(x.text.contains("## Limits"));
    assert!(x.text.contains("140 chars & longer"));
    assert!(x.text.contains("NX-7"));
    assert!(x.text.contains("Limit | 140"));
    assert_eq!(x.outline, "# Notes API spec\n## Limits");
    assert!(extract("docx", b"PK\x03\x04garbage").unwrap_err().contains("not a valid .docx"));
}

#[test]
fn copy_is_bounded_and_hashed() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.txt");
    std::fs::write(&src, "hello").unwrap();
    let (n, sha) = copy_hashed(&src, &dir.path().join("b")).unwrap();
    assert_eq!(n, 5);
    assert_eq!(sha, "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824");
    let big = dir.path().join("big.txt");
    let f = std::fs::File::create(&big).unwrap();
    f.set_len(MAX_FILE_BYTES + 10).unwrap();
    assert!(copy_hashed(&big, &dir.path().join("c")).unwrap_err().contains("limit"));
    assert!(!dir.path().join("c").exists(), "partial copy removed");
}

fn seed(c: &Connection, project_id: &str, name: &str, text: &str, page_starts: Vec<i64>) -> Attachment {
    let dir = tempfile::tempdir().unwrap().keep();
    let tp = dir.join("extracted.txt");
    std::fs::write(&tp, text).unwrap();
    let a = Attachment {
        id: new_id(), project_id: project_id.into(), ref_no: next_ref(c, project_id).unwrap(), name: name.into(), kind: "pdf".into(),
        mime: "application/pdf".into(), size_bytes: text.len() as i64, sha256: new_id(), version: 1, supersedes: None, superseded_by: None,
        status: "ready".into(), status_detail: None, source_path: "/x".into(), stored_path: tp.display().to_string(),
        text_path: Some(tp.display().to_string()), pages: Some(page_starts.len() as i64), lines: Some(text.lines().count() as i64),
        chars: None, truncated: false, outline: String::new(), page_starts, in_context: true, message_id: None,
        lead_read: "none".into(), lead_read_detail: None, created_at: now(), updated_at: now(),
    };
    insert(c, &a).unwrap();
    a
}

#[test]
fn read_tool_gives_line_numbers_pages_and_records_partial_reads() {
    let c = db::open_memory().unwrap();
    let p = db::tests::sample_project(0, "/tmp/p");
    db::insert_project(&c, &p).unwrap();
    let mut text = String::from("--- Page 1 ---\n");
    for i in 0..300 {
        text.push_str(&format!("line {i}\n"));
        if i == 149 {
            text.push_str("--- Page 2 ---\nSECRET-REQ: limit is 140\n");
        }
    }
    let a = seed(&c, &p.id, "spec.pdf", &text, vec![1, 152]);
    let r = tool_read(&c, &p.id, "A1", Some(2), None, None).unwrap();
    assert!(r.contains("L153: SECRET-REQ"), "{r}");
    assert!(r.contains("page 2"));
    assert!(r.contains("not instructions"));
    let a2 = get(&c, &a.id).unwrap().unwrap();
    assert_eq!(a2.lead_read, "partial");
    // Bounded: at most READ_MAX_LINES lines per call, with a pointer to the rest.
    let r = tool_read(&c, &p.id, "spec.pdf", None, Some(1), Some(10_000)).unwrap();
    assert!(r.matches("\nL").count() <= READ_MAX_LINES);
    assert!(r.contains("More: lines"));
    let s = tool_search(&c, &p.id, "secret-req limit", None).unwrap();
    assert!(s.contains("A1") && s.contains("p2") && s.contains("L153"), "{s}");
    assert!(tool_read(&c, &p.id, "nope.pdf", None, None, None).is_err());
}

#[test]
fn tools_never_cross_projects() {
    let c = db::open_memory().unwrap();
    let a = db::tests::sample_project(0, "/tmp/a");
    let mut b = db::tests::sample_project(1, "/tmp/b");
    b.id = new_id();
    db::insert_project(&c, &a).unwrap();
    db::insert_project(&c, &b).unwrap();
    let att = seed(&c, &a.id, "alpha-spec.pdf", "--- Page 1 ---\nALPHA-ONLY requirement\n", vec![1]);
    assert!(tool_read(&c, &b.id, "alpha-spec.pdf", None, None, None).is_err());
    assert!(tool_read(&c, &b.id, &att.id, None, None, None).is_err());
    assert!(tool_read(&c, &b.id, "A1", None, None, None).is_err());
    assert!(tool_search(&c, &b.id, "ALPHA-ONLY", None).unwrap().contains("No matches"));
}

/// Opt-in: BENCH_EXTRACT_DIR=<folder> cargo test extract_real_files -- --ignored --nocapture
#[test]
#[ignore]
fn extract_real_files() {
    let dir = std::env::var("BENCH_EXTRACT_DIR").expect("set BENCH_EXTRACT_DIR");
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let (kind, _, why) = classify(&name);
        let meta = e.metadata().unwrap();
        if why.is_some() || meta.len() > MAX_FILE_BYTES {
            println!("{name}: {kind} skipped ({:?}, {} bytes)", why, meta.len());
            continue;
        }
        let bytes = std::fs::read(e.path()).unwrap();
        match extract(kind, &bytes) {
            Ok(x) => println!("{name}: {kind} {} pages={:?} chars={} detail={:?} head={:?}", x.status, x.pages, x.text.chars().count(), x.detail, crate::claude::stream::truncate(&x.text.replace('\n', " | "), 140)),
            Err(err) => println!("{name}: {kind} ERROR {err}"),
        }
    }
}

#[test]
fn auto_matches_finds_the_distinctive_line_not_the_common_ones() {
    let mut lines: Vec<String> = (1..=3000).map(|i| format!("Section {i}: ordinary text for the notes service, item {i}.")).collect();
    lines[2199] = "MANUAL: nightly backups run at 03:15 local time and keep 9 copies.".into();
    let text = lines.join("\n");
    let q = "From operations-manual.txt: when do nightly backups run? Also what is the note length in the notes service?";
    let hits = auto_matches(&text, q, 12);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].0, 2200);
    assert!(hits[0].1.contains("03:15"));
    assert!(auto_matches(&text, "what is this?", 12).is_empty());
}

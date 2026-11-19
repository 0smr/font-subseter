use std::{fs, path::Path, process::Command};

use harfrust::{FontRef, ShapeOptions, ShaperData, UnicodeBuffer};
use ttf_parser::Face;

#[test]
fn builds_and_shapes_svg_and_font_icons() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    fs::write(
        path.join("shape.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20">
            <g transform="translate(2 4)"><path d="M0 0 C3 2 7 2 8 0 L8 10 H0 Z"/></g>
        </svg>"#,
    )
    .unwrap();
    fs::write(
        path.join("source.json"),
        r#"{"source-icon":{"svg":"shape.svg","codepoint":"U+F0123"}}"#,
    )
    .unwrap();
    assert!(run(path, "source.json", "source.ttf", &[]).status.success());
    fs::write(
        path.join("mixed.json"),
        r#"{
            "close":"U+F0123",
            "close-box":{"svg":"shape.svg","codepoint":"U+E000"},
            "re.map":{"font":2,"source_codepoint":"U+F0123","codepoint":"U+E001"}
        }"#,
    )
    .unwrap();
    assert!(
        run(
            path,
            "mixed.json",
            "mixed.ttf",
            &["source.ttf", "source.ttf"]
        )
        .status
        .success()
    );

    let bytes = fs::read(path.join("mixed.ttf")).unwrap();
    let ttf = Face::parse(&bytes, 0).unwrap();
    let font = FontRef::new(&bytes).unwrap();
    let data = ShaperData::new(&font);
    let shaper = data.shaper(&font).build();
    for (name, encoded) in [
        ("close", '\u{F0123}'),
        ("close_box", '\u{E000}'),
        ("re_map", '\u{E001}'),
    ] {
        let id = ttf.glyph_index(encoded).unwrap();
        assert_eq!(ttf.glyph_name(id), Some(name));
        let bbox = ttf.glyph_bounding_box(id).unwrap();
        assert_eq!((bbox.y_min, bbox.y_max), (50, 950));
        for text in [name, &encoded.to_string()] {
            let mut buffer = UnicodeBuffer::new();
            buffer.push_str(text);
            buffer.guess_segment_properties();
            let result = shaper.shape(buffer, ShapeOptions::default());
            assert_eq!(result.glyph_infos().len(), 1);
            assert_eq!(result.glyph_infos()[0].glyph_id, u32::from(id.0));
            assert_eq!(result.glyph_positions()[0].x_advance, 1000);
        }
    }

    let result = run(
        path,
        "mixed.json",
        "mixed.ttf",
        &["source.ttf", "source.ttf"],
    );
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("creating mixed.ttf"));
    assert_eq!(fs::read(path.join("mixed.ttf")).unwrap(), bytes);

    let result = run(path, "mixed.json", "missing.ttf", &[]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("U+F0123 is missing"));
    assert!(!path.join("missing.ttf").exists());

    fs::write(path.join("collision.json"), r#"{"a-b":{"svg":"shape.svg","codepoint":"U+E000"},"a.b":{"svg":"shape.svg","codepoint":"U+E001"}}"#).unwrap();
    let result = run(path, "collision.json", "collision.ttf", &[]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("duplicate glyph name after normalization")
    );
}

fn run(path: &Path, mapping: &str, output: &str, sources: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_font-subsetter"))
        .current_dir(path)
        .args(["--mapping", mapping, "--output", output])
        .args(sources)
        .output()
        .unwrap()
}

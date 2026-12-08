use std::{fs, path::Path, process::Command};

use harfrust::{FontRef, ShapeOptions, ShaperData, UnicodeBuffer};
use ttf_parser::Face;
use write_fonts::{
    FontBuilder,
    read::types::{F2Dot14, Fixed, GlyphId, Tag},
    tables::{
        fvar::{AxisInstanceArrays, Fvar, VariationAxisRecord},
        gvar::{GlyphDelta, GlyphDeltas, GlyphVariations, Gvar, Tent},
    },
};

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
        r#"{"svg":{"source-icon":{"svg":"shape.svg","codepoint":"U+F0123"}}}"#,
    )
    .unwrap();
    assert!(run(path, "source.json", "source.ttf", &[]).status.success());
    fs::write(
        path.join("mixed.json"),
        r#"{
            "source.ttf":{"close":"source_icon","re.map":{"source_codepoint":"U+F0123","codepoint":"U+E001"}},
            "svg":{"close-box":{"svg":"shape.svg","codepoint":"U+E000"}}
        }"#,
    )
    .unwrap();
    assert!(
        run(
            path,
            "mixed.json",
            "mixed.ttf",
            &["--weight=500", "source.ttf"]
        )
        .status
        .success()
    );

    let bytes = fs::read(path.join("mixed.ttf")).unwrap();
    let commented_mapping = r#"{
        // Import from the source font first.
        "source.ttf": {
            "close": "source_icon",
            "re.map": {"source_codepoint": "U+F0123", "codepoint": "U+E001",},
        },
        /* SVG paths are relative to the mapping file. */
        "svg": {"close-box": {"svg": ".//shape.svg", "codepoint": "U+E000"},},
    }"#;
    for (mapping, output) in [
        ("commented.json", "commented-json.ttf"),
        ("commented.jsonc", "commented-jsonc.ttf"),
    ] {
        fs::write(path.join(mapping), commented_mapping).unwrap();
        let result = run(path, mapping, output, &["source.ttf"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(fs::read(path.join(output)).unwrap(), bytes);
    }

    let ttf = Face::parse(&bytes, 0).unwrap();
    let font = FontRef::new(&bytes).unwrap();
    let data = ShaperData::new(&font);
    let shaper = data.shaper(&font).build();
    for (name, encoded) in [
        ("close", '\u{E002}'),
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

    let result = run(path, "mixed.json", "mixed.ttf", &["source.ttf"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("creating mixed.ttf"));
    assert_eq!(fs::read(path.join("mixed.ttf")).unwrap(), bytes);

    let result = run(path, "mixed.json", "missing.ttf", &[]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("unknown font filename"));
    assert!(!path.join("missing.ttf").exists());

    fs::write(path.join("collision.json"), r#"{"svg":{"a-b":{"svg":"shape.svg","codepoint":"U+E000"},"a.b":{"svg":"shape.svg","codepoint":"U+E001"}}}"#).unwrap();
    let result = run(path, "collision.json", "collision.ttf", &[]);
    assert!(result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("conflicting"));

    for (flag, output) in [("-q", "quiet-short.ttf"), ("--quiet", "quiet-long.ttf")] {
        let result = run(path, "collision.json", output, &[flag]);
        assert!(result.status.success());
        assert!(result.stdout.is_empty());
        assert!(result.stderr.is_empty());
        assert_eq!(
            fs::read(path.join(output)).unwrap(),
            fs::read(path.join("collision.ttf")).unwrap()
        );
    }

    let result = run(path, "mixed.json", "quiet-error.ttf", &["--quiet"]);
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("unknown font filename"));
}

#[test]
fn selects_variable_weight_for_outlines_and_advances() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    fs::write(
        path.join("shape.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20">
            <path d="M0 0 H20 V20 H0 Z"/>
        </svg>"#,
    )
    .unwrap();
    fs::write(
        path.join("source.json"),
        r#"{"svg":{"square":{"svg":"shape.svg","codepoint":"U+E000"}}}"#,
    )
    .unwrap();
    assert!(run(path, "source.json", "source.ttf", &[]).status.success());

    let source = fs::read(path.join("source.ttf")).unwrap();
    let face = Face::parse(&source, 0).unwrap();
    let square = face.glyph_index('\u{E000}').unwrap();
    let variations = (0..face.number_of_glyphs())
        .map(|id| {
            let mut deltas = Vec::new();
            if id == square.0 {
                // Move the four contour points and increase the advance via the right phantom point.
                let points = [80, 80, 80, 80, 0, 80, 0, 0];
                deltas.push(GlyphDeltas::new(
                    vec![Tent::new(F2Dot14::from_f32(1.0), None)],
                    points.map(|x| GlyphDelta::required(x, 0)).to_vec(),
                ));
            }
            GlyphVariations::new(GlyphId::new(id.into()), deltas)
        })
        .collect();
    let axis = VariationAxisRecord::new(
        Tag::new(b"wght"),
        Fixed::from_i32(100),
        Fixed::from_i32(400),
        Fixed::from_i32(900),
        0,
        256.into(),
    );
    let mut font = FontBuilder::new();
    font.copy_missing_tables(write_fonts::read::FontRef::new(&source).unwrap())
        .add_table(&Fvar::new(AxisInstanceArrays::new(vec![axis], vec![])))
        .unwrap()
        .add_table(&Gvar::new(variations, 1).unwrap())
        .unwrap();
    fs::write(path.join("variable.ttf"), font.build()).unwrap();
    fs::write(
        path.join("icons.json"),
        r#"{"variable.ttf":{"square":true}}"#,
    )
    .unwrap();

    for (output, args, x_min, advance) in [
        ("default.ttf", &["variable.ttf"][..], 50, 1000),
        (
            "medium.ttf",
            &["--weight=500", "variable.ttf"][..],
            66,
            1016,
        ),
        (
            "heavy.ttf",
            &["--weight", "900", "variable.ttf"][..],
            130,
            1080,
        ),
    ] {
        let result = run(path, "icons.json", output, args);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let bytes = fs::read(path.join(output)).unwrap();
        let subset = Face::parse(&bytes, 0).unwrap();
        let id = subset.glyph_index('\u{E000}').unwrap();
        assert!(!subset.is_variable());
        assert_eq!(subset.glyph_bounding_box(id).unwrap().x_min, x_min);
        assert_eq!(subset.glyph_hor_advance(id), Some(advance));
    }

    let result = run(
        path,
        "icons.json",
        "invalid.ttf",
        &["--weight=950", "variable.ttf"],
    );
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("outside the range 100–900 for variable.ttf")
    );
    assert!(!path.join("invalid.ttf").exists());
}

fn run(path: &Path, mapping: &str, output: &str, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_font-subsetter"))
        .current_dir(path)
        .args(["--mapping", mapping, "--output", output])
        .args(args)
        .output()
        .unwrap()
}

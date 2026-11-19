# Font subsetter

Build a single TrueType icon font from selected glyphs in existing fonts, SVG outlines, or both. Each icon is accessible by its output codepoint and by typing its JSON name in an app that supports OpenType standard ligatures (`liga`).

## Run from a Git submodule

With this repository checked out at `tools/font-subsetter` inside a parent project, run this command from the parent project root.

```sh
cargo run --release --locked --manifest-path tools/font-subsetter/Cargo.toml -- \
  --mapping icons.json --output assets/icons.ttf --family "Project Icons" \
  vendor/first.ttf vendor/second.otf
```

Rust and Cargo are the only build tools required. The default family is `Subset Icons`. A custom family must include at least one ASCII letter or digit for the PostScript name. The command creates the output directory if needed and refuses to overwrite an existing font.

## Mapping file

```json
{
  "close": "U+F0156",
  "close-box": {
    "font": 2,
    "source_codepoint": "U+F0156",
    "codepoint": "U+E001"
  },
  "app-logo": {
    "svg": "icons/logo.svg",
    "codepoint": "U+E002"
  }
}
```

- A string looks up a codepoint in the first input font that contains it and uses the same codepoint in the output. Existing Anahita font-subset mappings work as-is.
- A font object selects an input by its 1-based position. Omit `source_codepoint` to use the output codepoint for lookup.
- An SVG object resolves its path relative to the mapping file. For SVG-only builds, omit the positional font inputs.
- Use unique `U+XXXX` output codepoints with four to six hex digits. Private-use codepoints are customary for icons. Names are case-sensitive, start with an ASCII letter, and contain 2–63 ASCII letters, digits, hyphens, periods, or underscores. Hyphens and periods become underscores in output glyph names and ligatures: `close-box` and `close.box` each become `close_box`. Names must remain unique after this replacement. The longest match wins when names share a prefix.

The output is a static, unhinted icon font. The tool rebuilds selected TrueType and CFF outlines at 1000 units per em, resolves composite outlines, scales advances, and uses default instances of variable inputs. Source shaping tables and metadata are replaced by the generated font's tables. Color and bitmap glyphs, font collections, and compressed webfont inputs are unsupported. Keep the input licenses and attribution when redistributing the result.

SVG icons use solid, opaque, nonzero-winding fills and support affine transforms. Convert strokes and text to filled outlines and flatten clipping, masks, filters, and overlapping shapes before import. The tool centers each SVG outline in a 1000-unit square with 50 units of padding before rounding the outline to font coordinates.

## Verify

```sh
cargo test --locked
```

The integration test builds an SVG font, imports it into a mixed font, and verifies the direct codepoints and ligatures with a Rust OpenType shaper.

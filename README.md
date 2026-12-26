# Font subsetter

Build a single TrueType icon font from selected glyphs in existing fonts, SVG outlines, or both. Each icon is accessible by its output codepoint and by typing its JSON name in an app that supports OpenType standard ligatures (`liga`).

## Installation

With Git, Rust, and Cargo installed, clone the repository and install the command.

```sh
git clone https://github.com/0smr/font-subseter
cd font-subseter
cargo install --locked --path .
```

To update an existing installation, run these commands from the repository root.

```sh
git pull https://github.com/0smr/font-subseter
cargo install --locked --path .
```

## Usage

Run the installed command from your project root.

```sh
font-subsetter --mapping icons.json --output assets/icons.ttf --family "Icon Font" \
  vendor/first.ttf vendor/second.otf
```

Alternatively, if you use this repository as a Git submodule at `tools/font-subsetter`, you can run it directly from the parent project root.

```sh
cargo run --release --locked --manifest-path tools/font-subsetter/Cargo.toml -- \
  --mapping icons.json --output assets/icons.ttf --family "Icon Font" \
  vendor/first.ttf vendor/second.otf
```

The default family is `Subset Icons`. A custom family must include at least one ASCII letter or digit for the PostScript name. The command creates the output directory if needed and refuses to overwrite an existing font.

Add `--weight=500` to select weight 500 for every input font with a `wght` axis. Use a value within each of those fonts' weight ranges. Static fonts, variable fonts without a weight axis, and SVG icons import as usual. Other axes use their default values.

In an interactive terminal, a single progress line shows the glyph currently being processed. Pass `-q` or `--quiet` to hide progress, warnings, and the completion message. Errors still print to stderr.

## Mapping file

Pass either a `.json` or `.jsonc` mapping to `--mapping`. Both support `//` line comments, `/* ... */` block comments, and trailing commas.

```json
{
    "first.ttf": {
        "info": true,
        "close": "close_circle",
        "close-box": {"source_codepoint": "U+F0156", "codepoint": "U+E001"},
        "square": {"source": "close_square"}
    },
    "svg": {
        "app-logo": {"svg": "icons/logo.svg", "codepoint": "U+E002"}
    }
}
```

Font groups match input filenames; `svg` is reserved. `true` selects a source glyph with the same name, and a string selects a source glyph by name. Objects select a source glyph by name or codepoint. SVG paths are relative to the mapping file. Missing glyphs and later conflicting names or explicit codepoints are skipped with a warning.

Output codepoints are optional. Explicit values are reserved first; other icons receive sequential values from `U+E000` to `U+F8FF` in mapping order. Adding or removing icons can change automatic values. Explicit values use `U+XXXX` notation with four to six hex digits. Names are case-sensitive, start with an ASCII letter, and contain 2–63 ASCII letters, digits, hyphens, periods, or underscores. Hyphens and periods become underscores in output glyph names and ligatures. The longest match wins when names share a prefix.

The output is a static, unhinted icon font. The tool rebuilds selected TrueType and CFF outlines at 1000 units per em, resolves composite outlines, and scales advances. Variable inputs use their default instances when `--weight` is omitted. Source shaping tables and metadata are replaced by the generated font's tables. Color and bitmap glyphs, font collections, and compressed webfont inputs are unsupported. Keep the input licenses and attribution when redistributing the result.

SVG icons use solid, opaque, nonzero-winding fills and support affine transforms. Convert strokes and text to filled outlines and flatten clipping, masks, filters, and overlapping shapes before import. The tool centers each SVG outline in a 1000-unit square with 50 units of padding before rounding the outline to font coordinates.

## Verify

```sh
cargo test --locked
```

The integration test builds an SVG font, imports it into a mixed font, and verifies the direct codepoints and ligatures with a Rust OpenType shaper.

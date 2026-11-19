mod font;
mod outline;

use std::{
    collections::BTreeSet,
    fmt, fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};

const USAGE: &str =
    "Usage: font-subsetter --mapping ICONS.json --output FONT.ttf [--family NAME] [FONT ...]";

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Entry {
    Codepoint(String),
    Font {
        font: usize,
        codepoint: String,
        source_codepoint: Option<String>,
    },
    Svg {
        svg: PathBuf,
        codepoint: String,
    },
}

struct Mapping(Vec<(String, Entry)>);

impl<'de> Deserialize<'de> for Mapping {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MappingVisitor;

        impl<'de> Visitor<'de> for MappingVisitor {
            type Value = Mapping;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object mapping glyph names to sources")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Mapping, A::Error> {
                let mut items = Vec::new();
                while let Some(entry) = entries.next_entry()? {
                    items.push(entry);
                }
                Ok(Mapping(items))
            }
        }

        deserializer.deserialize_map(MappingVisitor)
    }
}

fn run() -> Result<()> {
    let mut args = pico_args::Arguments::from_env();
    if args.contains(["-h", "--help"]) {
        println!("{USAGE}");
        return Ok(());
    }
    let mapping: PathBuf = args
        .value_from_os_str("--mapping", parse_path)
        .context(USAGE)?;
    let output: PathBuf = args
        .value_from_os_str("--output", parse_path)
        .context(USAGE)?;
    let family: String = args
        .opt_value_from_str("--family")?
        .unwrap_or_else(|| "Subset Icons".into());
    ensure!(
        output
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ttf")),
        "output must have a .ttf extension"
    );

    let source_data = args
        .finish()
        .into_iter()
        .map(PathBuf::from)
        .map(|path| {
            let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
            Ok((path, bytes))
        })
        .collect::<Result<Vec<_>>>()?;
    let sources = source_data
        .iter()
        .map(|(path, bytes)| {
            let face = ttf_parser::Face::parse(bytes, 0)
                .with_context(|| format!("reading font {}", path.display()))?;
            ensure!(
                ttf_parser::fonts_in_collection(bytes).is_none(),
                "provide individual TTF/OTF files instead of {}",
                path.display()
            );
            Ok((path, face))
        })
        .collect::<Result<Vec<_>>>()?;

    let glyphs = load_glyphs(&mapping, &sources)?;
    let bytes = font::build(&family, &glyphs)?;
    let directory = parent(&output);
    fs::create_dir_all(directory)?;
    let mut staged = tempfile::NamedTempFile::new_in(directory)?;
    staged.write_all(&bytes)?;
    staged
        .persist_noclobber(&output)
        .with_context(|| format!("creating {}", output.display()))?;
    println!("Wrote {} with {} icons", output.display(), glyphs.len());
    Ok(())
}

fn parse_path(value: &std::ffi::OsStr) -> Result<PathBuf, std::convert::Infallible> {
    Ok(value.into())
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn load_glyphs(
    mapping: &Path,
    sources: &[(&PathBuf, ttf_parser::Face<'_>)],
) -> Result<Vec<font::Icon>> {
    let bytes = fs::read(mapping).with_context(|| format!("reading {}", mapping.display()))?;
    let Mapping(mut entries) =
        serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", mapping.display()))?;
    ensure!(!entries.is_empty(), "the glyph mapping is empty");
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let mut encoded = BTreeSet::new();
    let mut names = BTreeSet::new();
    let mut icons = Vec::new();
    for (name, entry) in &entries {
        ensure!(
            (2..=63).contains(&name.len())
                && name.as_bytes()[0].is_ascii_alphabetic()
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)),
            "invalid glyph name {name:?}: use 2–63 ASCII letters, digits, hyphens, periods or underscores, starting with a letter"
        );
        let normalized = name.replace(['-', '.'], "_");
        ensure!(
            names.insert(normalized.clone()),
            "duplicate glyph name after normalization: {name:?} becomes {normalized:?}"
        );
        let codepoint = match entry {
            Entry::Codepoint(value)
            | Entry::Font {
                codepoint: value, ..
            }
            | Entry::Svg {
                codepoint: value, ..
            } => parse_codepoint(value),
        }
        .with_context(|| format!("invalid codepoint for {name}"))?;
        ensure!(
            encoded.insert(codepoint),
            "duplicate codepoint U+{:04X}",
            codepoint as u32
        );
        let (glyph, advance) = match entry {
            Entry::Codepoint(_) => {
                let Some((path, face, id)) = sources.iter().find_map(|(path, face)| {
                    face.glyph_index(codepoint).map(|id| (path, face, id))
                }) else {
                    bail!(
                        "{name}: U+{:04X} is missing from all input fonts",
                        codepoint as u32
                    );
                };
                outline::from_font(face, id)
                    .with_context(|| format!("reading glyph {name} from {}", path.display()))?
            }
            Entry::Font {
                font,
                source_codepoint,
                ..
            } => {
                let Some((path, face)) = font.checked_sub(1).and_then(|index| sources.get(index))
                else {
                    bail!("{name}: font index {font} is outside the input font list");
                };
                let input = source_codepoint
                    .as_deref()
                    .map(parse_codepoint)
                    .transpose()
                    .with_context(|| format!("invalid source codepoint for {name}"))?
                    .unwrap_or(codepoint);
                let id = face.glyph_index(input).with_context(|| {
                    format!(
                        "{name}: U+{:04X} is missing from {}",
                        input as u32,
                        path.display()
                    )
                })?;
                outline::from_font(face, id)
                    .with_context(|| format!("reading glyph {name} from {}", path.display()))?
            }
            Entry::Svg { svg, .. } => {
                let path = parent(mapping).join(svg);
                outline::from_svg(&path)
                    .with_context(|| format!("reading glyph {name} from {}", path.display()))?
            }
        };
        icons.push(font::Icon {
            name: normalized,
            codepoint,
            glyph,
            advance,
        });
    }
    Ok(icons)
}

fn parse_codepoint(value: &str) -> Result<char> {
    let hex = value.strip_prefix("U+").unwrap_or_default();
    ensure!(
        (4..=6).contains(&hex.len()) && hex.bytes().all(|c| c.is_ascii_hexdigit()),
        "expected U+XXXX notation, got {value:?}"
    );
    char::from_u32(u32::from_str_radix(hex, 16)?)
        .with_context(|| format!("{value} is outside the Unicode scalar range"))
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}

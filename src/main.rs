mod font;
mod outline;

use std::{
    collections::BTreeSet,
    fmt, fs,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};

const USAGE: &str = "Usage: font-subsetter --mapping ICONS.json[c] --output FONT.ttf [--family NAME] [--weight=VALUE] [-q|--quiet] [FONT ...]";
const WEIGHT_AXIS: ttf_parser::Tag = ttf_parser::Tag::from_bytes(b"wght");

#[derive(Deserialize)]
#[serde(untagged)]
enum Entry {
    Same(bool),
    Name(String),
    Object(Details),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Details {
    source: Option<String>,
    source_codepoint: Option<String>,
    codepoint: Option<String>,
    svg: Option<PathBuf>,
}

struct Ordered<T>(Vec<(String, T)>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Ordered<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OrderedVisitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for OrderedVisitor<T> {
            type Value = Ordered<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(entry) = entries.next_entry()? {
                    items.push(entry);
                }
                Ok(Ordered(items))
            }
        }
        deserializer.deserialize_map(OrderedVisitor(std::marker::PhantomData))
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
    let weight: Option<f32> = args.opt_value_from_str("--weight")?;
    let mut quiet = false;
    while args.contains(["-q", "--quiet"]) {
        quiet = true;
    }
    ensure!(
        weight.is_none_or(f32::is_finite),
        "--weight must be a finite number"
    );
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
            let mut face = ttf_parser::Face::parse(bytes, 0)
                .with_context(|| format!("reading font {}", path.display()))?;
            ensure!(
                ttf_parser::fonts_in_collection(bytes).is_none(),
                "provide individual TTF/OTF files instead of {}",
                path.display()
            );
            if let Some(weight) = weight
                && let Some(axis) = face
                    .variation_axes()
                    .into_iter()
                    .find(|axis| axis.tag == WEIGHT_AXIS)
            {
                ensure!(
                    (axis.min_value..=axis.max_value).contains(&weight),
                    "--weight {weight} is outside the range {}–{} for {}",
                    axis.min_value,
                    axis.max_value,
                    path.display()
                );
                face.set_variation(WEIGHT_AXIS, weight)
                    .with_context(|| format!("setting weight for {}", path.display()))?;
            }
            Ok((path, face))
        })
        .collect::<Result<Vec<_>>>()?;

    let glyphs = load_glyphs(&mapping, &sources, quiet)?;
    let bytes = font::build(&family, &glyphs)?;
    let directory = parent(&output);

    fs::create_dir_all(directory)?;

    let mut staged = tempfile::NamedTempFile::new_in(directory)?;

    staged.write_all(&bytes)?;
    staged
        .persist_noclobber(&output)
        .with_context(|| format!("creating {}", output.display()))?;
    if !quiet {
        println!("Wrote {} with {} icons", output.display(), glyphs.len());
    }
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
    quiet: bool,
) -> Result<Vec<font::Icon>> {
    let bytes = fs::read(mapping).with_context(|| format!("reading {}", mapping.display()))?;
    let parsing_context = || format!("parsing {}", mapping.display());
    let Ordered(groups): Ordered<Ordered<Entry>> = if mapping
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonc"))
    {
        let options = jsonc_parser::ParseOptions {
            allow_comments: true,
            allow_trailing_commas: true,
            allow_loose_object_property_names: false,
            allow_missing_commas: false,
            allow_single_quoted_strings: false,
            allow_hexadecimal_numbers: false,
            allow_unary_plus_numbers: false,
            allow_bare_decimal_point_numbers: false,
            allow_non_finite_numbers: false,
            allow_extended_string_escapes: false,
        };
        let input = std::str::from_utf8(&bytes).with_context(parsing_context)?;
        jsonc_parser::parse_to_serde_value(input, &options).with_context(parsing_context)?
    } else {
        serde_json::from_slice(&bytes).with_context(parsing_context)?
    };
    let mut filenames = BTreeSet::new();
    for (path, _) in sources {
        let filename = path.file_name().context("font path has no filename")?;
        ensure!(
            filenames.insert(filename),
            "ambiguous font filename: {}",
            path.display()
        );
    }
    let total = groups.iter().map(|(_, entries)| entries.0.len()).sum();
    let mut progress = GlyphProgress::new(total, quiet);
    let mut names = BTreeSet::new();
    let mut encoded = BTreeSet::new();
    let mut pending = Vec::new();
    for (group, Ordered(entries)) in groups {
        let source = if group == "svg" {
            None
        } else {
            Some(
                sources
                    .iter()
                    .find(|(path, _)| path.file_name().is_some_and(|f| f == group.as_str()))
                    .with_context(|| format!("unknown font filename {group:?}"))?,
            )
        };
        for (name, entry) in entries {
            ensure!(
                (2..=63).contains(&name.len())
                    && name.as_bytes()[0].is_ascii_alphabetic()
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_ .".contains(&c) && c != b' '),
                "invalid glyph name {name:?}"
            );
            progress.show(&name);
            let normalized = name.replace(['-', '.'], "_");
            let (source_name, source_cp, codepoint, svg) = match entry {
                Entry::Same(true) if source.is_some() => (Some(name.clone()), None, None, None),
                Entry::Name(value) if source.is_some() => (Some(value), None, None, None),
                Entry::Object(d) => (d.source, d.source_codepoint, d.codepoint, d.svg),
                _ => bail!("invalid entry for {name}"),
            };
            let codepoint = codepoint
                .as_deref()
                .map(parse_codepoint)
                .transpose()
                .with_context(|| format!("invalid codepoint for {name}"))?;
            let (glyph, advance) = if let Some((path, face)) = source {
                ensure!(
                    svg.is_none() && (source_name.is_some() ^ source_cp.is_some()),
                    "{name}: specify exactly one source or source_codepoint"
                );
                let id = if let Some(cp) = source_cp {
                    face.glyph_index(
                        parse_codepoint(&cp)
                            .with_context(|| format!("invalid source codepoint for {name}"))?,
                    )
                } else {
                    let target = source_name.unwrap();
                    (0..face.number_of_glyphs())
                        .map(ttf_parser::GlyphId)
                        .find(|&id| face.glyph_name(id) == Some(target.as_str()))
                };
                let Some(id) = id else {
                    progress.warn(format_args!(
                        "{group}: source glyph for {name} not found; skipped"
                    ));
                    continue;
                };
                outline::from_font(face, id)
                    .with_context(|| format!("reading glyph {name} from {}", path.display()))?
            } else {
                ensure!(
                    source_name.is_none() && source_cp.is_none() && svg.is_some(),
                    "{name}: SVG entry must specify svg"
                );
                outline::from_svg(&parent(mapping).join(svg.unwrap()))
                    .with_context(|| format!("reading SVG glyph {name}"))?
            };
            if names.contains(&normalized) || codepoint.is_some_and(|cp| encoded.contains(&cp)) {
                progress.warn(format_args!(
                    "{group}: conflicting name or codepoint for {name}; skipped"
                ));
                continue;
            }
            names.insert(normalized.clone());
            if let Some(cp) = codepoint {
                encoded.insert(cp);
            }
            pending.push((normalized, codepoint, glyph, advance));
        }
    }
    drop(progress);
    ensure!(!pending.is_empty(), "no valid glyphs in mapping");
    let mut next = 0xE000;
    let mut icons = Vec::new();
    for (name, codepoint, glyph, advance) in pending {
        let codepoint = if let Some(cp) = codepoint {
            cp
        } else {
            while next <= 0xF8FF && encoded.contains(&char::from_u32(next).unwrap()) {
                next += 1;
            }
            ensure!(next <= 0xF8FF, "private-use codepoint range exhausted");
            let cp = char::from_u32(next).unwrap();
            encoded.insert(cp);
            next += 1;
            cp
        };
        icons.push(font::Icon {
            name,
            codepoint,
            glyph,
            advance,
        });
    }
    Ok(icons)
}

struct GlyphProgress {
    quiet: bool,
    interactive: bool,
    current: usize,
    total: usize,
    last_draw: Option<Instant>,
}

impl GlyphProgress {
    fn new(total: usize, quiet: bool) -> Self {
        Self {
            quiet,
            interactive: !quiet
                && io::stderr().is_terminal()
                && std::env::var("TERM").as_deref() != Ok("dumb"),
            current: 0,
            total,
            last_draw: None,
        }
    }

    fn show(&mut self, name: &str) {
        self.current += 1;
        if !self.interactive
            || (self.current < self.total
                && self
                    .last_draw
                    .is_some_and(|last| last.elapsed() < Duration::from_millis(50)))
        {
            return;
        }
        let Some((terminal_size::Width(columns), _)) = terminal_size::terminal_size() else {
            return;
        };
        let width = usize::from(columns.saturating_sub(1));
        let line = format!("Glyphs {}/{} {name}", self.current, self.total);
        let _ = write!(io::stderr(), "\r\x1b[2K{line:.width$}");
        self.last_draw = Some(Instant::now());
    }

    fn warn(&mut self, message: fmt::Arguments<'_>) {
        if !self.quiet {
            self.clear();
            eprintln!("Warning: {message}");
        }
    }

    fn clear(&mut self) {
        if self.last_draw.take().is_some() {
            let _ = write!(io::stderr(), "\r\x1b[2K");
        }
    }
}

impl Drop for GlyphProgress {
    fn drop(&mut self) {
        self.clear();
    }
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

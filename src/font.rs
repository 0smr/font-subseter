use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use write_fonts::{
    FontBuilder,
    read::types::{Fixed, GlyphId, GlyphId16, Tag},
    tables::{
        cmap::Cmap,
        glyf::{Bbox, GlyfLocaBuilder, Glyph, SimpleGlyph},
        gsub::{
            ExtensionSubstFormat1, ExtensionSubtable, Gsub, Ligature, LigatureSet,
            LigatureSubstFormat1, SubstitutionLookup,
        },
        head::{Flags, Head},
        hhea::Hhea,
        hmtx::{Hmtx, LongMetric},
        layout::{
            CoverageTable, Feature, FeatureList, FeatureRecord, LangSys, Lookup, LookupFlag,
            LookupList, Script, ScriptList, ScriptRecord,
        },
        loca::LocaFormat,
        maxp::Maxp,
        name::{Name, NameRecord},
        os2::{Os2, SelectionFlags},
        post::Post,
    },
};

pub const UNITS_PER_EM: u16 = 1000;

pub struct Icon {
    pub name: String,
    pub codepoint: char,
    pub glyph: SimpleGlyph,
    pub advance: u16,
}

pub fn build(family: &str, icons: &[Icon]) -> Result<Vec<u8>> {
    let names = name_table(family)?;
    let mut glyph_names = vec![".notdef".to_owned()];
    let mut cmap = BTreeMap::new();
    let mut metrics = vec![LongMetric::new(UNITS_PER_EM, 0)];
    let mut glyf = GlyfLocaBuilder::new();
    glyf.add_glyph(&Glyph::Empty)?;
    let mut bounds: Option<Bbox> = None;
    let (mut max_points, mut max_contours) = (0, 0);
    let (mut min_lsb, mut min_rsb, mut max_extent) = (i16::MAX, i16::MAX, i16::MIN);

    // The post table reserves indices below 258 and above 32767.
    ensure!(
        icons.len() <= 32_000,
        "too many icons for a single TrueType font"
    );

    for (index, icon) in icons.iter().enumerate() {
        cmap.insert(icon.codepoint, GlyphId16::new((index + 1) as u16));
        glyph_names.push(icon.name.clone());

        let lsb = if icon.glyph.contours.is_empty() {
            glyf.add_glyph(&Glyph::Empty)?;
            0
        } else {
            let bbox = icon.glyph.bbox;
            bounds = Some(bounds.map_or(bbox, |previous| previous.union(bbox)));
            max_points = max_points.max(
                u16::try_from(
                    icon.glyph
                        .contours
                        .iter()
                        .map(|contour| contour.len())
                        .sum::<usize>(),
                )
                .context("too many points in a glyph")?,
            );
            max_contours = max_contours.max(
                i16::try_from(icon.glyph.contours.len()).context("too many contours in a glyph")?
                    as u16,
            );
            min_lsb = min_lsb.min(bbox.x_min);
            let rsb = i16::try_from(i32::from(icon.advance) - i32::from(bbox.x_max))
                .context("right side bearing out of range")?;
            min_rsb = min_rsb.min(rsb);
            max_extent = max_extent.max(bbox.x_max);
            glyf.add_glyph(&icon.glyph)
                .with_context(|| format!("compiling {}", icon.name))?;
            bbox.x_min
        };
        metrics.push(LongMetric::new(icon.advance, lsb));
    }

    // Every input character needs its own glyph ID for GSUB to distinguish names.
    let letters: BTreeSet<_> = icons.iter().flat_map(|icon| icon.name.chars()).collect();

    for letter in letters {
        if let std::collections::btree_map::Entry::Vacant(mapping) = cmap.entry(letter) {
            mapping.insert(GlyphId16::new(glyph_names.len() as u16));
            glyph_names.push(format!("input.{:04X}", letter as u32));
            glyf.add_glyph(&Glyph::Empty)?;
            metrics.push(LongMetric::new(0, 0));
        }
    }

    let (glyf, loca, format) = glyf.build();
    let bbox = bounds.unwrap_or_default();
    let ascent = (UNITS_PER_EM as i16).max(bbox.y_max);
    let descent = bbox.y_min.min(0);
    let glyph_count = glyph_names.len() as u16;
    let head = Head {
        font_revision: Fixed::from_f64(1.0),
        flags: Flags::LSB_AT_X_0,
        units_per_em: UNITS_PER_EM,
        x_min: bbox.x_min,
        y_min: bbox.y_min,
        x_max: bbox.x_max,
        y_max: bbox.y_max,
        index_to_loc_format: i16::from(format == LocaFormat::Long),
        ..Head::default()
    };

    let hhea = Hhea {
        ascender: ascent.into(),
        descender: descent.into(),
        advance_width_max: metrics
            .iter()
            .map(|metric| metric.advance)
            .max()
            .unwrap()
            .into(),
        min_left_side_bearing: bounds.map_or(0, |_| min_lsb).into(),
        min_right_side_bearing: bounds.map_or(0, |_| min_rsb).into(),
        x_max_extent: bounds.map_or(0, |_| max_extent).into(),
        caret_slope_rise: 1,
        number_of_h_metrics: glyph_count,
        ..Hhea::default()
    };

    let maxp = Maxp {
        num_glyphs: glyph_count,
        max_points: Some(max_points),
        max_contours: Some(max_contours),
        max_composite_points: Some(0),
        max_composite_contours: Some(0),
        max_zones: Some(1),
        max_twilight_points: Some(0),
        max_storage: Some(0),
        max_function_defs: Some(0),
        max_instruction_defs: Some(0),
        max_stack_elements: Some(0),
        max_size_of_instructions: Some(0),
        max_component_elements: Some(0),
        max_component_depth: Some(0),
    };

    let char_index = |c: &char| u16::try_from(*c as u32).unwrap_or(u16::MAX);
    let (advance_sum, advance_count) = metrics
        .iter()
        .filter(|metric| metric.advance != 0)
        .fold((0u64, 0u64), |(sum, count), metric| {
            (sum + u64::from(metric.advance), count + 1)
        });

    let os2 = Os2 {
        x_avg_char_width: (advance_sum / advance_count).min(i16::MAX as u64) as i16,
        ach_vend_id: Tag::new(b"NONE"),
        fs_selection: SelectionFlags::REGULAR,
        us_first_char_index: cmap.keys().next().map_or(0, char_index),
        us_last_char_index: cmap.keys().next_back().map_or(0, char_index),
        s_typo_ascender: ascent,
        s_typo_descender: descent,
        us_win_ascent: ascent as u16,
        us_win_descent: descent.unsigned_abs(),
        ul_code_page_range_1: Some(0),
        ul_code_page_range_2: Some(0),
        sx_height: Some(0),
        s_cap_height: Some(0),
        us_default_char: Some(0),
        us_break_char: Some(0),
        us_max_context: Some(
            icons
                .iter()
                .map(|icon| icon.name.len() as u16)
                .max()
                .unwrap(),
        ),
        ..Os2::default()
    };
    let cmap_table = Cmap::from_mappings(cmap.iter().map(|(&c, &id)| (c, GlyphId::from(id))))?;
    Ok(FontBuilder::new()
        .add_table(&head)?
        .add_table(&hhea)?
        .add_table(&maxp)?
        .add_table(&os2)?
        .add_table(&Hmtx::new(metrics, vec![]))?
        .add_table(&glyf)?
        .add_table(&loca)?
        .add_table(&cmap_table)?
        .add_table(&names)?
        .add_table(&Post::new_v2(glyph_names.iter().map(String::as_str)))?
        .add_table(&ligatures(icons, &cmap))
        .context("compiling name ligatures")?
        .build())
}

fn name_table(family: &str) -> Result<Name> {
    let ps_name: String = family.chars().filter(char::is_ascii_alphanumeric).collect();
    ensure!(
        !ps_name.is_empty()
            && ps_name.len() <= 55
            && family.len() <= 128
            && !family.chars().any(char::is_control),
        "invalid font family name"
    );
    Ok(Name::new(
        [
            (1, family.to_owned()),
            (2, "Regular".into()),
            (3, format!("{ps_name}-Regular;1.0")),
            (4, format!("{family} Regular")),
            (5, "Version 1.0".into()),
            (6, format!("{ps_name}-Regular")),
        ]
        .into_iter()
        .map(|(id, text)| NameRecord::new(3, 1, 0x0409, id.into(), text.into()))
        .collect(),
    ))
}

fn ligatures(icons: &[Icon], cmap: &BTreeMap<char, GlyphId16>) -> Gsub {
    let mut sets: BTreeMap<_, Vec<_>> = BTreeMap::new();

    for icon in icons {
        let mut sequence = icon.name.chars().map(|c| cmap[&c]);
        let first = sequence.next().unwrap();
        sets.entry(first)
            .or_default()
            .push(Ligature::new(cmap[&icon.codepoint], sequence.collect()));
    }

    let mut subtables = Vec::new();

    for (first, mut set) in sets {
        // OpenType tries entries in order, so a shared prefix must come last.
        set.sort_by_key(|ligature| std::cmp::Reverse(ligature.component_glyph_ids.len()));
        // Keep each ligature set's internal offsets below 64 KiB.
        for chunk in set.chunks(400) {
            let coverage = std::iter::once(first).collect::<CoverageTable>();
            let table = LigatureSubstFormat1::new(coverage, vec![LigatureSet::new(chunk.to_vec())]);
            subtables.push(ExtensionSubtable::Ligature(ExtensionSubstFormat1::new(
                4, table,
            )));
        }
    }

    Gsub::new(
        ScriptList::new(
            [b"DFLT", b"latn"]
                .into_iter()
                .map(|tag| {
                    ScriptRecord::new(
                        Tag::new(tag),
                        Script::new(Some(LangSys::new(vec![0])), vec![]),
                    )
                })
                .collect(),
        ),
        FeatureList::new(vec![FeatureRecord::new(
            Tag::new(b"liga"),
            Feature::new(None, vec![0]),
        )]),
        LookupList::new(vec![SubstitutionLookup::Extension(Lookup::new(
            LookupFlag::empty(),
            subtables,
        ))]),
    )
}

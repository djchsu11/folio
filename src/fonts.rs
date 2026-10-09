//! Loads real system fonts (with bold and italic faces) into egui, whose bundled fonts have
//! only a single weight.

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};
use fontdb::{Database, Family, ID, Query, Stretch, Style, Weight};

const SANS_CANDIDATES: &[&str] = &[
    "Adwaita Sans",
    "Inter",
    "Noto Sans",
    "Cantarell",
    "DejaVu Sans",
    "Liberation Sans",
];
const MONO_CANDIDATES: &[&str] = &[
    "Adwaita Mono",
    "JetBrains Mono",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "Liberation Mono",
];

pub const BOLD: &str = "bold";
pub const ITALIC: &str = "italic";
pub const BOLD_ITALIC: &str = "bold-italic";

/// How the renderer should request bold/italic text from the loaded fonts.
#[derive(Clone, Copy, Debug, Default)]
pub struct FontCaps {
    /// Bold faces are a variable font's weight axis rather than a separate file.
    pub bold_via_weight_axis: bool,
    /// No italic face was found; egui must slant the regular face.
    pub synthetic_italic: bool,
}

pub fn install(ctx: &egui::Context) -> FontCaps {
    let mut db = Database::new();
    db.load_system_fonts();

    let mut defs = FontDefinitions::default();
    let fallbacks = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();

    let Some(sans) = SANS_CANDIDATES.iter().find(|name| has_family(&db, name)) else {
        // Keep egui's defaults; bold and italic fall back to the regular face.
        for name in [BOLD, ITALIC, BOLD_ITALIC] {
            defs.families
                .insert(FontFamily::Name(name.into()), fallbacks.clone());
        }
        ctx.set_fonts(defs);
        return FontCaps {
            bold_via_weight_axis: false,
            synthetic_italic: true,
        };
    };

    let regular = face(&db, sans, Weight::NORMAL, Style::Normal);
    let bold = face(&db, sans, Weight::BOLD, Style::Normal);
    let italic = face(&db, sans, Weight::NORMAL, Style::Italic)
        .filter(|id| face_style(&db, *id) != Style::Normal);
    let bold_italic = face(&db, sans, Weight::BOLD, Style::Italic)
        .filter(|id| face_style(&db, *id) != Style::Normal);

    let bold_via_weight_axis = bold.is_some() && same_file(&db, regular, bold);
    let synthetic_italic = italic.is_none();

    let mut register = |key: &str, id: Option<ID>| -> Option<String> {
        let (data, index) = load_face(&db, id?)?;
        let name = format!("folio-{key}");
        defs.font_data.insert(
            name.clone(),
            Arc::new(FontData {
                index,
                ..FontData::from_owned(data)
            }),
        );
        Some(name)
    };

    let regular_name = register("regular", regular);
    let bold_name = if bold_via_weight_axis {
        regular_name.clone()
    } else {
        register("bold", bold).or_else(|| regular_name.clone())
    };
    let italic_name = register("italic", italic).or_else(|| regular_name.clone());
    let bold_italic_name = if bold_via_weight_axis || bold_italic.is_none() {
        italic_name.clone()
    } else {
        register("bold-italic", bold_italic)
    };

    let mono = MONO_CANDIDATES
        .iter()
        .find(|name| has_family(&db, name))
        .and_then(|name| register("mono", face(&db, name, Weight::NORMAL, Style::Normal)));

    let with_fallbacks = |primary: Option<String>| {
        let mut list: Vec<String> = primary.into_iter().collect();
        list.extend(fallbacks.iter().cloned());
        list
    };

    defs.families
        .insert(FontFamily::Proportional, with_fallbacks(regular_name));
    defs.families
        .insert(FontFamily::Name(BOLD.into()), with_fallbacks(bold_name));
    defs.families
        .insert(FontFamily::Name(ITALIC.into()), with_fallbacks(italic_name));
    defs.families.insert(
        FontFamily::Name(BOLD_ITALIC.into()),
        with_fallbacks(bold_italic_name),
    );
    if let Some(mono) = mono {
        defs.families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, mono);
    }

    ctx.set_fonts(defs);
    FontCaps {
        bold_via_weight_axis,
        synthetic_italic,
    }
}

fn has_family(db: &Database, name: &str) -> bool {
    db.faces()
        .any(|f| f.families.iter().any(|(family, _)| family == name))
}

fn face(db: &Database, family: &str, weight: Weight, style: Style) -> Option<ID> {
    db.query(&Query {
        families: &[Family::Name(family)],
        weight,
        stretch: Stretch::Normal,
        style,
    })
}

fn face_style(db: &Database, id: ID) -> Style {
    db.face(id).map_or(Style::Normal, |f| f.style)
}

fn same_file(db: &Database, a: Option<ID>, b: Option<ID>) -> bool {
    let (Some(a), Some(b)) = (a.and_then(|id| db.face(id)), b.and_then(|id| db.face(id))) else {
        return false;
    };
    let path = |source: &fontdb::Source| match source {
        fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) => Some(path.clone()),
        fontdb::Source::Binary(_) => None,
    };
    a.index == b.index && path(&a.source).is_some() && path(&a.source) == path(&b.source)
}

fn load_face(db: &Database, id: ID) -> Option<(Vec<u8>, u32)> {
    db.with_face_data(id, |data, index| (data.to_vec(), index))
}

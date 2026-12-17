//! Select Mac system faces and retain Iced's script fallback.
use iced::{Font, advanced::graphics::text::font_system};

#[derive(Clone, Copy)]
pub(crate) struct Faces {
    pub sans: Font,
    pub mono: Font,
}

pub(crate) fn install() -> Faces {
    let mut faces = Faces {
        sans: Font::DEFAULT,
        mono: Font::MONOSPACE,
    };
    if cfg!(target_os = "macos") {
        let mut text = font_system()
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let db = text.raw().db_mut();
        for (file, kind, sample) in [
            ("SFNS.ttf", "sans", 'A'),
            ("SFNSMono.ttf", "mono", '0'),
            ("Hiragino Sans GB.ttc", "cjk", '中'),
            ("CJKSymbolsFallback.ttc", "symbols", '︙'),
            ("Apple Color Emoji.ttc", "emoji", '😀'),
        ] {
            let path = std::path::Path::new("/System/Library/Fonts").join(file);
            let face=db.faces().find(|f| matches!(&f.source, fontdb::Source::File(p) | fontdb::Source::SharedFile(p,_) if p==&path))
                .and_then(|f| f.families.first().map(|(name,_)| (f.id,name.clone())));
            let face=face.or_else(|| {
                if db.load_font_file(&path).is_ok() {
                    db.faces().find(|f| matches!(&f.source, fontdb::Source::File(p) | fontdb::Source::SharedFile(p,_) if p==&path))
                        .and_then(|f| f.families.first().map(|(name,_)| (f.id,name.clone())))
                } else { None }
            });
            if let Some((id, name)) = face {
                let found = db
                    .with_face_data(id, |bytes, index| {
                        let font = ttf_parser::Face::parse(bytes, index).ok()?;
                        if font.glyph_index(sample).is_some() {
                            return Some(sample);
                        }
                        if kind != "symbols" {
                            return None;
                        }
                        // The fallback collection supplies isolated symbols. Its
                        // coverage varies by locale and macOS release.
                        let mut found = None;
                        if let Some(cmap) = font.tables().cmap {
                            for table in cmap.subtables.into_iter().filter(|t| t.is_unicode()) {
                                table.codepoints(|point| {
                                    if found.is_none() {
                                        found = char::from_u32(point).filter(|&c| {
                                            !c.is_control()
                                                && c != ' '
                                                && font.glyph_index(c).is_some()
                                        });
                                    }
                                });
                                if found.is_some() {
                                    break;
                                }
                            }
                        }
                        found
                    })
                    .flatten();
                println!(
                    "font role={kind} family={name:?} sample={:?} available={}",
                    found.unwrap_or(sample),
                    found.is_some()
                );
                match kind {
                    "sans" => {
                        db.set_sans_serif_family(name);
                        faces.sans = Font::DEFAULT;
                    }
                    "mono" => {
                        db.set_monospace_family(name);
                        faces.mono = Font::MONOSPACE;
                    }
                    _ => {}
                }
            } else {
                eprintln!("font unavailable: {file}");
            }
        }
    }
    faces
}

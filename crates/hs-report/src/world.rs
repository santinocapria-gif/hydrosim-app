//! Typst con la plantilla, los datos y las tipografías en memoria: no lee nada
//! del disco ni de la red.

use hs_core::{HsError, HsResult};
use std::collections::HashMap;
use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime, Duration, Smart};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};
use typst_layout::PagedDocument;
use typst_pdf::{PdfOptions, Timestamp};

struct Memory {
    library: LazyHash<Library>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
    main: Source,
    files: HashMap<FileId, Bytes>,
}

fn id(name: &str) -> HsResult<FileId> {
    let path = VirtualPath::new(name)
        .map_err(|e| HsError::Engine(format!("nombre de archivo del informe: {e:?}")))?;
    Ok(RootedPath::new(VirtualRoot::Project, path).intern())
}

impl World for Memory {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        &self.book
    }

    fn main(&self) -> FileId {
        self.main.id()
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main.id() {
            Ok(self.main.clone())
        } else {
            Err(FileError::NotSource)
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        self.files
            .get(&id)
            .cloned()
            .ok_or_else(|| FileError::NotFound(id.vpath().get_without_slash().into()))
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.get(index).cloned()
    }

    // El informe depende sólo de la corrida.
    fn today(&self, _: Option<Duration>) -> Option<Datetime> {
        None
    }
}

/// Compila `template` con `files` a la vista. `ident` identifica el documento y
/// `date` es la fecha que lleva; con lo mismo, el PDF es el mismo byte a byte.
pub fn pdf(
    template: &str,
    files: Vec<(String, Vec<u8>)>,
    ident: String,
    date: Option<Datetime>,
) -> HsResult<Vec<u8>> {
    let fonts: Vec<Font> = typst_assets::fonts()
        .flat_map(|f| Font::iter(Bytes::new(f)))
        .collect();
    let world = Memory {
        library: LazyHash::new(Library::default()),
        book: LazyHash::new(FontBook::from_fonts(&fonts)),
        fonts,
        main: Source::new(id("/informe.typ")?, template.into()),
        files: files
            .into_iter()
            .map(|(n, b)| Ok((id(&format!("/{n}"))?, Bytes::new(b))))
            .collect::<HsResult<_>>()?,
    };
    let fail = |e: &[typst::diag::SourceDiagnostic]| {
        let e: Vec<&str> = e.iter().map(|d| d.message.as_str()).collect();
        HsError::Engine(format!("no se pudo componer el informe: {}", e.join("; ")))
    };
    let out = typst::compile::<PagedDocument>(&world);
    for w in &out.warnings {
        tracing::warn!("informe: {}", w.message);
    }
    let doc = out.output.map_err(|e| fail(&e))?;
    let options = PdfOptions {
        ident: Smart::Custom(ident),
        timestamp: date.map(Timestamp::new_utc),
        ..Default::default()
    };
    let bytes = typst_pdf::pdf(&doc, &options).map_err(|e| fail(&e))?;
    // El compilador guarda resultados entre llamadas.
    typst::comemo::evict(0);
    Ok(bytes)
}

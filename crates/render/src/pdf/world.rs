//! The Typst [`World`] that keeps a document inside its request.
//!
//! `SandboxWorld` is the whole environment a compiled document lives in: the
//! standard library, the bundled fonts, the files of the request, and the date
//! the request names. It holds nothing else. There is no path from Typst to the
//! network or to the real file system: both loading functions answer from one
//! in-memory map and return an error for everything else.

use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use typst::WorldExt;
use typst::diag::{FileError, FileResult, SourceDiagnostic};
use typst::foundations::{Bytes, Datetime, Dict};
use typst::syntax::{DiagSpan, FileId, Lines, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{FontBook, FontFamily, FontList, TextElem};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};

use crate::date::Date;
use crate::diag::{Diagnostic, Location, Severity, TracePoint};
use crate::fonts::{self, Fonts};
use crate::limits::{LimitError, Limits};

use super::{
    DATA_PATH, FileContent, FileReason, InputError, InputFile, MAIN_PATH, MAX_INPUT_FILES,
};

/// What a document is told when it imports a package.
const PACKAGE_DENIED: &str = "packages are not available because this renderer has no network access; pass the package's files as inputs and import them by path";

/// Seconds in a day, for turning Typst's offset into whole days.
const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

/// One input file of a render.
struct FileData {
    /// The bytes Typst loads.
    data: Bytes,
    /// The same content as UTF-8 text when it is text, for parsing as source.
    text: Option<String>,
}

impl FileData {
    fn text(text: String) -> Self {
        Self {
            data: Bytes::from_string(text.clone()),
            text: Some(text),
        }
    }

    fn bytes(bytes: Vec<u8>) -> Self {
        Self {
            data: Bytes::new(bytes.clone()),
            text: String::from_utf8(bytes).ok(),
        }
    }

    fn len(&self) -> usize {
        self.data.len()
    }
}

/// The files of one render, keyed by normalised virtual path.
pub(super) struct Files {
    entries: BTreeMap<String, FileData>,
}

impl Files {
    /// Normalise and decode the main source and the request's files, refusing
    /// anything Typst could not load or that shadows a file the renderer
    /// provides itself.
    pub(super) fn new(source: String, files: &[InputFile]) -> Result<Self, InputError> {
        // Two entries are the renderer's own: the main source and the data file.
        let count = files.len() + 2;
        if count > MAX_INPUT_FILES {
            return Err(InputError::TooManyFiles {
                count,
                limit: MAX_INPUT_FILES,
            });
        }
        let mut entries = BTreeMap::new();
        entries.insert(MAIN_PATH.to_owned(), FileData::text(source));
        for (index, file) in files.iter().enumerate() {
            let path = VirtualPath::new(&file.path)
                .ok()
                .filter(|path| !path.is_root());
            let Some(path) = path else {
                return Err(InputError::file(index, file, FileReason::InvalidPath));
            };
            let reserved = match path.get_with_slash() {
                MAIN_PATH => Some("main source"),
                DATA_PATH => Some("data file"),
                _ => None,
            };
            if let Some(what) = reserved {
                return Err(InputError::file(index, file, FileReason::Reserved { what }));
            }
            let data = match &file.content {
                FileContent::Text(text) => FileData::text(text.clone()),
                FileContent::Base64(text) => match super::decode_base64(text) {
                    Some(bytes) => FileData::bytes(bytes),
                    None => return Err(InputError::file(index, file, FileReason::InvalidBase64)),
                },
            };
            if entries
                .insert(path.get_with_slash().to_owned(), data)
                .is_some()
            {
                return Err(InputError::file(index, file, FileReason::Duplicate));
            }
        }
        Ok(Self { entries })
    }

    /// Put the rendered JSON data at its reserved path.
    pub(super) fn insert_data(&mut self, json: Vec<u8>) {
        self.entries
            .insert(DATA_PATH.to_owned(), FileData::bytes(json));
    }

    /// Total size of every file, including the main source.
    pub(super) fn total_bytes(&self) -> usize {
        self.entries.values().map(FileData::len).sum()
    }

    /// Read supplied raster headers before Typst can decode their payloads.
    /// Other files remain untouched and are validated by their Typst loader.
    pub(super) fn check_raster_dimensions(&self, limits: &Limits) -> Result<(), LimitError> {
        for file in self.entries.values() {
            let reader = image::ImageReader::new(Cursor::new(file.data.as_slice()));
            if let Ok(reader) = reader.with_guessed_format()
                && let Ok((width, height)) = reader.into_dimensions()
            {
                limits.check_image(width, height)?;
            }
        }
        Ok(())
    }

    fn get(&self, path: &VirtualPath) -> Option<&FileData> {
        self.entries.get(path.get_with_slash())
    }
}

/// Parse one of the renderer's own constant paths. They are valid by
/// construction, so failure is reported as an internal fault, not as input.
fn virtual_path(path: &str) -> Result<VirtualPath, InputError> {
    VirtualPath::new(path)
        .map_err(|err| InputError::internal(format!("{path:?} is not a valid virtual path: {err}")))
}

/// Typst's view of one render request.
pub(super) struct SandboxWorld {
    fonts: Fonts,
    library: LazyHash<Library>,
    main: FileId,
    files: Files,
    /// Parsed sources, so repeated loads of the same file do not reparse it.
    sources: Mutex<HashMap<FileId, Source>>,
    today: Option<Date>,
}

impl SandboxWorld {
    /// Build the world from prepared files, bundled fonts, `sys.inputs` and
    /// the request's date.
    pub(super) fn new(
        files: Files,
        fonts: Fonts,
        inputs: Dict,
        today: Option<Date>,
    ) -> Result<Self, InputError> {
        let main = RootedPath::new(VirtualRoot::Project, virtual_path(MAIN_PATH)?).intern();

        // The default text font is ours, not the Typst CLI's, so a template
        // that sets no font still renders the same on every install. Raw
        // text asks for "DejaVu Sans Mono" by name, which is why that font
        // is the bundled monospace one.
        let mut library = Library::builder().with_inputs(inputs).build();
        super::json::install(&mut library);
        library
            .styles
            .set(TextElem::font, FontList(vec![FontFamily::new(fonts::SANS)]));

        Ok(Self {
            fonts,
            library: LazyHash::new(library),
            main,
            files,
            sources: Mutex::new(HashMap::new()),
            today,
        })
    }

    /// The file a diagnostic refers to. Every miss is a plain Typst file error,
    /// so the document only learns that the path does not exist in its world.
    fn lookup(&self, id: FileId) -> FileResult<&FileData> {
        match id.root() {
            VirtualRoot::Package(_) => Err(FileError::Other(Some(PACKAGE_DENIED.into()))),
            VirtualRoot::Project => self
                .files
                .get(id.vpath())
                .ok_or_else(|| FileError::NotFound(PathBuf::from(id.vpath().get_with_slash()))),
        }
    }

    /// Turn a Typst diagnostic into a located [`Diagnostic`].
    pub(super) fn diagnostic(&self, diagnostic: &SourceDiagnostic) -> Diagnostic {
        Diagnostic {
            severity: match diagnostic.severity {
                typst::diag::Severity::Error => Severity::Error,
                typst::diag::Severity::Warning => Severity::Warning,
            },
            message: diagnostic.message.to_string(),
            location: self.location(diagnostic.span),
            hints: diagnostic
                .hints
                .iter()
                .map(|hint| match self.location(hint.span) {
                    Some(location) => format!("{} (at {location})", hint.v),
                    None => hint.v.to_string(),
                })
                .chain(renderer_hints(&diagnostic.message))
                .collect(),
            trace: diagnostic
                .trace
                .iter()
                .map(|point| TracePoint {
                    message: point.v.to_string(),
                    location: self.location(point.span),
                })
                .collect(),
        }
    }

    /// Resolve a span to a 1-based line and column in its file.
    ///
    /// A span carries either a node of a parsed source or a byte range into
    /// any file. Both go through [`WorldExt::range`]; the text then gives the
    /// line and column, counted in characters the way editors do.
    fn location(&self, span: impl Into<DiagSpan>) -> Option<Location> {
        let span = span.into();
        let id = span.id()?;
        let range = self.range(span)?;
        let file = self.lookup(id).ok()?;
        let text = file.text.as_deref()?;
        let (line, column) = Lines::new(text).byte_to_line_column(range.start)?;
        Some(Location {
            file: id.vpath().get_with_slash().to_owned(),
            line: line + 1,
            column: column + 1,
        })
    }
}

/// What the caller can do about a Typst message that this renderer's
/// environment, not the document, is responsible for.
///
/// Typst writes its messages for its command-line tool, which has a clock and
/// a network. Here the fix is in the request.
fn renderer_hints(message: &str) -> Vec<String> {
    let mut hints = Vec::new();
    if message == "unable to get the current date" {
        hints.push(
            "this renderer has no clock; pass `today` in the request to use `datetime.today()`"
                .to_owned(),
        );
    }
    if message.starts_with("file not found") {
        hints.push(
            "only the request's `files` can be loaded: this renderer reads nothing from disk \
             and fetches nothing from the network"
                .to_owned(),
        );
    }
    hints
}

impl World for SandboxWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        self.fonts.book()
    }

    fn main(&self) -> FileId {
        self.main
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        // Parsing is not thread-safe to share before it is done, so the whole
        // check-parse-store sequence runs under the lock. The guard is never
        // held while panicking, but a poisoned lock still guards usable data.
        let mut sources = self.sources.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(source) = sources.get(&id) {
            return Ok(source.clone());
        }
        let text = self
            .lookup(id)?
            .text
            .clone()
            .ok_or(FileError::InvalidUtf8)?;
        let source = Source::new(id, text);
        sources.insert(id, source.clone());
        Ok(source)
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        self.lookup(id).map(|file| file.data.clone())
    }

    fn font(&self, index: usize) -> Option<typst::text::Font> {
        self.fonts.font(index)
    }

    /// The request names the day. No clock stands behind this function, so the
    /// same request always compiles to the same date.
    ///
    /// Typst passes an offset for `datetime.today(offset: ..)`. A request
    /// carries a day, not an instant, so an offset can only shift it by whole
    /// days; a shorter one leaves the day as given.
    fn today(&self, offset: Option<typst::foundations::Duration>) -> Option<Datetime> {
        let today = self.today?;
        let days = offset
            .map(|offset| {
                let [weeks, days, hours, minutes, seconds] = offset.decompose();
                let total = ((weeks * 7 + days) * 24 + hours) * 60 + minutes;
                (total * 60 + seconds).div_euclid(SECONDS_PER_DAY)
            })
            .unwrap_or(0);
        let shifted = today.plus_days(days)?;
        Datetime::from_ymd(shifted.year, shifted.month, shifted.day)
    }
}

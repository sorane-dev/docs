// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The document types ibisOffice declares to the operating system (Finder's Open With, the Dock's drop, the iOS share sheet and Files): `CFBundleDocumentTypes` and the
//! type declarations in the Info.plist of the macOS app (`scripts/bundle-macos.sh`) and the iOS app (`apps/ios/Info.plist`).
//!
//! The list of the extensions the app opens is one: `Kind::OPENABLE_EXTENSIONS`. Every extension of it is in exactly one group here (a test says so), and the plists are made from
//! these groups, not typed by hand: the macOS one at each bundle (`ibis-document-types macos`), the iOS one checked in between the marks of `apps/ios/Info.plist` (a test says it is
//! what `ibis-document-types ios` prints). So a new openable extension cannot be left out of Open With (GitHub: .md was not offered, 2026-12-06).
//!
//! Every group asks for the rank `Alternate`: ibisOffice is offered but never takes a type's default from the program the user chose.

/// What the app does with the files of a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The app edits and saves the format.
    Editor,
    /// The app only shows it (or reads it to convert).
    Viewer,
}

/// One extension of a group, and the uniform type identifier the system (or another maker) gives it, if there is one.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub extension: &'static str,
    /// The identifier of the system's or the Office's type; `None` where the extension is all there is to go by.
    pub uti: Option<&'static str>,
}

use crate::Kind;

const fn e(extension: &'static str, uti: Option<&'static str>) -> Entry {
    Entry { extension, uti }
}

/// The files of one kind, as Finder lists them under Open With.
#[derive(Clone, Copy, Debug)]
pub struct Group {
    pub name: &'static str,
    /// The icon file of the app's Resources (macOS), if the group has its own.
    pub icon: Option<&'static str>,
    pub role: Role,
    pub entries: &'static [Entry],
}

/// A type the app itself declares (it owns no type of the system for these): exported on macOS, imported on iOS. Its identifier is `jp.ne.ibis.ibisOffice.<extension>`
/// (the Quick Look extensions' `QLSupportedContentTypes` use them: a test says each is declared here).
#[derive(Clone, Copy, Debug)]
pub struct OwnType {
    pub extension: &'static str,
    pub description: &'static str,
    pub conforms_to: &'static [&'static str],
    pub mime: &'static [&'static str],
}

pub const OWN_TYPES: &[OwnType] = &[
    OwnType { extension: "xps", description: "XPS document", conforms_to: &["public.data", "public.content"], mime: &["application/vnd.ms-xpsdocument"] },
    OwnType { extension: "oxps", description: "OpenXPS document", conforms_to: &["public.data", "public.content"], mime: &["application/oxps"] },
    OwnType { extension: "xdw", description: "DocuWorks document", conforms_to: &["public.data", "public.content"], mime: &["application/vnd.fujixerox.docuworks"] },
    OwnType { extension: "xbd", description: "DocuWorks binder", conforms_to: &["public.data", "public.content"], mime: &["application/vnd.fujixerox.docuworks.binder"] },
    OwnType { extension: "tab", description: "Tab-separated text", conforms_to: &["public.tab-separated-values-text"], mime: &[] },
];

/// The identifier of the app's own type for `extension`.
pub fn own_uti(extension: &str) -> String {
    format!("jp.ne.ibis.ibisOffice.{extension}")
}

const MD: Option<&str> = Some("net.daringfireball.markdown");

// Keep the existing localized settings rows and their saved IDs. For the
// additional file formats that Docs imports or previews, declare the group,
// settings row and Linux MIME mapping together. The first extension is the
// settings ID. Only add globs absent from shared-mime-info (e.g. winmail.dat
// for TNEF, never every .dat file).
macro_rules! register_formats {
    (
        groups [$($group:expr,)*]
        settings [$($row:expr,)*]
        imports [$(
            $(#[$cfg:meta])* $name:literal [$first:literal $(=> $first_uti:literal)? $(, $ext:literal $(=> $uti:literal)?)*]
            $mime:literal [$($glob:literal),*],
        )*]
    ) => {
        pub const GROUPS: &[Group] = &[
            $($group,)*
            $($(#[$cfg])* Group {
                name: $name, icon: None, role: Role::Viewer,
                entries: &[e($first, register_formats!(@uti $($first_uti)?)), $(e($ext, register_formats!(@uti $($uti)?)),)*],
            },)*
        ];
        pub const FORMATS: &[(&str, &[&str])] = &[
            $($row,)*
            $($(#[$cfg])* ($first, &[$first, $($ext),*]),)*
        ];
        fn import_mime(ext: &str) -> &'static [&'static str] {
            match ext {
                $($(#[$cfg])* $first $(| $ext)* => &[$mime],)*
                _ => &[],
            }
        }
        const IMPORT_GLOBS: &[(&str, &str, &[&str])] = &[
            $($(#[$cfg])* ($mime, $name, &[$($glob),*]),)*
        ];
    };
    (@uti) => { None };
    (@uti $uti:literal) => { Some($uti) };
}

register_formats! {
groups [
    Group {
        name: "Document (Word, OpenDocument text)",
        icon: Some("DocIcon"),
        role: Role::Editor,
        entries: &[
            e("docx", Some("org.openxmlformats.wordprocessingml.document")),
            e("docm", Some("org.openxmlformats.wordprocessingml.document.macroenabled")),
            e("dotx", Some("org.openxmlformats.wordprocessingml.template")),
            e("dotm", Some("org.openxmlformats.wordprocessingml.template.macroenabled")),
            e("doc", Some("com.microsoft.word.doc")),
            e("dot", Some("com.microsoft.word.dot")),
            e("odt", Some("org.oasis-open.opendocument.text")),
            e("ott", Some("org.oasis-open.opendocument.text-template")),
        ],
    },
    Group {
        name: "Spreadsheet (Excel, OpenDocument spreadsheet)",
        icon: Some("SheetIcon"),
        role: Role::Editor,
        entries: &[
            e("xlsx", Some("org.openxmlformats.spreadsheetml.sheet")),
            e("xlsm", Some("org.openxmlformats.spreadsheetml.sheet.macroenabled")),
            e("xlsb", Some("com.microsoft.excel.sheet.binary.macroenabled")),
            e("xls", Some("com.microsoft.excel.xls")),
            e("xltx", Some("org.openxmlformats.spreadsheetml.template")),
            e("xltm", Some("org.openxmlformats.spreadsheetml.template.macroenabled")),
            e("xlk", None),
            e("ods", Some("org.oasis-open.opendocument.spreadsheet")),
            e("ots", Some("org.oasis-open.opendocument.spreadsheet-template")),
        ],
    },
    Group {
        name: "CSV / TSV text table",
        icon: Some("SheetIcon"),
        role: Role::Editor,
        entries: &[e("csv", Some("public.comma-separated-values-text")), e("tsv", Some("public.tab-separated-values-text")), e("tab", Some("jp.ne.ibis.ibisOffice.tab"))],
    },
    Group {
        name: "Presentation (PowerPoint, OpenDocument presentation)",
        icon: Some("SlideIcon"),
        role: Role::Editor,
        entries: &[
            e("pptx", Some("org.openxmlformats.presentationml.presentation")),
            e("pptm", Some("org.openxmlformats.presentationml.presentation.macroenabled")),
            e("ppsx", Some("org.openxmlformats.presentationml.slideshow")),
            e("ppsm", Some("org.openxmlformats.presentationml.slideshow.macroenabled")),
            e("potx", Some("org.openxmlformats.presentationml.template")),
            e("potm", Some("org.openxmlformats.presentationml.template.macroenabled")),
            e("ppt", Some("com.microsoft.powerpoint.ppt")),
            e("pps", Some("com.microsoft.powerpoint.pps")),
            e("pot", Some("com.microsoft.powerpoint.pot")),
            e("odp", Some("org.oasis-open.opendocument.presentation")),
            e("otp", Some("org.oasis-open.opendocument.presentation-template")),
        ],
    },
    Group { name: "Markdown document", icon: Some("DocIcon"), role: Role::Editor, entries: &[e("md", MD), e("markdown", MD)] },
    Group { name: "Hangul document", icon: None, role: Role::Viewer, entries: &[e("hwp", None), e("hwpx", None)] },
    // A reflowable EPUB is read to convert it (to a new .docx, #376): the reading app keeps being the one that opens a book (D2: `Alternate`).
    Group { name: "EPUB book", icon: None, role: Role::Viewer, entries: &[e("epub", Some("org.idpf.epub-container"))] },
    Group { name: "Ichitaro document", icon: None, role: Role::Viewer, entries: &[e("jtd", None), e("jtt", None), e("jttc", None)] },
    // Fujitsu OASYS (#375): read only, like 一太郎. A `.bin` of the same bytes opens when it is given, but is named nowhere (the design's D3).
    Group { name: "OASYS document", icon: None, role: Role::Viewer, entries: &[e("oas", None), e("oa2", None)] },
    Group { name: "PDF document", icon: None, role: Role::Viewer, entries: &[e("pdf", Some("com.adobe.pdf"))] },
    Group { name: "OFD document", icon: None, role: Role::Viewer, entries: &[e("ofd", None)] },
    Group { name: "XPS document", icon: None, role: Role::Viewer, entries: &[e("xps", Some("jp.ne.ibis.ibisOffice.xps")), e("oxps", Some("jp.ne.ibis.ibisOffice.oxps"))] },
    Group { name: "DocuWorks document", icon: None, role: Role::Viewer, entries: &[e("xdw", Some("jp.ne.ibis.ibisOffice.xdw"))] },
    Group { name: "DocuWorks binder", icon: None, role: Role::Viewer, entries: &[e("xbd", Some("jp.ne.ibis.ibisOffice.xbd"))] },
    Group { name: "Visio drawing", icon: None, role: Role::Viewer, entries: &[e("vsdx", None)] },
]
settings [
    ("settings.assoc.docx", &["docx", "docm", "dotx", "dotm", "doc", "dot"]),
    ("settings.assoc.odt", &["odt", "ott"]),
    ("settings.assoc.rtf", &["rtf"]),
    ("settings.assoc.markdown", &["md", "markdown"]),
    ("settings.assoc.text", &["txt"]),
    ("settings.assoc.xlsx", &["xlsx", "xlsm", "xlsb", "xls", "xltx", "xltm", "xlk"]),
    ("settings.assoc.ods", &["ods", "ots"]),
    ("settings.assoc.csv", &["csv", "tsv", "tab"]),
    ("settings.assoc.pptx", &["pptx", "pptm", "ppsx", "ppsm", "potx", "potm", "ppt", "pps", "pot"]),
    ("settings.assoc.odp", &["odp", "otp"]),
    ("settings.assoc.pdf", &["pdf"]),
    ("settings.assoc.xps", &["xps", "oxps"]),
    ("settings.assoc.ofd", &["ofd"]),
    ("settings.assoc.xdw", &["xdw", "xbd"]),
    ("settings.assoc.hangul", &["hwp", "hwpx"]),
    ("settings.assoc.epub", &["epub"]),
    ("settings.assoc.ichitaro", &["jtd", "jtt", "jttc"]),
    ("settings.assoc.oasys", &["oas", "oa2"]),
    ("settings.assoc.visio", &["vsdx"]),
]
imports [
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm"))]
    "GeoPackage" ["gpkg"] "application/geopackage+sqlite3" [],
    "三四郎" ["jsd", "jst"] "application/x-sanshiro" ["*.jsd", "*.jst"],
    "花子" ["jhd", "jhb"] "application/x-hanako" ["*.jhd", "*.jhb"],
    "dBASE" ["dbf"] "application/vnd.dbf" [],
    "Microsoft Access" ["mdb", "accdb", "mde", "accde"] "application/vnd.ms-access" ["*.accdb", "*.mde", "*.accde"],
    "MDBX" ["mdbx"] "application/x-sorane-mdbx" ["*.mdbx"],
    "SQLite" ["sqlite", "sqlite3", "db"] "application/vnd.sqlite3" ["*.sqlite", "*.db"],
    "Apache Parquet" ["parquet"] "application/vnd.apache.parquet" [],
    "Apache Arrow IPC" ["arrow", "ipc", "feather"] "application/vnd.apache.arrow.file" ["*.ipc", "*.feather"],
    "UOF Text" ["uot"] "application/vnd.uof.text" ["*.uot"],
    "WordPerfect" ["wpd", "wp6"] "application/vnd.wordperfect" [],
    "Lawtext" ["lawtext"] "text/x-lawtext" ["*.lawtext"],
    "DICOM" ["dcm" => "org.nema.dicom", "dicom" => "org.nema.dicom"] "application/dicom" ["*.dicom"],
    "JSON" ["json" => "public.json"] "application/json" [],
    "XML" ["xml" => "public.xml"] "application/xml" [],
    "SD-JWT" ["sd-jwt"] "application/sd-jwt" ["*.sd-jwt"],
    "ISO mdoc" ["mdoc"] "application/x-iso-mdoc" ["*.mdoc"],
    "Cineon" ["cin"] "image/x-cineon" ["*.cin"],
    "DPX" ["dpx"] "image/dpx" [],
    "OpenEXR" ["exr" => "com.ilm.openexr-image"] "image/x-exr" [],
    "Photoshop" ["psd" => "com.adobe.photoshop-image"] "image/vnd.adobe.photoshop" [],
    "Targa" ["tga" => "com.truevision.tga-image"] "image/x-tga" [],
    "TIFF" ["tif" => "public.tiff", "tiff" => "public.tiff"] "image/tiff" [],
    "JPEG 2000" ["jp2" => "public.jpeg-2000"] "image/jp2" [],
    "JPEG 2000 Codestream" ["j2k" => "public.jpeg-2000", "j2c" => "public.jpeg-2000"] "image/j2c" [],
    "JPEG XL" ["jxl" => "public.jpeg-xl"] "image/jxl" [],
    "HEIF" ["heic" => "public.heic", "heif" => "public.heif"] "image/heif" [],
    "DXF" ["dxf"] "image/vnd.dxf" [],
    "SXF" ["sfc", "p21", "p2z", "sfz"] "application/x-sxf" ["*.sfc", "*.p21", "*.p2z", "*.sfz"],
    "Jw_cad" ["jww"] "application/x-jww" ["*.jww"],
    "LAS" ["las", "laz"] "application/x-las" ["*.las", "*.laz"],
    "GeoJSON" ["geojson" => "public.geojson"] "application/geo+json" [],
    "Shapefile" ["shp"] "application/vnd.shp" [],
    "KML" ["kml"] "application/vnd.google-earth.kml+xml" [],
    "KMZ" ["kmz"] "application/vnd.google-earth.kmz" [],
    "GPX" ["gpx" => "com.topografix.gpx"] "application/gpx+xml" [],
    "ZIP" ["zip" => "public.zip-archive"] "application/zip" [],
    "HDF5" ["h5", "hdf5", "he5"] "application/x-hdf" ["*.he5"],
    "EML" ["eml" => "com.apple.mail.email"] "message/rfc822" [],
    "Outlook MSG" ["msg" => "com.microsoft.outlook.msg"] "application/vnd.ms-outlook" [],
    "MBOX" ["mbox"] "application/mbox" [],
    "TNEF (winmail.dat)" ["dat"] "application/vnd.ms-tnef" ["winmail.dat"],
    "LHA" ["lzh"] "application/x-lha" [],
    "7-Zip" ["7z" => "org.7-zip.7-zip-archive"] "application/x-7z-compressed" [],
    "e-Tax" ["etax", "xtx"] "application/x-etax" ["*.etax", "*.xtx"],
    "GML" ["gml", "citygml"] "application/gml+xml" ["*.citygml"],
    "IFC" ["ifc"] "application/x-step-ifc" ["*.ifc"],
    "InDesign IDML" ["idml" => "com.adobe.indesign-markup"] "application/vnd.adobe.indesign-idml-package" ["*.idml"],
    "Microsoft Project" ["mpp", "mpx", "mspdi"] "application/vnd.ms-project" ["*.mpp", "*.mpx", "*.mspdi"],
    "InfoPath" ["xsn"] "application/vnd.ms-infopath" ["*.xsn"],
    "Microsoft Publisher" ["pub"] "application/vnd.ms-publisher" [],
    "Visio (VSD)" ["vsd"] "application/vnd.visio" [],
    "OneNote" ["one", "onepkg", "onetoc2"] "application/onenote" ["*.one", "*.onepkg", "*.onetoc2"],
    "Pages" ["pages" => "com.apple.iwork.pages.sffpages"] "application/vnd.apple.pages" [],
    "Numbers" ["numbers" => "com.apple.iwork.numbers.sffnumbers"] "application/vnd.apple.numbers" [],
    "Keynote" ["key" => "com.apple.iwork.keynote.sffkey"] "application/vnd.apple.keynote" [],
    "STL" ["stl" => "public.standard-tesselated-geometry-format"] "model/stl" [],
    "Wavefront OBJ" ["obj" => "public.geometry-definition-format"] "model/obj" [],
    "glTF (GLB)" ["glb" => "org.khronos.glb"] "model/gltf-binary" [],
    "iCalendar" ["ics" => "com.apple.ical.ics"] "text/calendar" [],
    "vCard" ["vcf" => "public.vcard"] "text/vcard" [],
    "PKCS #7" ["p7s"] "application/pkcs7-signature" [],
    "draw.io" ["drawio", "dio"] "application/vnd.jgraph.mxfile" ["*.drawio", "*.dio"],
    "BPMN" ["bpmn"] "application/x-bpmn+xml" ["*.bpmn"],
    "XBRL" ["xbrl"] "application/xbrl+xml" ["*.xbrl"],
    "TeX" ["tex"] "text/x-tex" [],
    "AsciiDoc" ["adoc"] "text/asciidoc" ["*.adoc"],
    "reStructuredText" ["rst"] "text/prs.fallenstein.rst" [],
    "TrueType" ["ttf" => "public.truetype-ttf-font"] "font/ttf" [],
    "OpenType" ["otf" => "public.opentype-font"] "font/otf" [],
    "JSON-LD" ["jsonld"] "application/ld+json" [],
    "JSON Lines" ["jsonl", "ndjson" => "public.ndjson"] "application/x-ndjson" ["*.jsonl", "*.ndjson"],
    "YAML" ["yaml" => "public.yaml", "yml" => "public.yaml"] "application/yaml" [],
    "TOML" ["toml" => "public.toml"] "application/toml" [],
    "Jupyter Notebook" ["ipynb"] "application/vnd.jupyter" [],
    "RDF/XML" ["rdf", "owl"] "application/rdf+xml" [],
    "Turtle" ["ttl"] "text/turtle" [],
    "N-Triples" ["nt"] "application/n-triples" ["*.nt"],
    "N-Quads" ["nq"] "application/n-quads" ["*.nq"],
    "TriG" ["trig"] "application/trig" [],
    "SQL" ["sql" => "org.iso.sql"] "application/sql" [],
    "age" ["age"] "application/x-age" ["*.age"],
]
}

// ---- Linux (freedesktop) and Windows: the same list, from the same groups (K0185) ----

/// An extension the shared MIME database has no type for (or has one with another name): the app ships it in `crates/ibis-office-app/linux/jp.ne.ibis.ibisOffice.mime.xml`
/// (AppImage: `usr/share/mime/packages`, Flatpak: `/app/share/mime/packages`). The type, its name for the user and the extensions it is for.
pub const LINUX_OWN_MIMES: &[(&str, &str, &[&str])] = &[
    ("application/x-ibisoffice-xlk", "ibisOffice spreadsheet", &["xlk"]),
    ("application/x-ibisoffice-tab", "Tab-separated text", &["tab"]),
    ("application/x-hwp", "Hangul document", &["hwp"]),
    ("application/x-hwpx", "Hangul document (HWPX)", &["hwpx"]),
    ("application/x-ichitaro-jtd", "Ichitaro document", &["jtd"]),
    ("application/x-ichitaro-jtt", "Ichitaro template", &["jtt"]),
    ("application/x-ichitaro-jttc", "Ichitaro document (compressed)", &["jttc"]),
    ("application/x-oasys", "OASYS document", &["oas"]),
    ("application/x-oasys-win", "OASYS/Win document", &["oa2"]),
    ("application/ofd", "OFD document", &["ofd"]),
    ("application/vnd.fujixerox.docuworks", "DocuWorks document", &["xdw"]),
    ("application/vnd.fujixerox.docuworks.binder", "DocuWorks binder", &["xbd"]),
    ("application/vnd.ms-visio.drawing", "Visio drawing", &["vsdx"]),
];

/// The MIME types of an openable extension (the first is the one the shared database gives; `.doc` and `.dot` share a type, as do the old PowerPoint ones).
pub fn linux_mimes(extension: &str) -> &'static [&'static str] {
    match extension {
        "docx" => &["application/vnd.openxmlformats-officedocument.wordprocessingml.document"],
        "docm" => &["application/vnd.ms-word.document.macroEnabled.12"],
        "dotx" => &["application/vnd.openxmlformats-officedocument.wordprocessingml.template"],
        "dotm" => &["application/vnd.ms-word.template.macroEnabled.12"],
        "doc" | "dot" => &["application/msword"],
        "odt" => &["application/vnd.oasis.opendocument.text"],
        "ott" => &["application/vnd.oasis.opendocument.text-template"],
        "xlsx" => &["application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"],
        "xlsm" => &["application/vnd.ms-excel.sheet.macroEnabled.12"],
        "xlsb" => &["application/vnd.ms-excel.sheet.binary.macroEnabled.12"],
        "xls" => &["application/vnd.ms-excel"],
        "xltx" => &["application/vnd.openxmlformats-officedocument.spreadsheetml.template"],
        "xltm" => &["application/vnd.ms-excel.template.macroEnabled.12"],
        "ods" => &["application/vnd.oasis.opendocument.spreadsheet"],
        "ots" => &["application/vnd.oasis.opendocument.spreadsheet-template"],
        "csv" => &["text/csv"],
        "tsv" => &["text/tab-separated-values"],
        "pptx" => &["application/vnd.openxmlformats-officedocument.presentationml.presentation"],
        "pptm" => &["application/vnd.ms-powerpoint.presentation.macroEnabled.12"],
        "ppsx" => &["application/vnd.openxmlformats-officedocument.presentationml.slideshow"],
        "ppsm" => &["application/vnd.ms-powerpoint.slideshow.macroEnabled.12"],
        "potx" => &["application/vnd.openxmlformats-officedocument.presentationml.template"],
        "potm" => &["application/vnd.ms-powerpoint.template.macroEnabled.12"],
        "ppt" | "pps" | "pot" => &["application/vnd.ms-powerpoint"],
        "odp" => &["application/vnd.oasis.opendocument.presentation"],
        "otp" => &["application/vnd.oasis.opendocument.presentation-template"],
        "md" | "markdown" => &["text/markdown"],
        "epub" => &["application/epub+zip"],
        "pdf" => &["application/pdf"],
        "xps" => &["application/vnd.ms-xpsdocument"],
        "oxps" => &["application/oxps"],
        _ => {
            for (mime, _, extensions) in LINUX_OWN_MIMES {
                if extensions.contains(&extension) {
                    return std::slice::from_ref(mime);
                }
            }
            import_mime(extension)
        }
    }
}

/// Every MIME type of the openable extensions, each once, in the order of the groups.
pub fn linux_mime_list() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for group in GROUPS {
        for entry in group.entries {
            for mime in linux_mimes(entry.extension) {
                if !out.contains(mime) {
                    out.push(mime);
                }
            }
        }
    }
    out
}

/// The `MimeType=` line of `crates/ibis-office-app/linux/ibisoffice.desktop` (a test says the file has this line).
pub fn linux_desktop_mime_line() -> String {
    format!("MimeType={};", linux_mime_list().join(";"))
}

/// The shared-mime-info file of the types the database does not know (`jp.ne.ibis.ibisOffice.mime.xml`; a test says the file is this text).
pub fn linux_mime_xml() -> String {
    let mut text = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<mime-info xmlns=\"http://www.freedesktop.org/standards/shared-mime-info\">\n");
    for (mime, comment, extensions) in LINUX_OWN_MIMES {
        text.push_str(&format!("  <mime-type type=\"{mime}\">\n    <comment>{comment}</comment>\n"));
        for extension in *extensions {
            text.push_str(&format!("    <glob pattern=\"*.{extension}\"/>\n"));
        }
        text.push_str("  </mime-type>\n");
    }
    for (mime, comment, globs) in IMPORT_GLOBS {
        if globs.is_empty() {
            continue;
        }
        text.push_str(&format!("  <mime-type type=\"{mime}\">\n    <comment>{}</comment>\n", xml(comment)));
        for glob in *globs {
            text.push_str(&format!("    <glob pattern=\"{glob}\"/>\n"));
        }
        text.push_str("  </mime-type>\n");
    }
    text.push_str("</mime-info>\n");
    text
}

/// A kind of file as Windows lists it: the program ID Explorer's "Open with" list and the type's name come from, and the icon of the type (a resource of `ibisOffice.exe`: 2 the blue
/// document, 3 the green spreadsheet, 4 the orange presentation, `icons/doc/`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowsKind {
    pub progid: &'static str,
    pub icon: u32,
    pub name: &'static str,
}

/// The kinds: the editors of text, tables and slides, and the viewers together (their icon is the document's).
pub const WINDOWS_KINDS: [WindowsKind; 4] = [
    WindowsKind { progid: "ibisOffice.Document", icon: 2, name: "ibisOffice document" },
    WindowsKind { progid: "ibisOffice.Spreadsheet", icon: 3, name: "ibisOffice spreadsheet" },
    WindowsKind { progid: "ibisOffice.Presentation", icon: 4, name: "ibisOffice presentation" },
    WindowsKind { progid: "ibisOffice.Viewer", icon: 2, name: "ibisOffice viewer document" },
];

fn windows_kind_of_group(group: &Group) -> &'static WindowsKind {
    let progid = match (group.role, group.icon) {
        (Role::Viewer, _) => "ibisOffice.Viewer",
        (_, Some("SheetIcon")) => "ibisOffice.Spreadsheet",
        (_, Some("SlideIcon")) => "ibisOffice.Presentation",
        _ => "ibisOffice.Document",
    };
    WINDOWS_KINDS.iter().find(|k| k.progid == progid).unwrap_or(&WINDOWS_KINDS[0])
}

/// The text formats the app reads by converting them to a document (`DocxConvertFormat`), not by a group of its own, that the settings page's table offers too (Explorer's "Open with",
/// thumbnail and preview).
pub const ALSO_CONVERTED: &[&str] = &["rtf", "txt"];

/// The Windows kind of `extension` (any case, with or without the dot): its group's, a converted text's the document's. `None` for an extension the app does not open. The one place
/// Windows' program IDs come from: the app's "Open with" at its start (`open_with.rs`) and the settings page's table (`ibis_office_shellext::register`).
pub fn windows_kind(extension: &str) -> Option<&'static WindowsKind> {
    let extension = extension.trim_start_matches('.');
    group_of(extension).map(windows_kind_of_group).or_else(|| ALSO_CONVERTED.iter().any(|e| e.eq_ignore_ascii_case(extension)).then_some(&WINDOWS_KINDS[0]))
}

/// The program IDs of Explorer's "Open with" list, with the extensions of each (with the dot), in the order of `WINDOWS_KINDS`.
pub fn windows_kinds() -> Vec<(&'static str, Vec<String>)> {
    let mut kinds: Vec<(&'static str, Vec<String>)> = WINDOWS_KINDS.iter().map(|k| (k.progid, Vec::new())).collect();
    for group in GROUPS {
        let progid = windows_kind_of_group(group).progid;
        let list = &mut kinds.iter_mut().find(|(p, _)| *p == progid).unwrap().1;
        list.extend(group.entries.iter().map(|entry| format!(".{}", entry.extension)));
    }
    kinds
}

/// Whether the app draws the first page of a file of `extension` (`ibisOffice.exe --export png --range 1`: Explorer's thumbnail and preview, K0185): by its kind
/// (`Kind::draws_first_page`), and the converted texts. The one place the thumbnail handler (`ibis-office-shellext`) and the settings page's table ask.
pub fn draws_first_page(extension: &str) -> bool {
    let extension = extension.trim_start_matches('.');
    Kind::from_extension(extension).is_some_and(Kind::draws_first_page) || ALSO_CONVERTED.iter().any(|e| e.eq_ignore_ascii_case(extension))
}

/// The extensions (no dot) whose first page the app draws: what the thumbnail handler registers for itself (`DllRegisterServer`).
pub fn drawn_extensions() -> Vec<&'static str> {
    Kind::OPENABLE_EXTENSIONS.iter().chain(ALSO_CONVERTED).copied().filter(|e| draws_first_page(e)).collect()
}

/// The group of `extension` (any case).
pub fn group_of(extension: &str) -> Option<&'static Group> {
    GROUPS.iter().find(|g| g.entries.iter().any(|entry| entry.extension.eq_ignore_ascii_case(extension)))
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn strings(indent: &str, values: &[String]) -> String {
    let mut out = String::from("<array>\n");
    for v in values {
        out.push_str(&format!("{indent}\t<string>{}</string>\n", xml(v)));
    }
    out.push_str(&format!("{indent}</array>"));
    out
}

/// The identifiers of the system's (or another maker's) types of the group's entries, each once.
fn utis_of(group: &Group) -> Vec<String> {
    let mut utis: Vec<String> = Vec::new();
    for uti in group.entries.iter().filter_map(|entry| entry.uti) {
        if !utis.iter().any(|u| u == uti) {
            utis.push(uti.to_string());
        }
    }
    utis
}

// The iOS plist is generated on a desktop host. Match Kind::from_extension
// on the destination, where the GeoPackage reader isn't available.
fn ios_supports(group: &Group) -> bool {
    !group.entries.iter().any(|entry| entry.extension == "gpkg")
}

fn imported_uti(extension: &str) -> String {
    match extension {
        "ifc" => "dev.sorane.docs.ifc".into(),
        _ => own_uti(extension),
    }
}

/// The `CFBundleDocumentTypes` entry of the plist (tab-indented as the bundle script's plist is). `by_extension` is true for macOS, which lists the extensions as well as the types;
/// iOS goes by the types alone, so every extension without a type of the system gets the app's own identifier (`jp.ne.ibis.ibisOffice.<extension>`), imported by [`imported_declarations`].
fn document_types(by_extension: bool) -> String {
    let mut out = String::from("\t<key>CFBundleDocumentTypes</key>\n\t<array>\n");
    for group in GROUPS.iter().filter(|group| by_extension || ios_supports(group)) {
        out.push_str("\t\t<dict>\n");
        out.push_str(&format!("\t\t\t<key>CFBundleTypeName</key><string>{}</string>\n", xml(group.name)));
        if let Some(icon) = group.icon.filter(|_| by_extension) {
            out.push_str(&format!("\t\t\t<key>CFBundleTypeIconFile</key><string>{icon}</string>\n"));
        }
        let role = match group.role {
            Role::Editor => "Editor",
            Role::Viewer => "Viewer",
        };
        out.push_str(&format!("\t\t\t<key>CFBundleTypeRole</key><string>{role}</string>\n\t\t\t<key>LSHandlerRank</key><string>Alternate</string>\n"));
        let mut utis = utis_of(group);
        if !by_extension {
            for entry in group.entries {
                if entry.uti.is_none() {
                    utis.push(imported_uti(entry.extension));
                } else if entry.extension == "xdw" {
                    // Keep accepting documents shared with the original iOS type.
                    utis.push("dev.sorane.docs.xdw".into());
                }
            }
        }
        if !utis.is_empty() {
            out.push_str(&format!("\t\t\t<key>LSItemContentTypes</key>\n\t\t\t{}\n", strings("\t\t\t", &utis)));
        }
        if by_extension {
            let extensions: Vec<String> = group.entries.iter().map(|entry| entry.extension.to_string()).collect();
            out.push_str(&format!("\t\t\t<key>CFBundleTypeExtensions</key>\n\t\t\t{}\n", strings("\t\t\t", &extensions)));
        }
        out.push_str("\t\t</dict>\n");
    }
    out.push_str("\t</array>\n");
    out
}

fn type_declaration(uti: &str, description: &str, conforms_to: &[&str], extension: &str, mime: &[&str]) -> String {
    let mut out = String::from("\t\t<dict>\n");
    out.push_str(&format!("\t\t\t<key>UTTypeIdentifier</key><string>{uti}</string>\n\t\t\t<key>UTTypeDescription</key><string>{}</string>\n", xml(description)));
    let conforms: String = conforms_to.iter().map(|c| format!("<string>{c}</string>")).collect();
    out.push_str(&format!("\t\t\t<key>UTTypeConformsTo</key><array>{conforms}</array>\n"));
    out.push_str("\t\t\t<key>UTTypeTagSpecification</key>\n\t\t\t<dict>\n");
    out.push_str(&format!("\t\t\t\t<key>public.filename-extension</key><array><string>{extension}</string></array>\n"));
    if !mime.is_empty() {
        out.push_str(&format!("\t\t\t\t<key>public.mime-type</key>\n\t\t\t\t<array>{}</array>\n", mime.iter().map(|m| format!("<string>{m}</string>")).collect::<String>()));
    }
    out.push_str("\t\t\t</dict>\n\t\t</dict>\n");
    out
}

/// macOS: the types the app owns (`UTExportedTypeDeclarations`).
fn exported_declarations() -> String {
    let mut out = String::from("\t<key>UTExportedTypeDeclarations</key>\n\t<array>\n");
    for t in OWN_TYPES {
        out.push_str(&type_declaration(&own_uti(t.extension), t.description, t.conforms_to, t.extension, t.mime));
    }
    out.push_str("\t</array>\n");
    out
}

/// iOS: the same types imported, and one for each extension that has no type of the system and none of the app's own (hwp, jtd, vsdx...), conforming to `public.data`.
fn imported_declarations() -> String {
    let mut out = String::from("\t<key>UTImportedTypeDeclarations</key>\n\t<array>\n");
    for t in OWN_TYPES {
        out.push_str(&type_declaration(&own_uti(t.extension), t.description, t.conforms_to, t.extension, t.mime));
    }
    for group in GROUPS.iter().filter(|group| ios_supports(group)) {
        for entry in group.entries {
            if entry.uti.is_none() {
                out.push_str(&type_declaration(&imported_uti(entry.extension), &format!("{} (.{})", group.name, entry.extension), &["public.data", "public.content"], entry.extension, linux_mimes(entry.extension)));
            } else if entry.extension == "xdw" {
                out.push_str(&type_declaration("dev.sorane.docs.xdw", group.name, &["public.data", "public.content"], "xdw", linux_mimes("xdw")));
            }
        }
    }
    out.push_str("\t</array>\n");
    out
}

/// The macOS app's `CFBundleDocumentTypes` and `UTExportedTypeDeclarations`, as the lines of the plist's top-level dictionary.
pub fn macos_fragment() -> String {
    format!("{}{}", document_types(true), exported_declarations())
}

/// The iOS app's `CFBundleDocumentTypes` and `UTImportedTypeDeclarations`.
pub fn ios_fragment() -> String {
    format!("{}{}", document_types(false), imported_declarations())
}

/// The marks between which `apps/ios/Info.plist` holds [`ios_fragment`].
pub const IOS_BEGIN: &str = "<!-- begin generated: ibis-document-types ios (crates/ibis-formats/src/document_types.rs; do not edit by hand) -->";
pub const IOS_END: &str = "<!-- end generated -->";

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// Every extension the app opens is declared, once; nothing is declared that the app does not open.
    #[test]
    fn dt1_every_openable_extension_is_in_exactly_one_group() {
        for ext in Kind::OPENABLE_EXTENSIONS {
            let n = GROUPS.iter().flat_map(|g| g.entries).filter(|entry| entry.extension == *ext).count();
            assert_eq!(n, 1, "{ext} is in {n} groups");
        }
        for group in GROUPS {
            for entry in group.entries {
                assert!(Kind::OPENABLE_EXTENSIONS.contains(&entry.extension), "{} is declared but not openable", entry.extension);
                assert!(Kind::from_extension(entry.extension).is_some(), "{}: Kind::from_extension does not know it", entry.extension);
            }
        }
    }

    /// What `from_extension` reads is what the file dialog offers (the one list).
    #[test]
    fn dt2_the_list_is_what_from_extension_knows() {
        for ext in Kind::OPENABLE_EXTENSIONS {
            assert!(Kind::from_extension(ext).is_some(), "{ext}");
        }
        for ext in ["odt", "ott", "md", "markdown", "xbd", "hwp", "hwpx", "epub", "jtd", "oas", "oa2", "vsdx", "ofd"] {
            assert!(Kind::OPENABLE_EXTENSIONS.contains(&ext), "{ext}");
        }
    }

    /// The editable kinds are Editors, the fixed layout ones are Viewers, and nobody asks for more than `Alternate` (the default of a type is never taken).
    #[test]
    fn dt3_roles_and_the_rank() {
        for group in GROUPS {
            for entry in group.entries {
                let editable = matches!(entry.extension,
                    "docx" | "docm" | "dotx" | "dotm" | "doc" | "dot" | "odt" | "ott" | "md" | "markdown"
                    | "xlsx" | "xlsm" | "xlsb" | "xls" | "xltx" | "xltm" | "xlk" | "ods" | "ots" | "csv" | "tsv" | "tab"
                    | "pptx" | "pptm" | "ppsx" | "ppsm" | "potx" | "potm" | "ppt" | "pps" | "pot" | "odp" | "otp");
                assert_eq!(group.role == Role::Editor, editable, "{}", entry.extension);
            }
        }
        for (fragment, count) in [(macos_fragment(), GROUPS.len()), (ios_fragment(), GROUPS.iter().filter(|g| ios_supports(g)).count())] {
            assert_eq!(fragment.matches("<key>LSHandlerRank</key><string>Alternate</string>").count(), count);
            assert!(!fragment.contains("Owner") && !fragment.contains("<string>Default</string>"));
        }
    }

    /// The macOS fragment names every extension; the iOS one names every extension through a type that is declared.
    #[test]
    fn dt4_the_fragments_declare_every_extension() {
        let mac = macos_fragment();
        let ios = ios_fragment();
        for ext in Kind::OPENABLE_EXTENSIONS {
            assert!(mac.contains(&format!("<string>{ext}</string>")), "macOS: {ext}");
            let entry = GROUPS.iter().flat_map(|g| g.entries).find(|entry| entry.extension == *ext).unwrap();
            if *ext == "gpkg" {
                assert!(!ios.contains("gpkg"));
                continue;
            }
            let uti = entry.uti.map(str::to_string).unwrap_or_else(|| imported_uti(ext));
            assert!(ios.contains(&format!("<string>{uti}</string>")), "iOS: {ext} ({uti}) is not in a document type");
            if uti.starts_with("jp.ne.ibis.ibisOffice.") || uti.starts_with("dev.sorane.docs.") {
                assert!(ios.contains(&format!("<key>UTTypeIdentifier</key><string>{uti}</string>")), "iOS: {uti} is not declared");
            }
        }
        for t in OWN_TYPES {
            assert!(mac.contains(&format!("<key>UTTypeIdentifier</key><string>{}</string>", own_uti(t.extension))), "macOS exports {}", t.extension);
        }
        for uti in ["dev.sorane.docs.xdw", "dev.sorane.docs.ifc"] {
            assert_eq!(ios.matches(&format!("<string>{uti}</string>")).count(), 2, "{uti} declared and referenced");
        }
    }

    /// `apps/ios/Info.plist` holds exactly what the generator prints, between its marks.
    #[test]
    fn dt5_the_ios_plist_is_the_generated_one() {
        let plist = std::fs::read_to_string(root().join("apps/ios/Info.plist")).unwrap();
        let begin = plist.find(IOS_BEGIN).expect("begin mark");
        let end = plist.find(IOS_END).expect("end mark");
        let held = &plist[begin + IOS_BEGIN.len()..end];
        assert_eq!(held.trim(), ios_fragment().trim(), "regenerate: cargo run -p ibis-formats --bin ibis-document-types -- ios");
        assert_eq!(plist.matches("CFBundleDocumentTypes").count(), 1, "no hand-written document types beside the generated ones");
    }

    /// The bundle script takes the macOS plist's types from the generator, not from a hand-written list.
    #[test]
    fn dt6_the_macos_bundle_uses_the_generator() {
        let script = std::fs::read_to_string(root().join("scripts/bundle-macos.sh")).unwrap();
        assert!(script.contains("ibis-document-types") && script.contains("macos"));
        assert!(!script.contains("<key>CFBundleDocumentTypes</key>") && !script.contains("<key>UTExportedTypeDeclarations</key>"), "types typed by hand in the bundle script");
    }

    /// Every Quick Look type must be a document type in the corresponding
    /// app. Verify the actual QLSupportedContentTypes array, including UTIs
    /// from other vendors, and the declarations of our own types.
    #[test]
    fn dt7_the_quick_look_types_are_declared() {
        for (platform, types) in [("macos", document_types(true)), ("ios", document_types(false))] {
            for filename in ["Info.plist", "Info-thumbnail.plist"] {
                let plist = format!("apps/{platform}/quicklook/{filename}");
                let text = std::fs::read_to_string(root().join(&plist)).unwrap();
                let doc = roxmltree::Document::parse_with_options(&text, roxmltree::ParsingOptions {
                    allow_dtd: true, ..Default::default()
                }).unwrap();
                let array = doc.descendants()
                    .find(|n| n.has_tag_name("key") && n.text() == Some("QLSupportedContentTypes"))
                    .and_then(|n| n.next_sibling_element())
                    .filter(|n| n.has_tag_name("array"))
                    .expect("Quick Look content types");
                let mut seen = std::collections::HashSet::new();
                for node in array.children().filter(|n| n.is_element()) {
                    assert!(node.has_tag_name("string"));
                    let value = node.text().unwrap();
                    assert!(seen.insert(value), "{plist}: duplicate {value}");
                    assert!(types.contains(&format!("<string>{value}</string>")), "{plist}: {value} is not a document type");
                    if let Some(ext) = value.strip_prefix("jp.ne.ibis.ibisOffice.") {
                        assert!(OWN_TYPES.iter().any(|t| t.extension == ext), "{plist}: {value} is not declared by the app");
                    }
                }
                assert!(!seen.is_empty(), "{plist}: empty content types");
            }
        }
    }

    /// The text of a declaration reads as the plists of the repository do (a well formed dictionary).
    #[test]
    fn dt8_the_fragments_are_balanced() {
        for fragment in [macos_fragment(), ios_fragment()] {
            for tag in ["dict", "array"] {
                assert_eq!(fragment.matches(&format!("<{tag}>")).count(), fragment.matches(&format!("</{tag}>")).count(), "{tag}");
            }
        }
    }

    /// K0185: one list for every OS: the Linux launcher's `MimeType` and the shared-MIME file are what the generators print, the Windows "Open with" kinds list exactly the generated
    /// extensions, the settings page's table (`FORMATS`, Windows and Linux) lists every openable extension and nothing else but rtf and txt, and every openable extension has a MIME type.
    #[test]
    fn dt9_every_os_gets_the_same_list() {
        let read = |p: &str| std::fs::read_to_string(root().join(p)).unwrap_or_else(|e| panic!("{p}: {e}"));
        for ext in Kind::OPENABLE_EXTENSIONS {
            assert!(!linux_mimes(ext).is_empty(), "{ext}: no MIME type");
        }
        // Linux.
        let desktop = read("crates/ibis-office-app/linux/ibisoffice.desktop");
        assert_eq!(desktop.lines().find(|l| l.starts_with("MimeType=")).unwrap(), linux_desktop_mime_line(), "regenerate: ibis-document-types linux-desktop-mime");
        assert_eq!(read("crates/ibis-office-app/linux/jp.ne.ibis.ibisOffice.mime.xml"), linux_mime_xml(), "regenerate: ibis-document-types linux-mime-xml");
        assert!(read("scripts/bundle-linux.sh").contains("jp.ne.ibis.ibisOffice.mime.xml"), "the AppImage ships the MIME file");
        assert!(read("scripts/bundle-flatpak.sh").contains("jp.ne.ibis.ibisOffice.mime.xml"), "the Flatpak stages the MIME file");
        assert!(read("crates/ibis-office-app/linux/dev.sorane.Docs.yml").contains("staged/share/mime/packages/dev.sorane.Docs.xml /app/share/mime/packages/dev.sorane.Docs.xml"), "the Flatpak installs the MIME file");
        // Windows: every openable extension is in one kind (open_with.rs and the shell extension's registration ask `windows_kind`; dt10 says they keep no list of their own).
        let seen: Vec<String> = windows_kinds().into_iter().flat_map(|(_, e)| e).collect();
        for ext in Kind::OPENABLE_EXTENSIONS {
            assert_eq!(seen.iter().filter(|e| **e == format!(".{ext}")).count(), 1, "{ext} is in one Windows kind");
            assert!(windows_kind(ext).is_some(), "{ext}");
        }
        // The settings page's table (Windows and Linux).
        let page = read("crates/ibis-office-shell/src/settings_associations.rs");
        assert!(page.contains("pub use ibis_formats::document_types::FORMATS;"));
        let mut rows = std::collections::HashSet::new();
        let mut extensions = std::collections::HashSet::new();
        for &(key, exts) in FORMATS {
            assert!(rows.insert(key.trim_start_matches("settings.assoc.")), "duplicate settings row {key}");
            for ext in exts {
                assert!(extensions.insert(*ext), "duplicate association {ext}");
                assert!(Kind::OPENABLE_EXTENSIONS.contains(ext) || ALSO_CONVERTED.contains(ext), "unexpected association {ext}");
            }
        }
        for ext in Kind::OPENABLE_EXTENSIONS.iter().chain(ALSO_CONVERTED) {
            assert!(extensions.contains(ext), "{ext} is not in the settings page's table");
        }
    }

    /// K0185 (the commander's decision of 2026-12-06): Windows' program IDs and the formats the thumbnail handler draws come from this module only. Before, the shell extension had a
    /// match of its own (`progid_of`: .xlsb, .xlk and .tab were documents, .hwp, .pdf and .vsdx were not viewers) and a list of its own (`KNOWN`: no .hwp, .jtd, .vsdx, .xlsb, .doc,
    /// .xls, .ppt), and the app's start had a table of its own (`open_with.rs` `KINDS`).
    #[test]
    fn dt10_windows_keeps_no_list_of_its_own() {
        let read = |p: &str| std::fs::read_to_string(root().join(p)).unwrap_or_else(|e| panic!("{p}: {e}"));
        for (file, own) in [
            ("crates/ibis-office-shellext/src/register.rs", ["\"xlsx\" |", "\"pptx\" |", "\"docx\" |"]),
            ("crates/ibis-office-shellext/src/render.rs", ["pub const KNOWN", "\"hwp\", ", "\"xlsb\", "]),
            ("crates/ibis-office-shellext/src/com.rs", ["KNOWN", "\"docx\", \"", "\"xlsx\", \""]),
            ("crates/ibis-office-app/src/open_with.rs", ["const KINDS", "\".docx\"", "\".xlsx\""]),
        ] {
            let text = read(file);
            let text = text.split("#[cfg(test)]").next().unwrap();
            for needle in own {
                assert!(!text.contains(needle), "{file} keeps a list of its own ({needle})");
            }
        }
        // Every extension of the table draws or not by the one rule, and the viewers are viewers.
        for ext in ["hwp", "hwpx", "jtd", "jtt", "jttc", "oas", "oa2", "vsdx", "xlsb", "xlk", "doc", "xls", "ppt", "pdf", "xps", "ofd", "xdw", "xbd", "rtf", "txt"] {
            assert!(drawn_extensions().contains(&ext), "{ext} is drawn");
        }
        for (ext, progid) in [("xlsb", "ibisOffice.Spreadsheet"), ("xlk", "ibisOffice.Spreadsheet"), ("tab", "ibisOffice.Spreadsheet"), ("hwp", "ibisOffice.Viewer"), ("pdf", "ibisOffice.Viewer"), ("vsdx", "ibisOffice.Viewer"), ("md", "ibisOffice.Document"), ("rtf", "ibisOffice.Document")] {
            assert_eq!(windows_kind(ext).map(|k| k.progid), Some(progid), "{ext}");
        }
    }
}

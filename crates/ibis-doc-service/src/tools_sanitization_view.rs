// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use pdf_writer::{Content, Filter, Name, Pdf, Rect, Ref};

use crate::ToolError;

pub(crate) const POLICY_VERSION: &str = "sorane-docs-view-pdf-macos-v1";
const DPI: u32 = 144;
const MAX_SIDE: usize = 2400;
const MAX_PAGES: usize = 64;
const MAX_RASTER_BYTES: usize = 96 * 1024 * 1024;
const MAX_INFO_BYTES: usize = 1024 * 1024;
const TIME_LIMIT: Duration = Duration::from_secs(30);

// Source bytes are passed on stdin as a private intermediate file. The wrapper
// supplies the two paths as profile parameters, never as profile source.
const SANDBOX: &str = r#"
(version 1)
(deny default)
(allow process-exec (literal (param "PROGRAM")))
(allow file-read-metadata sysctl-read)
(allow file-read-data (literal (param "INPUT")))
(allow file-read-data file-write* (subpath (param "FONT_CACHE")))
(allow file-write-data (literal (param "OUTPUT")) (literal (param "DIAGNOSTIC")) (literal "/dev/null"))
(allow file-read-data file-write* (subpath (param "FONT_CACHE")))
(allow file-read-data file-map-executable
    (literal "/") (literal "/dev/null")
    (subpath "/System/Library") (subpath "/System/Cryptexes/OS")
    (subpath "/System/Volumes/Preboot/Cryptexes/OS")
    (subpath "/usr/lib") (subpath "/usr/share") (subpath "/Library/Fonts")
    (subpath "/opt/homebrew/Cellar") (subpath "/opt/homebrew/opt")
    (subpath "/opt/homebrew/lib") (subpath "/opt/homebrew/etc/fonts")
    (subpath "/opt/homebrew/var/cache/fontconfig")
    (subpath "/opt/homebrew/share/fontconfig") (subpath "/opt/homebrew/share/poppler") (subpath "/opt/homebrew/share/fonts")
    (subpath "/usr/local/Cellar") (subpath "/usr/local/opt")
    (subpath "/usr/local/lib") (subpath "/usr/local/etc/fonts")
    (subpath "/usr/local/var/cache/fontconfig")
    (subpath "/usr/local/share/fontconfig") (subpath "/usr/local/share/poppler") (subpath "/usr/local/share/fonts"))
"#;

#[derive(serde::Serialize)]
pub(crate) struct ViewChanges {
    pub rasterized_pages: usize,
    pub dpi: u32,
}

pub(crate) fn rasterize_pdf(bytes: &[u8]) -> Result<(Vec<u8>, ViewChanges), ToolError> {
    if !bytes.starts_with(b"%PDF-") {
        return Err(ToolError::invalid("A PDF document is required"));
    }
    let [pdfinfo, pdftoppm] = poppler().ok_or_else(|| {
        ToolError::new(
            "renderer_unavailable",
            "The viewing profile requires Homebrew Poppler and the macOS sandbox",
        )
    })?;
    let mut input = tempfile::NamedTempFile::new().map_err(io_error)?;
    input.write_all(bytes).map_err(io_error)?;

    let mut info = String::new();
    run(&pdfinfo, &["-"], &input, MAX_INFO_BYTES)?
        .take(MAX_INFO_BYTES as u64)
        .read_to_string(&mut info)
        .map_err(io_error)?;
    let pages = page_count(&info)?;

    let dpi = DPI.to_string();
    // One extra pixel distinguishes a clipped rendering from an admitted page.
    let crop_limit = (MAX_SIDE + 1).to_string();
    let last_page = pages.to_string();
    let args = [
        "-cropbox",
        "-r",
        &dpi,
        "-W",
        &crop_limit,
        "-H",
        &crop_limit,
        "-f",
        "1",
        "-l",
        &last_page,
        "-",
    ];
    let rendered = run(&pdftoppm, &args, &input, MAX_RASTER_BYTES)?;
    let copy = image_pdf(BufReader::new(rendered), pages)?;
    Ok((
        copy,
        ViewChanges {
            rasterized_pages: pages,
            dpi: DPI,
        },
    ))
}

fn poppler() -> Option<[PathBuf; 2]> {
    if !Path::new("/usr/bin/sandbox-exec").is_file() {
        return None;
    }
    for prefix in ["/opt/homebrew", "/usr/local"] {
        let base = Path::new(prefix);
        let cellar = base.join("Cellar/poppler");
        let programs =
            ["pdfinfo", "pdftoppm"].map(|name| base.join("bin").join(name).canonicalize().ok());
        if let [Some(info), Some(render)] = programs
            && [&info, &render]
                .into_iter()
                .all(|path| path.starts_with(&cellar) && path.is_file())
        {
            return Some([info, render]);
        }
    }
    None
}

fn run(
    program: &Path,
    args: &[&str],
    input: &tempfile::NamedTempFile,
    output_limit: usize,
) -> Result<File, ToolError> {
    let output = tempfile::NamedTempFile::new().map_err(io_error)?;
    let diagnostic = tempfile::NamedTempFile::new().map_err(io_error)?;
    // Fontconfig may have no usable system cache for fallback fonts. Keep its
    // writes inside a fresh directory owned by this conversion.
    let font_cache = tempfile::tempdir().map_err(io_error)?;
    let font_cache_path = font_cache.path().canonicalize().map_err(io_error)?;
    let input_path = input.path().canonicalize().map_err(io_error)?;
    let output_path = output.path().canonicalize().map_err(io_error)?;
    let diagnostic_path = diagnostic.path().canonicalize().map_err(io_error)?;
    // Fresh runners may have no system font cache. Keep any cache writes in
    // this invocation's private directory and continue treating stderr as an error.
    let font_cache = tempfile::tempdir().map_err(io_error)?;
    let font_cache_path = font_cache.path().canonicalize().map_err(io_error)?;
    let mut command = Command::new("/usr/bin/sandbox-exec");
    for (key, path) in [
        ("PROGRAM", program),
        ("INPUT", &input_path),
        ("OUTPUT", &output_path),
        ("DIAGNOSTIC", &diagnostic_path),
        ("FONT_CACHE", &font_cache_path),
        ("FONT_CACHE", &font_cache_path),
    ] {
        let mut parameter = std::ffi::OsString::from(format!("{key}="));
        parameter.push(path);
        command.arg("-D").arg(parameter);
    }
    command
        .args(["-p", SANDBOX])
        .arg(program)
        .args(args)
        .current_dir("/")
        .env_clear()
        .env("LC_ALL", "C")
        .env("HOME", "/nonexistent")
        .env("XDG_CACHE_HOME", &font_cache_path)
        .env("XDG_CACHE_HOME", &font_cache_path)
        .stdin(Stdio::from(input.reopen().map_err(io_error)?))
        .stdout(Stdio::from(output.reopen().map_err(io_error)?))
        .stderr(Stdio::from(diagnostic.reopen().map_err(io_error)?));
    // SAFETY: These calls only set this child's resource limits. No allocation,
    // locks or other parent state is accessed after fork.
    unsafe {
        command.pre_exec(move || {
            for (resource, limit) in [
                (libc::RLIMIT_FSIZE, output_limit as libc::rlim_t),
                (libc::RLIMIT_CPU, TIME_LIMIT.as_secs() as libc::rlim_t),
                (libc::RLIMIT_CORE, 0),
            ] {
                if libc::setrlimit(
                    resource,
                    &libc::rlimit {
                        rlim_cur: limit,
                        rlim_max: limit,
                    },
                ) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let mut child = command.spawn().map_err(io_error)?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < TIME_LIMIT => {
                std::thread::sleep(Duration::from_millis(20))
            }
            outcome => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(match outcome {
                    Err(error) => io_error(error),
                    _ => failed("The sandboxed renderer exceeded its time limit"),
                });
            }
        }
    };
    let mut errors = Vec::new();
    diagnostic
        .reopen()
        .map_err(io_error)?
        .take(4096)
        .read_to_end(&mut errors)
        .map_err(io_error)?;
    if !status.success()
        && errors
            .split(|&byte| byte == b'\n')
            .any(|line| line == b"Command Line Error: Incorrect password")
    {
        return Err(ToolError::new(
            "needs_password",
            "Unlock the PDF locally first",
        ));
    }
    if !status.success() || !errors.is_empty() {
        return Err(failed(
            "The sandboxed renderer could not process the entire PDF cleanly",
        ));
    }
    let mut file = output.reopen().map_err(io_error)?;
    if file.metadata().map_err(io_error)?.len() >= output_limit as u64 {
        return Err(failed("Renderer output exceeds its byte limit"));
    }
    file.rewind().map_err(io_error)?;
    Ok(file)
}

fn page_count(info: &str) -> Result<usize, ToolError> {
    let field = |prefix: &str| {
        let mut matches = info.lines().filter_map(|line| line.strip_prefix(prefix));
        let value = matches.next()?;
        matches.next().is_none().then(|| value.trim())
    };
    match field("Encrypted:").and_then(|value| value.split_whitespace().next()) {
        Some("no") => {}
        Some("yes") => {
            return Err(ToolError::new(
                "needs_password",
                "Unlock the PDF locally first",
            ));
        }
        _ => {
            return Err(failed(
                "The renderer did not report a definite encryption status",
            ));
        }
    }
    match field("Pages:").and_then(|value| value.parse::<usize>().ok()) {
        Some(count @ 1..=MAX_PAGES) => Ok(count),
        _ => Err(failed(
            "The PDF has no pages, ambiguous page information, or too many pages",
        )),
    }
}

fn image_pdf(mut source: impl BufRead, pages: usize) -> Result<Vec<u8>, ToolError> {
    let mut pdf = Pdf::new();
    let catalog = Ref::new(1);
    let tree = Ref::new(2);
    let page_ids: Vec<_> = (0..pages)
        .map(|index| Ref::new(3 + index as i32 * 3))
        .collect();
    pdf.catalog(catalog).pages(tree);
    pdf.pages(tree)
        .count(pages as i32)
        .kids(page_ids.iter().copied());

    for id in page_ids {
        let (width, height, rgb) = read_page(&mut source)?;
        let image_name = Name(b"PageImage");
        let width_pt = width as f32 * 72.0 / DPI as f32;
        let height_pt = height as f32 * 72.0 / DPI as f32;
        let mut next = id;
        let page_id = next.bump();
        let image_id = next.bump();
        let contents_id = next.bump();

        let mut page = pdf.page(page_id);
        page.parent(tree)
            .media_box(Rect::new(0.0, 0.0, width_pt, height_pt))
            .contents(contents_id);
        page.resources().x_objects().pair(image_name, image_id);
        drop(page);

        let data = miniz_oxide::deflate::compress_to_vec_zlib(&rgb, 3);
        let mut image = pdf.image_xobject(image_id, &data);
        image
            .width(width as i32)
            .height(height as i32)
            .bits_per_component(8);
        image.color_space().device_rgb();
        image.filter(Filter::FlateDecode);
        drop(image);

        let mut contents = Content::new();
        contents
            .save_state()
            .transform([width_pt, 0.0, 0.0, height_pt, 0.0, 0.0])
            .x_object(image_name)
            .restore_state();
        pdf.stream(contents_id, &contents.finish());
    }
    if !source.fill_buf().map_err(io_error)?.is_empty() {
        return Err(failed("The renderer returned more pages than expected"));
    }
    Ok(pdf.finish())
}

fn read_page(source: &mut impl BufRead) -> Result<(usize, usize, Vec<u8>), ToolError> {
    fn line(source: &mut impl BufRead) -> Result<String, ToolError> {
        let mut bytes = Vec::new();
        source
            .take(64)
            .read_until(b'\n', &mut bytes)
            .map_err(io_error)?;
        if bytes.pop() != Some(b'\n') {
            return Err(failed("The renderer returned an incomplete image header"));
        }
        String::from_utf8(bytes).map_err(io_error)
    }
    if line(source)? != "P6" {
        return Err(failed("The renderer did not return an RGB image"));
    }
    let dimensions = line(source)?;
    let (width, height) = dimensions
        .split_once(' ')
        .ok_or_else(|| failed("Invalid image dimensions"))?;
    let dimension = |value: &str| match value.parse::<usize>() {
        Ok(size @ 1..=MAX_SIDE) => Ok(size),
        _ => Err(failed("The PDF page exceeds the rendering dimension limit")),
    };
    let (width, height) = (dimension(width)?, dimension(height)?);
    if line(source)? != "255" {
        return Err(failed("Unsupported RGB sample depth"));
    }
    let mut rgb = vec![0; width * height * 3];
    source.read_exact(&mut rgb).map_err(io_error)?;
    Ok((width, height, rgb))
}

fn failed(message: &str) -> ToolError {
    ToolError::new("sanitization_error", message)
}

fn io_error(error: impl std::fmt::Display) -> ToolError {
    ToolError::new("sanitization_error", error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_copy_rejects_ambiguous_info_and_invalid_rgb_dimensions() {
        assert_eq!(page_count("Pages: 3\nEncrypted: no\n").unwrap(), 3);
        assert!(page_count("Pages: 1\nPages: 3\nEncrypted: no\n").is_err());
        assert!(page_count("Pages: 65\nEncrypted: no\n").is_err());
        assert_eq!(
            page_count("Pages: 1\nEncrypted: yes\n").unwrap_err().code,
            "needs_password"
        );
        assert!(read_page(&mut &b"P6\n2401 10\n255\n"[..]).is_err());
        assert!(read_page(&mut &b"P6\n1 1\n255\n\xff\x00"[..]).is_err());
        assert!(image_pdf(&b"P6\n1 1\n255\n\xff\x00\x01extra"[..], 1).is_err());
    }

    #[test]
    fn view_copy_sandbox_restricts_reads_to_the_intermediate_input() {
        let mut input = tempfile::NamedTempFile::new().unwrap();
        input.write_all(b"admitted input").unwrap();
        let executable = Path::new("/bin/cat");
        let mut contents = String::new();
        run(executable, &[], &input, 1024)
            .unwrap()
            .read_to_string(&mut contents)
            .unwrap();
        assert_eq!(contents, "admitted input");
        let private = tempfile::NamedTempFile::new().unwrap();
        assert!(
            run(
                executable,
                &[private.path().to_str().unwrap()],
                &input,
                1024
            )
            .is_err()
        );
    }

    fn synthetic_pdf() -> Vec<u8> {
        use pdf_writer::types::{ActionType, AnnotationType};
        use pdf_writer::{Str, TextStr};

        let mut pdf = Pdf::new();
        let root = Ref::new(1);
        let pages = Ref::new(2);
        let first = Ref::new(3);
        let second = Ref::new(4);
        let link = Ref::new(7);
        pdf.catalog(root).pages(pages);
        pdf.pages(pages).count(2).kids([first, second]);
        pdf.document_info(Ref::new(8))
            .title(TextStr("synthetic-source-title"));
        for (id, contents_id, color) in [
            (first, Ref::new(5), [1.0, 0.0, 0.0]),
            (second, Ref::new(6), [0.0, 0.0, 1.0]),
        ] {
            let mut page = pdf.page(id);
            page.parent(pages)
                .media_box(Rect::new(0.0, 0.0, 120.0, 100.0))
                .crop_box(Rect::new(10.0, 10.0, 110.0, 90.0))
                .contents(contents_id);
            if id == first {
                page.annotations([link]);
            } else {
                page.rotate(90);
            }
            drop(page);
            let mut content = Content::new();
            content
                .set_fill_rgb(color[0], color[1], color[2])
                .rect(0.0, 0.0, 120.0, 100.0)
                .fill_nonzero();
            pdf.stream(contents_id, &content.finish());
        }
        let mut annotation = pdf.annotation(link);
        annotation
            .subtype(AnnotationType::Link)
            .rect(Rect::new(20.0, 20.0, 30.0, 30.0));
        annotation
            .action()
            .action_type(ActionType::Uri)
            .uri(Str(b"https://example.invalid/private"));
        drop(annotation);
        pdf.finish()
    }

    #[test]
    #[ignore = "requires Homebrew Poppler and the macOS sandbox"]
    fn view_copy_rasterizes_pages_without_carrying_source_links_or_metadata() {
        use ibis_pdf::{DisplayCmd, PdfContainer};
        use serde_json::json;

        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("original.pdf");
        let output = directory.path().join("copy.pdf");
        let original = synthetic_pdf();
        std::fs::write(&source, &original).unwrap();
        let mut service = crate::Service::new(
            &[directory.path().to_path_buf()],
            false,
            crate::Limits::default(),
        );
        let args = json!({ "path": source, "output_path": output, "level": 3 });
        let report = service.call("doc_sanitize_copy", &args).unwrap();
        let bytes = std::fs::read(&output).unwrap();
        assert_eq!(report["changes"]["rasterized_pages"], 2);
        assert_eq!(report["changes"]["dpi"], DPI);
        assert_eq!(
            report["output_sha256"],
            ibis_formats::form_assist::sha256_hex(&bytes)
        );
        for excluded in [
            b"/Annots".as_slice(),
            b"/URI",
            b"synthetic-source-title",
            b"/Info",
        ] {
            assert!(
                !bytes
                    .windows(excluded.len())
                    .any(|window| window == excluded)
            );
        }

        let mut pdf = PdfContainer::from_bytes(bytes).unwrap();
        let pages = ibis_pdf::scene::collect_pages(&mut pdf).unwrap();
        assert_eq!(pages.len(), 2);
        for (index, (width, height, color)) in [
            (100.0, 80.0, [255, 0, 0, 255]),
            (80.0, 100.0, [0, 0, 255, 255]),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(pages[index].crop_box.width(), width);
            assert_eq!(pages[index].crop_box.height(), height);
            let scene = ibis_pdf::interpret::interpret_page_scene(&mut pdf, index).unwrap();
            assert!(scene.text_index.plain_text().is_empty());
            assert!(scene.display_list.iter().any(|cmd| matches!(cmd,
                DisplayCmd::DrawImage { rgba, .. } if rgba.chunks_exact(4).any(|pixel| pixel == color)
            )));
        }
        assert!(service.call("doc_sanitize_copy", &args).is_err());
        assert_eq!(std::fs::read(&source).unwrap(), original);

        let rejected = directory.path().join("rejected.pdf");
        let locked =
            include_bytes!("../../ibis-pdf/tests/fixtures/encrypted/aes-256-user-password.pdf");
        std::fs::write(&source, locked).unwrap();
        let error = service
            .call(
                "doc_sanitize_copy",
                &json!({
                    "path": source, "output_path": rejected, "level": 3
                }),
            )
            .unwrap_err();
        assert_eq!(error.code, "needs_password", "{error}");
        assert!(!rejected.exists());
    }

    #[test]
    #[ignore = "requires Homebrew Poppler, macOS sandbox, and system fonts"]
    fn view_copy_rasterizes_a_japanese_pdf_with_a_text_layer() {
        use ibis_pdf::{DisplayCmd, PdfContainer};
        let input = include_bytes!("../../ibis-pdf/tests/fixtures/non-embedded-cjk-fonts.pdf");
        let (output, changes) = rasterize_pdf(input).unwrap();
        assert_eq!(changes.rasterized_pages, 1);
        let mut pdf = PdfContainer::from_bytes(output).unwrap();
        let scene = ibis_pdf::interpret::interpret_page_scene(&mut pdf, 0).unwrap();
        assert!(scene.text_index.plain_text().is_empty());
        assert!(scene.display_list.iter().any(|command| matches!(command,
            DisplayCmd::DrawImage { width: 1190, height: 1684, rgba, .. }
                if rgba.chunks_exact(4).any(|pixel| pixel[..3] != [255, 255, 255])
        )));
    }
}

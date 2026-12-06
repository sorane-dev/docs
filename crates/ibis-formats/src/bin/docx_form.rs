// SPDX-License-Identifier: AGPL-3.0-only
use base64::{Engine, engine::general_purpose::STANDARD};
use ibis_formats::{form_data, form_template};
use std::{error::Error, fs, io::Write, path::Path};

fn read_value(path: &Path) -> Result<serde_json::Value, Box<dyn Error>> {
    let yaml = matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("yaml" | "yml")
    );
    Ok(form_template::parse_input(
        &fs::read_to_string(path)?,
        yaml,
    )?)
}

/// The fields of the record longer than their `maxChars`: for an HTML layout only the ones it prints.
fn too_long(command: &str, template: &Path, definition: &serde_json::Value, record: &serde_json::Value) -> Result<Vec<form_template::TooLong>, Box<dyn Error>> {
    Ok(if command.ends_with("-html") {
        form_template::html_too_long_fields(&fs::read_to_string(template)?, definition, record)?
    } else {
        form_template::too_long_fields(definition, record)?
    })
}

/// The filled document; refused (nothing is cut) when a field is longer than its `maxChars`.
fn generate(command: &str, template: &Path, definition: &serde_json::Value, record: &serde_json::Value) -> Result<Vec<u8>, Box<dyn Error>> {
    Ok(if command.ends_with("-html") {
        form_template::fill_html(&fs::read_to_string(template)?, definition, record)?.into_bytes()
    } else if command.ends_with("-md") {
        form_template::fill_markdown(&fs::read(template)?, definition, record)?
    } else {
        form_template::fill(&fs::read(template)?, definition, record)?
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(not(target_family = "wasm"))]
    if let Some(result) = pdf_command(&args) {
        return result;
    }
    match args.as_slice() {
        [command, layout, definition, record, mapping, output]
            if command == "review-html-claims" =>
        {
            let preview = form_template::preview_html_claims(
                &fs::read_to_string(layout)?,
                &read_value(Path::new(definition))?,
                &read_value(Path::new(record))?,
                &read_value(Path::new(mapping))?,
            )?;
            let page = review_html(&preview)?;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(output)?
                .write_all(page.as_bytes())?;
        }
        [command, layout, definition, record, mapping] if command == "preview-html-claims" => {
            let preview = form_template::preview_html_claims(
                &fs::read_to_string(layout)?,
                &read_value(Path::new(definition))?,
                &read_value(Path::new(record))?,
                &read_value(Path::new(mapping))?,
            )?;
            println!("{}", serde_json::to_string_pretty(&preview)?);
        }
        [command, input, output] if command == "export-md" || command == "compile-md" => {
            let source = fs::read(input)?;
            let result = if command == "export-md" {
                ibis_formats::markdown::export_docx_to_markdown(&source)?.into_bytes()
            } else {
                ibis_formats::markdown::import_markdown_to_docx_bytes(&source)?
            };
            fs::OpenOptions::new().write(true).create_new(true).open(output)?.write_all(&result)?;
        }
        [command, template] if command == "inspect" || command == "inspect-md" => {
            let bytes = fs::read(template)?;
            let fields = if command == "inspect-md" {
                form_template::inspect_markdown(&bytes)?
            } else {
                form_template::inspect(&bytes)?
            };
            println!("{}", serde_json::to_string_pretty(&fields)?);
        }
        [command, template, definition, record] if command == "check" || command == "check-html" || command == "check-md" => {
            let command = command.to_str().unwrap_or_default();
            let (definition, record) = (read_value(Path::new(definition))?, read_value(Path::new(record))?);
            let fields = too_long(command, Path::new(template), &definition, &record)?;
            print_too_long(&fields)?;
            if !fields.is_empty() {
                return Err("the record has fields longer than maxChars; it cannot be filled".into());
            }
            // The rest of what a fill checks (the template, its hash and its fields).
            generate(command, Path::new(template), &definition, &record)?;
        }
        [command, template, definition, record, output] if command == "fill" || command == "fill-html" || command == "fill-md" => {
            let command = command.to_str().unwrap_or_default();
            let document = generate(command, Path::new(template), &read_value(Path::new(definition))?, &read_value(Path::new(record))?)?;
            fs::OpenOptions::new().write(true).create_new(true).open(output)?.write_all(&document)?;
        }
        // A definition (JSON) for the template's tagged fields, every one `text`; edit the types by hand.
        [command, template, form_id] if command == "make-definition" => {
            let definition = form_template::make_definition(&fs::read(template)?, &form_id.to_string_lossy())?;
            println!("{}", serde_json::to_string_pretty(&definition)?);
        }
        // The header row of the CSV for this form (a blank sheet to fill in).
        [command, definition] if command == "csv-header" => {
            print!("{}", form_data::records_to_csv(&read_value(Path::new(definition))?, &[])?);
        }
        _ => return Err("usage: docx_form export-md|compile-md INPUT OUTPUT | docx_form inspect|inspect-md TEMPLATE | docx_form check|check-html|check-md TEMPLATE FORM RECORD | docx_form fill|fill-html|fill-md TEMPLATE FORM RECORD OUTPUT | docx_form make-definition TEMPLATE FORM_ID | docx_form csv-header FORM | docx_form preview-html-claims LAYOUT FORM RECORD MAPPING | docx_form review-html-claims LAYOUT FORM RECORD MAPPING OUTPUT | docx_form inspect-pdf|check-pdf|fill-pdf …".into()),
    }
    Ok(())
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn review_html(preview: &serde_json::Value) -> Result<String, Box<dyn Error>> {
    let html = preview["html"].as_str().ok_or("Missing print preview")?;
    let claims = format!("{}\n", serde_json::to_string_pretty(&preview["claims"])?);
    let claim_download = STANDARD.encode(claims.as_bytes());
    let claims = escape_html(&claims);
    let print_preview = escape_html(html);
    Ok(format!(r#"<!doctype html>
<html lang="ja">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; frame-src 'self'">
<title>帳票とクレームの確認</title>
<style>
  body {{ margin: 0; background: #f3f5f4; color: #172821; font: 1rem/1.5 system-ui, sans-serif; }}
  main {{ max-width: 85rem; margin: auto; padding: clamp(1rem, 3vw, 2.5rem); }}
  h1 {{ margin: 0 0 1.5rem; font-size: clamp(1.5rem, 3vw, 2.25rem); }}
  .panels {{ display: grid; grid-template-columns: 3fr 2fr; gap: 1rem; align-items: start; }}
  section, aside {{ min-width: 0; background: white; border: 1px solid #ccd7d1; border-radius: .6rem; padding: 1rem; }}
  aside {{ margin-bottom: 1rem; }}
  h2 {{ margin: 0 0 .8rem; font-size: 1.15rem; }}
  iframe {{ display: block; width: 100%; min-height: 30rem; border: 0; }}
  pre {{ overflow: auto; background: #edf2ef; border-radius: .4rem; padding: 1rem; }}
  a {{ display: inline-block; background: #154d39; color: white; padding: .55rem .9rem; border-radius: .35rem; }}
  a:focus-visible {{ outline: 3px solid #236849; outline-offset: 3px; }}
  @media (max-width: 50rem) {{ .panels {{ grid-template-columns: 1fr; }} }}
</style>
<main>
  <h1>帳票とクレームの確認</h1>
  <div class="panels">
    <section>
      <h2>紙面プレビュー</h2>
      <iframe title="紙面プレビュー" sandbox srcdoc="{print_preview}"></iframe>
    </section>
    <section>
      <h2>クレーム候補</h2>
      <pre tabindex="0">{claims}</pre>
      <a download="claims.json" href="data:application/json;base64,{claim_download}">クレームをJSONで保存</a>
    </section>
  </div>
</main>
</html>
"#))
}

/// `{"tooLong": [{fieldId, chars, maxChars}]}` on standard output (no values, only IDs and counts).
fn print_too_long(fields: &[form_template::TooLong]) -> Result<(), Box<dyn Error>> {
    let fields: Vec<_> = fields
        .iter()
        .map(|item| serde_json::json!({ "fieldId": item.field_id, "chars": item.chars, "maxChars": item.max_chars }))
        .collect();
    println!("{}", serde_json::to_string_pretty(&serde_json::json!({ "tooLong": fields }))?);
    Ok(())
}

#[cfg(not(target_family = "wasm"))]
fn pdf_command(args: &[std::ffi::OsString]) -> Option<Result<(), Box<dyn Error>>> {
    let command = args.first()?.to_str()?;
    if !matches!(command, "inspect-pdf" | "check-pdf" | "fill-pdf") {
        return None;
    }
    Some((|| {
        match (command, &args[1..]) {
            ("inspect-pdf", [template]) => {
                let fields = form_template::pdf::inspect(fs::read(template)?)?;
                println!("{}", serde_json::to_string_pretty(&fields)?);
            }
            ("check-pdf", [template, definition, record, font, validator]) |
            ("fill-pdf", [template, definition, record, font, validator, _]) => {
                let (definition, record) = (read_value(Path::new(definition))?, read_value(Path::new(record))?);
                if command == "check-pdf" {
                    let fields = form_template::too_long_fields(&definition, &record)?;
                    print_too_long(&fields)?;
                    if !fields.is_empty() {
                        return Err("the record has fields longer than maxChars; it cannot be filled".into());
                    }
                }
                let document = form_template::pdf::fill_validated(
                    Path::new(template),
                    &definition,
                    &record,
                    fs::read(font)?,
                    Path::new(validator),
                )?;
                if let Some(output) = args.get(6) {
                    let mut file = tempfile::NamedTempFile::new_in(
                        Path::new(output).parent().filter(|path| !path.as_os_str().is_empty())
                            .unwrap_or_else(|| Path::new(".")),
                    )?;
                    file.write_all(&document)?;
                    file.persist_noclobber(output)?;
                }
            }
            _ => return Err("usage: docx_form inspect-pdf TEMPLATE | docx_form check-pdf TEMPLATE FORM RECORD FONT VERAPDF | docx_form fill-pdf TEMPLATE FORM RECORD FONT VERAPDF OUTPUT".into()),
        }
        Ok(())
    })())
}

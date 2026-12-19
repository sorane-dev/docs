// SPDX-License-Identifier: AGPL-3.0-only

use std::path::PathBuf;

use gpui_kit::*;
use zeroize::Zeroizing;

use crate::card_evidence::{self, passkey};
use crate::card_evidence_cli::{Request, write_new};
use crate::i18n::text;
use crate::structured_code_view::StructuredCodeView;

fn review(request: &Request) -> Result<String, String> {
    request.presentation().validate_number_purpose()?;
    // Keep the complete review visible in the native dialog. Prevent request
    // text from supplying a new line or changing the direction of the labels.
    let safe = |value: &str, maximum: usize| {
        !value.trim().is_empty()
            && value.len() <= maximum
            && !value.chars().any(|ch| {
                ch.is_control()
                    || matches!(ch,
                        '\u{061c}' | '\u{200e}' | '\u{200f}'
                        | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                    )
            })
    };
    let purpose = request
        .claims
        .contains("my_number")
        .then(|| request.number_purpose.as_deref().unwrap_or("").trim());
    let endpoint = url::Url::parse(&request.response_uri)
        .ok()
        .filter(|url| {
            url.scheme() == "https"
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
        })
        .ok_or_else(|| text("card-presentation.invalid").to_string())?;
    let claims = request
        .claims
        .iter()
        .map(|claim| format!("{claim:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    if !safe(&request.response_uri, 300)
        || !safe(endpoint.as_str(), 300)
        || !safe(&request.client_id, 200)
        || request.claims.iter().any(|value| !safe(value, 100))
        || !safe(&claims, 500)
        || purpose.is_some_and(|value| !safe(value, 200))
    {
        return Err(text("card-presentation.invalid").to_string());
    }
    let mut message = format!(
        "{}  {}\n{}  {}\n\n{}\n{}\n{}",
        text("card-presentation.verifier"),
        request.client_id,
        text("card-presentation.endpoint"),
        endpoint,
        text("card-presentation.claims"),
        claims,
        text("card-presentation.metadata"),
    );
    if let Some(purpose) = purpose {
        message.push_str(&format!(
            "\n\n{}\n{purpose}",
            text("card-presentation.number")
        ));
    }
    message.push_str(&format!(
        "\n\n{}  {}\n{}",
        text("card-presentation.format"),
        request.format_name(),
        text("card-presentation.cleartext-output"),
    ));
    Ok(message)
}

pub(crate) fn export(
    evidence_path: PathBuf,
    expected_digest: [u8; 32],
    window: &mut Window,
    cx: &mut Context<StructuredCodeView>,
) {
    let selected_request = ibis_office_base::scenario_prompt::prompt_for_paths(cx, PathPromptOptions {
        files: true,
        directories: false,
        filters: crate::open_filters::extensions_filters(
            "file.open-filter.subset.json",
            &[ibis_formats::document_types::EXT_JSON],
        ),
        multiple: false,
        prompt: Some(text("card-presentation.request").into()),
    });
    cx.spawn_in(window, async move |view, cx| {
        let outcome = async {
            let Some(request_path) = selected_request
                .await
                .map_err(|_| "Could not select the presentation request")?
                .map_err(|error| error.to_string())?
                .and_then(|paths| paths.into_iter().next())
            else {
                return Ok::<_, String>(None);
            };
            let mut filename = PathBuf::from(request_path.file_stem().unwrap_or_default());
            if filename.as_os_str().is_empty() {
                filename = "identity".into();
            }
            filename.add_extension("vp.json");
            let (request, message, bytes, binding) = cx
                .background_executor()
                .spawn(async move {
                    let request = Request::load(&request_path)?;
                    request.validate_sensitive_recipient()?;
                    let message = review(&request)?;
                    let bytes = crate::read_file::read_card_evidence_bytes(&evidence_path)?;
                    if card_evidence::passkey_digest(&bytes) != expected_digest {
                        return Err(text("card-scan.changed").to_string());
                    }
                    let binding = passkey::binding(&bytes)?;
                    Ok::<_, String>((request, message, bytes, binding))
                })
                .await?;
            let buttons = [
                PromptButton::ok(text("card-presentation.save")),
                PromptButton::cancel(text("_shell.cancel")),
            ];
            let Ok(confirmation) = view.update_in(cx, |_, window, cx| {
                #[cfg(feature = "scenarios")]
                if let Some(reply) = crate::scenario::native_card_evidence::review_presentation(
                    &message, &buttons,
                ) {
                    return reply;
                }
                window.prompt(
                    PromptLevel::Warning,
                    &text("card-presentation.confirm"),
                    Some(&message),
                    &buttons,
                    cx,
                )
            }) else {
                return Ok(None);
            };
            if confirmation.await.ok() != Some(0) {
                return Ok(None);
            }
            let selected_folder = view
                .update_in(cx, |_, _, cx| {
                    ibis_office_base::scenario_prompt::prompt_for_paths(cx, PathPromptOptions {
                        files: false,
                        directories: true,
                        filters: Vec::new(),
                        multiple: false,
                        prompt: Some(text("card-presentation.folder").into()),
                    })
                })
                .map_err(|error| error.to_string())?;
            let Some(folder) = selected_folder
                .await
                .map_err(|_| "Could not select the VP destination folder")?
                .map_err(|error| error.to_string())?
                .and_then(|paths| paths.into_iter().next())
            else {
                return Ok(None);
            };
            let output = folder.join(filename);
            if view.update(cx, |_, _| ()).is_err() {
                return Ok(None);
            }
            let key = passkey::mac::unlock(&binding).await?;
            if view.update(cx, |_, _| ()).is_err() {
                return Ok(None);
            }
            cx.background_executor()
                .spawn(async move {
                    request.validate_sensitive_recipient()?;
                    let vp = Zeroizing::new(card_evidence::present_with_passkey(
                        &bytes,
                        &binding,
                        &key,
                        &request.presentation(),
                    )?);
                    write_new(&output, vp.as_bytes())?;
                    Ok(Some(output))
                })
                .await
        }
        .await;
        let _ = view.update_in(cx, |view, window, cx| {
            view.finish_card_presentation(cx);
            let (level, title, message) = match outcome {
                Ok(Some(path)) => (
                    PromptLevel::Info,
                    text("card-presentation.saved"),
                    path.to_string_lossy().into_owned(),
                ),
                Ok(None) => return,
                Err(error) => (
                    PromptLevel::Warning,
                    text("card-presentation.failed"),
                    error,
                ),
            };
            let _ = window.prompt(level, &title, Some(&message), &[PromptButton::ok("OK")], cx);
        });
    })
    .detach();
}

pub(crate) fn export_cose_mdoc(
    evidence_path: PathBuf,
    window: &mut Window,
    cx: &mut Context<StructuredCodeView>,
) {
    use crate::cose_mdoc_store::{
        DEFAULT_STORAGE_KEY_ALIAS, HardwareDeviceKey, load_hardware_storage_key,
    };

    let selected_request = ibis_office_base::scenario_prompt::prompt_for_paths(cx, PathPromptOptions {
        files: true,
        directories: false,
        filters: crate::open_filters::extensions_filters(
            "file.open-filter.subset.json",
            &[ibis_formats::document_types::EXT_JSON],
        ),
        multiple: false,
        prompt: Some(text("card-presentation.request").into()),
    });
    cx.spawn_in(window, async move |view, cx| {
        let outcome = async {
            let Some(request_path) = selected_request
                .await
                .map_err(|_| "Could not select the presentation request")?
                .map_err(|error| error.to_string())?
                .and_then(|paths| paths.into_iter().next())
            else {
                return Ok::<_, String>(None);
            };
            let mut filename = PathBuf::from(request_path.file_stem().unwrap_or_default());
            if filename.as_os_str().is_empty() {
                filename = "identity".into();
            }
            filename.add_extension("vp.json");
            let (request, message, bytes) = cx
                .background_executor()
                .spawn(async move {
                    let request = Request::load(&request_path)?;
                    request.validate_sensitive_recipient()?;
                    let message = review(&request)?;
                    let bytes = crate::read_file::read_card_evidence_bytes(&evidence_path)?;
                    Ok::<_, String>((request, message, bytes))
                })
                .await?;
            let buttons = [
                PromptButton::ok(text("card-presentation.save")),
                PromptButton::cancel(text("_shell.cancel")),
            ];
            let Ok(confirmation) = view.update_in(cx, |_, window, cx| {
                window.prompt(
                    PromptLevel::Warning,
                    &text("card-presentation.confirm"),
                    Some(&message),
                    &buttons,
                    cx,
                )
            }) else {
                return Ok(None);
            };
            if confirmation.await.ok() != Some(0) {
                return Ok(None);
            }
            let selected_folder = view
                .update_in(cx, |_, _, cx| {
                    ibis_office_base::scenario_prompt::prompt_for_paths(cx, PathPromptOptions {
                        files: false,
                        directories: true,
                        filters: Vec::new(),
                        multiple: false,
                        prompt: Some(text("card-presentation.folder").into()),
                    })
                })
                .map_err(|error| error.to_string())?;
            let Some(folder) = selected_folder
                .await
                .map_err(|_| "Could not select the VP destination folder")?
                .map_err(|error| error.to_string())?
                .and_then(|paths| paths.into_iter().next())
            else {
                return Ok(None);
            };
            let output = folder.join(filename);
            if view.update(cx, |_, _| ()).is_err() {
                return Ok(None);
            }
            cx.background_executor()
                .spawn(async move {
                    request.validate_sensitive_recipient()?;
                    let storage_key = load_hardware_storage_key(DEFAULT_STORAGE_KEY_ALIAS)?;
                    let hw_signer = HardwareDeviceKey::default_device_key();
                    let vp = Zeroizing::new(card_evidence::present_cose_mdoc(
                        &bytes,
                        &storage_key,
                        &request.presentation(),
                        &hw_signer,
                    )?);
                    write_new(&output, vp.as_bytes())?;
                    Ok(Some(output))
                })
                .await
        }
        .await;
        let _ = view.update_in(cx, |view, window, cx| {
            view.finish_card_presentation(cx);
            let (level, title, message) = match outcome {
                Ok(Some(path)) => (
                    PromptLevel::Info,
                    text("card-presentation.saved"),
                    path.to_string_lossy().into_owned(),
                ),
                Ok(None) => return,
                Err(error) => (
                    PromptLevel::Warning,
                    text("card-presentation.failed"),
                    error,
                ),
            };
            let _ = window.prompt(level, &title, Some(&message), &[PromptButton::ok("OK")], cx);
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::review;
    use crate::card_evidence_cli::Request;

    #[test]
    fn card_presentation_review_keeps_recipient_and_number_purpose_visible() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("request.json");
        let mut data = serde_json::json!({
            "format": "mdoc",
            "credential_id": "identity",
            "client_id": "x509_san_dns:verifier.example",
            "nonce": "test-nonce",
            "response_uri": "https://verifier.example/response",
            "claims": ["my_number"],
            "number_purpose": "Synthetic statutory purpose"
        });
        std::fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        let message = review(&Request::load(&path).unwrap()).unwrap();
        for value in [
            "x509_san_dns:verifier.example",
            "https://verifier.example/response",
            "my_number",
            "Synthetic statutory purpose",
        ] {
            assert!(message.contains(value));
        }
        data["client_id"] = serde_json::json!("verifier.example\nhttps://different.example");
        std::fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        assert!(review(&Request::load(&path).unwrap()).is_err());
    }
}

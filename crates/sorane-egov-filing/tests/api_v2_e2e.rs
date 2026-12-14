use std::collections::BTreeMap;
use std::sync::Mutex;

use sorane_egov_filing::{
    DynamicFormSchema, EgovApiConfig, EgovAuthConfig, EgovFilingClient, FormEntry, PackageManifest,
    SignatureMode, build_authorize_url, exchange_authorization_code, fill_skeleton_xml,
    pkce_s256_challenge,
};
use sorane_http::{HttpRequest, HttpResponse, SyncHttpTransport};

struct MockEgovTransport {
    requests: Mutex<Vec<(String, String)>>,
}

impl MockEgovTransport {
    fn new() -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
        }
    }
}

impl SyncHttpTransport for MockEgovTransport {
    fn send(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, String> {
        self.requests
            .lock()
            .unwrap()
            .push((request.method.to_string(), request.url.to_string()));
        let url = request.url;
        let (status, body) = if url.ends_with("/oauth/token") {
            let body_str = request
                .body
                .and_then(|b| std::str::from_utf8(b).ok())
                .unwrap_or("");
            assert!(body_str.contains("code=auth-code-123"));
            assert!(body_str.contains("code_verifier=sorane-egov-pkce-code-verifier-example-1234567890"));
            (
                200,
                br#"{"access_token":"tok-abc","token_type":"Bearer","expires_in":3600}"#.to_vec(),
            )
        } else if url.ends_with("/skeleton") {
            (
                200,
                br#"<?xml version="1.0" encoding="UTF-8"?><FORM><SHIMEI/><JUSHO/></FORM>"#.to_vec(),
            )
        } else if url.contains("/v2/procedures") {
            (
                200,
                r#"{"results":[{"proc_id":"1100000000001","proc_name":"社会保険被保険者資格取得届","ministry_name":"厚生労働省"}]}"#
                    .as_bytes()
                    .to_vec(),
            )
        } else if url.ends_with("/v2/applications") && request.method == "POST" {
            assert!(
                request
                    .headers
                    .iter()
                    .any(|(k, v)| k.eq_ignore_ascii_case("authorization") && *v == "Bearer tok-abc")
            );
            assert!(!request.body.unwrap_or(&[]).is_empty());
            (
                201,
                br#"{"arrive_id":"202612120001","arrive_date":"2026-12-12","status":"accepted"}"#
                    .to_vec(),
            )
        } else if url.ends_with("/v2/applications/202612120001") {
            (
                200,
                r#"{"arrive_id":"202612120001","status":"completed","message":"審査完了"}"#
                    .as_bytes()
                    .to_vec(),
            )
        } else if url.ends_with("/v2/deliveries") {
            (
                200,
                r#"{"results":[{"delivery_id":"deliv-1","title":"公文書通知"}]}"#
                    .as_bytes()
                    .to_vec(),
            )
        } else if url.ends_with("/v2/deliveries/deliv-1/download") {
            (200, b"PK\x03\x04official-doc".to_vec())
        } else {
            (404, b"not found".to_vec())
        };

        Ok(HttpResponse { status, body })
    }
}

#[test]
fn egov_api_v2_pkce_fill_package_submit_status_and_delivery_e2e() {
    let transport = MockEgovTransport::new();
    let auth = EgovAuthConfig {
        authorize_url: "https://auth.example.test/oauth/authorize".into(),
        token_url: "https://auth.example.test/oauth/token".into(),
        client_id: "sorane-docs-client".into(),
        client_secret: None,
        redirect_uri: "https://docs.sorane.dev/callback".into(),
        scope: "openid filing".into(),
    };

    let challenge = pkce_s256_challenge("sorane-egov-pkce-code-verifier-example-1234567890").unwrap();
    let auth_url = build_authorize_url(&auth, "state-1", Some(&challenge));
    assert!(auth_url.contains("code_challenge="));

    let token = exchange_authorization_code(&transport, &auth, "auth-code-123", Some("sorane-egov-pkce-code-verifier-example-1234567890"))
        .unwrap();
    assert_eq!(token.access_token, "tok-abc");

    let client = EgovFilingClient::new(
        &transport,
        EgovApiConfig {
            base_url: "https://docs.sorane.dev/api/egov".into(),
            ..Default::default()
        },
    );

    let procs = client
        .list_procedures(&token.access_token, Some("資格取得"))
        .unwrap();
    assert_eq!(procs.len(), 1);
    assert_eq!(procs[0].proc_id, "1100000000001");

    let skeleton = client
        .fetch_skeleton_xml(&token.access_token, &procs[0].proc_id)
        .unwrap();
    let schema = DynamicFormSchema::from_skeleton_xml(&skeleton).unwrap();
    let mut claims = BTreeMap::new();
    claims.insert("full_name".to_string(), "空音 太郎".to_string());
    claims.insert("address".to_string(), "東京都千代田区1-1-1".to_string());
    let bound = schema.bind_vc_claims(&claims);
    let filled = fill_skeleton_xml(&skeleton, &bound).unwrap();

    let manifest = PackageManifest {
        procedure_id: procs[0].proc_id.clone(),
        procedure_name: procs[0].proc_name.clone(),
        applicant_name: Some("空音 太郎".into()),
        signature_mode: SignatureMode::Standard,
        forms: vec![FormEntry {
            file_name: "form.xml".into(),
            form_id: "FORM01".into(),
            xml_bytes: filled,
        }],
        attachments: Vec::new(),
    };
    let built = manifest.build_package("egov_pkg_01", None).unwrap();

    let receipt = client
        .submit_application_zip(&token.access_token, &built.zip_file_name, &built.zip_bytes)
        .unwrap();
    assert_eq!(receipt.arrive_id, "202612120001");

    let status = client
        .get_application_status(&token.access_token, &receipt.arrive_id)
        .unwrap();
    assert_eq!(status.status, "completed");

    let deliveries = client.list_deliveries(&token.access_token).unwrap();
    assert_eq!(deliveries[0].delivery_id, "deliv-1");
    let official = client
        .download_delivery(&token.access_token, &deliveries[0].delivery_id)
        .unwrap();
    assert!(official.starts_with(b"PK\x03\x04"));
}

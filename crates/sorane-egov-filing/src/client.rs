use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sorane_http::{HttpRequest, SyncHttpTransport, percent_encode_component};

use crate::error::FilingError;

const DEFAULT_TIMEOUT_SECS: u64 = 30;
const DEFAULT_MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const MULTIPART_BOUNDARY: &str = "----SoraneEgovFilingBoundary7MA4YWxkTrZu0gW";

/// OAuth 2.0 / OIDC configuration for e-Gov 電子申請 API v2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgovAuthConfig {
    pub authorize_url: String,
    pub token_url: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub redirect_uri: String,
    pub scope: String,
}

/// OAuth 2.0 token response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    #[serde(default)]
    pub token_type: Option<String>,
    #[serde(default)]
    pub expires_in: Option<u64>,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub id_token: Option<String>,
}

/// API client configuration (supports direct `api.e-gov.go.jp` or Cloudflare Worker proxy base URL).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgovApiConfig {
    pub base_url: String,
    pub timeout_secs: u64,
    pub max_response_bytes: usize,
}

impl Default for EgovApiConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.e-gov.go.jp".to_string(),
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcedureSummary {
    pub proc_id: String,
    pub proc_name: String,
    #[serde(default)]
    pub ministry_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmissionReceipt {
    pub arrive_id: String,
    #[serde(default)]
    pub arrive_date: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplicationStatus {
    pub arrive_id: String,
    pub status: String,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorrectionNotice {
    pub correction_id: String,
    pub title: String,
    #[serde(default)]
    pub due_date: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryItem {
    pub delivery_id: String,
    pub title: String,
    #[serde(default)]
    pub issued_at: Option<String>,
    #[serde(default)]
    pub arrive_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ListEnvelope<T> {
    #[serde(default = "Vec::new")]
    results: Vec<T>,
}

/// Compute PKCE `S256` code challenge from a `code_verifier`.
pub fn pkce_s256_challenge(code_verifier: &str) -> Result<String, FilingError> {
    if code_verifier.len() < 43 || code_verifier.len() > 128 {
        return Err(FilingError::Auth(
            "PKCE code_verifier length must be between 43 and 128 characters".into(),
        ));
    }
    let digest = Sha256::digest(code_verifier.as_bytes());
    Ok(URL_SAFE_NO_PAD.encode(digest))
}

/// Build the OAuth 2.0 / OIDC authorization URL (with optional PKCE `S256` challenge).
pub fn build_authorize_url(
    config: &EgovAuthConfig,
    state: &str,
    code_challenge: Option<&str>,
) -> String {
    let base = config.authorize_url.trim_end_matches('?');
    let mut url = format!(
        "{base}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}",
        percent_encode_component(&config.client_id),
        percent_encode_component(&config.redirect_uri),
        percent_encode_component(&config.scope),
        percent_encode_component(state),
    );
    if let Some(challenge) = code_challenge {
        url.push_str("&code_challenge=");
        url.push_str(&percent_encode_component(challenge));
        url.push_str("&code_challenge_method=S256");
    }
    url
}

/// Exchange an OAuth 2.0 authorization code for access/refresh tokens.
pub fn exchange_authorization_code<T: SyncHttpTransport>(
    transport: &T,
    config: &EgovAuthConfig,
    code: &str,
    code_verifier: Option<&str>,
) -> Result<TokenResponse, FilingError> {
    let mut form = format!(
        "grant_type=authorization_code&code={}&redirect_uri={}&client_id={}",
        percent_encode_component(code),
        percent_encode_component(&config.redirect_uri),
        percent_encode_component(&config.client_id),
    );
    if let Some(secret) = &config.client_secret {
        form.push_str("&client_secret=");
        form.push_str(&percent_encode_component(secret));
    }
    if let Some(verifier) = code_verifier {
        form.push_str("&code_verifier=");
        form.push_str(&percent_encode_component(verifier));
    }
    post_token_form(transport, &config.token_url, form.as_bytes())
}

/// Refresh an OAuth 2.0 access token using a refresh token.
pub fn refresh_access_token<T: SyncHttpTransport>(
    transport: &T,
    config: &EgovAuthConfig,
    refresh_token: &str,
) -> Result<TokenResponse, FilingError> {
    let mut form = format!(
        "grant_type=refresh_token&refresh_token={}&client_id={}",
        percent_encode_component(refresh_token),
        percent_encode_component(&config.client_id),
    );
    if let Some(secret) = &config.client_secret {
        form.push_str("&client_secret=");
        form.push_str(&percent_encode_component(secret));
    }
    post_token_form(transport, &config.token_url, form.as_bytes())
}

fn post_token_form<T: SyncHttpTransport>(
    transport: &T,
    token_url: &str,
    body: &[u8],
) -> Result<TokenResponse, FilingError> {
    let req = HttpRequest {
        method: "POST",
        url: token_url,
        headers: &[
            ("Content-Type", "application/x-www-form-urlencoded"),
            ("Accept", "application/json"),
        ],
        body: Some(body),
        timeout_secs: DEFAULT_TIMEOUT_SECS,
        max_response_bytes: 1024 * 1024,
    };
    let resp = transport.send(&req).map_err(FilingError::Http)?;
    if !(200..300).contains(&resp.status) {
        return Err(FilingError::Api {
            status: resp.status,
            body: String::from_utf8_lossy(&resp.body).into_owned(),
        });
    }
    serde_json::from_slice(&resp.body)
        .map_err(|e| FilingError::Parse(format!("invalid token JSON: {e}")))
}

/// Sans-I/O client for e-Gov 電子申請 API v2.
pub struct EgovFilingClient<'a, T: SyncHttpTransport> {
    transport: &'a T,
    config: EgovApiConfig,
}

impl<'a, T: SyncHttpTransport> EgovFilingClient<'a, T> {
    pub fn new(transport: &'a T, config: EgovApiConfig) -> Self {
        Self { transport, config }
    }

    fn endpoint(&self, path: &str) -> String {
        format!(
            "{}/{}",
            self.config.base_url.trim_end_matches('/'),
            path.trim_start_matches('/')
        )
    }

    fn get_bytes(&self, access_token: &str, path: &str, accept: &str) -> Result<Vec<u8>, FilingError> {
        let url = self.endpoint(path);
        let auth = format!("Bearer {access_token}");
        let req = HttpRequest {
            method: "GET",
            url: &url,
            headers: &[("Authorization", &auth), ("Accept", accept)],
            body: None,
            timeout_secs: self.config.timeout_secs,
            max_response_bytes: self.config.max_response_bytes,
        };
        let resp = self.transport.send(&req).map_err(FilingError::Http)?;
        if !(200..300).contains(&resp.status) {
            return Err(FilingError::Api {
                status: resp.status,
                body: String::from_utf8_lossy(&resp.body).into_owned(),
            });
        }
        Ok(resp.body)
    }

    fn get_json<R: for<'de> Deserialize<'de>>(
        &self,
        access_token: &str,
        path: &str,
    ) -> Result<R, FilingError> {
        let bytes = self.get_bytes(access_token, path, "application/json")?;
        serde_json::from_slice(&bytes)
            .map_err(|e| FilingError::Parse(format!("invalid JSON response from {path}: {e}")))
    }

    /// List available filing procedures, optionally filtered by keyword.
    pub fn list_procedures(
        &self,
        access_token: &str,
        keyword: Option<&str>,
    ) -> Result<Vec<ProcedureSummary>, FilingError> {
        let path = match keyword {
            Some(kw) if !kw.trim().is_empty() => {
                format!(
                    "shinsei/v2/procedures?keyword={}",
                    percent_encode_component(kw.trim())
                )
            }
            _ => "shinsei/v2/procedures".to_string(),
        };
        let env: ListEnvelope<ProcedureSummary> = self.get_json(access_token, &path)?;
        Ok(env.results)
    }

    /// Fetch the blank skeleton XML for a specific procedure ID.
    pub fn fetch_skeleton_xml(
        &self,
        access_token: &str,
        proc_id: &str,
    ) -> Result<Vec<u8>, FilingError> {
        validate_id("proc_id", proc_id)?;
        let path = format!("shinsei/v2/procedures/{}/skeleton", percent_encode_component(proc_id));
        self.get_bytes(access_token, &path, "application/xml")
    }

    /// Fetch prefill profile data for the authenticated applicant.
    pub fn fetch_prefill_data(&self, access_token: &str) -> Result<serde_json::Value, FilingError> {
        self.get_json(access_token, "shinsei/v2/prefill")
    }

    /// Submit a signed ZIP package via `multipart/form-data`.
    pub fn submit_application_zip(
        &self,
        access_token: &str,
        file_name: &str,
        zip_bytes: &[u8],
    ) -> Result<SubmissionReceipt, FilingError> {
        if file_name.trim().is_empty() || file_name.contains(['"', '\r', '\n', '/', '\\']) {
            return Err(FilingError::InvalidInput(format!(
                "invalid submission file_name: {file_name}"
            )));
        }
        let url = self.endpoint("shinsei/v2/applications");
        let auth = format!("Bearer {access_token}");
        let content_type = format!("multipart/form-data; boundary={MULTIPART_BOUNDARY}");

        let mut body = Vec::with_capacity(zip_bytes.len() + 256);
        body.extend_from_slice(
            format!(
                "--{MULTIPART_BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\nContent-Type: application/zip\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(zip_bytes);
        body.extend_from_slice(format!("\r\n--{MULTIPART_BOUNDARY}--\r\n").as_bytes());

        let req = HttpRequest {
            method: "POST",
            url: &url,
            headers: &[
                ("Authorization", &auth),
                ("Content-Type", &content_type),
                ("Accept", "application/json"),
            ],
            body: Some(&body),
            timeout_secs: self.config.timeout_secs,
            max_response_bytes: self.config.max_response_bytes,
        };
        let resp = self.transport.send(&req).map_err(FilingError::Http)?;
        if !(200..300).contains(&resp.status) {
            return Err(FilingError::Api {
                status: resp.status,
                body: String::from_utf8_lossy(&resp.body).into_owned(),
            });
        }
        serde_json::from_slice(&resp.body)
            .map_err(|e| FilingError::Parse(format!("invalid submission receipt JSON: {e}")))
    }

    /// Query processing status for an application (`arrive_id`).
    pub fn get_application_status(
        &self,
        access_token: &str,
        arrive_id: &str,
    ) -> Result<ApplicationStatus, FilingError> {
        validate_id("arrive_id", arrive_id)?;
        let path = format!("shinsei/v2/applications/{}", percent_encode_component(arrive_id));
        self.get_json(access_token, &path)
    }

    /// Retrieve correction notices (補正通知) for an application.
    pub fn get_correction_notices(
        &self,
        access_token: &str,
        arrive_id: &str,
    ) -> Result<Vec<CorrectionNotice>, FilingError> {
        validate_id("arrive_id", arrive_id)?;
        let path = format!(
            "shinsei/v2/applications/{}/corrections",
            percent_encode_component(arrive_id)
        );
        let env: ListEnvelope<CorrectionNotice> = self.get_json(access_token, &path)?;
        Ok(env.results)
    }

    /// Download official documents (公文書) ZIP archive for a completed application.
    pub fn download_official_documents(
        &self,
        access_token: &str,
        arrive_id: &str,
    ) -> Result<Vec<u8>, FilingError> {
        validate_id("arrive_id", arrive_id)?;
        let path = format!(
            "shinsei/v2/applications/{}/official-documents",
            percent_encode_component(arrive_id)
        );
        self.get_bytes(access_token, &path, "application/zip")
    }

    /// List electronic delivery notifications (電子送達一覧).
    pub fn list_deliveries(&self, access_token: &str) -> Result<Vec<DeliveryItem>, FilingError> {
        let env: ListEnvelope<DeliveryItem> = self.get_json(access_token, "shinsei/v2/deliveries")?;
        Ok(env.results)
    }

    /// Download an electronic delivery document ZIP archive.
    pub fn download_delivery(
        &self,
        access_token: &str,
        delivery_id: &str,
    ) -> Result<Vec<u8>, FilingError> {
        validate_id("delivery_id", delivery_id)?;
        let path = format!(
            "shinsei/v2/deliveries/{}/download",
            percent_encode_component(delivery_id)
        );
        self.get_bytes(access_token, &path, "application/zip")
    }
}

fn validate_id(label: &str, value: &str) -> Result<(), FilingError> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.contains(['/', '\\', '?', '#']) {
        return Err(FilingError::InvalidInput(format!("invalid {label}: {value}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sorane_http::HttpResponse;
    use std::cell::RefCell;

    struct RecordedRequest {
        method: String,
        url: String,
        body: Option<Vec<u8>>,
    }

    struct MockTransport {
        responses: RefCell<Vec<Result<HttpResponse, String>>>,
        recorded: RefCell<Vec<RecordedRequest>>,
    }

    impl MockTransport {
        fn with_responses(responses: Vec<Result<HttpResponse, String>>) -> Self {
            Self {
                responses: RefCell::new(responses),
                recorded: RefCell::new(Vec::new()),
            }
        }
    }

    impl SyncHttpTransport for MockTransport {
        fn send(&self, req: &HttpRequest<'_>) -> Result<HttpResponse, String> {
            self.recorded.borrow_mut().push(RecordedRequest {
                method: req.method.to_string(),
                url: req.url.to_string(),
                body: req.body.map(|b| b.to_vec()),
            });
            self.responses.borrow_mut().remove(0)
        }
    }

    #[test]
    fn builds_pkce_authorize_url_and_exchanges_token() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier).expect("valid verifier");
        let auth = EgovAuthConfig {
            authorize_url: "https://auth.e-gov.go.jp/oauth2/authorize".into(),
            token_url: "https://auth.e-gov.go.jp/oauth2/token".into(),
            client_id: "sorane-client".into(),
            client_secret: None,
            redirect_uri: "https://docs.sorane.dev/oauth/callback".into(),
            scope: "openid shinsei".into(),
        };

        let url = build_authorize_url(&auth, "xyz123", Some(&challenge));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("state=xyz123"));

        let transport = MockTransport::with_responses(vec![Ok(HttpResponse {
            status: 200,
            body: br#"{"access_token":"tok_abc","token_type":"Bearer","expires_in":3600,"refresh_token":"ref_123"}"#.to_vec(),
        })]);

        let token = exchange_authorization_code(&transport, &auth, "code_999", Some(verifier))
            .expect("token exchange");
        assert_eq!(token.access_token, "tok_abc");
        assert_eq!(token.refresh_token.as_deref(), Some("ref_123"));
        let recorded = transport.recorded.borrow();
        let body_str = std::str::from_utf8(recorded[0].body.as_deref().unwrap()).unwrap();
        assert!(body_str.contains("grant_type=authorization_code"));
        assert!(body_str.contains("code_verifier="));
    }

    #[test]
    fn submits_zip_and_queries_status_and_deliveries() {
        let transport = MockTransport::with_responses(vec![
            Ok(HttpResponse {
                status: 200,
                body: r#"{"arrive_id":"202612110001","status":"審査中"}"#
                    .as_bytes()
                    .to_vec(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: r#"{"arrive_id":"202612110001","status":"手続終了","message":"公文書が発行されました"}"#
                    .as_bytes()
                    .to_vec(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: b"PK\x03\x04OFFICIAL".to_vec(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: r#"{"results":[{"delivery_id":"DEL-1","title":"決定通知書"}]}"#
                    .as_bytes()
                    .to_vec(),
            }),
        ]);

        let client = EgovFilingClient::new(&transport, EgovApiConfig::default());
        let receipt = client
            .submit_application_zip("tok", "pkg.zip", b"PK\x03\x04DATA")
            .expect("submit");
        assert_eq!(receipt.arrive_id, "202612110001");

        let status = client
            .get_application_status("tok", "202612110001")
            .expect("status");
        assert_eq!(status.status, "手続終了");

        let doc_zip = client
            .download_official_documents("tok", "202612110001")
            .expect("official doc");
        assert!(doc_zip.starts_with(b"PK\x03\x04"));

        let deliveries = client.list_deliveries("tok").expect("deliveries");
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].delivery_id, "DEL-1");

        let recorded = transport.recorded.borrow();
        assert_eq!(recorded[0].method, "POST");
        assert!(recorded[0].url.ends_with("/shinsei/v2/applications"));
        let upload_body = recorded[0].body.as_deref().unwrap();
        assert!(upload_body.windows(12).any(|w| w == b"PK\x03\x04DATA\r\n--"));
    }
}

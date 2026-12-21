// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! AIアシスタント (#229, #231) the parts of Amazon Bedrock that are not the app's own to choose: the signing of a request (AWS Signature Version 4), the
//! credentials a connection that says 「Bedrock」 uses (the environment's, or a profile of the credentials/config files, STS `AssumeRole`, and IAM Identity
//! Center SSO with OIDC refresh/device authorization), and the reading of Bedrock's answer (the `vnd.amazon.eventstream` binary frames of `converse-stream`).
//!
//! Nothing here reads a variable or a file until a connection is used ([`resolve_credentials`] / [`resolve_for_profile`] is what the use calls, with the system's
//! environment and files: [`SystemSource`]); what it returns is kept in memory for that request and is never written (except refreshed/signed-in SSO OIDC cache
//! tokens written back to `~/.aws/sso/cache` with owner-only permissions). Based in part on the approach of masanork's fork
//! (https://github.com/masanork/ibis-office; the contributor agreed to the CLA: Bedrock with SigV4, `AWS_PROFILE` and `CLAUDE_CODE_USE_BEDROCK`).

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

/// What a request is signed with.
#[derive(Clone, PartialEq, Eq)]
pub struct AwsCredentials {
    pub access_key: String,
    pub secret_key: String,
    /// The temporary credentials' token (an assumed role, SSO), when there is one.
    pub session_token: Option<String>,
}

impl std::fmt::Debug for AwsCredentials {
    /// The secrets are not in a log or an error.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "AwsCredentials {{ access_key: {}, secret_key: ***, session_token: {} }}",
            self.access_key,
            if self.session_token.is_some() { "***" } else { "none" }
        )
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

/// The text of a canonical URI: each segment percent-encoded (the unreserved characters stay).
fn encode_path(path: &str) -> String {
    let mut out = String::new();
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => out.push(byte as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// The headers a signed request needs: `x-amz-date`, `x-amz-security-token` (with temporary credentials) and `Authorization`. `headers` are the ones that are signed
/// besides `host` and `x-amz-date` (their names lower case); `amz_date` is `YYYYMMDDTHHMMSSZ`.
#[allow(clippy::too_many_arguments)]
pub fn sign_v4(method: &str, host: &str, path: &str, query: &str, headers: &[(&str, &str)], body: &[u8], region: &str, service: &str, credentials: &AwsCredentials, amz_date: &str) -> Vec<(String, String)> {
    let date = &amz_date[..8];
    let mut signed: Vec<(String, String)> = vec![("host".into(), host.to_string()), ("x-amz-date".into(), amz_date.to_string())];
    if let Some(token) = &credentials.session_token {
        signed.push(("x-amz-security-token".into(), token.clone()));
    }
    signed.extend(headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string())));
    signed.sort();
    let canonical_headers: String = signed.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed_names = signed.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");
    let canonical = format!("{method}\n{}\n{query}\n{canonical_headers}\n{signed_names}\n{}", encode_path(path), hex(&Sha256::digest(body)));
    let scope = format!("{date}/{region}/{service}/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", hex(&Sha256::digest(canonical.as_bytes())));
    let k_date = hmac(format!("AWS4{}", credentials.secret_key).as_bytes(), date);
    let k_region = hmac(&k_date, region);
    let k_service = hmac(&k_region, service);
    let k_signing = hmac(&k_service, "aws4_request");
    let signature = hex(&hmac(&k_signing, &to_sign));
    let mut out = vec![("x-amz-date".to_string(), amz_date.to_string())];
    if let Some(token) = &credentials.session_token {
        out.push(("x-amz-security-token".to_string(), token.clone()));
    }
    out.push(("Authorization".to_string(), format!("AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_names}, Signature={signature}", credentials.access_key)));
    out
}

// ---------------------------------------------------------------------------------------------------------------------------------
// The credentials

/// Where the credentials are read from (the system's; a test's own, which counts the reads).
pub trait AwsSource {
    fn var(&self, name: &str) -> Option<String>;
    /// The text of the file `.aws/<name>` of the user's folder.
    fn aws_file(&self, name: &str) -> Option<String>;
    /// Persist a cache file under `.aws/` (only `sso/cache/*.json` on [`SystemSource`]).
    fn write_aws_file(&self, _name: &str, _content: &str) -> Result<(), String> {
        Ok(())
    }
    /// Read an arbitrary path (used for `web_identity_token_file`).
    fn read_path(&self, _path: &str) -> Option<String> {
        None
    }
}

/// The system's environment and the user's `.aws` folder.
pub struct SystemSource;

#[cfg(not(target_family = "wasm"))]
fn aws_home_dir() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()));
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()));
    home.map(std::path::PathBuf::from)
}

impl AwsSource for SystemSource {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    }

    fn aws_file(&self, name: &str) -> Option<String> {
        #[cfg(target_family = "wasm")]
        {
            let _ = name;
            None
        }
        #[cfg(not(target_family = "wasm"))]
        {
            if name == "config"
                && let Some(path) = self.var("AWS_CONFIG_FILE")
            {
                return std::fs::read_to_string(path).ok();
            }
            if name == "credentials"
                && let Some(path) = self.var("AWS_SHARED_CREDENTIALS_FILE")
            {
                return std::fs::read_to_string(path).ok();
            }
            let home = aws_home_dir()?;
            std::fs::read_to_string(home.join(".aws").join(name)).ok()
        }
    }

    fn read_path(&self, path: &str) -> Option<String> {
        #[cfg(target_family = "wasm")]
        {
            let _ = path;
            None
        }
        #[cfg(not(target_family = "wasm"))]
        {
            std::fs::read_to_string(path).ok()
        }
    }

    fn write_aws_file(&self, name: &str, content: &str) -> Result<(), String> {
        #[cfg(target_family = "wasm")]
        {
            let _ = (name, content);
            Err("writing AWS cache files is unavailable in the browser".into())
        }
        #[cfg(not(target_family = "wasm"))]
        {
            use std::io::Write as _;

            static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

            let Some(leaf) = name.strip_prefix("sso/cache/") else {
                return Err("only sso/cache/*.json may be written".into());
            };
            if leaf.is_empty()
                || !leaf.ends_with(".json")
                || leaf.contains('/')
                || leaf.contains('\\')
                || leaf.contains("..")
            {
                return Err("invalid AWS SSO cache filename".into());
            }
            let home = aws_home_dir().ok_or_else(|| "HOME/USERPROFILE is not set".to_string())?;
            let dir = home.join(".aws").join("sso").join("cache");
            std::fs::create_dir_all(&dir).map_err(|e| format!("failed to create SSO cache dir: {e}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
            }
            let target = dir.join(leaf);
            let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let tmp = dir.join(format!(".tmp-{}-{seq}", std::process::id()));
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                opts.mode(0o600);
            }
            let write_res = (|| -> std::io::Result<()> {
                let mut file = opts.open(&tmp)?;
                file.write_all(content.as_bytes())?;
                file.flush()?;
                Ok(())
            })();
            if let Err(err) = write_res {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("failed to write SSO cache file: {err}"));
            }
            if let Err(err) = std::fs::rename(&tmp, &target) {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("failed to finalize SSO cache file: {err}"));
            }
            Ok(())
        }
    }
}

/// Why no credentials were found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CredentialsError {
    /// Neither the environment nor the profile has keys, and the profile is not an SSO one.
    NotFound(String),
    /// The SSO profile has no usable token (none cached, or the portal refused it): `aws sso login` is what makes one.
    SsoLoginNeeded(String),
    /// The portal could not be asked, or gave something else.
    Network(String),
}

fn ini_section_matches(header: &str, target: &str) -> bool {
    let header = header.trim();
    if header == target {
        return true;
    }
    if let Some(rest) = header.strip_prefix("profile")
        && rest.starts_with(char::is_whitespace)
        && rest.trim() == target
    {
        return true;
    }
    if let Some(target_session) = target.strip_prefix("sso-session ")
        && let Some(rest) = header.strip_prefix("sso-session")
        && rest.starts_with(char::is_whitespace)
        && rest.trim() == target_session.trim()
    {
        return true;
    }
    false
}

/// The value of `key` in the section `[profile]` of a credentials/config file (`[default]`, `[name]`, `[profile name]`, `[sso-session name]`).
/// Ignores indented sub-properties under nested blocks (e.g. `s3 =\n  max_concurrent_requests = ...`).
fn ini_value(text: &str, profile: &str, key: &str) -> Option<String> {
    let mut inside = false;
    let mut in_nested_block = false;
    for raw_line in text.lines() {
        let is_indented = raw_line.starts_with(' ') || raw_line.starts_with('\t');
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if !is_indented {
            in_nested_block = false;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_nested_block = false;
            inside = ini_section_matches(name, profile);
            continue;
        }
        if inside {
            if is_indented && in_nested_block {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let k = k.trim();
                let v = v.trim();
                if v.is_empty() && !is_indented {
                    in_nested_block = true;
                } else if !is_indented {
                    in_nested_block = false;
                }
                if k == key && !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

fn profile_value_config_first(source: &dyn AwsSource, profile: &str, key: &str) -> Option<String> {
    source
        .aws_file("config")
        .and_then(|file| ini_value(&file, profile, key))
        .or_else(|| source.aws_file("credentials").and_then(|file| ini_value(&file, profile, key)))
}

fn profile_value_creds_first(source: &dyn AwsSource, profile: &str, key: &str) -> Option<String> {
    source
        .aws_file("credentials")
        .and_then(|file| ini_value(&file, profile, key))
        .or_else(|| source.aws_file("config").and_then(|file| ini_value(&file, profile, key)))
}

/// List configured AWS profile names from `config` and `credentials` (`default` first if present, remaining sorted alphabetically).
pub fn list_profiles(source: &dyn AwsSource) -> Vec<String> {
    let mut profiles = BTreeSet::new();
    if let Some(config) = source.aws_file("config") {
        for raw_line in config.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                let header = name.trim();
                if header == "default" {
                    profiles.insert("default".to_string());
                } else if let Some(rest) = header.strip_prefix("profile")
                    && rest.starts_with(char::is_whitespace)
                {
                    let profile = rest.trim();
                    if !profile.is_empty() {
                        profiles.insert(profile.to_string());
                    }
                }
            }
        }
    }
    if let Some(creds) = source.aws_file("credentials") {
        for raw_line in creds.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                let header = name.trim();
                if !header.is_empty() {
                    profiles.insert(header.to_string());
                }
            }
        }
    }
    let has_default = profiles.remove("default");
    let mut out = Vec::with_capacity(profiles.len() + usize::from(has_default));
    if has_default {
        out.push("default".to_string());
    }
    out.extend(profiles);
    out
}

/// Region configured directly on `profile` (or inherited via `source_profile` up to depth 8).
pub fn profile_region(source: &dyn AwsSource, profile: &str) -> Option<String> {
    fn inner(source: &dyn AwsSource, profile: &str, depth: usize) -> Option<String> {
        if depth > 8 || profile.trim().is_empty() {
            return None;
        }
        if let Some(region) = profile_value_config_first(source, profile, "region") {
            return Some(region);
        }
        if let Some(src) = profile_value_config_first(source, profile, "source_profile") {
            return inner(source, &src, depth + 1);
        }
        None
    }
    inner(source, profile.trim(), 0)
}

/// Partition domain suffix for standard AWS vs China regions.
pub(crate) fn partition_suffix(region: &str) -> &'static str {
    if region.starts_with("cn-") {
        "amazonaws.com.cn"
    } else {
        "amazonaws.com"
    }
}

/// Read the AWS region configured via `AWS_REGION` or `AWS_DEFAULT_REGION`.
pub fn env_region(source: &dyn AwsSource) -> Option<String> {
    ["AWS_REGION", "AWS_DEFAULT_REGION"].into_iter().find_map(|name| {
        source
            .var(name)
            .map(|v| v.trim().to_string())
            .filter(|s| !s.is_empty())
    })
}

/// Resolve the AWS region from explicit input, environment variables, or the selected/default profile (`None` if none set).
pub fn resolve_profile_region(typed: Option<&str>, profile: Option<&str>, source: &dyn AwsSource) -> Option<String> {
    if let Some(typed) = typed.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(typed.to_string());
    }
    if let Some(region) = env_region(source) {
        return Some(region);
    }
    let effective_profile = profile
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| source.var("AWS_PROFILE"))
        .or_else(|| source.var("AWS_DEFAULT_PROFILE"))
        .unwrap_or_else(|| "default".to_string());
    profile_region(source, &effective_profile)
}

/// The region a Bedrock connection signs for: `typed`, else `AWS_REGION` / `AWS_DEFAULT_REGION`, else the named/environment profile's `region`, else `us-east-1`.
pub fn region_for_profile(typed: &str, profile: &str, source: &dyn AwsSource) -> String {
    resolve_profile_region(Some(typed), Some(profile), source).unwrap_or_else(|| "us-east-1".to_string())
}

/// Resolve Bedrock's signing region: explicit region, else explicit `bedrock-runtime.<region>.amazonaws.com[.cn]` host, else `AWS_REGION` / `AWS_DEFAULT_REGION` / profile `region`, else `us-east-1`.
pub fn resolve_bedrock_region(typed: &str, base_url: &str, profile: &str, source: &dyn AwsSource) -> String {
    if let Some(region) = Some(typed.trim()).filter(|s| !s.is_empty()) {
        return region.to_string();
    }
    if let Some(region) = super::connection::bedrock_region_from_url(base_url) {
        return region;
    }
    region_for_profile("", profile, source)
}

/// The credentials a connection is used with, read now: the keys of the environment (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`), else those of the
/// profile `AWS_PROFILE` (`default` when none) in the credentials/config file. Kept nowhere.
pub fn resolve_credentials(source: &dyn AwsSource) -> Result<AwsCredentials, CredentialsError> {
    if let (Some(access_key), Some(secret_key)) = (source.var("AWS_ACCESS_KEY_ID"), source.var("AWS_SECRET_ACCESS_KEY")) {
        return Ok(AwsCredentials { access_key, secret_key, session_token: source.var("AWS_SESSION_TOKEN") });
    }
    let profile = source
        .var("AWS_PROFILE")
        .or_else(|| source.var("AWS_DEFAULT_PROFILE"))
        .unwrap_or_else(|| "default".to_string());
    if let (Some(access_key), Some(secret_key)) = (
        profile_value_creds_first(source, &profile, "aws_access_key_id"),
        profile_value_creds_first(source, &profile, "aws_secret_access_key"),
    ) {
        return Ok(AwsCredentials {
            access_key,
            secret_key,
            session_token: profile_value_creds_first(source, &profile, "aws_session_token"),
        });
    }
    Err(CredentialsError::NotFound(profile))
}

fn civil_from_unix(secs: u64) -> (i64, i64, i64, u64, u64, u64) {
    let days = (secs / 86_400) as i64;
    let rest = secs % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day, rest / 3600, rest % 3600 / 60, rest % 60)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// The UTC time of `secs` since 1970 as `YYYYMMDDTHHMMSSZ` (what the signature's date is).
pub fn amz_date(secs: u64) -> String {
    let (year, month, day, hour, min, sec) = civil_from_unix(secs);
    format!("{year:04}{month:02}{day:02}T{hour:02}{min:02}{sec:02}Z")
}

/// Format `secs` since 1970 as RFC 3339 UTC (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn format_rfc3339_utc(secs: u64) -> String {
    let (year, month, day, hour, min, sec) = civil_from_unix(secs);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

/// Parse an RFC 3339 timestamp (`Z`, `UTC`, or `+/-HH:MM` / `+/-HHMM`, with optional fractional seconds) into Unix seconds.
pub fn parse_rfc3339_utc(raw: &str) -> Option<u64> {
    let s = raw.trim();
    let b = s.as_bytes();
    if b.len() < 20 {
        return None;
    }
    let parse_digits = |slice: &[u8]| -> Option<i64> {
        if slice.is_empty() || !slice.iter().all(|c| c.is_ascii_digit()) {
            return None;
        }
        std::str::from_utf8(slice).ok()?.parse().ok()
    };
    if b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let year = parse_digits(&b[0..4])?;
    let month = parse_digits(&b[5..7])?;
    let day = parse_digits(&b[8..10])?;
    let hour = parse_digits(&b[11..13])?;
    let min = parse_digits(&b[14..16])?;
    let sec = parse_digits(&b[17..19])?;
    if !(1..=12).contains(&month) || !(1..=days_in_month(year, month)).contains(&day) || !(0..24).contains(&hour) || !(0..60).contains(&min) || !(0..60).contains(&sec) {
        return None;
    }
    let mut rest = &s[19..];
    if let Some(after_dot) = rest.strip_prefix('.') {
        let frac_len = after_dot.bytes().take_while(|c| c.is_ascii_digit()).count();
        if frac_len == 0 {
            return None;
        }
        rest = &after_dot[frac_len..];
    }
    let offset_secs: i64 = if rest.eq_ignore_ascii_case("Z") || rest.eq_ignore_ascii_case("UTC") {
        0
    } else if let Some(sign) = rest.bytes().next().filter(|c| *c == b'+' || *c == b'-') {
        let tz = &rest[1..].as_bytes();
        let (oh, om) = if tz.len() == 5 && tz[2] == b':' {
            (parse_digits(&tz[0..2])?, parse_digits(&tz[3..5])?)
        } else if tz.len() == 4 {
            (parse_digits(&tz[0..2])?, parse_digits(&tz[2..4])?)
        } else {
            return None;
        };
        if !(0..24).contains(&oh) || !(0..60).contains(&om) {
            return None;
        }
        let mag = oh * 3600 + om * 60;
        if sign == b'+' { mag } else { -mag }
    } else {
        return None;
    };
    let days = days_from_civil(year, month, day);
    let unix = days * 86_400 + hour * 3600 + min * 60 + sec - offset_secs;
    u64::try_from(unix).ok()
}

/// A path segment percent-encoded (the model's id has a `:`).
pub fn encode_segment(segment: &str) -> String {
    encode_path(segment).replace('/', "%2F")
}

/// How the SSO portal is asked (`GET url` with these headers): the status and the body, or why it did not answer.
pub type PortalGet<'a> = &'a dyn Fn(&str, &[(String, String)]) -> Result<(u32, String), String>;

/// Generic HTTP request hook (`method`, `url`, `headers`, `body`) -> `(status, response_body)`.
pub type HttpCall<'a> = &'a dyn Fn(&str, &str, &[(String, String)], Option<&[u8]>) -> Result<(u32, String), String>;

#[cfg(not(target_family = "wasm"))]
pub(crate) fn http_client(timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    let connect = timeout.min(Duration::from_secs(15)).max(Duration::from_secs(1));
    reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect)
        .timeout(timeout)
        .build()
        .map_err(|err| format!("HTTPS クライアントを作成できませんでした: {err}"))
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn http_exchange(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<(u32, String), String> {
    let client = http_client(timeout)?;
    let parsed_method = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|err| format!("invalid HTTP method {method}: {err}"))?;
    let mut builder = client.request(parsed_method, url);
    for (name, value) in headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    if let Some(bytes) = body {
        builder = builder.body(bytes.to_vec());
    }
    let response = builder.send().map_err(|err| err.to_string())?;
    let status = response.status().as_u16() as u32;
    let text = response.text().map_err(|err| err.to_string())?;
    Ok((status, text))
}

#[cfg(not(target_family = "wasm"))]
fn map_reqwest_error(err: reqwest::Error) -> super::client::TestError {
    let summary = if err.is_timeout() {
        "shell.ai.error.timeout"
    } else if err.is_connect() {
        "shell.ai.error.unreachable"
    } else {
        "shell.ai.error.network"
    };
    super::client::TestError {
        models: Vec::new(),
        summary,
        detail: err.to_string(),
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn send_request(request: &super::client::Request) -> Result<super::client::Answer, super::client::TestError> {
    let timeout = Duration::from_secs((request.max_seconds as u64).max(1));
    let client = http_client(timeout).map_err(|detail| super::client::TestError {
        models: Vec::new(),
        summary: "shell.ai.error.network",
        detail,
    })?;
    let method = reqwest::Method::from_bytes(request.method.as_bytes()).map_err(|err| super::client::TestError {
        models: Vec::new(),
        summary: "shell.ai.error.network",
        detail: err.to_string(),
    })?;
    let mut builder = client.request(method, &request.url);
    for (name, value) in &request.headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    if let Some(body) = &request.body {
        builder = builder.body(body.clone());
    }
    let response = builder.send().map_err(map_reqwest_error)?;
    let status = response.status().as_u16() as u32;
    let body = response.text().map_err(map_reqwest_error)?;
    Ok(super::client::Answer { status, body })
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn open_stream(request: &super::client::Request) -> Result<reqwest::blocking::Response, super::client::TestError> {
    let timeout = Duration::from_secs((request.max_seconds as u64).max(1));
    let client = http_client(timeout).map_err(|detail| super::client::TestError {
        models: Vec::new(),
        summary: "shell.ai.error.network",
        detail,
    })?;
    let method = reqwest::Method::from_bytes(request.method.as_bytes()).map_err(|err| super::client::TestError {
        models: Vec::new(),
        summary: "shell.ai.error.network",
        detail: err.to_string(),
    })?;
    let mut builder = client.request(method, &request.url);
    for (name, value) in &request.headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    if let Some(body) = &request.body {
        builder = builder.body(body.clone());
    }
    builder.send().map_err(map_reqwest_error)
}

fn canonical_host(base: &super::connection::CheckedUrl) -> String {
    if base.url.starts_with("https://") {
        base.host_port.strip_suffix(":443").unwrap_or(&base.host_port).to_string()
    } else if base.url.starts_with("http://") {
        base.host_port.strip_suffix(":80").unwrap_or(&base.host_port).to_string()
    } else {
        base.host_port.clone()
    }
}

fn sso_session_details(source: &dyn AwsSource, profile: &str) -> Option<(String, String, String, bool)> {
    let config = source.aws_file("config")?;
    match ini_value(&config, profile, "sso_session") {
        Some(session) => {
            let section = format!("sso-session {session}");
            let start_url = ini_value(&config, &section, "sso_start_url")?;
            let region = ini_value(&config, &section, "sso_region")?;
            Some((session, start_url, region, true))
        }
        None => {
            let url = ini_value(&config, profile, "sso_start_url")?;
            let region = ini_value(&config, profile, "sso_region")?;
            Some((url.clone(), url, region, false))
        }
    }
}

fn sso_cache_rel_path(session_key: &str) -> String {
    use sha1::{Digest as _, Sha1};
    let key: String = Sha1::digest(session_key.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    format!("sso/cache/{key}.json")
}

fn sso_oidc_base(source: &dyn AwsSource, sso_region: &str) -> String {
    source
        .var("AWS_ENDPOINT_URL_SSO_OIDC")
        .unwrap_or_else(|| format!("https://oidc.{sso_region}.{}", partition_suffix(sso_region)))
        .trim_end_matches('/')
        .to_string()
}

fn sso_portal_base(source: &dyn AwsSource, sso_region: &str) -> String {
    source
        .var("AWS_ENDPOINT_URL_SSO")
        .unwrap_or_else(|| format!("https://portal.sso.{sso_region}.{}", partition_suffix(sso_region)))
        .trim_end_matches('/')
        .to_string()
}

fn refresh_sso_token(
    source: &dyn AwsSource,
    profile: &str,
    sso_region: &str,
    cache_rel: &str,
    cache_json: &mut serde_json::Value,
    http: HttpCall,
    now_secs: u64,
) -> Result<String, CredentialsError> {
    if let Some(reg_exp) = cache_json.get("registrationExpiresAt").and_then(|v| v.as_str())
        && parse_rfc3339_utc(reg_exp).is_some_and(|exp| exp <= now_secs)
    {
        return Err(CredentialsError::SsoLoginNeeded(profile.to_string()));
    }
    let (Some(client_id), Some(client_secret), Some(refresh_token)) = (
        cache_json.get("clientId").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_string),
        cache_json.get("clientSecret").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_string),
        cache_json.get("refreshToken").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_string),
    ) else {
        return Err(CredentialsError::SsoLoginNeeded(profile.to_string()));
    };
    let url = format!("{}/token", sso_oidc_base(source, sso_region));
    let req_body = serde_json::json!({
        "clientId": client_id,
        "clientSecret": client_secret,
        "grantType": "refresh_token",
        "refreshToken": refresh_token,
    })
    .to_string();
    let headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    let (status, resp_body) = http("POST", &url, &headers, Some(req_body.as_bytes()))
        .map_err(|_| CredentialsError::SsoLoginNeeded(profile.to_string()))?;
    if !(200..300).contains(&status) {
        return Err(CredentialsError::SsoLoginNeeded(profile.to_string()));
    }
    let resp: serde_json::Value = serde_json::from_str(&resp_body)
        .map_err(|_| CredentialsError::SsoLoginNeeded(profile.to_string()))?;
    let Some(new_access) = resp.get("accessToken").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_string) else {
        return Err(CredentialsError::SsoLoginNeeded(profile.to_string()));
    };
    let expires_in = resp.get("expiresIn").and_then(|v| v.as_u64()).unwrap_or(28_800);
    if let Some(obj) = cache_json.as_object_mut() {
        obj.insert("accessToken".into(), serde_json::Value::String(new_access.clone()));
        obj.insert("expiresAt".into(), serde_json::Value::String(format_rfc3339_utc(now_secs.saturating_add(expires_in))));
        if let Some(new_refresh) = resp.get("refreshToken").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            obj.insert("refreshToken".into(), serde_json::Value::String(new_refresh.to_string()));
        }
    }
    if let Ok(serialized) = serde_json::to_string_pretty(cache_json) {
        let _ = source.write_aws_file(cache_rel, &serialized);
    }
    Ok(new_access)
}

fn resolve_sso_internal(
    source: &dyn AwsSource,
    profile: &str,
    http: HttpCall,
    now_secs: u64,
    allow_refresh: bool,
) -> Result<AwsCredentials, CredentialsError> {
    let not_found = || CredentialsError::NotFound(profile.to_string());
    let (session, _start_url, sso_region, _) = sso_session_details(source, profile).ok_or_else(not_found)?;
    let (account, role) = (
        profile_value_config_first(source, profile, "sso_account_id").ok_or_else(not_found)?,
        profile_value_config_first(source, profile, "sso_role_name").ok_or_else(not_found)?,
    );
    let cache_rel = sso_cache_rel_path(&session);
    let cache_raw = source
        .aws_file(&cache_rel)
        .ok_or_else(|| CredentialsError::SsoLoginNeeded(profile.to_string()))?;
    let mut cache_json = serde_json::from_str::<serde_json::Value>(&cache_raw)
        .map_err(|_| CredentialsError::SsoLoginNeeded(profile.to_string()))?;

    let cached_token = cache_json
        .get("accessToken")
        .and_then(|t| t.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let token_valid = cached_token.is_some()
        && match cache_json.get("expiresAt").and_then(|e| e.as_str()) {
            None => true,
            Some(exp) => parse_rfc3339_utc(exp).is_some_and(|exp_secs| exp_secs > now_secs.saturating_add(60)),
        };

    let mut refreshed = false;
    let mut token = if token_valid {
        cached_token.expect("checked above")
    } else if allow_refresh {
        refreshed = true;
        refresh_sso_token(source, profile, &sso_region, &cache_rel, &mut cache_json, http, now_secs)?
    } else {
        return Err(CredentialsError::SsoLoginNeeded(profile.to_string()));
    };

    let portal_url = format!(
        "{}/federation/credentials?account_id={}&role_name={}",
        sso_portal_base(source, &sso_region),
        encode_segment(&account),
        encode_segment(&role)
    );
    let mut response = http("GET", &portal_url, &[("x-amz-sso_bearer_token".to_string(), token.clone())], None)
        .map_err(CredentialsError::Network)?;
    if (response.0 == 401 || response.0 == 403) && allow_refresh && !refreshed {
        token = refresh_sso_token(source, profile, &sso_region, &cache_rel, &mut cache_json, http, now_secs)?;
        response = http("GET", &portal_url, &[("x-amz-sso_bearer_token".to_string(), token)], None)
            .map_err(CredentialsError::Network)?;
    }
    let (status, body) = response;
    if status == 401 || status == 403 {
        return Err(CredentialsError::SsoLoginNeeded(profile.to_string()));
    }
    if !(200..300).contains(&status) {
        return Err(CredentialsError::Network(format!("HTTP {status}")));
    }
    let value: serde_json::Value = serde_json::from_str(&body)
        .map_err(|_| CredentialsError::Network("the portal's answer is not JSON".to_string()))?;
    let field = |name: &str| value.pointer(&format!("/roleCredentials/{name}")).and_then(|v| v.as_str()).map(str::to_string);
    match (field("accessKeyId"), field("secretAccessKey")) {
        (Some(access_key), Some(secret_key)) => Ok(AwsCredentials {
            access_key,
            secret_key,
            session_token: field("sessionToken"),
        }),
        _ => Err(CredentialsError::Network("the portal gave no credentials".to_string())),
    }
}

/// The credentials of a profile that signs in through IAM Identity Center (SSO): the access token cached in `~/.aws/sso/cache`, and the
/// role credentials the portal gives for it (`GET /federation/credentials`).
pub fn resolve_sso(source: &dyn AwsSource, profile: &str, get: PortalGet) -> Result<AwsCredentials, CredentialsError> {
    let http = |method: &str, url: &str, headers: &[(String, String)], _body: Option<&[u8]>| -> Result<(u32, String), String> {
        if method == "GET" {
            get(url, headers)
        } else {
            Err("POST not supported by PortalGet".into())
        }
    };
    resolve_sso_internal(source, profile, &http, crate::clock::unix_millis() / 1000, false)
}

/// The credentials a Bedrock connection is used with: the static keys (environment, profile), else the profile's SSO login.
pub fn resolve_all(source: &dyn AwsSource, get: PortalGet) -> Result<AwsCredentials, CredentialsError> {
    match resolve_credentials(source) {
        Ok(credentials) => Ok(credentials),
        Err(CredentialsError::NotFound(profile)) => resolve_sso(source, &profile, get),
        Err(other) => Err(other),
    }
}

fn xml_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn xml_tag(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = start + body[start..].find(&close)?;
    let value = xml_unescape(body[start..end].trim());
    (!value.is_empty()).then_some(value)
}

fn parse_sts_credentials(body: &str, root: &str, result_name: &str) -> Result<AwsCredentials, CredentialsError> {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        let base = format!("/{root}/{result_name}/Credentials");
        let get = |k: &str| {
            value
                .pointer(&format!("{base}/{k}"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        if let (Some(access_key), Some(secret_key)) = (get("AccessKeyId"), get("SecretAccessKey")) {
            return Ok(AwsCredentials {
                access_key,
                secret_key,
                session_token: get("SessionToken"),
            });
        }
    }
    if let (Some(access_key), Some(secret_key)) = (xml_tag(body, "AccessKeyId"), xml_tag(body, "SecretAccessKey")) {
        return Ok(AwsCredentials {
            access_key,
            secret_key,
            session_token: xml_tag(body, "SessionToken"),
        });
    }
    Err(CredentialsError::Network("STS returned no credentials".into()))
}

fn parse_sts_error(status: u32, body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(msg) = value
            .pointer("/Error/Message")
            .or_else(|| value.get("message"))
            .or_else(|| value.get("Message"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            return format!("STS HTTP {status}: {msg}");
        }
    }
    if let Some(msg) = xml_tag(body, "Message") {
        return format!("STS HTTP {status}: {msg}");
    }
    format!("STS HTTP {status}")
}

fn sts_endpoint_parts(source: &dyn AwsSource, profile: &str) -> Result<(String, String, String, String), CredentialsError> {
    let sts_region = profile_region(source, profile)
        .or_else(|| source.var("AWS_REGION"))
        .or_else(|| source.var("AWS_DEFAULT_REGION"));
    let (raw_url, signing_region) = if let Some(endpoint) = source.var("AWS_ENDPOINT_URL_STS") {
        (endpoint, sts_region.unwrap_or_else(|| "us-east-1".to_string()))
    } else if let Some(region) = sts_region {
        (format!("https://sts.{region}.{}/", partition_suffix(&region)), region)
    } else {
        ("https://sts.amazonaws.com/".to_string(), "us-east-1".to_string())
    };
    let checked = super::connection::check_base_url(&raw_url)
        .map_err(|_| CredentialsError::Network("invalid STS endpoint URL".into()))?;
    let host = canonical_host(&checked);
    let after_scheme = checked.url.split_once("://").map(|(_, rest)| rest).unwrap_or("");
    let tail = after_scheme
        .strip_prefix(&checked.host_port)
        .unwrap_or("");
    let path = if tail.is_empty() { "/" } else { tail };
    let post_url = if tail.is_empty() { format!("{}/", checked.url) } else { checked.url.clone() };
    Ok((post_url, host, path.to_string(), signing_region))
}

fn assume_role_with_profile(
    source: &dyn AwsSource,
    profile: &str,
    role_arn: &str,
    http: HttpCall,
    now_secs: u64,
    depth: usize,
) -> Result<AwsCredentials, CredentialsError> {
    if profile_value_config_first(source, profile, "mfa_serial").is_some() {
        return Err(CredentialsError::NotFound(format!("{profile} (mfa_serial is not supported)")));
    }
    let session_name = profile_value_config_first(source, profile, "role_session_name")
        .unwrap_or_else(|| "soraneDocs".to_string());
    let (post_url, sts_host, sts_path, signing_region) = sts_endpoint_parts(source, profile)?;

    if let Some(token_file) = profile_value_config_first(source, profile, "web_identity_token_file") {
        let token = source
            .read_path(&token_file)
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .ok_or_else(|| CredentialsError::NotFound(format!("{profile} (web_identity_token_file unreadable)")))?;
        let mut body = format!(
            "Action=AssumeRoleWithWebIdentity&Version=2011-06-15&RoleArn={}&RoleSessionName={}&WebIdentityToken={}",
            encode_segment(role_arn),
            encode_segment(&session_name),
            encode_segment(&token)
        );
        if let Some(duration) = profile_value_config_first(source, profile, "duration_seconds") {
            body.push_str(&format!("&DurationSeconds={}", encode_segment(&duration)));
        }
        let headers = vec![
            ("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string()),
            ("Accept".to_string(), "application/json".to_string()),
        ];
        let (status, resp_body) = http("POST", &post_url, &headers, Some(body.as_bytes()))
            .map_err(CredentialsError::Network)?;
        if !(200..300).contains(&status) {
            return Err(CredentialsError::Network(parse_sts_error(status, &resp_body)));
        }
        return parse_sts_credentials(&resp_body, "AssumeRoleWithWebIdentityResponse", "AssumeRoleWithWebIdentityResult");
    }

    let Some(source_profile) = profile_value_config_first(source, profile, "source_profile") else {
        return Err(CredentialsError::NotFound(format!(
            "{profile} (role_arn requires source_profile or web_identity_token_file)"
        )));
    };
    let source_creds = resolve_named_profile(source, &source_profile, http, now_secs, depth + 1)?;
    let mut body = format!(
        "Action=AssumeRole&Version=2011-06-15&RoleArn={}&RoleSessionName={}",
        encode_segment(role_arn),
        encode_segment(&session_name)
    );
    if let Some(external_id) = profile_value_config_first(source, profile, "external_id") {
        body.push_str(&format!("&ExternalId={}", encode_segment(&external_id)));
    }
    if let Some(duration) = profile_value_config_first(source, profile, "duration_seconds") {
        body.push_str(&format!("&DurationSeconds={}", encode_segment(&duration)));
    }
    let signed = sign_v4(
        "POST",
        &sts_host,
        &sts_path,
        "",
        &[("content-type", "application/x-www-form-urlencoded")],
        body.as_bytes(),
        &signing_region,
        "sts",
        &source_creds,
        &amz_date(now_secs),
    );
    let mut headers = vec![
        ("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string()),
        ("Accept".to_string(), "application/json".to_string()),
    ];
    headers.extend(signed);
    let (status, resp_body) = http("POST", &post_url, &headers, Some(body.as_bytes()))
        .map_err(CredentialsError::Network)?;
    if !(200..300).contains(&status) {
        return Err(CredentialsError::Network(parse_sts_error(status, &resp_body)));
    }
    parse_sts_credentials(&resp_body, "AssumeRoleResponse", "AssumeRoleResult")
}

fn resolve_named_profile(
    source: &dyn AwsSource,
    profile: &str,
    http: HttpCall,
    now_secs: u64,
    depth: usize,
) -> Result<AwsCredentials, CredentialsError> {
    if depth > 8 {
        return Err(CredentialsError::NotFound(format!("{profile} (circular source_profile)")));
    }
    if let (Some(access_key), Some(secret_key)) = (
        profile_value_creds_first(source, profile, "aws_access_key_id"),
        profile_value_creds_first(source, profile, "aws_secret_access_key"),
    ) {
        return Ok(AwsCredentials {
            access_key,
            secret_key,
            session_token: profile_value_creds_first(source, profile, "aws_session_token"),
        });
    }
    if let Some(role_arn) = profile_value_config_first(source, profile, "role_arn") {
        return assume_role_with_profile(source, profile, &role_arn, http, now_secs, depth);
    }
    match resolve_sso_internal(source, profile, http, now_secs, true) {
        Ok(creds) => return Ok(creds),
        Err(CredentialsError::NotFound(_)) => {}
        Err(other) => return Err(other),
    }
    if profile_value_config_first(source, profile, "credential_process").is_some() {
        return Err(CredentialsError::NotFound(format!(
            "{profile} (credential_process is not supported without external commands)"
        )));
    }
    Err(CredentialsError::NotFound(profile.to_string()))
}

/// Resolve AWS credentials for an explicit profile (ignoring ambient static env keys when `explicit_profile` is non-empty),
/// supporting env/static keys, STS `AssumeRole` / `AssumeRoleWithWebIdentity`, and IAM Identity Center SSO (with OIDC refresh).
pub fn resolve_for_profile(
    source: &dyn AwsSource,
    explicit_profile: Option<&str>,
    http: HttpCall,
    now_secs: u64,
) -> Result<AwsCredentials, CredentialsError> {
    let explicit = explicit_profile.map(str::trim).filter(|s| !s.is_empty());
    if explicit.is_none()
        && let (Some(access_key), Some(secret_key)) = (source.var("AWS_ACCESS_KEY_ID"), source.var("AWS_SECRET_ACCESS_KEY"))
    {
        return Ok(AwsCredentials {
            access_key,
            secret_key,
            session_token: source.var("AWS_SESSION_TOKEN"),
        });
    }
    let profile = explicit
        .map(str::to_string)
        .or_else(|| source.var("AWS_PROFILE"))
        .or_else(|| source.var("AWS_DEFAULT_PROFILE"))
        .unwrap_or_else(|| "default".to_string());
    resolve_named_profile(source, &profile, http, now_secs, 0)
}

/// SSO settings of a profile (resolved through `source_profile` if the profile assumes a role from an SSO profile).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SsoProfileInfo {
    pub profile: String,
    pub session_key: String,
    pub start_url: String,
    pub sso_region: String,
    pub uses_sso_session: bool,
}

/// Return IAM Identity Center SSO configuration for `profile` (or `AWS_PROFILE` / `default` when empty), following `source_profile` chains.
pub fn sso_profile_info(source: &dyn AwsSource, profile: &str) -> Option<SsoProfileInfo> {
    fn inner(source: &dyn AwsSource, profile: &str, depth: usize) -> Option<SsoProfileInfo> {
        if depth > 8 || profile.is_empty() {
            return None;
        }
        if let Some((session_key, start_url, sso_region, uses_sso_session)) = sso_session_details(source, profile) {
            return Some(SsoProfileInfo {
                profile: profile.to_string(),
                session_key,
                start_url,
                sso_region,
                uses_sso_session,
            });
        }
        if let Some(src) = profile_value_config_first(source, profile, "source_profile") {
            return inner(source, &src, depth + 1);
        }
        None
    }
    let trimmed = profile.trim();
    let effective = if trimmed.is_empty() {
        source
            .var("AWS_PROFILE")
            .or_else(|| source.var("AWS_DEFAULT_PROFILE"))
            .unwrap_or_else(|| "default".to_string())
    } else {
        trimmed.to_string()
    };
    inner(source, &effective, 0)
}

/// State of an in-flight Pure Rust AWS SSO OIDC device authorization flow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SsoDeviceAuth {
    pub info: SsoProfileInfo,
    pub client_id: String,
    pub client_secret: String,
    pub registration_expires_at: Option<u64>,
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: String,
    pub expires_in: u64,
    pub interval: u64,
}

/// Outcome of polling AWS SSO OIDC `CreateToken`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SsoTokenPoll {
    Pending,
    SlowDown,
    Complete {
        access_token: String,
        expires_in: u64,
        refresh_token: Option<String>,
    },
}

/// Register an SSO OIDC public client and start device authorization.
pub fn start_sso_device_auth(source: &dyn AwsSource, info: &SsoProfileInfo, http: HttpCall) -> Result<SsoDeviceAuth, String> {
    let base = sso_oidc_base(source, &info.sso_region);
    let headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    let reg_body = if info.uses_sso_session {
        serde_json::json!({
            "clientName": "soraneDocs",
            "clientType": "public",
            "scopes": ["sso:account:access"],
            "grantTypes": ["urn:ietf:params:oauth:grant-type:device_code", "refresh_token"],
        })
    } else {
        serde_json::json!({
            "clientName": "soraneDocs",
            "clientType": "public",
        })
    }
    .to_string();
    let (status, body) = http("POST", &format!("{base}/client/register"), &headers, Some(reg_body.as_bytes()))?;
    if !(200..300).contains(&status) {
        return Err(format!("AWS SSO クライアント登録に失敗しました (HTTP {status})"));
    }
    let reg: serde_json::Value = serde_json::from_str(&body)
        .map_err(|_| "AWS SSO クライアント登録の応答を読み取れませんでした。".to_string())?;
    let client_id = reg
        .get("clientId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "AWS SSO クライアント ID が返りませんでした。".to_string())?
        .to_string();
    let client_secret = reg
        .get("clientSecret")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "AWS SSO クライアントシークレットが返りませんでした。".to_string())?
        .to_string();
    let registration_expires_at = reg.get("clientSecretExpiresAt").and_then(|v| v.as_u64());

    let dev_body = serde_json::json!({
        "clientId": client_id,
        "clientSecret": client_secret,
        "startUrl": info.start_url,
    })
    .to_string();
    let (status, body) = http("POST", &format!("{base}/device_authorization"), &headers, Some(dev_body.as_bytes()))?;
    if !(200..300).contains(&status) {
        return Err(format!("AWS SSO デバイス認証の開始に失敗しました (HTTP {status})"));
    }
    let dev: serde_json::Value = serde_json::from_str(&body)
        .map_err(|_| "AWS SSO デバイス認証の応答を読み取れませんでした。".to_string())?;
    let str_field = |k: &str| dev.get(k).and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_string);
    let device_code = str_field("deviceCode").ok_or_else(|| "deviceCode が返りませんでした。".to_string())?;
    let user_code = str_field("userCode").ok_or_else(|| "userCode が返りませんでした。".to_string())?;
    let verification_uri = str_field("verificationUri").ok_or_else(|| "verificationUri が返りませんでした。".to_string())?;
    let verification_uri_complete = str_field("verificationUriComplete").unwrap_or_else(|| verification_uri.clone());
    let expires_in = dev.get("expiresIn").and_then(|v| v.as_u64()).unwrap_or(600);
    let interval = dev.get("interval").and_then(|v| v.as_u64()).unwrap_or(5).max(1);
    Ok(SsoDeviceAuth {
        info: info.clone(),
        client_id,
        client_secret,
        registration_expires_at,
        device_code,
        user_code,
        verification_uri,
        verification_uri_complete,
        expires_in,
        interval,
    })
}

/// Poll AWS SSO OIDC `/token` for completion of a device authorization flow.
pub fn poll_sso_device_token(source: &dyn AwsSource, auth: &SsoDeviceAuth, http: HttpCall) -> Result<SsoTokenPoll, String> {
    let base = sso_oidc_base(source, &auth.info.sso_region);
    let headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    let req_body = serde_json::json!({
        "clientId": auth.client_id,
        "clientSecret": auth.client_secret,
        "grantType": "urn:ietf:params:oauth:grant-type:device_code",
        "deviceCode": auth.device_code,
    })
    .to_string();
    let (status, body) = http("POST", &format!("{base}/token"), &headers, Some(req_body.as_bytes()))?;
    let val: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    if (200..300).contains(&status) {
        let access_token = val
            .get("accessToken")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "AWS SSO アクセストークンが返りませんでした。".to_string())?
            .to_string();
        let expires_in = val.get("expiresIn").and_then(|v| v.as_u64()).unwrap_or(28_800);
        let refresh_token = val
            .get("refreshToken")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        return Ok(SsoTokenPoll::Complete {
            access_token,
            expires_in,
            refresh_token,
        });
    }
    match val.get("error").and_then(|v| v.as_str()) {
        Some("authorization_pending") => Ok(SsoTokenPoll::Pending),
        Some("slow_down") => Ok(SsoTokenPoll::SlowDown),
        Some("expired_token") => Err("認証コードの有効期限が切れました。もう一度お試しください。".into()),
        Some("access_denied") => Err("AWS SSO の認証がキャンセルされました。".into()),
        Some(code) => {
            let desc = val.get("error_description").and_then(|v| v.as_str()).unwrap_or("");
            if desc.is_empty() {
                Err(format!("AWS SSO 認証に失敗しました ({code})"))
            } else {
                Err(format!("AWS SSO 認証に失敗しました ({code}: {desc})"))
            }
        }
        None => Err(format!("AWS SSO トークン取得に失敗しました (HTTP {status})")),
    }
}

/// Write AWS CLI v2-compatible SSO token cache JSON to `.aws/sso/cache/<sha1>.json`.
pub fn save_sso_token(
    source: &dyn AwsSource,
    auth: &SsoDeviceAuth,
    access_token: &str,
    expires_in: u64,
    refresh_token: Option<&str>,
    now_secs: u64,
) -> Result<(), String> {
    let mut obj = serde_json::Map::new();
    obj.insert("startUrl".into(), serde_json::Value::String(auth.info.start_url.clone()));
    obj.insert("region".into(), serde_json::Value::String(auth.info.sso_region.clone()));
    obj.insert("accessToken".into(), serde_json::Value::String(access_token.to_string()));
    obj.insert("expiresAt".into(), serde_json::Value::String(format_rfc3339_utc(now_secs.saturating_add(expires_in))));
    obj.insert("clientId".into(), serde_json::Value::String(auth.client_id.clone()));
    obj.insert("clientSecret".into(), serde_json::Value::String(auth.client_secret.clone()));
    if let Some(reg_exp) = auth.registration_expires_at {
        obj.insert("registrationExpiresAt".into(), serde_json::Value::String(format_rfc3339_utc(reg_exp)));
    }
    if let Some(refresh) = refresh_token.filter(|s| !s.is_empty()) {
        obj.insert("refreshToken".into(), serde_json::Value::String(refresh.to_string()));
    }
    let json = serde_json::to_string_pretty(&serde_json::Value::Object(obj))
        .map_err(|err| format!("SSO キャッシュをシリアライズできませんでした: {err}"))?;
    source.write_aws_file(&sso_cache_rel_path(&auth.info.session_key), &json)
}

// ---------------------------------------------------------------------------------------------------------------------------------
// The answer

/// One frame of `application/vnd.amazon.eventstream`: the `:event-type` (or `:exception-type` / `:error-code`), `:message-type`, `:error-message` headers and the payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub kind: String,
    pub message_type: String,
    pub error_message: Option<String>,
    pub payload: Vec<u8>,
}

/// Take the whole frames off the front of `buffer` (a frame that has not all come stays). A frame is: total length, headers length, a CRC of those, the headers,
/// the payload, a CRC of all of it (the CRCs are not checked here: the connection is TLS).
pub fn take_frames(buffer: &mut Vec<u8>) -> Vec<Frame> {
    let mut out = Vec::new();
    loop {
        if buffer.len() < 12 {
            break;
        }
        let total = u32::from_be_bytes([buffer[0], buffer[1], buffer[2], buffer[3]]) as usize;
        let headers_len = u32::from_be_bytes([buffer[4], buffer[5], buffer[6], buffer[7]]) as usize;
        if total < 16 || headers_len > total - 16 || buffer.len() < total {
            break;
        }
        let headers = &buffer[12..12 + headers_len];
        let payload = buffer[12 + headers_len..total - 4].to_vec();
        let mut kind = String::new();
        let mut message_type = String::new();
        let mut error_message = None;
        let mut at = 0usize;
        while at < headers.len() {
            let name_len = headers[at] as usize;
            at += 1;
            let Some(name_end) = at.checked_add(name_len) else { break };
            let Some(name_bytes) = headers.get(at..name_end) else { break };
            let name = String::from_utf8_lossy(name_bytes).into_owned();
            at = name_end;
            let Some(&value_type) = headers.get(at) else { break };
            at += 1;
            match value_type {
                // 0: bool true, 1: bool false (0-byte payload)
                0 | 1 => {}
                // 2: int8
                2 => {
                    let Some(next) = at.checked_add(1).filter(|&n| n <= headers.len()) else { break };
                    at = next;
                }
                // 3: int16
                3 => {
                    let Some(next) = at.checked_add(2).filter(|&n| n <= headers.len()) else { break };
                    at = next;
                }
                // 4: int32
                4 => {
                    let Some(next) = at.checked_add(4).filter(|&n| n <= headers.len()) else { break };
                    at = next;
                }
                // 5: int64, 8: timestamp
                5 | 8 => {
                    let Some(next) = at.checked_add(8).filter(|&n| n <= headers.len()) else { break };
                    at = next;
                }
                // 9: uuid
                9 => {
                    let Some(next) = at.checked_add(16).filter(|&n| n <= headers.len()) else { break };
                    at = next;
                }
                // 6: byte array (2-byte big-endian length + bytes)
                6 => {
                    let Some(len_end) = at.checked_add(2) else { break };
                    let Some(len_bytes) = headers.get(at..len_end) else { break };
                    let len = u16::from_be_bytes([len_bytes[0], len_bytes[1]]) as usize;
                    let Some(next) = len_end.checked_add(len).filter(|&n| n <= headers.len()) else { break };
                    at = next;
                }
                // 7: UTF-8 string (2-byte big-endian length + bytes)
                7 => {
                    let Some(len_end) = at.checked_add(2) else { break };
                    let Some(len_bytes) = headers.get(at..len_end) else { break };
                    let len = u16::from_be_bytes([len_bytes[0], len_bytes[1]]) as usize;
                    let Some(next) = len_end.checked_add(len) else { break };
                    let Some(val_bytes) = headers.get(len_end..next) else { break };
                    let value = String::from_utf8_lossy(val_bytes).into_owned();
                    at = next;
                    match name.as_str() {
                        ":event-type" | ":exception-type" => kind = value,
                        ":message-type" => message_type = value,
                        ":error-code" => {
                            if kind.is_empty() {
                                kind = value;
                            }
                        }
                        ":error-message" => error_message = Some(value),
                        _ => {}
                    }
                }
                _ => break,
            }
        }
        out.push(Frame { kind, message_type, error_message, payload });
        buffer.drain(..total);
    }
    out
}

/// The text of a `contentBlockDelta` frame of `converse-stream`.
pub fn converse_text(frame: &Frame) -> Option<String> {
    if frame.kind != "contentBlockDelta" {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&frame.payload).ok()?;
    value.pointer("/delta/text").and_then(|t| t.as_str()).map(str::to_string)
}

fn format_stream_error(kind: &str, msg: &str) -> String {
    if !kind.is_empty() && msg != kind && !msg.contains(kind) {
        format!("{kind}: {msg}")
    } else {
        msg.to_string()
    }
}

/// What a frame of `converse-stream` says, as the pieces of the answer (`chat.rs`).
pub fn converse_pieces(frame: &Frame) -> Vec<super::chat::Piece> {
    use super::chat::Piece;
    let value: serde_json::Value = serde_json::from_slice(&frame.payload).unwrap_or_default();
    let payload_msg = value
        .get("message")
        .or_else(|| value.get("Message"))
        .and_then(|m| m.as_str())
        .filter(|s| !s.is_empty());
    if frame.message_type == "exception" || frame.message_type == "error" {
        let msg = payload_msg
            .or_else(|| frame.error_message.as_deref().filter(|s| !s.is_empty()))
            .or_else(|| (!frame.kind.is_empty()).then_some(frame.kind.as_str()))
            .unwrap_or("Bedrock stream error");
        return vec![Piece::Failed(format_stream_error(&frame.kind, msg))];
    }
    let index = value.get("contentBlockIndex").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
    match frame.kind.as_str() {
        "contentBlockDelta" => {
            let mut out = Vec::new();
            if let Some(rc) = value.pointer("/delta/reasoningContent") {
                let text = rc.get("text").and_then(|t| t.as_str()).filter(|t| !t.is_empty()).map(str::to_string);
                let signature = rc.get("signature").and_then(|s| s.as_str()).filter(|s| !s.is_empty()).map(str::to_string);
                let redacted = rc.get("redactedContent").and_then(|r| r.as_str()).filter(|r| !r.is_empty()).map(str::to_string);
                if text.is_some() || signature.is_some() || redacted.is_some() {
                    out.push(Piece::Reasoning { index, text, signature, redacted });
                }
            }
            if let Some(text) = value.pointer("/delta/text").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                out.push(Piece::Text(text.to_string()));
            }
            if let Some(tool_input) = value.pointer("/delta/toolUse/input") {
                if let Some(input) = tool_input.as_str() {
                    out.push(Piece::Call { index, id: None, name: None, args: input.to_string(), thought_signature: None });
                } else if tool_input.is_object() {
                    out.push(Piece::Call { index, id: None, name: None, args: tool_input.to_string(), thought_signature: None });
                }
            }
            out
        }
        "contentBlockStart" => match value.pointer("/start/toolUse") {
            Some(tool) => vec![Piece::Call { index, id: tool.get("toolUseId").and_then(|t| t.as_str()).map(str::to_string), name: tool.get("name").and_then(|t| t.as_str()).map(str::to_string), args: String::new(), thought_signature: None }],
            None => Vec::new(),
        },
        "messageStop" => match value.get("stopReason").and_then(|s| s.as_str()) {
            Some(reason @ ("malformed_tool_use" | "malformed_model_output" | "content_filtered" | "guardrail_intervened" | "model_context_window_exceeded")) => {
                vec![Piece::Failed(format!("Bedrock stopped generating (stopReason: {reason})"))]
            }
            _ => vec![Piece::Done],
        },
        kind if kind.ends_with("Exception") || kind.ends_with("Error") => {
            let msg = payload_msg
                .or_else(|| frame.error_message.as_deref().filter(|s| !s.is_empty()))
                .unwrap_or(kind);
            vec![Piece::Failed(format_stream_error(kind, msg))]
        }
        _ => Vec::new(),
    }
}

/// Parse an AWS Coral JSON error payload (including HTTP 200 `Output.__type` from control-plane endpoints).
#[cfg(not(target_family = "wasm"))]
pub(crate) fn parse_bedrock_coral_error(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    if let Some(kind) = value.pointer("/Output/__type").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        return Some(kind.to_string());
    }
    if value.pointer("/output/message").is_none()
        && let Some(kind) = value.get("__type").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
    {
        return Some(kind.to_string());
    }
    None
}

/// Whether Bedrock returned HTTP 400 indicating the bare model ID requires a cross-Region inference profile.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn is_bedrock_inference_profile_required(status: u32, body: &str) -> bool {
    if status != 400 {
        return false;
    }
    let normalized = body.replace(['\u{2019}', '\u{2018}'], "'").to_ascii_lowercase();
    normalized.contains("on-demand throughput isn't supported")
        || (normalized.contains("on-demand throughput") && normalized.contains("inference profile"))
}

/// Try a regional profile for an unavailable global profile. Payload validation applies to every profile.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn is_bedrock_global_profile_retry(model: &str, status: u32, body: &str) -> bool {
    model.starts_with("global.")
        && (status == 403 || (status == 400 && body.to_ascii_lowercase().contains("model identifier is invalid")))
}

#[cfg(all(test, not(target_family = "wasm")))]
#[test]
fn bedrock_global_profile_retry_excludes_tool_schema_errors() {
    let model = "global.anthropic.claude-opus-5-5";
    assert!(!is_bedrock_global_profile_retry(model, 400, "tools.71.custom.input_schema: input_schema does not support oneOf, allOf, or anyOf at the top level"));
    assert!(is_bedrock_global_profile_retry(model, 400, "The provided model identifier is invalid."));
    assert!(is_bedrock_global_profile_retry(model, 403, "Access denied"));
    assert!(!is_bedrock_global_profile_retry("jp.anthropic.claude-opus-5-5", 403, "Access denied"));
}

/// Active AWS Bedrock inference profile metadata from `ListInferenceProfiles`.
#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BedrockInferenceProfile {
    pub id: String,
    pub arn: String,
    pub profile_type: String,
    pub model_ids: Vec<String>,
}

#[cfg(not(target_family = "wasm"))]
impl BedrockInferenceProfile {
    /// Model identifier expected by Bedrock Runtime Converse (`inferenceProfileArn` for application profiles, `inferenceProfileId` for system-defined profiles).
    pub fn invocable_id(&self) -> &str {
        if self.profile_type.eq_ignore_ascii_case("APPLICATION") && !self.arn.is_empty() {
            &self.arn
        } else if !self.id.is_empty() {
            &self.id
        } else {
            &self.arn
        }
    }
}

/// Parse an AWS Bedrock `ListInferenceProfiles` (`GET /inference-profiles`) response into active profile summaries and next pagination token.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn parse_bedrock_inference_profile_summaries(body: &str) -> (Vec<BedrockInferenceProfile>, Option<String>) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return (Vec::new(), None);
    };
    let profiles = value
        .get("inferenceProfileSummaries")
        .and_then(|s| s.as_array())
        .map(|items| {
            items
                .iter()
                .filter(|item| item.get("status").and_then(|s| s.as_str()).is_none_or(|s| s == "ACTIVE"))
                .filter_map(|item| {
                    let id = item
                        .get("inferenceProfileId")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_string();
                    let arn = item
                        .get("inferenceProfileArn")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_string();
                    if id.is_empty() && arn.is_empty() {
                        return None;
                    }
                    let profile_type = item
                        .get("type")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("SYSTEM_DEFINED")
                        .to_string();
                    let mut model_ids = Vec::new();
                    if let Some(models) = item.get("models").and_then(|m| m.as_array()) {
                        for entry in models {
                            if let Some(model_arn) = entry.get("modelArn").and_then(|a| a.as_str())
                                && let Some((_, model_id)) = model_arn.split_once("foundation-model/")
                            {
                                let model_id = model_id.trim();
                                if !model_id.is_empty() && !model_ids.iter().any(|m| m == model_id) {
                                    model_ids.push(model_id.to_string());
                                }
                            }
                        }
                    }
                    Some(BedrockInferenceProfile {
                        id,
                        arn,
                        profile_type,
                        model_ids,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let next = value
        .get("nextToken")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (profiles, next)
}

/// Parse an AWS Bedrock `ListInferenceProfiles` (`GET /inference-profiles`) response into active invocable profile IDs/ARNs and next pagination token.
#[cfg(all(test, not(target_family = "wasm")))]
pub(crate) fn parse_bedrock_inference_profiles(body: &str) -> (Vec<String>, Option<String>) {
    let (profiles, next) = parse_bedrock_inference_profile_summaries(body);
    let ids = profiles
        .into_iter()
        .map(|p| p.invocable_id().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    (ids, next)
}

/// The region a Bedrock connection signs for: the one typed, else `AWS_REGION` or `AWS_DEFAULT_REGION`, else the profile's `region`, else `us-east-1`.
pub fn region_or_default(typed: &str, source: &dyn AwsSource) -> String {
    region_for_profile(typed, "", source)
}

fn base_path_prefix(base: &super::connection::CheckedUrl) -> &str {
    let after_scheme = base.url.split_once("://").map(|(_, rest)| rest).unwrap_or("");
    let tail = after_scheme.strip_prefix(&base.host_port).unwrap_or("");
    tail.split(['?', '#']).next().unwrap_or("").trim_end_matches('/')
}

/// Sign a `GET` request to Bedrock's control plane (e.g. `ListInferenceProfiles`).
#[cfg(not(target_family = "wasm"))]
pub(crate) fn bedrock_control_get_request(
    base: &super::connection::CheckedUrl,
    path: &str,
    query: &str,
    region: &str,
    profile: &str,
    now_secs: u64,
    source: &dyn AwsSource,
) -> Result<super::client::Request, CredentialsError> {
    let prefix = base.url.trim_end_matches('/');
    let url = if query.is_empty() {
        format!("{prefix}{path}")
    } else {
        format!("{prefix}{path}?{query}")
    };
    if profile.trim().is_empty()
        && let Some(token) = source.var("AWS_BEARER_TOKEN_BEDROCK")
    {
        return Ok(super::client::Request {
            method: "GET",
            url,
            headers: vec![("Authorization".to_string(), format!("Bearer {token}"))],
            body: None,
            max_seconds: 15,
            stream: false,
        });
    }
    let http = |method: &str, url: &str, headers: &[(String, String)], req_body: Option<&[u8]>| -> Result<(u32, String), String> {
        http_exchange(method, url, headers, req_body, Duration::from_secs(20))
    };
    let explicit = (!profile.trim().is_empty()).then_some(profile);
    let credentials = resolve_for_profile(source, explicit, &http, now_secs)?;
    let full_path = format!("{}{path}", base_path_prefix(base));
    let host = canonical_host(base);
    let headers = sign_v4("GET", &host, &full_path, query, &[], b"", region, "bedrock", &credentials, &amz_date(now_secs));
    Ok(super::client::Request { method: "GET", url, headers, body: None, max_seconds: 15, stream: false })
}

/// The signed request of one Bedrock operation (`converse-stream`, `converse`): the credentials are resolved now (the environment, the profile, STS `AssumeRole`, the SSO login),
/// the body and the headers are signed. `base` is the runtime's address (checked by the caller); `now_secs` is the time (seconds since 1970).
#[allow(clippy::too_many_arguments)]
pub(crate) fn bedrock_request(
    base: &super::connection::CheckedUrl,
    model: &str,
    operation: &str,
    region: &str,
    profile: &str,
    body: String,
    stream: bool,
    now_secs: u64,
    source: &dyn AwsSource,
) -> Result<super::client::Request, CredentialsError> {
    let op_path = format!("/model/{}/{operation}", encode_segment(model));
    let prefix = base.url.trim_end_matches('/');
    // A Bedrock API key (`AWS_BEARER_TOKEN_BEDROCK`): sent as a bearer token when no explicit profile is selected.
    if profile.trim().is_empty()
        && let Some(token) = source.var("AWS_BEARER_TOKEN_BEDROCK")
    {
        let mut headers = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Authorization".to_string(), format!("Bearer {token}")),
        ];
        if stream {
            headers.push(("Accept".to_string(), "application/vnd.amazon.eventstream".to_string()));
        }
        return Ok(super::client::Request { method: "POST", url: format!("{prefix}{op_path}"), headers, body: Some(body), max_seconds: 300, stream });
    }
    let http = |method: &str, url: &str, headers: &[(String, String)], req_body: Option<&[u8]>| -> Result<(u32, String), String> {
        #[cfg(not(target_family = "wasm"))]
        {
            http_exchange(method, url, headers, req_body, Duration::from_secs(20))
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = (method, url, headers, req_body);
            Err("AWS credential HTTP requests are unavailable in the browser".into())
        }
    };
    let explicit = (!profile.trim().is_empty()).then_some(profile);
    let credentials = resolve_for_profile(source, explicit, &http, now_secs)?;
    let full_path = format!("{}{op_path}", base_path_prefix(base));
    let host = canonical_host(base);
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    let signed = if stream {
        headers.push(("Accept".to_string(), "application/vnd.amazon.eventstream".to_string()));
        sign_v4(
            "POST",
            &host,
            &full_path,
            "",
            &[("accept", "application/vnd.amazon.eventstream"), ("content-type", "application/json")],
            body.as_bytes(),
            region,
            "bedrock",
            &credentials,
            &amz_date(now_secs),
        )
    } else {
        sign_v4(
            "POST",
            &host,
            &full_path,
            "",
            &[("content-type", "application/json")],
            body.as_bytes(),
            region,
            "bedrock",
            &credentials,
            &amz_date(now_secs),
        )
    };
    headers.extend(signed);
    Ok(super::client::Request { method: "POST", url: format!("{prefix}{op_path}"), headers, body: Some(body), max_seconds: 300, stream })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// K10: the signature is the one AWS publishes for its test suite ("get-vanilla"): the same keys, date, region, service and request.
    #[test]
    fn ai229_sigv4_known_vector() {
        let _env = crate::test_env::settings_folder();
        let credentials = AwsCredentials { access_key: "AKIDEXAMPLE".into(), secret_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(), session_token: None };
        let headers = sign_v4("GET", "example.amazonaws.com", "/", "", &[], b"", "us-east-1", "service", &credentials, "20150830T123600Z");
        let auth = headers.iter().find(|(k, _)| k == "Authorization").map(|(_, v)| v.as_str()).unwrap();
        assert_eq!(auth, "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31");
        // Temporary credentials add their token to the signed headers.
        let temporary = AwsCredentials { session_token: Some("TOKEN".into()), ..credentials };
        let headers = sign_v4("POST", "bedrock-runtime.us-east-1.amazonaws.com", "/model/m:1/converse-stream", "", &[("content-type", "application/json")], b"{}", "us-east-1", "bedrock", &temporary, "20260101T000000Z");
        let auth = headers.iter().find(|(k, _)| k == "Authorization").map(|(_, v)| v.as_str()).unwrap();
        assert!(auth.contains("SignedHeaders=content-type;host;x-amz-date;x-amz-security-token"), "{auth}");
        assert!(headers.iter().any(|(k, v)| k == "x-amz-security-token" && v == "TOKEN"));
    }

    /// A source that counts what is asked of it.
    struct Counting {
        vars: Vec<(&'static str, &'static str)>,
        file: Option<&'static str>,
        asked: Cell<usize>,
    }

    impl AwsSource for Counting {
        fn var(&self, name: &str) -> Option<String> {
            self.asked.set(self.asked.get() + 1);
            self.vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
        }
        fn aws_file(&self, _name: &str) -> Option<String> {
            self.asked.set(self.asked.get() + 1);
            self.file.map(str::to_string)
        }
    }

    /// K10: nothing is read until the credentials are asked for; then the environment's keys, else the profile's, are used; the secrets are not in the debug text.
    #[test]
    fn ai229_bedrock_reads_aws_files_only_on_connect() {
        let _env = crate::test_env::settings_folder();
        let source = Counting { vars: vec![("AWS_PROFILE", "work")], file: Some("[default]\naws_access_key_id = AKD\naws_secret_access_key = SD\n\n[work]\naws_access_key_id = AKW\naws_secret_access_key = SW\naws_session_token = TW\n"), asked: Cell::new(0) };
        assert_eq!(source.asked.get(), 0, "making the source reads nothing");
        let credentials = resolve_credentials(&source).unwrap();
        assert!(source.asked.get() > 0);
        assert_eq!((credentials.access_key.as_str(), credentials.secret_key.as_str(), credentials.session_token.as_deref()), ("AKW", "SW", Some("TW")), "the profile AWS_PROFILE names");
        let shown = format!("{credentials:?}");
        assert!(!shown.contains("SW") && !shown.contains("TW"), "{shown}");
        // The environment's keys come first.
        let env = Counting { vars: vec![("AWS_ACCESS_KEY_ID", "AKE"), ("AWS_SECRET_ACCESS_KEY", "SE")], file: None, asked: Cell::new(0) };
        assert_eq!(resolve_credentials(&env).unwrap().access_key, "AKE");
        // None: the name of the profile that was looked for.
        let none = Counting { vars: vec![], file: None, asked: Cell::new(0) };
        assert_eq!(resolve_credentials(&none), Err(CredentialsError::NotFound("default".into())));
    }

    /// K10: the answer's frames are read from bytes that come in any pieces, and the text is taken from the deltas; a token or key made from them is not kept (nothing
    /// here writes: the credentials are values in memory).
    #[test]
    fn ai229_bedrock_token_not_persisted() {
        let _env = crate::test_env::settings_folder();
        fn frame(kind: &str, payload: &str) -> Vec<u8> {
            let mut headers = Vec::new();
            for (name, value) in [(":event-type", kind), (":content-type", "application/json")] {
                headers.push(name.len() as u8);
                headers.extend_from_slice(name.as_bytes());
                headers.push(7);
                headers.extend_from_slice(&(value.len() as u16).to_be_bytes());
                headers.extend_from_slice(value.as_bytes());
            }
            let total = 12 + headers.len() + payload.len() + 4;
            let mut out = Vec::new();
            out.extend_from_slice(&(total as u32).to_be_bytes());
            out.extend_from_slice(&(headers.len() as u32).to_be_bytes());
            out.extend_from_slice(&[0, 0, 0, 0]);
            out.extend_from_slice(&headers);
            out.extend_from_slice(payload.as_bytes());
            out.extend_from_slice(&[0, 0, 0, 0]);
            out
        }
        let mut bytes = frame("contentBlockDelta", r#"{"delta":{"text":"こんにちは"}}"#);
        bytes.extend(frame("messageStop", "{}"));
        for size in [1usize, 5, 13, 1000] {
            let mut buffer = Vec::new();
            let mut frames = Vec::new();
            for chunk in bytes.chunks(size) {
                buffer.extend_from_slice(chunk);
                frames.extend(take_frames(&mut buffer));
            }
            assert_eq!(frames.len(), 2, "chunks of {size}");
            assert_eq!(converse_text(&frames[0]).as_deref(), Some("こんにちは"));
            assert_eq!(frames[1].kind, "messageStop");
            assert!(buffer.is_empty());
        }
    }

    fn event_frame(kind: &str, payload: &str) -> Vec<u8> {
        let mut headers = Vec::new();
        for (name, value) in [(":event-type", kind), (":content-type", "application/json")] {
            headers.push(name.len() as u8);
            headers.extend_from_slice(name.as_bytes());
            headers.push(7);
            headers.extend_from_slice(&(value.len() as u16).to_be_bytes());
            headers.extend_from_slice(value.as_bytes());
        }
        let total = 12 + headers.len() + payload.len() + 4;
        let mut out = Vec::new();
        out.extend_from_slice(&(total as u32).to_be_bytes());
        out.extend_from_slice(&(headers.len() as u32).to_be_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&headers);
        out.extend_from_slice(payload.as_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out
    }

    /// Serializes the tests that set the AWS variables.
    static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Bedrock round trip against the fake runtime on this computer: the request is signed (the fake recomputes the signature from what it received and the
    /// keys: it is the same one, the model's `:` double-encoded in the canonical path), the temporary token is in its header, no secret is in the request, and the answer's
    /// frames come out as text; a tool call comes out too. Nothing goes to AWS.
    #[test]
    fn ai229_bedrock_signed_stream_and_tool_call() {
        let _env = crate::test_env::settings_folder();
        use crate::ai::chat::{self, ChatMsg, Item, Target};
        use crate::ai::client::fake::{FakeAi, Recorded};
        use crate::ai::connection::Service;
        use crate::ai::tools::ToolDef;
        use std::sync::Arc;
        let _lock = ENV.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the tests that set these variables hold `ENV`.
        unsafe {
            std::env::set_var("AWS_ACCESS_KEY_ID", "AKIDTEST");
            std::env::set_var("AWS_SECRET_ACCESS_KEY", "SECRET-TEST-KEY-9");
            std::env::set_var("AWS_SESSION_TOKEN", "TOKEN-TEST");
            std::env::remove_var("AWS_PROFILE");
        }
        let answer = Arc::new(|r: &Recorded| {
            let wants_tool = r.body.contains("toolConfig") && r.body.contains("use the tool") && !r.body.contains("toolResult");
            let mut out = Vec::new();
            if wants_tool {
                out.extend(event_frame("contentBlockStart", r#"{"contentBlockIndex":1,"start":{"toolUse":{"toolUseId":"tu-1","name":"xlsx_get_cells"}}}"#));
                out.extend(event_frame("contentBlockDelta", r#"{"contentBlockIndex":1,"delta":{"toolUse":{"input":"{\"sheet\":"}}}"#));
                out.extend(event_frame("contentBlockDelta", r#"{"contentBlockIndex":1,"delta":{"toolUse":{"input":"\"S1\"}"}}}"#));
            } else {
                out.extend(event_frame("contentBlockDelta", r#"{"contentBlockIndex":0,"delta":{"text":"こん"}}"#));
                out.extend(event_frame("contentBlockDelta", r#"{"contentBlockIndex":0,"delta":{"text":"にちは"}}"#));
            }
            out.extend(event_frame("messageStop", r#"{"stopReason":"end_turn"}"#));
            (200, out, vec![])
        });
        let fake = FakeAi::start_bytes(answer);
        let tools = vec![ToolDef { name: "xlsx_get_cells".into(), description: "cells".into(), parameters: serde_json::json!({"type": "object", "properties": {"sheet": {"type": "string"}}}), edits: false }];
        let target = Target { service: Service::Bedrock, base_url: fake.url(), model: "anthropic.claude-test-v1:0".into(), key: String::new(), tools: tools.clone(), guide: String::new(), web_search: false, region: "ap-northeast-1".into(), aws_profile: String::new(), openai: Default::default(), host: None };
        let collect = |stream: &chat::Stream| {
            let (mut text, mut calls) = (String::new(), Vec::new());
            while let Ok(item) = stream.rx.recv_timeout(std::time::Duration::from_secs(20)) {
                match item {
                    Item::Text(t) => text.push_str(&t),
                    Item::Reasoning(_) => {}
                    Item::Done(c) => {
                        calls = c;
                        break;
                    }
                    Item::Error(e) => panic!("{e:?}"),
                }
            }
            (text, calls)
        };
        let (text, _) = collect(&chat::start(&target, &[ChatMsg::user("hello")]).unwrap());
        assert_eq!(text, "こんにちは");
        let request = fake.all()[0].clone();
        assert_eq!(request.path, "/model/anthropic.claude-test-v1%3A0/converse-stream");
        let header = |name: &str| request.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
        assert_eq!(header("x-amz-security-token").as_deref(), Some("TOKEN-TEST"));
        assert_eq!(header("accept").as_deref(), Some("application/vnd.amazon.eventstream"));
        // The signature is the one the keys make for what was received.
        let credentials = AwsCredentials { access_key: "AKIDTEST".into(), secret_key: "SECRET-TEST-KEY-9".into(), session_token: Some("TOKEN-TEST".into()) };
        let expected = sign_v4("POST", &header("host").unwrap(), &request.path, "", &[("accept", "application/vnd.amazon.eventstream"), ("content-type", "application/json")], request.body.as_bytes(), "ap-northeast-1", "bedrock", &credentials, &header("x-amz-date").unwrap());
        assert_eq!(header("authorization"), expected.iter().find(|(k, _)| k == "Authorization").map(|(_, v)| v.clone()), "the signature");
        assert!(!request.headers.iter().any(|(_, v)| v.contains("SECRET-TEST-KEY-9")) && !request.body.contains("SECRET-TEST-KEY-9"), "the secret key is nowhere in the request");
        // A tool call.
        let (_, calls) = collect(&chat::start(&target, &[ChatMsg::user("use the tool")]).unwrap());
        assert_eq!(calls.len(), 1);
        assert_eq!((calls[0].id.as_str(), calls[0].name.as_str(), calls[0].args.as_str()), ("tu-1", "xlsx_get_cells", r#"{"sheet":"S1"}"#));
        // The next request carries the call and its result in Bedrock's shape.
        let history = vec![ChatMsg::user("use the tool"), ChatMsg::assistant_calls("", calls.clone()), ChatMsg::tool_result(&calls[0], "{\"cells\":1}")];
        let _ = collect(&chat::start(&target, &history).unwrap());
        let body: serde_json::Value = serde_json::from_str(&fake.all().last().unwrap().body).unwrap();
        assert_eq!(body["messages"][1]["content"][0]["toolUse"]["toolUseId"], "tu-1");
        assert_eq!(body["messages"][2]["content"][0]["toolResult"]["toolUseId"], "tu-1");
        assert!(body["toolConfig"]["tools"][0]["toolSpec"]["name"] == "xlsx_get_cells");
        // SAFETY: as above.
        unsafe {
            for name in ["AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN"] {
                std::env::remove_var(name);
            }
        }
    }

    /// A source with files of its own (no variables but the portal's address).
    struct Files {
        portal: String,
        files: Vec<(String, String)>,
    }

    impl AwsSource for Files {
        fn var(&self, name: &str) -> Option<String> {
            (name == "AWS_ENDPOINT_URL_SSO").then(|| self.portal.clone())
        }
        fn aws_file(&self, name: &str) -> Option<String> {
            self.files.iter().find(|(n, _)| n == name).map(|(_, t)| t.clone())
        }
    }

    /// K10: an SSO profile: the token cached by `aws sso login` (the file named by the SHA-1 of the session's name) is sent to the portal (the fake on this computer), which gives
    /// the role's credentials. Nothing is written; with no cached token, or one the portal refuses, the answer says to sign in.
    #[test]
    fn ai229_sso_profile_credentials_from_the_portal() {
        let _env = crate::test_env::settings_folder();
        use crate::ai::client::fake::{FakeAi, Recorded};
        use sha1::{Digest as _, Sha1};
        use std::sync::Arc;
        let portal = FakeAi::start(Arc::new(|r: &Recorded| {
            let token = r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-amz-sso_bearer_token")).map(|(_, v)| v.clone()).unwrap_or_default();
            if token == "tok-good" && r.path.starts_with("/federation/credentials?account_id=123456789012&role_name=Dev%20Role") {
                (200, r#"{"roleCredentials":{"accessKeyId":"ROLEKEY","secretAccessKey":"ROLESECRET","sessionToken":"ROLETOKEN","expiration":1}}"#.to_string(), vec![])
            } else {
                (401, r#"{"message":"expired"}"#.to_string(), vec![])
            }
        }));
        let cache_name = |session: &str| format!("sso/cache/{}.json", Sha1::digest(session.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>());
        let config = "[profile dev]\nsso_session = corp\nsso_account_id = 123456789012\nsso_role_name = Dev Role\n\n[sso-session corp]\nsso_start_url = https://corp.awsapps.com/start\nsso_region = ap-northeast-1\n";
        let get = |url: &str, headers: &[(String, String)]| {
            let request = crate::ai::client::Request { method: "GET", url: url.to_string(), headers: headers.to_vec(), body: None, max_seconds: 10, stream: false };
            crate::ai::client::run(&request).map(|a| (a.status, a.body)).map_err(|e| e.detail)
        };
        let source = Files { portal: portal.url(), files: vec![("config".into(), config.into()), (cache_name("corp"), r#"{"accessToken":"tok-good","expiresAt":"2999-01-01T00:00:00Z"}"#.into())] };
        let credentials = resolve_sso(&source, "dev", &get).unwrap();
        assert_eq!((credentials.access_key.as_str(), credentials.secret_key.as_str(), credentials.session_token.as_deref()), ("ROLEKEY", "ROLESECRET", Some("ROLETOKEN")));
        assert_eq!(portal.count(), 1);
        // A refused token and no token say to sign in.
        let refused = Files { portal: portal.url(), files: vec![("config".into(), config.into()), (cache_name("corp"), r#"{"accessToken":"tok-old"}"#.into())] };
        assert_eq!(resolve_sso(&refused, "dev", &get), Err(CredentialsError::SsoLoginNeeded("dev".into())));
        let none = Files { portal: portal.url(), files: vec![("config".into(), config.into())] };
        assert_eq!(resolve_sso(&none, "dev", &get), Err(CredentialsError::SsoLoginNeeded("dev".into())));
    }

    #[test]
    fn the_utc_date_of_a_time() {
        let _env = crate::test_env::settings_folder();
        assert_eq!(amz_date(0), "19700101T000000Z");
        assert_eq!(amz_date(1_440_938_160), "20150830T123600Z");
        assert_eq!(amz_date(1_709_164_799), "20240228T235959Z");
        assert_eq!(amz_date(1_709_164_800), "20240229T000000Z", "a leap day");
    }

    /// The test connection of a Bedrock connection: one signed question to the fake runtime; with no credentials it says so and sends nothing.
    #[test]
    fn ai229_bedrock_test_connection() {
        let _env = crate::test_env::settings_folder();
        use crate::ai::client::fake::{FakeAi, Recorded};
        use crate::ai::client::{TestTarget, test_connection};
        use crate::ai::connection::Service;
        use std::sync::Arc;
        let _lock = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fake = FakeAi::start(Arc::new(|_: &Recorded| (200, r#"{"output":{"message":{"content":[{"text":"OK"}]}}}"#.to_string(), vec![])));
        let target = TestTarget { service: Service::Bedrock, base_url: fake.url(), model: "m:1".into(), key: String::new(), region: "us-east-1".into(), aws_profile: String::new(), format: Default::default(), connection_id: None, max_seconds: 8 };
        let (home, profile_dir) = (std::env::var_os("HOME"), std::env::var_os("USERPROFILE"));
        // SAFETY: the tests that set these variables hold ENV.
        unsafe {
            std::env::remove_var("AWS_ACCESS_KEY_ID");
            std::env::remove_var("AWS_SECRET_ACCESS_KEY");
            std::env::remove_var("AWS_PROFILE");
            std::env::set_var("USERPROFILE", std::env::temp_dir().join("ibis-no-aws-home"));
            std::env::set_var("HOME", std::env::temp_dir().join("ibis-no-aws-home"));
        }
        let error = test_connection(&target).unwrap_err();
        assert_eq!(error.summary, "shell.ai.error.aws-credentials");
        assert_eq!(fake.count(), 0, "nothing was sent without credentials");
        let automatic = TestTarget { base_url: String::new(), ..target.clone() };
        assert_eq!(test_connection(&automatic).unwrap_err().summary, "shell.ai.error.aws-credentials");
        unsafe {
            std::env::set_var("AWS_ACCESS_KEY_ID", "AKIDTEST2");
            std::env::set_var("AWS_SECRET_ACCESS_KEY", "SECRET2");
        }
        let ok = test_connection(&target).expect("connects");
        assert_eq!(ok.model, "m:1");
        assert_eq!(fake.all()[0].path, "/model/m%3A1/converse");
        unsafe {
            std::env::remove_var("AWS_ACCESS_KEY_ID");
            std::env::remove_var("AWS_SECRET_ACCESS_KEY");
            match home {
                Some(v) => std::env::set_var("HOME", v),
                None => std::env::remove_var("HOME"),
            }
            match profile_dir {
                Some(v) => std::env::set_var("USERPROFILE", v),
                None => std::env::remove_var("USERPROFILE"),
            }
        }
    }

    /// (AM7) Bedrock's refusals on the test connection (each told with its own words and the model id asked first): 403 (signature, permission), 400 `ValidationException` (the model id is not valid), 429 `ThrottlingException`,
    /// 403 for a region that does not have the model; the secret key and the signature are in no word of it.
    #[test]
    fn am7_bedrock_failures_are_told_with_the_model_and_no_secret() {
        let _env = crate::test_env::settings_folder();
        use crate::ai::client::fake::{FakeAi, Recorded};
        use crate::ai::client::{TestTarget, test_connection};
        use crate::ai::connection::Service;
        use std::sync::Arc;
        let _lock = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let (home, profile_dir) = (std::env::var_os("HOME"), std::env::var_os("USERPROFILE"));
        // SAFETY: the tests that set these variables hold ENV.
        unsafe {
            std::env::set_var("AWS_ACCESS_KEY_ID", "AKIDTEST7");
            std::env::set_var("AWS_SECRET_ACCESS_KEY", "SECRETVALUE7");
            std::env::remove_var("AWS_PROFILE");
            std::env::remove_var("AWS_BEARER_TOKEN_BEDROCK");
        }
        let cases = [
            (403u16, r#"{"message":"The security token included in the request is invalid."}"#, "shell.ai.error.key", "security token"),
            (400, r#"{"message":"The provided model identifier is invalid.","__type":"ValidationException"}"#, "shell.ai.error.other", "model identifier is invalid"),
            (429, r#"{"message":"Too many requests, please wait before trying again.","__type":"ThrottlingException"}"#, "shell.ai.error.rate-limit", "Too many requests"),
            (403, r#"{"message":"Invocation of model ID m:1 with on-demand throughput isn't supported in this region."}"#, "shell.ai.error.key", "isn't supported in this region"),
        ];
        for (status, body, summary, word) in cases {
            let fake = FakeAi::start(Arc::new(move |_: &Recorded| (status, body.to_string(), vec![])));
            let target = TestTarget { service: Service::Bedrock, base_url: fake.url(), model: "m:1".into(), key: String::new(), region: "us-east-1".into(), aws_profile: String::new(), format: Default::default(), connection_id: None, max_seconds: 8 };
            let error = test_connection(&target).unwrap_err();
            assert_eq!(error.summary, summary, "{status}: {}", error.detail);
            assert!(error.detail.starts_with(&format!("m:1: HTTP {status}")), "the model id asked, then the status: {}", error.detail);
            assert!(error.detail.contains(word), "{status}: the service's words: {}", error.detail);
            assert!(!error.detail.contains("SECRETVALUE7"), "{status}: no secret");
            // The request that was signed carries the access key id and a signature, never the secret.
            let sent = &fake.all()[0];
            assert!(sent.headers.iter().all(|(_, v)| !v.contains("SECRETVALUE7")) && !sent.body.contains("SECRETVALUE7"));
        }
        unsafe {
            std::env::remove_var("AWS_ACCESS_KEY_ID");
            std::env::remove_var("AWS_SECRET_ACCESS_KEY");
            match home {
                Some(v) => std::env::set_var("HOME", v),
                None => std::env::remove_var("HOME"),
            }
            match profile_dir {
                Some(v) => std::env::set_var("USERPROFILE", v),
                None => std::env::remove_var("USERPROFILE"),
            }
        }
    }

    /// A Bedrock API key (`AWS_BEARER_TOKEN_BEDROCK`) is a bearer token and nothing is signed; the region falls back to `AWS_REGION`.
    #[test]
    fn ai229_bedrock_api_key_and_region_default() {
        let _env = crate::test_env::settings_folder();
        let base = crate::ai::connection::check_base_url("http://127.0.0.1:1").unwrap();
        let source = Counting { vars: vec![("AWS_BEARER_TOKEN_BEDROCK", "brk-test"), ("AWS_REGION", "eu-west-1")], file: None, asked: Cell::new(0) };
        let request = bedrock_request(&base, "m:1", "converse", "eu-west-1", "", "{}".into(), false, 0, &source).unwrap();
        assert!(request.headers.iter().any(|(k, v)| k == "Authorization" && v == "Bearer brk-test"));
        assert!(!request.headers.iter().any(|(k, _)| k == "x-amz-date" || k == "x-amz-security-token"), "nothing is signed");
        assert!(request.url.ends_with("/model/m%3A1/converse"));
        assert_eq!(region_or_default("", &source), "eu-west-1");
        assert_eq!(region_or_default(" ap-northeast-1 ", &source), "ap-northeast-1");
        assert_eq!(region_or_default("", &Counting { vars: vec![], file: None, asked: Cell::new(0) }), "us-east-1");
    }

    struct MemAws {
        vars: Vec<(String, String)>,
        files: std::cell::RefCell<std::collections::BTreeMap<String, String>>,
        paths: std::collections::BTreeMap<String, String>,
    }

    impl MemAws {
        fn new(vars: Vec<(&str, &str)>, files: Vec<(&str, &str)>) -> Self {
            Self {
                vars: vars.into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                files: std::cell::RefCell::new(files.into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()),
                paths: std::collections::BTreeMap::new(),
            }
        }
    }

    impl AwsSource for MemAws {
        fn var(&self, name: &str) -> Option<String> {
            self.vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
        }
        fn aws_file(&self, name: &str) -> Option<String> {
            self.files.borrow().get(name).cloned()
        }
        fn write_aws_file(&self, name: &str, content: &str) -> Result<(), String> {
            self.files.borrow_mut().insert(name.to_string(), content.to_string());
            Ok(())
        }
        fn read_path(&self, path: &str) -> Option<String> {
            self.paths.get(path).cloned()
        }
    }

    #[test]
    fn list_profiles_and_nested_ini_subblocks() {
        let config = "\
[default]
region = us-east-1
s3 =
  max_concurrent_requests = 20

[profile   work]
region = ap-northeast-1
sso_session = corp

[sso-session   corp]
sso_start_url = https://corp.awsapps.com/start
sso_region = us-west-2
region = ignore-sso-session
";
        let creds = "\
[work]
aws_access_key_id = AKW
aws_secret_access_key = SW

[sandbox]
aws_access_key_id = AKS
aws_secret_access_key = SS
";
        let src = MemAws::new(vec![], vec![("config", config), ("credentials", creds)]);
        assert_eq!(list_profiles(&src), vec!["default", "sandbox", "work"]);
        assert_eq!(ini_value(config, "default", "region").as_deref(), Some("us-east-1"));
        assert_eq!(ini_value(config, "default", "max_concurrent_requests"), None);
        assert_eq!(ini_value(config, "work", "region").as_deref(), Some("ap-northeast-1"));
        assert_eq!(ini_value(config, "sso-session corp", "sso_region").as_deref(), Some("us-west-2"));
    }

    #[test]
    fn profile_region_inherits_source_profile_and_respects_precedence() {
        let config = "\
[profile base]
region = ap-northeast-1

[profile assumed]
role_arn = arn:aws:iam::123456789012:role/Admin
source_profile = base

[profile custom]
role_arn = arn:aws:iam::123456789012:role/Custom
source_profile = base
region = eu-central-1
";
        let src = MemAws::new(vec![("AWS_REGION", "us-west-2")], vec![("config", config)]);
        assert_eq!(profile_region(&src, "assumed").as_deref(), Some("ap-northeast-1"));
        assert_eq!(profile_region(&src, "custom").as_deref(), Some("eu-central-1"));
        assert_eq!(resolve_profile_region(Some(" ca-central-1 "), Some("custom"), &src).as_deref(), Some("ca-central-1"));
        assert_eq!(resolve_profile_region(None, Some("custom"), &src).as_deref(), Some("us-west-2"));
        let no_env = MemAws::new(vec![], vec![("config", config)]);
        assert_eq!(region_for_profile("", "assumed", &no_env), "ap-northeast-1");
        assert_eq!(region_for_profile("", "missing", &no_env), "us-east-1");
    }

    #[test]
    fn rfc3339_utc_round_trips_and_parses_offsets() {
        assert_eq!(format_rfc3339_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_rfc3339_utc(1_709_164_800), "2024-02-29T00:00:00Z");
        assert_eq!(parse_rfc3339_utc("2024-02-29T00:00:00Z"), Some(1_709_164_800));
        assert_eq!(parse_rfc3339_utc("2024-02-29T09:00:00.123+09:00"), Some(1_709_164_800));
        assert_eq!(parse_rfc3339_utc("2024-02-28T19:00:00-0500"), Some(1_709_164_800));
        assert_eq!(parse_rfc3339_utc("2024-02-29T00:00:00UTC"), Some(1_709_164_800));
    }

    #[test]
    fn resolve_for_profile_isolates_explicit_profile_and_rejects_mfa_or_process() {
        let config = "\
[profile cfgonly]
aws_access_key_id = AKCFG
aws_secret_access_key = SECCFG

[profile mfa]
role_arn = arn:aws:iam::123456789012:role/R
source_profile = cfgonly
mfa_serial = arn:aws:iam::123456789012:mfa/user

[profile proc]
credential_process = /usr/local/bin/custom-creds
";
        let src = MemAws::new(
            vec![("AWS_ACCESS_KEY_ID", "AKENV"), ("AWS_SECRET_ACCESS_KEY", "SECENV")],
            vec![("config", config)],
        );
        let no_http = |_: &str, _: &str, _: &[(String, String)], _: Option<&[u8]>| -> Result<(u32, String), String> {
            Err("unexpected http".into())
        };
        assert_eq!(resolve_for_profile(&src, None, &no_http, 100).unwrap().access_key, "AKENV");
        assert_eq!(resolve_for_profile(&src, Some("cfgonly"), &no_http, 100).unwrap().access_key, "AKCFG");
        match resolve_for_profile(&src, Some("mfa"), &no_http, 100) {
            Err(CredentialsError::NotFound(msg)) => assert!(msg.contains("mfa_serial"), "{msg}"),
            other => panic!("expected mfa_serial NotFound, got {other:?}"),
        }
        match resolve_for_profile(&src, Some("proc"), &no_http, 100) {
            Err(CredentialsError::NotFound(msg)) => assert!(msg.contains("credential_process"), "{msg}"),
            other => panic!("expected credential_process NotFound, got {other:?}"),
        }
    }

    #[test]
    fn sso_refresh_token_handles_expired_and_401_portal_retry() {
        let config = "\
[profile dev]
sso_session = corp
sso_account_id = 123456789012
sso_role_name = BedrockRole

[sso-session corp]
sso_start_url = https://corp.awsapps.com/start
sso_region = us-east-1
";
        let rel = sso_cache_rel_path("corp");
        let expired_cache = serde_json::json!({
            "accessToken": "old-tok",
            "expiresAt": format_rfc3339_utc(100),
            "clientId": "cid-1",
            "clientSecret": "csec-1",
            "refreshToken": "ref-1",
        })
        .to_string();
        let src = MemAws::new(vec![], vec![("config", config), (rel.as_str(), expired_cache.as_str())]);
        let calls = std::cell::RefCell::new(Vec::new());
        let http = |method: &str, url: &str, headers: &[(String, String)], body: Option<&[u8]>| -> Result<(u32, String), String> {
            calls.borrow_mut().push((method.to_string(), url.to_string(), body.map(|b| String::from_utf8_lossy(b).into_owned())));
            if url.ends_with("/token") {
                return Ok((200, r#"{"accessToken":"new-tok","expiresIn":3600,"refreshToken":"ref-2"}"#.to_string()));
            }
            let tok = headers.iter().find(|(k, _)| k == "x-amz-sso_bearer_token").map(|(_, v)| v.as_str());
            if tok == Some("new-tok") {
                Ok((200, r#"{"roleCredentials":{"accessKeyId":"AKNEW","secretAccessKey":"SECNEW","sessionToken":"TOKNEW"}}"#.to_string()))
            } else {
                Ok((401, "expired".to_string()))
            }
        };
        let creds = resolve_for_profile(&src, Some("dev"), &http, 500).unwrap();
        assert_eq!(creds.access_key, "AKNEW");
        assert_eq!(creds.session_token.as_deref(), Some("TOKNEW"));
        assert!(calls.borrow().iter().any(|(_, u, _)| u.ends_with("/token")));
        let saved: serde_json::Value = serde_json::from_str(&src.aws_file(&rel).unwrap()).unwrap();
        assert_eq!(saved["accessToken"], "new-tok");
        assert_eq!(saved["refreshToken"], "ref-2");

        // Now test a valid-looking expiry timestamp that the portal rejects with 401 -> refresh & retry.
        let unrevoked = serde_json::json!({
            "accessToken": "stale-tok",
            "expiresAt": format_rfc3339_utc(9999),
            "clientId": "cid-1",
            "clientSecret": "csec-1",
            "refreshToken": "ref-2",
        })
        .to_string();
        src.write_aws_file(&rel, &unrevoked).unwrap();
        calls.borrow_mut().clear();
        let creds2 = resolve_for_profile(&src, Some("dev"), &http, 500).unwrap();
        assert_eq!(creds2.access_key, "AKNEW");
        assert_eq!(calls.borrow().len(), 3, "portal 401 -> token refresh -> portal 200");
    }

    #[test]
    fn sts_assume_role_xml_web_identity_and_cycle_guard() {
        let config = "\
[profile sso-base]
sso_account_id = 111122223333
sso_role_name = BaseRole
sso_start_url = https://org.awsapps.com/start
sso_region = us-east-1

[profile assume-sso]
role_arn = arn:aws:iam::999988887777:role/TargetRole
source_profile = sso-base
external_id = ext-42
region = ap-northeast-1

[profile webid]
role_arn = arn:aws:iam::999988887777:role/WebRole
web_identity_token_file = /tmp/web-token
region = us-east-1

[profile cycle-a]
role_arn = arn:aws:iam::1:role/A
source_profile = cycle-b

[profile cycle-b]
role_arn = arn:aws:iam::1:role/B
source_profile = cycle-a
";
        let cache_rel = sso_cache_rel_path("https://org.awsapps.com/start");
        let cache = serde_json::json!({"accessToken":"sso-tok","expiresAt":"2999-01-01T00:00:00Z"}).to_string();
        let mut src = MemAws::new(vec![], vec![("config", config), (&cache_rel, &cache)]);
        src.paths.insert("/tmp/web-token".into(), "oidc-jwt-token\n".into());

        let http = |method: &str, url: &str, headers: &[(String, String)], body: Option<&[u8]>| -> Result<(u32, String), String> {
            let body_str = body.map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
            if method == "GET" && url.contains("/federation/credentials") {
                return Ok((200, r#"{"roleCredentials":{"accessKeyId":"AKSSO","secretAccessKey":"SECSSO","sessionToken":"TOKSSO"}}"#.to_string()));
            }
            if body_str.contains("Action=AssumeRole&") {
                assert!(headers.iter().any(|(k, v)| k == "Authorization" && v.contains("AKSSO")));
                assert!(body_str.contains("ExternalId=ext-42"));
                return Ok((200, "<AssumeRoleResponse><AssumeRoleResult><Credentials><AccessKeyId>AKROLE</AccessKeyId><SecretAccessKey>SECROLE</SecretAccessKey><SessionToken>TOKROLE</SessionToken></Credentials></AssumeRoleResult></AssumeRoleResponse>".into()));
            }
            if body_str.contains("Action=AssumeRoleWithWebIdentity") {
                assert!(body_str.contains("WebIdentityToken=oidc-jwt-token"));
                return Ok((200, r#"{"AssumeRoleWithWebIdentityResponse":{"AssumeRoleWithWebIdentityResult":{"Credentials":{"AccessKeyId":"AKWEB","SecretAccessKey":"SECWEB","SessionToken":"TOKWEB"}}}}"#.into()));
            }
            Err(format!("unexpected call {method} {url}"))
        };

        let creds = resolve_for_profile(&src, Some("assume-sso"), &http, 500).unwrap();
        assert_eq!((creds.access_key.as_str(), creds.session_token.as_deref()), ("AKROLE", Some("TOKROLE")));

        let web_creds = resolve_for_profile(&src, Some("webid"), &http, 500).unwrap();
        assert_eq!((web_creds.access_key.as_str(), web_creds.session_token.as_deref()), ("AKWEB", Some("TOKWEB")));

        match resolve_for_profile(&src, Some("cycle-a"), &http, 500) {
            Err(CredentialsError::NotFound(msg)) => assert!(msg.contains("circular"), "{msg}"),
            other => panic!("expected cycle guard error, got {other:?}"),
        }
    }

    #[test]
    fn sso_device_auth_flow_polls_and_saves_cache_file() {
        let config = "\
[profile my-sso]
sso_session = corp
sso_account_id = 123456789012
sso_role_name = ReadWrite

[sso-session corp]
sso_start_url = https://corp.awsapps.com/start
sso_region = ap-northeast-1
";
        let src = MemAws::new(vec![], vec![("config", config)]);
        let info = sso_profile_info(&src, "my-sso").unwrap();
        assert_eq!(info.sso_region, "ap-northeast-1");
        assert!(info.uses_sso_session);

        let poll_count = std::cell::Cell::new(0usize);
        let http = |method: &str, url: &str, _headers: &[(String, String)], body: Option<&[u8]>| -> Result<(u32, String), String> {
            assert_eq!(method, "POST");
            if url.ends_with("/client/register") {
                return Ok((200, r#"{"clientId":"cid","clientSecret":"csec","clientSecretExpiresAt":2000000000}"#.into()));
            }
            if url.ends_with("/device_authorization") {
                return Ok((200, r#"{"deviceCode":"dev-1","userCode":"ABCD-EFGH","verificationUri":"https://device.sso.ap-northeast-1.amazonaws.com/","verificationUriComplete":"https://device.sso.ap-northeast-1.amazonaws.com/?user_code=ABCD-EFGH","expiresIn":600,"interval":5}"#.into()));
            }
            if url.ends_with("/token") {
                let b = String::from_utf8_lossy(body.unwrap_or_default());
                assert!(b.contains("device-code") || b.contains("device_code"));
                let n = poll_count.get();
                poll_count.set(n + 1);
                return match n {
                    0 => Ok((400, r#"{"error":"authorization_pending"}"#.into())),
                    1 => Ok((400, r#"{"error":"slow_down"}"#.into())),
                    _ => Ok((200, r#"{"accessToken":"final-tok","expiresIn":28800,"refreshToken":"final-ref"}"#.into())),
                };
            }
            Err(url.to_string())
        };

        let auth = start_sso_device_auth(&src, &info, &http).unwrap();
        assert_eq!(auth.user_code, "ABCD-EFGH");
        assert_eq!(poll_sso_device_token(&src, &auth, &http).unwrap(), SsoTokenPoll::Pending);
        assert_eq!(poll_sso_device_token(&src, &auth, &http).unwrap(), SsoTokenPoll::SlowDown);
        match poll_sso_device_token(&src, &auth, &http).unwrap() {
            SsoTokenPoll::Complete { access_token, expires_in, refresh_token } => {
                save_sso_token(&src, &auth, &access_token, expires_in, refresh_token.as_deref(), 1_700_000_000).unwrap();
            }
            other => panic!("expected Complete, got {other:?}"),
        }
        let cache: serde_json::Value = serde_json::from_str(&src.aws_file(&sso_cache_rel_path("corp")).unwrap()).unwrap();
        assert_eq!(cache["startUrl"], "https://corp.awsapps.com/start");
        assert_eq!(cache["region"], "ap-northeast-1");
        assert_eq!(cache["accessToken"], "final-tok");
        assert_eq!(cache["refreshToken"], "final-ref");
        assert_eq!(cache["clientId"], "cid");
    }

    #[test]
    fn take_frames_skips_non_string_header_value_types() {
        fn push_header(headers: &mut Vec<u8>, name: &str, value_type: u8, value_bytes: &[u8]) {
            headers.push(name.len() as u8);
            headers.extend_from_slice(name.as_bytes());
            headers.push(value_type);
            headers.extend_from_slice(value_bytes);
        }
        fn build(headers: &[u8], payload: &str) -> Vec<u8> {
            let total = 12 + headers.len() + payload.len() + 4;
            let mut out = Vec::new();
            out.extend_from_slice(&(total as u32).to_be_bytes());
            out.extend_from_slice(&(headers.len() as u32).to_be_bytes());
            out.extend_from_slice(&[0, 0, 0, 0]);
            out.extend_from_slice(headers);
            out.extend_from_slice(payload.as_bytes());
            out.extend_from_slice(&[0, 0, 0, 0]);
            out
        }
        let mut h1 = Vec::new();
        push_header(&mut h1, ":btrue", 0, &[]);
        push_header(&mut h1, ":bfalse", 1, &[]);
        push_header(&mut h1, ":i8", 2, &[7]);
        push_header(&mut h1, ":i16", 3, &[0, 9]);
        push_header(&mut h1, ":i32", 4, &[0, 0, 0, 11]);
        push_header(&mut h1, ":i64", 5, &[0, 0, 0, 0, 0, 0, 0, 12]);
        push_header(&mut h1, ":bytes", 6, &[0, 2, 0xaa, 0xbb]);
        push_header(&mut h1, ":ts", 8, &[0, 0, 0, 0, 0, 0, 0, 13]);
        push_header(&mut h1, ":uuid", 9, &[1u8; 16]);
        for (name, val) in [(":message-type", "event"), (":event-type", "contentBlockDelta")] {
            let mut v = Vec::new();
            v.extend_from_slice(&(val.len() as u16).to_be_bytes());
            v.extend_from_slice(val.as_bytes());
            push_header(&mut h1, name, 7, &v);
        }
        let mut h2 = Vec::new();
        push_header(&mut h2, ":ts", 8, &[0u8; 8]);
        for (name, val) in [(":message-type", "error"), (":error-code", "throttlingException"), (":error-message", "slow down")] {
            let mut v = Vec::new();
            v.extend_from_slice(&(val.len() as u16).to_be_bytes());
            v.extend_from_slice(val.as_bytes());
            push_header(&mut h2, name, 7, &v);
        }
        let mut buf = build(&h1, r#"{"delta":{"text":"ok"}}"#);
        buf.extend(build(&h2, "{}"));
        let frames = take_frames(&mut buf);
        assert!(buf.is_empty());
        assert_eq!(frames.len(), 2);
        assert_eq!((frames[0].message_type.as_str(), frames[0].kind.as_str()), ("event", "contentBlockDelta"));
        assert_eq!(converse_text(&frames[0]).as_deref(), Some("ok"));
        assert_eq!(
            (frames[1].message_type.as_str(), frames[1].kind.as_str(), frames[1].error_message.as_deref()),
            ("error", "throttlingException", Some("slow down"))
        );
    }

    #[test]
    fn converse_pieces_handles_errors_abnormal_stops_and_object_tool_input() {
        use super::super::chat::Piece;
        let err_frame = Frame {
            kind: "throttlingException".into(),
            message_type: "error".into(),
            error_message: Some("slow down".into()),
            payload: b"{}".to_vec(),
        };
        assert_eq!(converse_pieces(&err_frame), vec![Piece::Failed("throttlingException: slow down".into())]);

        let exc_frame = Frame {
            kind: "validationException".into(),
            message_type: "exception".into(),
            error_message: None,
            payload: br#"{"message":"bad turn order"}"#.to_vec(),
        };
        assert_eq!(converse_pieces(&exc_frame), vec![Piece::Failed("validationException: bad turn order".into())]);

        for reason in ["malformed_tool_use", "malformed_model_output", "content_filtered", "guardrail_intervened", "model_context_window_exceeded"] {
            let stop = Frame {
                kind: "messageStop".into(),
                message_type: "event".into(),
                error_message: None,
                payload: format!(r#"{{"stopReason":"{reason}"}}"#).into_bytes(),
            };
            match converse_pieces(&stop).as_slice() {
                [Piece::Failed(msg)] => assert!(msg.contains(reason), "{msg}"),
                other => panic!("expected failure for {reason}, got {other:?}"),
            }
        }
        for ok_reason in ["end_turn", "tool_use"] {
            let stop = Frame {
                kind: "messageStop".into(),
                message_type: "event".into(),
                error_message: None,
                payload: format!(r#"{{"stopReason":"{ok_reason}"}}"#).into_bytes(),
            };
            assert_eq!(converse_pieces(&stop), vec![Piece::Done]);
        }

        let obj_delta = Frame {
            kind: "contentBlockDelta".into(),
            message_type: "event".into(),
            error_message: None,
            payload: br#"{"contentBlockIndex":2,"delta":{"toolUse":{"input":{"sheet":"S1"}}}}"#.to_vec(),
        };
        assert_eq!(
            converse_pieces(&obj_delta),
            vec![Piece::Call { index: 2, id: None, name: None, args: r#"{"sheet":"S1"}"#.into(), thought_signature: None }]
        );
    }

    #[test]
    fn bedrock_request_signs_custom_path_prefix_and_stream_accept() {
        let _env = crate::test_env::settings_folder();
        let _lock = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let src = MemAws::new(
            vec![("AWS_ACCESS_KEY_ID", "AKIDPREFIX"), ("AWS_SECRET_ACCESS_KEY", "SECRET-PREFIX-KEY")],
            vec![],
        );
        let base = super::super::connection::CheckedUrl {
            url: "https://proxy.example.com/bedrock/prod".into(),
            host_port: "proxy.example.com".into(),
            host: "proxy.example.com".into(),
            private_network: false,
        };
        let req_stream = bedrock_request(&base, "m:1", "converse-stream", "us-east-1", "", "{}".into(), true, 1_767_225_600, &src).unwrap();
        assert_eq!(req_stream.url, "https://proxy.example.com/bedrock/prod/model/m%3A1/converse-stream");
        let h_stream = |name: &str| req_stream.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
        assert_eq!(h_stream("accept").as_deref(), Some("application/vnd.amazon.eventstream"));
        let creds = AwsCredentials { access_key: "AKIDPREFIX".into(), secret_key: "SECRET-PREFIX-KEY".into(), session_token: None };
        let expected_stream = sign_v4(
            "POST",
            "proxy.example.com",
            "/bedrock/prod/model/m%3A1/converse-stream",
            "",
            &[("accept", "application/vnd.amazon.eventstream"), ("content-type", "application/json")],
            b"{}",
            "us-east-1",
            "bedrock",
            &creds,
            &h_stream("x-amz-date").unwrap(),
        );
        assert_eq!(h_stream("authorization"), expected_stream.iter().find(|(k, _)| k == "Authorization").map(|(_, v)| v.clone()));

        let req_sync = bedrock_request(&base, "m:1", "converse", "us-east-1", "", "{}".into(), false, 1_767_225_600, &src).unwrap();
        assert!(!req_sync.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("accept")));
        let h_sync = |name: &str| req_sync.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
        let expected_sync = sign_v4(
            "POST",
            "proxy.example.com",
            "/bedrock/prod/model/m%3A1/converse",
            "",
            &[("content-type", "application/json")],
            b"{}",
            "us-east-1",
            "bedrock",
            &creds,
            &h_sync("x-amz-date").unwrap(),
        );
        assert_eq!(h_sync("authorization"), expected_sync.iter().find(|(k, _)| k == "Authorization").map(|(_, v)| v.clone()));
    }

    #[test]
    fn chat_start_bedrock_stream_failures_surface_explicit_errors() {
        let _env = crate::test_env::settings_folder();
        let _lock = ENV.lock().unwrap_or_else(|e| e.into_inner());
        use crate::ai::chat::{self, ChatMsg, Item, Target};
        use crate::ai::client::fake::{FakeAi, Recorded};
        use crate::ai::connection::Service;
        use std::sync::Arc;
        // SAFETY: tests mutating AWS_* environment variables hold `ENV`.
        unsafe {
            std::env::set_var("AWS_ACCESS_KEY_ID", "AKIDERR");
            std::env::set_var("AWS_SECRET_ACCESS_KEY", "SECRET-ERR-KEY");
            std::env::set_var("AWS_SESSION_TOKEN", "TOK-ERR");
            std::env::remove_var("AWS_PROFILE");
            std::env::remove_var("AWS_BEARER_TOKEN_BEDROCK");
        }
        let header_frame = |headers: &[(&str, &str)], payload: &str| {
            let mut raw_h = Vec::new();
            for (name, val) in headers {
                raw_h.push(name.len() as u8);
                raw_h.extend_from_slice(name.as_bytes());
                raw_h.push(7);
                raw_h.extend_from_slice(&(val.len() as u16).to_be_bytes());
                raw_h.extend_from_slice(val.as_bytes());
            }
            let total = 12 + raw_h.len() + payload.len() + 4;
            let mut out = Vec::new();
            out.extend_from_slice(&(total as u32).to_be_bytes());
            out.extend_from_slice(&(raw_h.len() as u32).to_be_bytes());
            out.extend_from_slice(&[0, 0, 0, 0]);
            out.extend_from_slice(&raw_h);
            out.extend_from_slice(payload.as_bytes());
            out.extend_from_slice(&[0, 0, 0, 0]);
            out
        };
        let run_case = |bytes: Vec<u8>| {
            let fake = FakeAi::start_bytes(Arc::new(move |_: &Recorded| (200, bytes.clone(), vec![])));
            let target = Target {
                service: Service::Bedrock,
                base_url: fake.url(),
                model: "anthropic.claude-test-v1:0".into(),
                key: String::new(),
                tools: Vec::new(),
                guide: String::new(),
                web_search: false,
                region: "ap-northeast-1".into(),
                aws_profile: String::new(),
                openai: Default::default(),
                host: None,
            };
            let stream = chat::start(&target, &[ChatMsg::user("hello")]).unwrap();
            let mut texts = String::new();
            let mut saw_done = false;
            let mut err = None;
            while let Ok(item) = stream.rx.recv_timeout(std::time::Duration::from_secs(20)) {
                match item {
                    Item::Text(t) => texts.push_str(&t),
                    Item::Reasoning(_) => {}
                    Item::Done(_) => {
                        saw_done = true;
                        break;
                    }
                    Item::Error(e) => {
                        err = Some(e);
                        break;
                    }
                }
            }
            (texts, saw_done, err)
        };

        // 1) Truncated / non-eventstream 200 body.
        let (_, done, err) = run_case(b"not-eventstream".to_vec());
        assert!(!done);
        let err = err.expect("truncated body must error");
        assert_eq!(err.summary, "shell.ai.error.service");
        assert!(err.detail.contains("before messageStop"), "{}", err.detail);

        // 2) Empty messageStop without text or tool calls.
        let (_, done, err) = run_case(event_frame("messageStop", r#"{"stopReason":"end_turn"}"#));
        assert!(!done);
        let err = err.expect("empty stream must error");
        assert_eq!(err.summary, "shell.ai.error.service");
        assert!(err.detail.contains("empty response"), "{}", err.detail);

        // 3) Partial text + truncated tool call without messageStop must error rather than emit incomplete Item::Done.
        let mut partial = event_frame("contentBlockDelta", r#"{"contentBlockIndex":0,"delta":{"text":"途中"}}"#);
        partial.extend(event_frame("contentBlockStart", r#"{"contentBlockIndex":1,"start":{"toolUse":{"toolUseId":"tu-1","name":"docx_replace_text"}}}"#));
        partial.extend(event_frame("contentBlockDelta", r#"{"contentBlockIndex":1,"delta":{"toolUse":{"input":"{\"old\":"}}}"#));
        let (texts, done, err) = run_case(partial);
        assert_eq!(texts, "途中");
        assert!(!done);
        assert_eq!(err.expect("missing messageStop must error").summary, "shell.ai.error.service");

        // 4) Abnormal messageStop stopReason.
        let mut malformed = event_frame("contentBlockStart", r#"{"contentBlockIndex":0,"start":{"toolUse":{"toolUseId":"tu-1","name":"docx_replace_text"}}}"#);
        malformed.extend(event_frame("messageStop", r#"{"stopReason":"malformed_tool_use"}"#));
        let (_, done, err) = run_case(malformed);
        assert!(!done);
        let err = err.expect("malformed_tool_use must error");
        assert!(err.detail.contains("malformed_tool_use"), "{}", err.detail);

        // 5) `:message-type = error` frame.
        let err_frame = header_frame(
            &[(":message-type", "error"), (":error-code", "throttlingException"), (":error-message", "Rate exceeded")],
            "{}",
        );
        let (_, done, err) = run_case(err_frame);
        assert!(!done);
        let err = err.expect(":message-type error must surface");
        assert_eq!(err.summary, "shell.ai.error.service");
        assert!(err.detail.contains("throttlingException") && err.detail.contains("Rate exceeded"), "{}", err.detail);

        // SAFETY: as above.
        unsafe {
            for name in ["AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN"] {
                std::env::remove_var(name);
            }
        }
    }

    #[test]
    fn bedrock_coral_profiles_retry_and_reasoning_tests() {
        let _env = crate::ai::connection::tests::isolated("bedrock-profiles-retry");
        let _lock = ENV.lock().unwrap_or_else(|e| e.into_inner());
        use crate::ai::chat::{self, ChatMsg, Item, OpenAiOptions, Piece, ReasoningBlock, Target};
        use crate::ai::client::{self, TestTarget, fake::{FakeAi, Recorded}};
        use crate::ai::connection::{self, ApiFormat, Connection, Service, Status};
        use std::sync::Arc;

        // SAFETY: tests mutating AWS_* environment variables hold `ENV`.
        unsafe {
            std::env::set_var("AWS_ACCESS_KEY_ID", "AKIDRETRY");
            std::env::set_var("AWS_SECRET_ACCESS_KEY", "SECRET-RETRY-KEY");
            std::env::set_var("AWS_SESSION_TOKEN", "TOK-RETRY");
            std::env::remove_var("AWS_PROFILE");
            std::env::remove_var("AWS_BEARER_TOKEN_BEDROCK");
        }

        // 1) Coral JSON error detection (90-byte UnknownOperationException vs normal Converse output).
        let coral_90 = r#"{"Output":{"__type":"com.amazon.coral.service#UnknownOperationException"},"Version":"1.0"}"#;
        assert_eq!(coral_90.len(), 90);
        assert_eq!(
            parse_bedrock_coral_error(coral_90).as_deref(),
            Some("com.amazon.coral.service#UnknownOperationException")
        );
        assert_eq!(
            parse_bedrock_coral_error(r#"{"output":{"message":{"role":"assistant","content":[{"text":"ok"}]}}}"#),
            None
        );

        // 2) Inference profile required (400 vs 403).
        assert!(is_bedrock_inference_profile_required(
            400,
            "Invocation of model ID anthropic.claude-sonnet-5-5 with on-demand throughput isn't supported. Retry with an inference profile."
        ));
        assert!(!is_bedrock_inference_profile_required(403, "on-demand throughput isn't supported"));

        // 3) Parse ListInferenceProfiles filtering active items and returning nextToken.
        let (ids, next) = parse_bedrock_inference_profiles(
            r#"{"inferenceProfileSummaries":[
                {"inferenceProfileId":"jp.anthropic.claude-sonnet-5-5","status":"ACTIVE"},
                {"inferenceProfileId":"old.inactive.model","status":"INACTIVE"},
                {"inferenceProfileId":"global.anthropic.claude-opus-5-5"}
            ],"nextToken":"page-2"}"#,
        );
        assert_eq!(ids, vec!["jp.anthropic.claude-sonnet-5-5", "global.anthropic.claude-opus-5-5"]);
        assert_eq!(next.as_deref(), Some("page-2"));

        // 4) test_bedrock rejects control-plane host without hitting network.
        let cp_err = client::test_connection(&TestTarget {
            service: Service::Bedrock,
            base_url: "https://bedrock.ap-northeast-1.amazonaws.com".into(),
            model: "global.anthropic.claude-sonnet-5-5".into(),
            key: String::new(),
            region: "ap-northeast-1".into(),
            aws_profile: String::new(),
            format: ApiFormat::Chat,
            connection_id: None,
            max_seconds: 5,
        })
        .unwrap_err();
        assert_eq!(cp_err.summary, "shell.ai.error.address");
        assert!(cp_err.detail.contains("management endpoint"), "{}", cp_err.detail);

        // 5) test_bedrock rejects HTTP 200 Coral error.
        let coral_fake = FakeAi::start(Arc::new(move |_: &Recorded| (200, coral_90.into(), vec![])));
        let coral_err = client::test_connection(&TestTarget {
            service: Service::Bedrock,
            base_url: coral_fake.url(),
            model: "global.anthropic.claude-sonnet-5-5".into(),
            key: String::new(),
            region: "ap-northeast-1".into(),
            aws_profile: String::new(),
            format: ApiFormat::Chat,
            connection_id: None,
            max_seconds: 5,
        })
        .unwrap_err();
        assert_eq!(coral_err.summary, "shell.ai.error.service");
        assert!(coral_err.detail.contains("UnknownOperationException"), "{}", coral_err.detail);

        // 6) test_bedrock retries bare model on 400 inference-profile error and updates last_model.
        let conn = Connection {
            id: "bedrock-retry-test".into(),
            name: "Bedrock Retry".into(),
            service: Service::Bedrock,
            base_url: String::new(),
            env: None,
            status: Status::Connected,
            region: "ap-northeast-1".into(),
            aws_profile: String::new(),
            api_format: ApiFormat::Chat,
            reasoning: String::new(),
        };
        connection::save(&conn);

        let retry_fake = FakeAi::start(Arc::new(|r: &Recorded| {
            if r.path.contains("/model/anthropic.claude-sonnet-5-5/converse") {
                (
                    400,
                    r#"{"message":"Invocation of model ID anthropic.claude-sonnet-5-5 with on-demand throughput isn't supported."}"#.into(),
                    vec![],
                )
            } else {
                (
                    200,
                    r#"{"output":{"message":{"role":"assistant","content":[{"text":"ok"}]}}}"#.into(),
                    vec![],
                )
            }
        }));
        let ok = client::test_connection(&TestTarget {
            service: Service::Bedrock,
            base_url: retry_fake.url(),
            model: "anthropic.claude-sonnet-5-5".into(),
            key: String::new(),
            region: "ap-northeast-1".into(),
            aws_profile: String::new(),
            format: ApiFormat::Chat,
            connection_id: Some(conn.id.clone()),
            max_seconds: 5,
        })
        .expect("test_bedrock should succeed after retrying jp. profile");
        assert_eq!(ok.model, "jp.anthropic.claude-sonnet-5-5");
        assert_eq!(connection::last_model(&conn.id), "jp.anthropic.claude-sonnet-5-5");

        // 7) converse_pieces parses reasoningContent (text + signature and redactedContent).
        let event_frame = |kind: &str, payload: &str| {
            let headers = [(":message-type", "event"), (":event-type", kind), (":content-type", "application/json")];
            let mut raw_h = Vec::new();
            for (name, val) in headers {
                raw_h.push(name.len() as u8);
                raw_h.extend_from_slice(name.as_bytes());
                raw_h.push(7);
                raw_h.extend_from_slice(&(val.len() as u16).to_be_bytes());
                raw_h.extend_from_slice(val.as_bytes());
            }
            let total = 12 + raw_h.len() + payload.len() + 4;
            let mut out = Vec::new();
            out.extend_from_slice(&(total as u32).to_be_bytes());
            out.extend_from_slice(&(raw_h.len() as u32).to_be_bytes());
            out.extend_from_slice(&[0, 0, 0, 0]);
            out.extend_from_slice(&raw_h);
            out.extend_from_slice(payload.as_bytes());
            out.extend_from_slice(&[0, 0, 0, 0]);
            out
        };
        let mut r_frame_bytes = event_frame(
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"reasoningContent":{"text":"thought ","signature":"sig-1"}}}"#,
        );
        let parsed_r = take_frames(&mut r_frame_bytes);
        assert_eq!(
            converse_pieces(&parsed_r[0]),
            vec![Piece::Reasoning {
                index: 0,
                text: Some("thought ".into()),
                signature: Some("sig-1".into()),
                redacted: None,
            }]
        );
        let mut red_frame_bytes = event_frame(
            "contentBlockDelta",
            r#"{"contentBlockIndex":1,"delta":{"reasoningContent":{"redactedContent":"enc-blob"}}}"#,
        );
        let parsed_red = take_frames(&mut red_frame_bytes);
        assert_eq!(
            converse_pieces(&parsed_red[0]),
            vec![Piece::Reasoning {
                index: 1,
                text: None,
                signature: None,
                redacted: Some("enc-blob".into()),
            }]
        );

        // 8) chat::start retries bare model ID on 400 and emits accumulated Item::Reasoning before Item::Done.
        let chat_fake = FakeAi::start_bytes(Arc::new(move |r: &Recorded| {
            if r.path.contains("/model/anthropic.claude-opus-5-5/converse-stream") {
                (
                    400,
                    br#"{"message":"Invocation of model ID anthropic.claude-opus-5-5 with on-demand throughput isn't supported."}"#.to_vec(),
                    vec![],
                )
            } else {
                let mut stream = Vec::new();
                stream.extend(event_frame(
                    "contentBlockDelta",
                    r#"{"contentBlockIndex":0,"delta":{"reasoningContent":{"text":"step","signature":"sig-r"}}}"#,
                ));
                stream.extend(event_frame("contentBlockDelta", r#"{"contentBlockIndex":1,"delta":{"text":"hi"}}"#));
                stream.extend(event_frame("messageStop", r#"{"stopReason":"end_turn"}"#));
                (200, stream, vec![])
            }
        }));
        connection::set_last_model(&conn.id, "anthropic.claude-opus-5-5");
        let stream = chat::start(
            &Target {
                service: Service::Bedrock,
                base_url: chat_fake.url(),
                model: "anthropic.claude-opus-5-5".into(),
                key: String::new(),
                tools: Vec::new(),
                guide: String::new(),
                web_search: false,
                region: "ap-northeast-1".into(),
                aws_profile: String::new(),
                openai: OpenAiOptions { connection_id: Some(conn.id.clone()), ..Default::default() },
                host: None,
            },
            &[ChatMsg::user("hello")],
        )
        .unwrap();
        let mut texts = String::new();
        let mut reasonings = Vec::new();
        let mut done = false;
        while let Ok(item) = stream.rx.recv_timeout(std::time::Duration::from_secs(20)) {
            match item {
                Item::Text(t) => texts.push_str(&t),
                Item::Reasoning(r) => reasonings.push(r),
                Item::Done(_) => {
                    done = true;
                    break;
                }
                Item::Error(e) => panic!("unexpected chat error: {e:?}"),
            }
        }
        assert!(done);
        assert_eq!(texts, "hi");
        assert_eq!(
            reasonings,
            vec![ReasoningBlock {
                text: "step".into(),
                signature: Some("sig-r".into()),
                redacted: None,
            }]
        );
        assert_eq!(connection::last_model(&conn.id), "jp.anthropic.claude-opus-5-5");

        // SAFETY: as above.
        unsafe {
            for name in ["AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN"] {
                std::env::remove_var(name);
            }
        }
    }

    #[test]
    fn bedrock_curly_apostrophe_application_profiles_and_error_propagation() {
        let _env = crate::ai::connection::tests::isolated("bedrock-opus-55-fixes");
        let _lock = ENV.lock().unwrap_or_else(|e| e.into_inner());
        use crate::ai::chat::{self, ChatMsg, Item, OpenAiOptions, Target};
        use crate::ai::client::{self, TestTarget, fake::{FakeAi, Recorded}};
        use crate::ai::connection::{self, ApiFormat, Connection, Service, Status};
        use std::sync::Arc;

        // SAFETY: tests mutating AWS_* environment variables hold `ENV`.
        unsafe {
            std::env::set_var("AWS_ACCESS_KEY_ID", "AKIDOPUS55");
            std::env::set_var("AWS_SECRET_ACCESS_KEY", "SECRET-OPUS55");
            std::env::set_var("AWS_SESSION_TOKEN", "TOK-OPUS55");
            std::env::remove_var("AWS_PROFILE");
            std::env::remove_var("AWS_BEARER_TOKEN_BEDROCK");
        }

        // 1) Unicode right single quotation mark (U+2019) from live AWS Bedrock error body.
        assert!(is_bedrock_inference_profile_required(
            400,
            "Invocation of model ID anthropic.claude-opus-5-5 with on-demand throughput isn\u{2019}t supported. Retry your request with the ID or ARN of an inference profile that contains this model."
        ));
        assert!(is_bedrock_inference_profile_required(
            400,
            "Invocation of model ID anthropic.claude-opus-5-5 with on-demand throughput isn\u{2019}t supported."
        ));

        // 2) Parse both SYSTEM_DEFINED and APPLICATION inference profile summaries with underlying foundation model IDs.
        let (summaries, _) = parse_bedrock_inference_profile_summaries(
            r#"{"inferenceProfileSummaries":[
                {"inferenceProfileId":"jp.anthropic.claude-opus-5-5","inferenceProfileArn":"arn:aws:bedrock:ap-northeast-1::inference-profile/jp.anthropic.claude-opus-5-5","type":"SYSTEM_DEFINED","status":"ACTIVE","models":[{"modelArn":"arn:aws:bedrock:ap-northeast-1::foundation-model/anthropic.claude-opus-5-5"}]},
                {"inferenceProfileId":"abc123456789","inferenceProfileArn":"arn:aws:bedrock:ap-northeast-1:111122223333:application-inference-profile/abc123456789","type":"APPLICATION","status":"ACTIVE","models":[{"modelArn":"arn:aws:bedrock:ap-northeast-1::foundation-model/anthropic.claude-opus-5-5"}]}
            ]}"#,
        );
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].invocable_id(), "jp.anthropic.claude-opus-5-5");
        assert_eq!(summaries[0].model_ids, vec!["anthropic.claude-opus-5-5"]);
        assert_eq!(
            summaries[1].invocable_id(),
            "arn:aws:bedrock:ap-northeast-1:111122223333:application-inference-profile/abc123456789"
        );

        // 3) resolve_bedrock_region precedence: typed > URL > AWS_REGION > AWS_DEFAULT_REGION > profile > us-east-1.
        let env_and_profile = Counting {
            vars: vec![("AWS_REGION", "ap-northeast-1"), ("AWS_DEFAULT_REGION", "us-west-2")],
            file: Some("[default]\nregion = eu-west-1\n"),
            asked: Cell::new(0),
        };
        assert_eq!(
            resolve_bedrock_region("eu-central-1", "https://bedrock-runtime.us-east-2.amazonaws.com", "", &env_and_profile),
            "eu-central-1"
        );
        assert_eq!(
            resolve_bedrock_region("", "https://bedrock-runtime.us-east-2.amazonaws.com", "", &env_and_profile),
            "us-east-2"
        );
        assert_eq!(resolve_bedrock_region("", "", "", &env_and_profile), "ap-northeast-1");
        let default_only = Counting {
            vars: vec![("AWS_DEFAULT_REGION", "ap-south-1")],
            file: Some("[default]\nregion = eu-west-1\n"),
            asked: Cell::new(0),
        };
        assert_eq!(resolve_bedrock_region("", "", "", &default_only), "ap-south-1");

        // 4) ListInferenceProfiles fetches both default SYSTEM_DEFINED and alphabetically-signed type=APPLICATION profiles.
        let list_fake = FakeAi::start(Arc::new(|r: &Recorded| {
            if r.path == "/inference-profiles?maxResults=200&type=APPLICATION" {
                (
                    200,
                    r#"{"inferenceProfileSummaries":[{"inferenceProfileId":"app987","inferenceProfileArn":"arn:aws:bedrock:ap-northeast-1:111122223333:application-inference-profile/app987","type":"APPLICATION","status":"ACTIVE","models":[{"modelArn":"arn:aws:bedrock:ap-northeast-1::foundation-model/anthropic.claude-opus-5-5"}]}]}"#
                        .into(),
                    vec![],
                )
            } else {
                (
                    200,
                    r#"{"inferenceProfileSummaries":[{"inferenceProfileId":"jp.anthropic.claude-opus-5-5","type":"SYSTEM_DEFINED","status":"ACTIVE"}]}"#
                        .into(),
                    vec![],
                )
            }
        }));
        let discovered = client::list_bedrock_inference_profiles_from(&list_fake.url(), "ap-northeast-1", "", 5).unwrap();
        assert!(discovered.iter().any(|m| m == "jp.anthropic.claude-opus-5-5"), "{discovered:?}");
        assert!(
            discovered.iter().any(|m| m == "arn:aws:bedrock:ap-northeast-1:111122223333:application-inference-profile/app987"),
            "{discovered:?}"
        );

        // 5) test_bedrock surfaces retry candidate failure instead of stale bare-model HTTP 400 when all fallbacks fail.
        let all_fail_fake = FakeAi::start(Arc::new(|r: &Recorded| {
            if r.path.contains("/model/anthropic.claude-opus-5-5/converse") {
                (
                    400,
                    r#"{"message":"Invocation of model ID anthropic.claude-opus-5-5 with on-demand throughput isn\u2019t supported. Retry your request with the ID or ARN of an inference profile that contains this model."}"#
                        .into(),
                    vec![],
                )
            } else if r.path.contains("/model/global.anthropic.claude-opus-5-5/converse") {
                (
                    403,
                    r#"{"__type":"AccessDeniedException","message":"User is not authorized to invoke global.anthropic.claude-opus-5-5"}"#
                        .into(),
                    vec![],
                )
            } else {
                (
                    400,
                    r#"{"__type":"ValidationException","message":"The provided model identifier is invalid."}"#
                        .into(),
                    vec![],
                )
            }
        }));
        let err = client::test_connection(&TestTarget {
            service: Service::Bedrock,
            base_url: all_fail_fake.url(),
            model: "anthropic.claude-opus-5-5".into(),
            key: String::new(),
            region: "ap-northeast-1".into(),
            aws_profile: String::new(),
            format: ApiFormat::Chat,
            connection_id: None,
            max_seconds: 5,
        })
        .unwrap_err();
        assert_eq!(err.summary, "shell.ai.error.key", "must surface AccessDenied candidate failure: {}", err.detail);
        assert!(err.detail.contains("global.anthropic.claude-opus-5-5"), "{}", err.detail);
        assert!(err.detail.contains("HTTP 403"), "{}", err.detail);
        assert!(!err.detail.contains("on-demand throughput isn\u{2019}t supported"), "stale bare 400 hidden: {}", err.detail);

        // 6) chat::start also surfaces retry candidate failure instead of stale bare-model HTTP 400 when all fallbacks fail.
        let chat_fail_stream = chat::start(
            &Target {
                service: Service::Bedrock,
                base_url: all_fail_fake.url(),
                model: "anthropic.claude-opus-5-5".into(),
                key: String::new(),
                tools: Vec::new(),
                guide: String::new(),
                web_search: false,
                region: "ap-northeast-1".into(),
                aws_profile: String::new(),
                openai: Default::default(),
                host: None,
            },
            &[ChatMsg::user("hello")],
        )
        .unwrap();
        let mut chat_err = None;
        while let Ok(item) = chat_fail_stream.rx.recv_timeout(std::time::Duration::from_secs(20)) {
            if let Item::Error(e) = item {
                chat_err = Some(e);
                break;
            }
        }
        let chat_err = chat_err.expect("expected surfaced fallback error");
        assert_eq!(chat_err.summary, "shell.ai.error.key", "{}", chat_err.detail);
        assert!(chat_err.detail.contains("global.anthropic.claude-opus-5-5"), "{}", chat_err.detail);

        // 7) inherit_model keeps working model unpersisted unless fallback switched to a working inference profile.
        let conn = Connection {
            id: "bedrock-inherit-fallback".into(),
            name: "Bedrock Inherit".into(),
            service: Service::Bedrock,
            base_url: String::new(),
            env: None,
            status: Status::Connected,
            region: "ap-northeast-1".into(),
            aws_profile: String::new(),
            api_format: ApiFormat::Chat,
            reasoning: String::new(),
        };
        connection::save(&conn);
        connection::set_last_model(&conn.id, "");
        let ok_stream_bytes = {
            let mut v = Vec::new();
            v.extend(event_frame("contentBlockDelta", r#"{"contentBlockIndex":0,"delta":{"text":"ok"}}"#));
            v.extend(event_frame("messageStop", r#"{"stopReason":"end_turn"}"#));
            v
        };
        let inherit_fake = FakeAi::start_bytes(Arc::new(move |r: &Recorded| {
            if r.path.contains("/model/anthropic.claude-opus-5-5/converse-stream") {
                (
                    400,
                    b"Invocation of model ID anthropic.claude-opus-5-5 with on-demand throughput isn\xE2\x80\x99t supported.".to_vec(),
                    vec![],
                )
            } else {
                (200, ok_stream_bytes.clone(), vec![])
            }
        }));
        // Works unchanged with inherit_model=true -> last_model stays empty.
        let unchanged = chat::start(
            &Target {
                service: Service::Bedrock,
                base_url: inherit_fake.url(),
                model: "global.anthropic.claude-sonnet-5-5".into(),
                key: String::new(),
                tools: Vec::new(),
                guide: String::new(),
                web_search: false,
                region: "ap-northeast-1".into(),
                aws_profile: String::new(),
                openai: OpenAiOptions { connection_id: Some(conn.id.clone()), inherit_model: true, ..Default::default() },
                host: None,
            },
            &[ChatMsg::user("hello")],
        )
        .unwrap();
        while let Ok(item) = unchanged.rx.recv_timeout(std::time::Duration::from_secs(20)) {
            if matches!(item, Item::Done(_)) {
                break;
            }
        }
        assert_eq!(connection::last_model(&conn.id), "");

        // Fallback switched from bare anthropic.claude-opus-5-5 -> jp.anthropic.claude-opus-5-5 IS persisted!
        let switched = chat::start(
            &Target {
                service: Service::Bedrock,
                base_url: inherit_fake.url(),
                model: "anthropic.claude-opus-5-5".into(),
                key: String::new(),
                tools: Vec::new(),
                guide: String::new(),
                web_search: false,
                region: "ap-northeast-1".into(),
                aws_profile: String::new(),
                openai: OpenAiOptions { connection_id: Some(conn.id.clone()), inherit_model: true, ..Default::default() },
                host: None,
            },
            &[ChatMsg::user("hello")],
        )
        .unwrap();
        while let Ok(item) = switched.rx.recv_timeout(std::time::Duration::from_secs(20)) {
            if matches!(item, Item::Done(_)) {
                break;
            }
        }
        assert_eq!(connection::last_model(&conn.id), "jp.anthropic.claude-opus-5-5");

        // SAFETY: as above.
        unsafe {
            for name in ["AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN"] {
                std::env::remove_var(name);
            }
        }
    }
}

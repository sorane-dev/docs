// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

// This is an explicit command-line operation. The MCP server does not fetch URLs.
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    io::{self, Read, Seek, SeekFrom},
    time::{Duration, Instant},
};
use ureq::Agent;
use url::Url;

const BLOCK: u64 = 64 * 1024;
const MAX_BLOCKS: usize = 256;
const STAC_LIMIT: u64 = 2 * 1024 * 1024;
const TOTAL_TIME: Duration = Duration::from_secs(60);

struct RangeReader {
    agent: Agent,
    url: Url,
    pos: u64,
    len: u64,
    validator: Option<(&'static str, String)>,
    blocks: BTreeMap<u64, Vec<u8>>,
    deadline: Instant,
}

impl RangeReader {
    fn open(agent: Agent, url: Url, deadline: Instant) -> io::Result<Self> {
        let mut reader = Self {
            agent,
            url,
            pos: 0,
            len: 0,
            validator: None,
            blocks: BTreeMap::new(),
            deadline,
        };
        reader.fetch(0)?;
        Ok(reader)
    }

    fn fetch(&mut self, start: u64) -> io::Result<()> {
        if self.blocks.len() == MAX_BLOCKS || Instant::now() >= self.deadline {
            return Err(io::Error::other(
                "COG preview exceeded its HTTP transfer or time budget",
            ));
        }
        if !self.blocks.is_empty() && self.validator.is_none() {
            return Err(io::Error::other(
                "COG server must supply a strong ETag or Last-Modified for multi-range reads",
            ));
        }
        let requested_end = start.saturating_add(BLOCK - 1);
        let mut request = self
            .agent
            .get(self.url.as_str())
            .header("Range", format!("bytes={start}-{requested_end}"))
            .header("Accept-Encoding", "identity");
        if let Some((_, value)) = &self.validator {
            request = request.header("If-Range", value);
        }
        let mut response = request.call().map_err(io::Error::other)?;
        let header = |name| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
        };
        if response.status().as_u16() != 206
            || header("Content-Encoding").is_some_and(|value| value != "identity")
        {
            return Err(io::Error::other(
                "COG server did not return an unencoded HTTP 206 range",
            ));
        }
        let range = header("Content-Range")
            .and_then(content_range)
            .ok_or_else(|| io::Error::other("Invalid COG Content-Range"))?;
        let (first, last, size) = range;
        if first != start
            || size == 0
            || last != requested_end.min(size - 1)
            || first > last
            || (self.len != 0 && self.len != size)
        {
            return Err(io::Error::other(
                "COG server returned an unexpected byte interval or changed the file size",
            ));
        }
        if self.blocks.is_empty() {
            self.validator = header("ETag")
                .filter(|value| value.starts_with('"'))
                .map(|value| ("ETag", value.into()))
                .or_else(|| header("Last-Modified").map(|value| ("Last-Modified", value.into())));
        } else if let Some((name, value)) = &self.validator
            && header(*name) != Some(value.as_str())
        {
            return Err(io::Error::other(
                "COG object changed while reading its ranges",
            ));
        }
        self.len = size;
        let expected = usize::try_from(last - first + 1).expect("one range block");
        let mut bytes = Vec::with_capacity(expected);
        response
            .body_mut()
            .as_reader()
            .take(expected as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() != expected {
            return Err(io::Error::other(
                "COG response length does not match Content-Range",
            ));
        }
        self.blocks.insert(start, bytes);
        Ok(())
    }
}

fn content_range(header: &str) -> Option<(u64, u64, u64)> {
    let (range, size) = header.strip_prefix("bytes ")?.split_once('/')?;
    let (first, last) = range.split_once('-')?;
    Some((first.parse().ok()?, last.parse().ok()?, size.parse().ok()?))
}

impl Read for RangeReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || output.is_empty() {
            return Ok(0);
        }
        let block = self.pos / BLOCK * BLOCK;
        if !self.blocks.contains_key(&block) {
            self.fetch(block)?;
        }
        let offset = (self.pos - block) as usize;
        let bytes = &self.blocks[&block][offset..];
        let len = bytes.len().min(output.len());
        output[..len].copy_from_slice(&bytes[..len]);
        self.pos += len as u64;
        Ok(len)
    }
}

impl Seek for RangeReader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.pos = match from {
            SeekFrom::Start(pos) => Some(pos),
            SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
            SeekFrom::End(delta) => self.len.checked_add_signed(delta),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid GeoTIFF offset"))?;
        Ok(self.pos)
    }
}

fn https(url: Url) -> Result<Url, String> {
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return Err("Enter an HTTPS URL without embedded credentials".into());
    }
    Ok(url)
}

fn public_url(url: &Url) -> String {
    let mut display = url.clone();
    display.set_query(None);
    display.set_fragment(None);
    display.into()
}

fn markdown_text(value: &str) -> String {
    let mut escaped = String::new();
    for ch in value.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '\r' | '\n' => escaped.push(' '),
            '\\' | '`' | '*' | '_' | '[' | ']' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            _ => escaped.push(ch),
        }
    }
    escaped
}

struct StacAsset {
    url: Url,
    report: String,
}

fn stac_asset(
    item: &serde_json::Value,
    item_url: &Url,
    key: Option<&str>,
) -> Result<StacAsset, String> {
    if item["type"] != "Feature" || item["stac_version"].as_str().is_none() {
        return Err(
            "Expected a STAC Item; use its Item URL rather than a collection or catalog URL".into(),
        );
    }
    let assets = item["assets"]
        .as_object()
        .ok_or("STAC Item has no assets")?;
    let is_tiff = |asset: &serde_json::Value| {
        asset["type"].as_str().is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("image/tiff"))
        }) || asset["href"].as_str().is_some_and(|value| {
            let path = value
                .split(['?', '#'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            path.ends_with(".tif") || path.ends_with(".tiff")
        })
    };
    let (key, asset) = if let Some(key) = key {
        let asset = assets
            .get(key)
            .ok_or("The STAC Item does not contain that asset key")?;
        (key, asset)
    } else {
        let mut candidates = assets.iter().filter(|(_, asset)| is_tiff(asset));
        let Some((key, asset)) = candidates.next() else {
            return Err("No GeoTIFF asset found in STAC Item".into());
        };
        if candidates.next().is_some() {
            let names = assets
                .iter()
                .filter(|(_, asset)| is_tiff(asset))
                .map(|(key, _)| key.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "Several GeoTIFF assets are available; select one using --asset: {names}"
            ));
        }
        (key.as_str(), asset)
    };
    let href = asset["href"].as_str().ok_or("STAC asset has no href")?;
    let url = https(item_url.join(href).map_err(|err| err.to_string())?)?;
    let mut report = String::from("\n## STAC\n\n");
    for (caption, value) in [
        ("Item", item["id"].as_str()),
        ("コレクション", item["collection"].as_str()),
        ("日時", item["properties"]["datetime"].as_str()),
        ("開始日時", item["properties"]["start_datetime"].as_str()),
        ("終了日時", item["properties"]["end_datetime"].as_str()),
        ("アセット", Some(key)),
    ] {
        if let Some(value) = value {
            writeln!(report, "- **{caption}** {}", markdown_text(value)).unwrap();
        }
    }
    if let Some(bbox) = item["bbox"]
        .as_array()
        .filter(|values| matches!(values.len(), 4 | 6) && values.iter().all(|v| v.is_number()))
    {
        let values = bbox
            .iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(report, "- **対象範囲 (STAC bbox)** {values}").unwrap();
    }
    let providers = if item["properties"]["providers"].is_array() {
        &item["properties"]["providers"]
    } else {
        &item["providers"]
    };
    let names = provider_names(providers);
    if !names.is_empty() {
        writeln!(report, "- **提供元** {names}").unwrap();
    }
    writeln!(
        report,
        "- **STAC Item URL** {}",
        markdown_text(&public_url(item_url))
    )
    .unwrap();
    Ok(StacAsset { url, report })
}

fn provider_names(providers: &serde_json::Value) -> String {
    providers
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|provider| provider["name"].as_str())
        .map(markdown_text)
        .collect::<Vec<_>>()
        .join(", ")
}

fn json_at(agent: &Agent, url: &Url) -> Result<serde_json::Value, String> {
    let mut response = agent
        .get(url.as_str())
        .call()
        .map_err(|err| err.to_string())?;
    if response.status().as_u16() != 200 {
        return Err("STAC URL did not return HTTP 200".into());
    }
    let mut json = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(STAC_LIMIT + 1)
        .read_to_end(&mut json)
        .map_err(|err| err.to_string())?;
    if json.len() as u64 > STAC_LIMIT {
        return Err("STAC metadata exceeds its size limit".into());
    }
    serde_json::from_slice(&json).map_err(|err| err.to_string())
}

fn collection_link(item: &serde_json::Value) -> Option<&str> {
    item["links"]
        .as_array()?
        .iter()
        .find(|link| link["rel"] == "collection")?["href"]
        .as_str()
}

pub(crate) fn run(args: &[String]) -> Result<String, String> {
    let (source, item, key) = match args {
        [url] => (url, false, None),
        [flag, url] if flag == "--stac" => (url, true, None),
        [flag, url, option, key] if flag == "--stac" && option == "--asset" => {
            (url, true, Some(key.as_str()))
        }
        _ => {
            return Err(
                "usage: --preview-cog URL | --preview-cog --stac ITEM_URL [--asset KEY]".into(),
            );
        }
    };
    let source = https(Url::parse(source).map_err(|err| err.to_string())?)?;
    let agent: Agent = Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(10)))
        .max_redirects(0)
        .build()
        .into();
    let deadline = Instant::now() + TOTAL_TIME;
    let (url, stac) = if item {
        let item = json_at(&agent, &source)?;
        let mut asset = stac_asset(&item, &source, key)?;
        if let Some(href) = collection_link(&item)
            && let Ok(collection_url) = source
                .join(href)
                .map_err(|err| err.to_string())
                .and_then(https)
        {
            writeln!(
                asset.report,
                "- **STAC Collection URL** {}",
                markdown_text(&public_url(&collection_url))
            )
            .unwrap();
            if item["properties"]["providers"].is_null() && item["providers"].is_null() {
                if let Ok(collection) = json_at(&agent, &collection_url) {
                    let names = provider_names(&collection["providers"]);
                    if !names.is_empty() {
                        writeln!(asset.report, "- **提供元** {names}").unwrap();
                    }
                }
            }
        }
        (asset.url, asset.report)
    } else {
        (source, String::new())
    };
    let mut reader =
        RangeReader::open(agent, url.clone(), deadline).map_err(|err| err.to_string())?;
    let mut report = ibis_formats::production_image::preview_geotiff_reader(&mut reader)?;
    let bytes = reader.blocks.values().map(Vec::len).sum::<usize>();
    writeln!(
        report,
        "\n- **COG URL** {}",
        markdown_text(&public_url(&url))
    )
    .unwrap();
    writeln!(
        report,
        "- **取得量** {bytes} / {} バイト（{} 範囲）",
        reader.len,
        reader.blocks.len()
    )
    .unwrap();
    report.push_str(&stac);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use tiny_http::{Header, Response, Server, StatusCode};

    #[test]
    fn reads_disjoint_ranges_with_validator_and_reuses_cached_blocks() {
        let server = Server::http("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}", server.server_addr())).unwrap();
        let worker = thread::spawn(move || {
            for (index, (start, end)) in [(0, BLOCK - 1), (BLOCK * 3, BLOCK * 3 + 15)]
                .into_iter()
                .enumerate()
            {
                let req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                let header = |name: &'static str| {
                    req.headers()
                        .iter()
                        .find(|h| h.field.equiv(name))
                        .map(|h| h.value.as_str())
                };
                assert_eq!(
                    header("Range"),
                    Some(format!("bytes={start}-{}", start + BLOCK - 1).as_str())
                );
                assert_eq!(header("If-Range"), (index > 0).then_some("\"original\""));
                let response = Response::from_data(vec![index as u8; (end - start + 1) as usize])
                    .with_status_code(StatusCode(206))
                    .with_header(
                        Header::from_bytes(
                            "Content-Range",
                            format!("bytes {start}-{end}/{}", BLOCK * 3 + 16),
                        )
                        .unwrap(),
                    )
                    .with_header(Header::from_bytes("ETag", "\"original\"").unwrap());
                req.respond(response).unwrap();
            }
        });
        let agent = Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        let mut reader =
            RangeReader::open(agent, url, Instant::now() + Duration::from_secs(10)).unwrap();
        let mut bytes = [0; 4];
        assert_eq!(reader.seek(SeekFrom::End(-4)).unwrap(), BLOCK * 3 + 12);
        reader.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, [1; 4]);
        reader.seek(SeekFrom::Start(1)).unwrap();
        reader.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, [0; 4]);
        assert_eq!(reader.blocks.len(), 2);
        worker.join().unwrap();
    }

    #[test]
    fn rejects_a_server_that_ignores_ranges() {
        let server = Server::http("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}", server.server_addr())).unwrap();
        let worker = thread::spawn(move || {
            let req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            req.respond(Response::from_string("whole object")).unwrap();
        });
        let agent = Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        let result = RangeReader::open(agent, url, Instant::now() + Duration::from_secs(5));
        assert!(result.err().unwrap().to_string().contains("HTTP 206"));
        worker.join().unwrap();
    }

    #[test]
    fn stac_keeps_source_metadata_and_requires_a_choice_for_multiple_bands() {
        let item = serde_json::json!({
            "type": "Feature", "stac_version": "1.1.0", "id": "scene-1", "collection": "dem",
            "bbox": [139.0, 34.0, 140.0, 35.0],
            "properties": {"datetime": "2026-01-01T00:00:00Z", "providers": [{"name":"公開機関"}]},
            "assets": {
                "b1": {"type": "image/tiff; application=geotiff", "href": "../b1.tif"},
                "b2": {"href": "../b2.tiff?secret=1"},
                "preview": {"type": "image/jpeg", "href": "thumb.jpg"}
            }
        });
        let base = Url::parse("https://example.com/scenes/item.json?token=test").unwrap();
        assert!(
            stac_asset(&item, &base, None)
                .err()
                .unwrap()
                .contains("b1, b2")
        );
        let chosen = stac_asset(&item, &base, Some("b2")).unwrap();
        assert_eq!(chosen.url.as_str(), "https://example.com/b2.tiff?secret=1");
        for needle in [
            "scene-1",
            "2026-01-01T00:00:00Z",
            "139.0, 34.0, 140.0, 35.0",
            "公開機関",
        ] {
            assert!(chosen.report.contains(needle));
        }
        assert!(!chosen.report.contains("token=test"));
        assert_eq!(public_url(&chosen.url), "https://example.com/b2.tiff");
    }
}

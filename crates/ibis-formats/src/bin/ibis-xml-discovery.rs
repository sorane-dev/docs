// SPDX-License-Identifier: AGPL-3.0-only

//! Native diagnostic entry point for acquiring and inspecting definition graphs.

#[cfg(target_family = "wasm")]
fn main() {}

#[cfg(not(target_family = "wasm"))]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    match native::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_family = "wasm"))]
mod native {
    use std::{
        collections::BTreeSet,
        env, fs,
        io::{self, Read, Write},
        path::{Path, PathBuf},
        time::{Duration, Instant},
    };

    use ibis_formats::{
        Error,
        structured_preview::xml_references::{
            XmlPackage,
            discovery::{Resource, discover_with_sources},
            package_path, package_uri,
        },
    };
    use sha2::{Digest, Sha256};
    use url::{Host, Url};

    const USAGE: &str = "ibis-xml-discovery <file | URL> [--zip FILE] [--catalog MEMBER] [--allow-host HOST]... [--cache DIR]";
    const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;

    #[derive(Default)]
    struct Options {
        entry: String,
        archive: Option<PathBuf>,
        catalog: Option<String>,
        hosts: BTreeSet<String>,
        cache: Option<PathBuf>,
    }

    impl Options {
        fn parse() -> Result<Self, Error> {
            let mut args = env::args().skip(1);
            let mut options = Self {
                entry: args.next().ok_or_else(|| Error::new(USAGE))?,
                ..Default::default()
            };
            while let Some(flag) = args.next() {
                let value = args.next().ok_or_else(|| Error::new(USAGE))?;
                match flag.as_str() {
                    "--zip" => options.archive = Some(value.into()),
                    "--catalog" => options.catalog = Some(value),
                    "--cache" => options.cache = Some(value.into()),
                    "--allow-host" => {
                        options.hosts.insert(value.to_ascii_lowercase());
                    }
                    _ => return Err(Error::new(USAGE)),
                }
            }
            if options.catalog.is_some() && options.archive.is_none() {
                return Err(Error::new("--catalog requires --zip"));
            }
            Ok(options)
        }
    }

    pub fn run() -> Result<(), Error> {
        let options = Options::parse()?;
        let archive = options
            .archive
            .as_ref()
            .map(|path| read_bounded(fs::File::open(path).map_err(io_error)?, MAX_ARCHIVE_BYTES))
            .transpose()?;
        let package = archive
            .as_ref()
            .map(|bytes| match options.catalog.as_deref() {
                Some(member) => XmlPackage::new(bytes, Some(member)),
                None => XmlPackage::with_embedded_catalog(bytes),
            })
            .transpose()?;
        let (entry, folder) = if let Ok(uri) = Url::parse(&options.entry)
            && matches!(uri.scheme(), "http" | "https")
        {
            (uri, None)
        } else if package.is_some() {
            (package_uri(&options.entry)?, None)
        } else {
            let file = fs::canonicalize(&options.entry).map_err(io_error)?;
            let name = file
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| Error::new("Entry file name must be UTF-8"))?;
            (package_uri(name)?, file.parent().map(Path::to_owned))
        };
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .https_only(true)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(8)))
            .build()
            .into();
        let cutoff = Instant::now() + Duration::from_secs(45);
        let report = discover_with_sources(entry.clone(), |uri, limit| {
            if let Some(package) = &package
                && package.locate(uri)?.is_some()
                && let Some((_, bytes)) = package.read(uri, limit)?
            {
                return Ok(Some(bytes.into()));
            }
            if uri.scheme() == "xml-package" {
                return match &folder {
                    Some(folder) => {
                        local_document(folder, uri, limit).map(|bytes| bytes.map(Resource::from))
                    }
                    None => Ok(None),
                };
            }
            remote_document(&agent, &options, uri, limit, cutoff)
        });
        let stdout = io::stdout().lock();
        serde_json::to_writer_pretty(stdout, &report)
            .map_err(|error| Error::new(error.to_string()))?;
        println!();
        let mut entry = entry;
        entry.set_fragment(None);
        if report.documents.contains_key(entry.as_str()) {
            Ok(())
        } else {
            Err(Error::new("Entry document could not be loaded"))
        }
    }

    fn local_document(folder: &Path, uri: &Url, limit: usize) -> Result<Option<Vec<u8>>, Error> {
        let path = folder.join(package_path(uri)?);
        let path = match fs::canonicalize(path) {
            Ok(path) if path.starts_with(folder) => path,
            Ok(_) => return Err(Error::new("XML dependency is outside the entry folder")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error(error)),
        };
        if !path.is_file() {
            return Ok(None);
        }
        read_bounded(fs::File::open(path).map_err(io_error)?, limit).map(Some)
    }

    fn remote_document(
        agent: &ureq::Agent,
        options: &Options,
        uri: &Url,
        limit: usize,
        cutoff: Instant,
    ) -> Result<Option<Resource>, Error> {
        check_remote_uri(uri)?;
        let cache_file = options.cache.as_ref().map(|directory| {
            directory.join(format!("{:x}", Sha256::digest(uri.as_str().as_bytes())))
        });
        if let Some(path) = &cache_file {
            match fs::File::open(path) {
                Ok(file) => return read_cached(file, limit).map(Some),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(io_error(error)),
            }
        }
        let resource = download(agent, &options.hosts, uri, limit, cutoff)?;
        if let Some(path) = &cache_file
            && let Some(directory) = path.parent()
        {
            fs::create_dir_all(directory).map_err(io_error)?;
            let mut file = tempfile::NamedTempFile::new_in(directory).map_err(io_error)?;
            let base = resource.effective_base.as_ref().map_or("", Url::as_str);
            file.write_all(&(base.len() as u32).to_le_bytes())
                .map_err(io_error)?;
            file.write_all(base.as_bytes()).map_err(io_error)?;
            file.write_all(&resource.bytes).map_err(io_error)?;
            match file.persist_noclobber(path) {
                Ok(_) => {}
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                    return read_cached(fs::File::open(path).map_err(io_error)?, limit).map(Some);
                }
                Err(error) => return Err(io_error(error.error)),
            }
        }
        Ok(Some(resource))
    }

    fn check_remote_uri(uri: &Url) -> Result<(), Error> {
        if matches!(uri.scheme(), "http" | "https")
            && uri.username().is_empty()
            && uri.password().is_none()
            && uri.port().is_none()
            && uri.as_str().len() <= 8_192
        {
            Ok(())
        } else {
            Err(Error::new("Unsupported remote definition URI"))
        }
    }

    fn download(
        agent: &ureq::Agent,
        hosts: &BTreeSet<String>,
        uri: &Url,
        limit: usize,
        cutoff: Instant,
    ) -> Result<Resource, Error> {
        let mut url = uri.clone();
        for redirects in 0..=5 {
            check_remote_uri(&url)?;
            if !matches!(url.host(), Some(Host::Domain(host)) if hosts.contains(host)) {
                return Err(Error::new(format!(
                    "Publisher is not enabled for retrieval: {}",
                    url.host_str().unwrap_or_default()
                )));
            }
            if Instant::now() >= cutoff {
                return Err(Error::new("Remote retrieval time limit reached"));
            }
            url.set_scheme("https")
                .map_err(|_| Error::new("Cannot use HTTPS for this resource"))?;
            let mut response = agent.get(url.as_str())
                .header("Accept", "application/xml, text/xml, application/rdf+xml, application/ld+json, application/json, */*;q=0.2")
                .call().map_err(|error| Error::new(error.to_string()))?;
            if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                let location = response
                    .headers()
                    .get("location")
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| Error::new("Publisher redirect is missing Location"))?;
                url = url
                    .join(location)
                    .map_err(|error| Error::new(error.to_string()))?;
                url.set_fragment(None);
                continue;
            }
            if !response.status().is_success()
                || response
                    .headers()
                    .get("content-type")
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|mime| mime.to_ascii_lowercase().starts_with("text/html"))
            {
                return Err(Error::new(format!(
                    "Publisher did not return a definition document ({})",
                    response.status()
                )));
            }
            return Ok(Resource {
                bytes: read_bounded(response.body_mut().as_reader(), limit)?,
                effective_base: (redirects > 0).then_some(url),
            });
        }
        Err(Error::new("Publisher redirect limit reached"))
    }

    fn read_cached(mut file: fs::File, limit: usize) -> Result<Resource, Error> {
        let mut size = [0; 4];
        file.read_exact(&mut size).map_err(io_error)?;
        let size = u32::from_le_bytes(size) as usize;
        if size > 8_192 {
            return Err(Error::new("Invalid XML definition cache entry"));
        }
        let mut base = vec![0; size];
        file.read_exact(&mut base).map_err(io_error)?;
        let effective_base = if base.is_empty() {
            None
        } else {
            let base = std::str::from_utf8(&base).map_err(|error| Error::new(error.to_string()))?;
            let base = Url::parse(base).map_err(|error| Error::new(error.to_string()))?;
            check_remote_uri(&base)?;
            Some(base)
        };
        Ok(Resource {
            bytes: read_bounded(file, limit)?,
            effective_base,
        })
    }

    fn read_bounded(reader: impl Read, limit: usize) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::new();
        reader
            .take((limit + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        if bytes.len() > limit {
            return Err(Error::new("Document exceeds byte limit"));
        }
        Ok(bytes)
    }

    fn io_error(error: io::Error) -> Error {
        Error::new(error.to_string())
    }
}

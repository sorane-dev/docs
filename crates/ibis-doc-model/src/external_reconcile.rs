// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Lazy external dataset registry for `SORANE.FIELDMATCH(..., "address")` / `"postal"`.
//!
//! Datasets (Digital Agency ABR `town` and Japan Post `utf_ken_all`) are registered
//! with zero I/O. The index or on-demand SQLite connection is initialized lazily on
//! first lookup via `OnceLock`.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use ibis_calc::eval::{AddressLookup, PostalLookup};
use sha2::{Digest, Sha256};

#[cfg(not(target_family = "wasm"))]
use std::fs::File;
#[cfg(not(target_family = "wasm"))]
use std::io::{BufRead, BufReader, Read};
#[cfg(not(target_family = "wasm"))]
use std::path::{Path, PathBuf};
#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
use std::sync::Mutex;
#[cfg(not(target_family = "wasm"))]
use std::time::Instant;

use crate::external_reconcile_domains::{
    InMemoryCorporateIndex, InMemoryNameDictionary, InMemoryPhoneMunicipalityIndex,
    InMemoryVariantClusterIndex,
};

pub const ABR_DEFAULT_SOURCE_URL: &str = "https://www.digital.go.jp/policies/base_registry_address_tos";
pub const ABR_DEFAULT_LICENSE: &str = "デジタル庁 アドレス・ベース・レジストリ利用規約（出典および編集・加工主体の記載が必要）";
pub const JAPAN_POST_DEFAULT_SOURCE_URL: &str = "https://www.post.japanpost.jp/service/search/zipcode/download/utf-readme.html";
pub const JAPAN_POST_DEFAULT_LICENSE: &str = "日本郵便 UTF-8形式郵便番号データ（著作権非主張・自由配布可）";
pub const NTA_CORPORATE_DEFAULT_SOURCE_URL: &str = "https://www.houjin-bangou.nta.go.jp/download/";
pub const NTA_CORPORATE_DEFAULT_LICENSE: &str = "国税庁 法人番号公表サイト（PDL 1.0 / 出典記載）";
pub const EXTERNAL_DICT_DEFAULT_LICENSE: &str = "利用者登録の外部データセット（出典・ライセンスは登録時に指定）";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExternalDatasetKind {
    AbrTown,
    JapanPostUtfKenAll,
    CorporateNumber,
    NameDictionary,
    VariantCluster,
    PhoneMunicipality,
}

impl ExternalDatasetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AbrTown => "abr_town",
            Self::JapanPostUtfKenAll => "japan_post_utf_ken_all",
            Self::CorporateNumber => "corporate_number",
            Self::NameDictionary => "name_dictionary",
            Self::VariantCluster => "variant_cluster",
            Self::PhoneMunicipality => "phone_municipality",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "abr" | "abr_town" | "town" => Some(Self::AbrTown),
            "postal" | "japan_post" | "japan_post_utf_ken_all" | "utf_ken_all" => Some(Self::JapanPostUtfKenAll),
            "corporate" | "corporate_number" | "corporate-number" | "nta_corporate" => Some(Self::CorporateNumber),
            "name" | "name_dictionary" | "name-dictionary" | "surname_reading" => Some(Self::NameDictionary),
            "variant" | "variant_cluster" | "mj_variant" | "mj-variant" => Some(Self::VariantCluster),
            "phone" | "phone_municipality" | "area_code" | "jis_municipality" => Some(Self::PhoneMunicipality),
            _ => None,
        }
    }

    pub fn default_source_url(self) -> &'static str {
        match self {
            Self::AbrTown => ABR_DEFAULT_SOURCE_URL,
            Self::JapanPostUtfKenAll => JAPAN_POST_DEFAULT_SOURCE_URL,
            Self::CorporateNumber => NTA_CORPORATE_DEFAULT_SOURCE_URL,
            Self::NameDictionary | Self::VariantCluster | Self::PhoneMunicipality => "",
        }
    }

    pub fn default_license(self) -> &'static str {
        match self {
            Self::AbrTown => ABR_DEFAULT_LICENSE,
            Self::JapanPostUtfKenAll => JAPAN_POST_DEFAULT_LICENSE,
            Self::CorporateNumber => NTA_CORPORATE_DEFAULT_LICENSE,
            Self::NameDictionary | Self::VariantCluster | Self::PhoneMunicipality => EXTERNAL_DICT_DEFAULT_LICENSE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExternalDatasetFormat {
    Csv,
    Parquet,
    Sqlite,
}

impl ExternalDatasetFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Parquet => "parquet",
            Self::Sqlite => "sqlite",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "csv" => Some(Self::Csv),
            "parquet" => Some(Self::Parquet),
            "sqlite" | "sqlite3" | "db" => Some(Self::Sqlite),
            _ => None,
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Self::parse(&ext)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalDatasetProvenance {
    pub source_name: String,
    pub path: Option<String>,
    pub table_name: Option<String>,
    pub source_url: String,
    pub version: Option<String>,
    pub license: String,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProvenanceOverrides {
    pub source_name: Option<String>,
    pub source_url: Option<String>,
    pub version: Option<String>,
    pub license: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalDatasetStatus {
    pub kind: ExternalDatasetKind,
    pub registered: bool,
    pub format: Option<ExternalDatasetFormat>,
    pub loaded: bool,
    pub lookup_mode: Option<&'static str>,
    pub record_count: Option<usize>,
    pub load_duration_ms: Option<u64>,
    pub estimated_memory_bytes: Option<usize>,
    pub error: Option<String>,
    pub provenance: Option<ExternalDatasetProvenance>,
}

#[derive(Clone)]
enum DatasetSource {
    #[cfg(not(target_family = "wasm"))]
    Path(PathBuf),
    Bytes(Arc<[u8]>),
}

struct RegistrationSpec {
    kind: ExternalDatasetKind,
    format: ExternalDatasetFormat,
    source: DatasetSource,
    table_name: Option<String>,
    provenance: ExternalDatasetProvenance,
}

struct LoadedBackend {
    backend: BackendImpl,
    sha256: String,
    load_duration_ms: u64,
    estimated_memory_bytes: usize,
    record_count: Option<usize>,
    lookup_mode: &'static str,
}

enum BackendImpl {
    AbrMemory(InMemoryAbrIndex),
    PostalMemory(InMemoryPostalIndex),
    CorporateMemory(InMemoryCorporateIndex),
    NameDictMemory(InMemoryNameDictionary),
    VariantClusterMemory(InMemoryVariantClusterIndex),
    PhoneMunicipalityMemory(InMemoryPhoneMunicipalityIndex),
    #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    AbrSqlite(SqliteAbrIndex),
    #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    PostalSqlite(SqlitePostalIndex),
}

struct DatasetSlot {
    spec: RegistrationSpec,
    loaded: OnceLock<Result<LoadedBackend, String>>,
}

impl DatasetSlot {
    fn new(spec: RegistrationSpec) -> Self {
        Self {
            spec,
            loaded: OnceLock::new(),
        }
    }

    fn get_or_load(&self) -> Result<&LoadedBackend, &str> {
        self.loaded
            .get_or_init(|| load_backend(&self.spec))
            .as_ref()
            .map_err(String::as_str)
    }

    fn status(&self) -> ExternalDatasetStatus {
        let mut provenance = self.spec.provenance.clone();
        match self.loaded.get() {
            None => ExternalDatasetStatus {
                kind: self.spec.kind,
                registered: true,
                format: Some(self.spec.format),
                loaded: false,
                lookup_mode: None,
                record_count: None,
                load_duration_ms: None,
                estimated_memory_bytes: None,
                error: None,
                provenance: Some(provenance),
            },
            Some(Ok(ok)) => {
                provenance.sha256 = Some(ok.sha256.clone());
                ExternalDatasetStatus {
                    kind: self.spec.kind,
                    registered: true,
                    format: Some(self.spec.format),
                    loaded: true,
                    lookup_mode: Some(ok.lookup_mode),
                    record_count: ok.record_count,
                    load_duration_ms: Some(ok.load_duration_ms),
                    estimated_memory_bytes: Some(ok.estimated_memory_bytes),
                    error: None,
                    provenance: Some(provenance),
                }
            }
            Some(Err(err)) => ExternalDatasetStatus {
                kind: self.spec.kind,
                registered: true,
                format: Some(self.spec.format),
                loaded: false,
                lookup_mode: None,
                record_count: None,
                load_duration_ms: None,
                estimated_memory_bytes: None,
                error: Some(err.clone()),
                provenance: Some(provenance),
            },
        }
    }
}

pub struct ExternalReconcileRegistry {
    abr_town: RwLock<Option<Arc<DatasetSlot>>>,
    japan_post: RwLock<Option<Arc<DatasetSlot>>>,
    corporate_number: RwLock<Option<Arc<DatasetSlot>>>,
    name_dictionary: RwLock<Option<Arc<DatasetSlot>>>,
    variant_cluster: RwLock<Option<Arc<DatasetSlot>>>,
    phone_municipality: RwLock<Option<Arc<DatasetSlot>>>,
}

impl Default for ExternalReconcileRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ExternalReconcileRegistry {
    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<ExternalReconcileRegistry> = OnceLock::new();
        GLOBAL.get_or_init(Self::new)
    }

    pub const fn new() -> Self {
        Self {
            abr_town: RwLock::new(None),
            japan_post: RwLock::new(None),
            corporate_number: RwLock::new(None),
            name_dictionary: RwLock::new(None),
            variant_cluster: RwLock::new(None),
            phone_municipality: RwLock::new(None),
        }
    }

    fn slot_lock(&self, kind: ExternalDatasetKind) -> &RwLock<Option<Arc<DatasetSlot>>> {
        match kind {
            ExternalDatasetKind::AbrTown => &self.abr_town,
            ExternalDatasetKind::JapanPostUtfKenAll => &self.japan_post,
            ExternalDatasetKind::CorporateNumber => &self.corporate_number,
            ExternalDatasetKind::NameDictionary => &self.name_dictionary,
            ExternalDatasetKind::VariantCluster => &self.variant_cluster,
            ExternalDatasetKind::PhoneMunicipality => &self.phone_municipality,
        }
    }

    /// Register a local file path with zero I/O. Actual loading/indexing is deferred until first lookup.
    #[cfg(not(target_family = "wasm"))]
    pub fn register_path(
        &self,
        kind: ExternalDatasetKind,
        format: Option<ExternalDatasetFormat>,
        path: PathBuf,
        table_name: Option<String>,
        overrides: ProvenanceOverrides,
    ) -> Result<ExternalDatasetStatus, String> {
        let format = format
            .or_else(|| ExternalDatasetFormat::from_path(&path))
            .ok_or_else(|| format!("Unsupported dataset extension for {}", path.display()))?;
        let default_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(kind.as_str())
            .to_owned();
        let provenance = ExternalDatasetProvenance {
            source_name: overrides.source_name.unwrap_or(default_name),
            path: Some(path.to_string_lossy().into_owned()),
            table_name: table_name.clone(),
            source_url: overrides.source_url.unwrap_or_else(|| kind.default_source_url().to_owned()),
            version: overrides.version,
            license: overrides.license.unwrap_or_else(|| kind.default_license().to_owned()),
            sha256: None,
        };
        let slot = Arc::new(DatasetSlot::new(RegistrationSpec {
            kind,
            format,
            source: DatasetSource::Path(path),
            table_name,
            provenance,
        }));
        let status = slot.status();
        *self.slot_lock(kind).write().unwrap() = Some(slot);
        Ok(status)
    }

    /// Register in-memory bytes (used on Web or tests) with zero upfront parsing.
    pub fn register_bytes(
        &self,
        kind: ExternalDatasetKind,
        format: ExternalDatasetFormat,
        bytes: Vec<u8>,
        source_name: String,
        overrides: ProvenanceOverrides,
    ) -> Result<ExternalDatasetStatus, String> {
        if !matches!(format, ExternalDatasetFormat::Csv | ExternalDatasetFormat::Parquet) {
            return Err(format!(
                "In-memory registration supports CSV or Parquet, got {}",
                format.as_str()
            ));
        }
        let provenance = ExternalDatasetProvenance {
            source_name: overrides.source_name.unwrap_or(source_name),
            path: None,
            table_name: None,
            source_url: overrides.source_url.unwrap_or_else(|| kind.default_source_url().to_owned()),
            version: overrides.version,
            license: overrides.license.unwrap_or_else(|| kind.default_license().to_owned()),
            sha256: None,
        };
        let slot = Arc::new(DatasetSlot::new(RegistrationSpec {
            kind,
            format,
            source: DatasetSource::Bytes(Arc::from(bytes)),
            table_name: None,
            provenance,
        }));
        let status = slot.status();
        *self.slot_lock(kind).write().unwrap() = Some(slot);
        Ok(status)
    }

    pub fn unregister(&self, kind: ExternalDatasetKind) -> bool {
        self.slot_lock(kind).write().unwrap().take().is_some()
    }

    pub fn unregister_all(&self) {
        *self.abr_town.write().unwrap() = None;
        *self.japan_post.write().unwrap() = None;
        *self.corporate_number.write().unwrap() = None;
        *self.name_dictionary.write().unwrap() = None;
        *self.variant_cluster.write().unwrap() = None;
        *self.phone_municipality.write().unwrap() = None;
    }

    pub fn status(&self, kind: ExternalDatasetKind) -> ExternalDatasetStatus {
        let guard = self.slot_lock(kind).read().unwrap();
        match guard.as_ref() {
            Some(slot) => slot.status(),
            None => ExternalDatasetStatus {
                kind,
                registered: false,
                format: None,
                loaded: false,
                lookup_mode: None,
                record_count: None,
                load_duration_ms: None,
                estimated_memory_bytes: None,
                error: None,
                provenance: None,
            },
        }
    }

    pub fn all_statuses(&self) -> Vec<ExternalDatasetStatus> {
        vec![
            self.status(ExternalDatasetKind::AbrTown),
            self.status(ExternalDatasetKind::JapanPostUtfKenAll),
            self.status(ExternalDatasetKind::CorporateNumber),
            self.status(ExternalDatasetKind::NameDictionary),
            self.status(ExternalDatasetKind::VariantCluster),
            self.status(ExternalDatasetKind::PhoneMunicipality),
        ]
    }

    pub fn address_lookup(&self, address: &str) -> Option<AddressLookup> {
        let slot = self.abr_town.read().unwrap().clone()?;
        let loaded = slot.get_or_load().ok()?;
        match &loaded.backend {
            BackendImpl::AbrMemory(index) => index.lookup(address),
            #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            BackendImpl::AbrSqlite(index) => index.lookup(address),
            _ => None,
        }
    }

    pub fn postal_lookup(&self, postal_code: &str) -> Option<PostalLookup> {
        let slot = self.japan_post.read().unwrap().clone()?;
        let loaded = slot.get_or_load().ok()?;
        match &loaded.backend {
            BackendImpl::PostalMemory(index) => index.lookup(postal_code),
            #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            BackendImpl::PostalSqlite(index) => index.lookup(postal_code),
            _ => None,
        }
    }

    pub fn corporate_number_is_listed(&self, number: &str) -> Option<bool> {
        let slot = self.corporate_number.read().unwrap().clone()?;
        let loaded = slot.get_or_load().ok()?;
        match &loaded.backend {
            BackendImpl::CorporateMemory(index) => index.is_listed(number),
            _ => None,
        }
    }

    pub fn registered_corporate_name(&self, number: &str) -> Option<String> {
        let slot = self.corporate_number.read().unwrap().clone()?;
        let loaded = slot.get_or_load().ok()?;
        match &loaded.backend {
            BackendImpl::CorporateMemory(index) => index.name(number),
            _ => None,
        }
    }

    pub fn registered_corporate_address(&self, number: &str) -> Option<String> {
        let slot = self.corporate_number.read().unwrap().clone()?;
        let loaded = slot.get_or_load().ok()?;
        match &loaded.backend {
            BackendImpl::CorporateMemory(index) => index.address(number),
            _ => None,
        }
    }

    pub fn lookup_name_readings(&self, surface: &str) -> Option<Vec<String>> {
        let slot = self.name_dictionary.read().unwrap().clone()?;
        let loaded = slot.get_or_load().ok()?;
        match &loaded.backend {
            BackendImpl::NameDictMemory(index) => index.lookup(surface),
            _ => None,
        }
    }

    pub fn name_reading_matches(&self, surface: &str, reading: &str) -> Option<bool> {
        let slot = self.name_dictionary.read().unwrap().clone()?;
        let loaded = slot.get_or_load().ok()?;
        match &loaded.backend {
            BackendImpl::NameDictMemory(index) => index.reading_matches(surface, reading),
            _ => None,
        }
    }

    pub fn name_variant_cluster(&self, ch: char) -> Option<u32> {
        let slot = self.variant_cluster.read().unwrap().clone()?;
        let loaded = slot.get_or_load().ok()?;
        match &loaded.backend {
            BackendImpl::VariantClusterMemory(index) => index.cluster_index(ch),
            _ => None,
        }
    }

    pub fn area_code_prefecture(&self, phone: &str) -> Option<String> {
        let slot = self.phone_municipality.read().unwrap().clone()?;
        let loaded = slot.get_or_load().ok()?;
        match &loaded.backend {
            BackendImpl::PhoneMunicipalityMemory(index) => index.area_code_prefecture(phone),
            _ => None,
        }
    }

    pub fn municipality_by_code(&self, code: &str) -> Option<(String, String)> {
        let slot = self.phone_municipality.read().unwrap().clone()?;
        let loaded = slot.get_or_load().ok()?;
        match &loaded.backend {
            BackendImpl::PhoneMunicipalityMemory(index) => index.municipality_by_code(code),
            _ => None,
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_lower(&hasher.finalize())
}

#[cfg(not(target_family = "wasm"))]
fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn elapsed_ms(#[cfg(not(target_family = "wasm"))] start: Instant) -> u64 {
    #[cfg(not(target_family = "wasm"))]
    {
        start.elapsed().as_millis() as u64
    }
    #[cfg(target_family = "wasm")]
    {
        0
    }
}

fn load_backend(spec: &RegistrationSpec) -> Result<LoadedBackend, String> {
    #[cfg(not(target_family = "wasm"))]
    let start = Instant::now();

    match (spec.kind, spec.format, &spec.source) {
        (ExternalDatasetKind::AbrTown, ExternalDatasetFormat::Csv, DatasetSource::Bytes(bytes)) => {
            let sha256 = sha256_hex(bytes);
            let text = std::str::from_utf8(bytes).map_err(|e| format!("ABR CSV is not UTF-8: {e}"))?;
            let index = InMemoryAbrIndex::from_csv_lines(text.lines())?;
            let mem = index.estimated_memory_bytes();
            let count = index.len();
            Ok(LoadedBackend {
                backend: BackendImpl::AbrMemory(index),
                sha256,
                load_duration_ms: elapsed_ms(#[cfg(not(target_family = "wasm"))] start),
                estimated_memory_bytes: mem,
                record_count: Some(count),
                lookup_mode: "in-memory",
            })
        }
        (ExternalDatasetKind::JapanPostUtfKenAll, ExternalDatasetFormat::Csv, DatasetSource::Bytes(bytes)) => {
            let sha256 = sha256_hex(bytes);
            let text = std::str::from_utf8(bytes).map_err(|e| format!("Japan Post CSV is not UTF-8: {e}"))?;
            let index = InMemoryPostalIndex::from_csv_lines(text.lines())?;
            let mem = index.estimated_memory_bytes();
            let count = index.len();
            Ok(LoadedBackend {
                backend: BackendImpl::PostalMemory(index),
                sha256,
                load_duration_ms: elapsed_ms(#[cfg(not(target_family = "wasm"))] start),
                estimated_memory_bytes: mem,
                record_count: Some(count),
                lookup_mode: "in-memory",
            })
        }
        #[cfg(not(target_family = "wasm"))]
        (ExternalDatasetKind::AbrTown, ExternalDatasetFormat::Csv, DatasetSource::Path(path)) => {
            let sha256 = sha256_file_hex(path)?;
            let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let reader = BufReader::with_capacity(256 * 1024, file);
            let mut lines_iter = reader.lines().map_while(Result::ok);
            let index = InMemoryAbrIndex::from_csv_lines_owned(&mut lines_iter)?;
            let mem = index.estimated_memory_bytes();
            let count = index.len();
            Ok(LoadedBackend {
                backend: BackendImpl::AbrMemory(index),
                sha256,
                load_duration_ms: start.elapsed().as_millis() as u64,
                estimated_memory_bytes: mem,
                record_count: Some(count),
                lookup_mode: "in-memory",
            })
        }
        #[cfg(not(target_family = "wasm"))]
        (ExternalDatasetKind::JapanPostUtfKenAll, ExternalDatasetFormat::Csv, DatasetSource::Path(path)) => {
            let sha256 = sha256_file_hex(path)?;
            let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let reader = BufReader::with_capacity(256 * 1024, file);
            let mut lines_iter = reader.lines().map_while(Result::ok);
            let index = InMemoryPostalIndex::from_csv_lines_owned(&mut lines_iter)?;
            let mem = index.estimated_memory_bytes();
            let count = index.len();
            Ok(LoadedBackend {
                backend: BackendImpl::PostalMemory(index),
                sha256,
                load_duration_ms: start.elapsed().as_millis() as u64,
                estimated_memory_bytes: mem,
                record_count: Some(count),
                lookup_mode: "in-memory",
            })
        }
        (
            kind @ (ExternalDatasetKind::CorporateNumber
            | ExternalDatasetKind::NameDictionary
            | ExternalDatasetKind::VariantCluster
            | ExternalDatasetKind::PhoneMunicipality),
            ExternalDatasetFormat::Csv,
            DatasetSource::Bytes(bytes),
        ) => {
            let sha256 = sha256_hex(bytes);
            let text = std::str::from_utf8(bytes).map_err(|e| format!("CSV is not UTF-8: {e}"))?;
            let mut lines_iter = text.lines().map(str::to_owned);
            load_domain_csv(kind, &mut lines_iter, sha256, elapsed_ms(#[cfg(not(target_family = "wasm"))] start))
        }
        #[cfg(not(target_family = "wasm"))]
        (
            kind @ (ExternalDatasetKind::CorporateNumber
            | ExternalDatasetKind::NameDictionary
            | ExternalDatasetKind::VariantCluster
            | ExternalDatasetKind::PhoneMunicipality),
            ExternalDatasetFormat::Csv,
            DatasetSource::Path(path),
        ) => {
            let sha256 = sha256_file_hex(path)?;
            let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let reader = BufReader::with_capacity(256 * 1024, file);
            let mut lines_iter = reader.lines().map_while(Result::ok);
            load_domain_csv(kind, &mut lines_iter, sha256, start.elapsed().as_millis() as u64)
        }
        #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm")))]
        (ExternalDatasetKind::AbrTown, ExternalDatasetFormat::Parquet, DatasetSource::Bytes(bytes)) => {
            let sha256 = sha256_hex(bytes);
            let index = InMemoryAbrIndex::from_parquet_bytes(bytes)?;
            let mem = index.estimated_memory_bytes();
            let count = index.len();
            Ok(LoadedBackend {
                backend: BackendImpl::AbrMemory(index),
                sha256,
                load_duration_ms: elapsed_ms(#[cfg(not(target_family = "wasm"))] start),
                estimated_memory_bytes: mem,
                record_count: Some(count),
                lookup_mode: "in-memory",
            })
        }
        #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm")))]
        (ExternalDatasetKind::JapanPostUtfKenAll, ExternalDatasetFormat::Parquet, DatasetSource::Bytes(bytes)) => {
            let sha256 = sha256_hex(bytes);
            let index = InMemoryPostalIndex::from_parquet_bytes(bytes)?;
            let mem = index.estimated_memory_bytes();
            let count = index.len();
            Ok(LoadedBackend {
                backend: BackendImpl::PostalMemory(index),
                sha256,
                load_duration_ms: elapsed_ms(#[cfg(not(target_family = "wasm"))] start),
                estimated_memory_bytes: mem,
                record_count: Some(count),
                lookup_mode: "in-memory",
            })
        }
        #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm")))]
        (
            kind @ (ExternalDatasetKind::CorporateNumber
            | ExternalDatasetKind::NameDictionary
            | ExternalDatasetKind::VariantCluster
            | ExternalDatasetKind::PhoneMunicipality),
            ExternalDatasetFormat::Parquet,
            DatasetSource::Bytes(bytes),
        ) => {
            let sha256 = sha256_hex(bytes);
            let table = crate::query::read_parquet_bytes(bytes)?;
            let mut lines_iter = parquet_table_csv_lines(&table).into_iter();
            load_domain_csv(kind, &mut lines_iter, sha256, elapsed_ms(#[cfg(not(target_family = "wasm"))] start))
        }
        #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        (ExternalDatasetKind::AbrTown, ExternalDatasetFormat::Parquet, DatasetSource::Path(path)) => {
            let sha256 = sha256_file_hex(path)?;
            let index = InMemoryAbrIndex::from_parquet(path)?;
            let mem = index.estimated_memory_bytes();
            let count = index.len();
            Ok(LoadedBackend {
                backend: BackendImpl::AbrMemory(index),
                sha256,
                load_duration_ms: start.elapsed().as_millis() as u64,
                estimated_memory_bytes: mem,
                record_count: Some(count),
                lookup_mode: "in-memory",
            })
        }
        #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        (ExternalDatasetKind::JapanPostUtfKenAll, ExternalDatasetFormat::Parquet, DatasetSource::Path(path)) => {
            let sha256 = sha256_file_hex(path)?;
            let index = InMemoryPostalIndex::from_parquet(path)?;
            let mem = index.estimated_memory_bytes();
            let count = index.len();
            Ok(LoadedBackend {
                backend: BackendImpl::PostalMemory(index),
                sha256,
                load_duration_ms: start.elapsed().as_millis() as u64,
                estimated_memory_bytes: mem,
                record_count: Some(count),
                lookup_mode: "in-memory",
            })
        }
        #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        (
            kind @ (ExternalDatasetKind::CorporateNumber
            | ExternalDatasetKind::NameDictionary
            | ExternalDatasetKind::VariantCluster
            | ExternalDatasetKind::PhoneMunicipality),
            ExternalDatasetFormat::Parquet,
            DatasetSource::Path(path),
        ) => {
            let sha256 = sha256_file_hex(path)?;
            let table = crate::query::read_parquet(path)?;
            let mut lines_iter = parquet_table_csv_lines(&table).into_iter();
            load_domain_csv(kind, &mut lines_iter, sha256, start.elapsed().as_millis() as u64)
        }
        #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        (ExternalDatasetKind::AbrTown, ExternalDatasetFormat::Sqlite, DatasetSource::Path(path)) => {
            let sha256 = sha256_file_hex(path)?;
            let index = SqliteAbrIndex::open(path, spec.table_name.as_deref())?;
            Ok(LoadedBackend {
                backend: BackendImpl::AbrSqlite(index),
                sha256,
                load_duration_ms: start.elapsed().as_millis() as u64,
                estimated_memory_bytes: 0,
                record_count: None,
                lookup_mode: "sqlite-on-demand",
            })
        }
        #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        (ExternalDatasetKind::JapanPostUtfKenAll, ExternalDatasetFormat::Sqlite, DatasetSource::Path(path)) => {
            let sha256 = sha256_file_hex(path)?;
            let index = SqlitePostalIndex::open(path, spec.table_name.as_deref())?;
            Ok(LoadedBackend {
                backend: BackendImpl::PostalSqlite(index),
                sha256,
                load_duration_ms: start.elapsed().as_millis() as u64,
                estimated_memory_bytes: 0,
                record_count: None,
                lookup_mode: "sqlite-on-demand",
            })
        }
        _ => Err("Unsupported dataset source/format combination on this platform".into()),
    }
}

fn load_domain_csv(
    kind: ExternalDatasetKind,
    lines: &mut dyn Iterator<Item = String>,
    sha256: String,
    load_duration_ms: u64,
) -> Result<LoadedBackend, String> {
    match kind {
        ExternalDatasetKind::CorporateNumber => {
            let index = InMemoryCorporateIndex::from_csv_lines_owned(lines)?;
            let mem = index.estimated_memory_bytes();
            let count = index.len();
            Ok(LoadedBackend {
                backend: BackendImpl::CorporateMemory(index),
                sha256,
                load_duration_ms,
                estimated_memory_bytes: mem,
                record_count: Some(count),
                lookup_mode: "in-memory",
            })
        }
        ExternalDatasetKind::NameDictionary => {
            let index = InMemoryNameDictionary::from_csv_lines_owned(lines)?;
            let mem = index.estimated_memory_bytes();
            let count = index.len();
            Ok(LoadedBackend {
                backend: BackendImpl::NameDictMemory(index),
                sha256,
                load_duration_ms,
                estimated_memory_bytes: mem,
                record_count: Some(count),
                lookup_mode: "in-memory",
            })
        }
        ExternalDatasetKind::VariantCluster => {
            let index = InMemoryVariantClusterIndex::from_csv_lines_owned(lines)?;
            let mem = index.estimated_memory_bytes();
            let count = index.len();
            Ok(LoadedBackend {
                backend: BackendImpl::VariantClusterMemory(index),
                sha256,
                load_duration_ms,
                estimated_memory_bytes: mem,
                record_count: Some(count),
                lookup_mode: "in-memory",
            })
        }
        ExternalDatasetKind::PhoneMunicipality => {
            let index = InMemoryPhoneMunicipalityIndex::from_csv_lines_owned(lines)?;
            let mem = index.estimated_memory_bytes();
            let count = index.len();
            Ok(LoadedBackend {
                backend: BackendImpl::PhoneMunicipalityMemory(index),
                sha256,
                load_duration_ms,
                estimated_memory_bytes: mem,
                record_count: Some(count),
                lookup_mode: "in-memory",
            })
        }
        _ => Err("Unsupported domain CSV kind".into()),
    }
}

// ---------------------------------------------------------------------------
// Compact normalization & FNV-1a hashing for address prefix matching
// ---------------------------------------------------------------------------

fn fnv1a64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn fold_width_char(c: char) -> char {
    match c {
        '０'..='９' | 'Ａ'..='Ｚ' | 'ａ'..='ｚ' | '－' => {
            char::from_u32(c as u32 - 0xfee0).unwrap_or(c)
        }
        '‐' | '‑' | '−' => '-',
        _ => c,
    }
}

/// Normalize a town/address prefix for dictionary key lookup:
/// - Trim and remove whitespace
/// - Fold fullwidth ASCII digits/letters/hyphens
/// - Fold `ヶ`/`ケ`/`ヵ`/`が` -> `が`
/// - Strip `大字` and `字` when they precede a town name
/// - Convert kanji numerals before `丁目` (e.g. `二丁目` -> `2丁目`)
fn normalize_place_key(raw: &str) -> String {
    let mut s = String::with_capacity(raw.len());
    for c in raw.chars() {
        if c.is_whitespace() || c == '\u{3000}' {
            continue;
        }
        let c = fold_width_char(c);
        s.push(match c {
            'ヶ' | 'ケ' | 'ヵ' | 'が' => 'が',
            _ => c,
        });
    }
    let s = s.replace("大字", "");
    normalize_chome_kanji(&s)
}

fn normalize_chome_kanji(s: &str) -> String {
    // Replace `<kanji_num>丁目` with `<ascii_num>丁目`
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find("丁目") {
        let before = &rest[..pos];
        let mut num_start = before.len();
        for (idx, ch) in before.char_indices().rev() {
            if matches!(
                ch,
                '〇' | '零' | '一' | '二' | '三' | '四' | '五' | '六' | '七' | '八' | '九' | '十' | '百' | '千'
            ) {
                num_start = idx;
            } else {
                break;
            }
        }
        if num_start < before.len() {
            if let Some(n) = parse_kanji_small_num(&before[num_start..]) {
                out.push_str(&before[..num_start]);
                out.push_str(&n.to_string());
                out.push_str("丁目");
                rest = &rest[pos + "丁目".len()..];
                continue;
            }
        }
        out.push_str(&rest[..pos + "丁目".len()]);
        rest = &rest[pos + "丁目".len()..];
    }
    out.push_str(rest);
    out
}

fn parse_kanji_small_num(text: &str) -> Option<u32> {
    let mut total = 0u32;
    let mut pending: Option<u32> = None;
    let mut prev_unit = 10_000u32;
    for c in text.chars() {
        let c = if c == '零' { '〇' } else { c };
        if let Some(d) = "〇一二三四五六七八九".chars().position(|x| x == c) {
            if pending.replace(d as u32).is_some() {
                return None;
            }
        } else {
            let unit = match c {
                '十' => 10,
                '百' => 100,
                '千' => 1000,
                _ => return None,
            };
            if unit >= prev_unit || pending == Some(0) {
                return None;
            }
            total += pending.take().unwrap_or(1) * unit;
            prev_unit = unit;
        }
    }
    Some(total + pending.unwrap_or(0))
}

fn parse_csv_row(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == ',' {
            fields.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    fields.push(cur);
    fields
}

// ---------------------------------------------------------------------------
// Compact in-memory ABR Town Index
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Municipality {
    lasdec_code: String,
    pref: String,
    rest_prefix: String,
}

#[derive(Clone, Copy)]
struct CompactAbrEntry {
    muni_id: u16,
    machiaza_offset: u32,
    machiaza_len: u8,
    town_offset: u32,
    town_len: u16,
}

struct InMemoryAbrIndex {
    municipalities: Vec<Municipality>,
    muni_map: HashMap<(String, String), u16>,
    arena: String,
    entries: Vec<CompactAbrEntry>,
    /// Maps FNV-1a hash of normalized full or pref-less town key -> entry indices.
    /// Using a flat `u32` slot for the common unique case, or `COLLISION` sentinel + overflow list.
    hash_index: HashMap<u64, u32>,
    collisions: Vec<(u64, Vec<u32>)>,
}

const COLLISION_BIT: u32 = 0x8000_0000;

enum AbrKeyMatch {
    Missing,
    Unique(AddressLookup),
    Ambiguous,
}

impl InMemoryAbrIndex {
    fn new() -> Self {
        Self {
            municipalities: Vec::new(),
            muni_map: HashMap::new(),
            arena: String::new(),
            entries: Vec::new(),
            hash_index: HashMap::new(),
            collisions: Vec::new(),
        }
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    fn estimated_memory_bytes(&self) -> usize {
        let muni_bytes = self.municipalities.capacity() * std::mem::size_of::<Municipality>()
            + self.municipalities.iter().map(|m| m.lasdec_code.capacity() + m.pref.capacity() + m.rest_prefix.capacity()).sum::<usize>();
        let entries_bytes = self.entries.capacity() * std::mem::size_of::<CompactAbrEntry>();
        let index_bytes = self.hash_index.capacity() * (std::mem::size_of::<u64>() + std::mem::size_of::<u32>() + 1);
        let coll_bytes = self.collisions.iter().map(|(_, v)| v.capacity() * 4 + 24).sum::<usize>();
        self.arena.capacity() + muni_bytes + entries_bytes + index_bytes + coll_bytes
    }

    fn intern_muni(&mut self, lasdec_code: &str, pref: &str, rest_prefix: &str) -> u16 {
        let key = (lasdec_code.to_owned(), rest_prefix.to_owned());
        if let Some(&id) = self.muni_map.get(&key) {
            return id;
        }
        let id = self.municipalities.len() as u16;
        self.municipalities.push(Municipality {
            lasdec_code: lasdec_code.to_owned(),
            pref: pref.to_owned(),
            rest_prefix: rest_prefix.to_owned(),
        });
        self.muni_map.insert(key, id);
        id
    }

    fn insert_hash(&mut self, h: u64, entry_idx: u32) {
        if let Some(existing) = self.hash_index.get_mut(&h) {
            if *existing & COLLISION_BIT != 0 {
                let c_idx = (*existing & !COLLISION_BIT) as usize;
                self.collisions[c_idx].1.push(entry_idx);
            } else {
                let prev = *existing;
                let c_idx = self.collisions.len() as u32;
                self.collisions.push((h, vec![prev, entry_idx]));
                *existing = COLLISION_BIT | c_idx;
            }
        } else {
            self.hash_index.insert(h, entry_idx);
        }
    }

    fn push_row(
        &mut self,
        lasdec_code: &str,
        machiaza_id: &str,
        pref: &str,
        county: &str,
        city: &str,
        ward: &str,
        oaza_cho: &str,
        chome: &str,
        koaza: &str,
    ) {
        if lasdec_code.is_empty() || machiaza_id.is_empty() {
            return;
        }
        let rest_prefix = format!("{county}{city}{ward}");
        let muni_id = self.intern_muni(lasdec_code, pref, &rest_prefix);
        let town_part = format!("{oaza_cho}{chome}{koaza}");
        let machiaza_offset = self.arena.len() as u32;
        self.arena.push_str(machiaza_id);
        let machiaza_len = machiaza_id.len().min(u8::MAX as usize) as u8;
        let town_offset = self.arena.len() as u32;
        self.arena.push_str(&town_part);
        let town_len = town_part.len().min(u16::MAX as usize) as u16;

        let entry_idx = self.entries.len() as u32;
        self.entries.push(CompactAbrEntry {
            muni_id,
            machiaza_offset,
            machiaza_len,
            town_offset,
            town_len,
        });

        let full_key = normalize_place_key(&format!("{pref}{rest_prefix}{town_part}"));
        if !full_key.is_empty() {
            self.insert_hash(fnv1a64(&full_key), entry_idx);
        }
        if !pref.is_empty() {
            let no_pref_key = normalize_place_key(&format!("{rest_prefix}{town_part}"));
            if !no_pref_key.is_empty() && no_pref_key != full_key {
                self.insert_hash(fnv1a64(&no_pref_key), entry_idx);
            }
        }
        if !county.is_empty() {
            let no_county_key = normalize_place_key(&format!("{pref}{city}{ward}{town_part}"));
            if !no_county_key.is_empty() && no_county_key != full_key {
                self.insert_hash(fnv1a64(&no_county_key), entry_idx);
            }
        }
    }

    fn from_csv_lines<'a>(lines: impl Iterator<Item = &'a str>) -> Result<Self, String> {
        let mut owned = lines.map(str::to_owned);
        Self::from_csv_lines_owned(&mut owned)
    }

    fn from_csv_lines_owned(lines: &mut dyn Iterator<Item = String>) -> Result<Self, String> {
        let Some(header_line) = lines.next() else {
            return Err("ABR CSV is empty".into());
        };
        let header = parse_csv_row(header_line.trim_start_matches('\u{feff}'));
        let col_idx = |names: &[&str]| -> Option<usize> {
            header.iter().position(|h| {
                let h = h.trim().to_ascii_lowercase();
                names.iter().any(|n| h == *n)
            })
        };
        let i_lg = col_idx(&["lg_code", "lasdec_code", "全国地方公共団体コード"])
            .ok_or("ABR CSV missing lg_code / lasdec_code column")?;
        let i_machi = col_idx(&["machiaza_id", "町字id"])
            .ok_or("ABR CSV missing machiaza_id column")?;
        let i_pref = col_idx(&["pref", "都道府県名"]);
        let i_county = col_idx(&["county", "郡名"]);
        let i_city = col_idx(&["city", "市区町村名"]);
        let i_ward = col_idx(&["ward", "政令市区名", "区名"]);
        let i_oaza = col_idx(&["oaza_cho", "大字・町名", "大字町名"]);
        let i_chome = col_idx(&["chome", "丁目名"]);
        let i_koaza = col_idx(&["koaza", "小字名"]);

        let mut idx = Self::new();
        for line in lines {
            if line.trim().is_empty() {
                continue;
            }
            let row = parse_csv_row(&line);
            let get = |i: Option<usize>| i.and_then(|k| row.get(k)).map(|s| s.trim()).unwrap_or("");
            idx.push_row(
                get(Some(i_lg)),
                get(Some(i_machi)),
                get(i_pref),
                get(i_county),
                get(i_city),
                get(i_ward),
                get(i_oaza),
                get(i_chome),
                get(i_koaza),
            );
        }
        Ok(idx)
    }

    #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    fn from_parquet(path: &Path) -> Result<Self, String> {
        let table = crate::query::read_parquet(path)?;
        Self::from_parquet_table(&table)
    }

    #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm")))]
    fn from_parquet_bytes(bytes: &[u8]) -> Result<Self, String> {
        let table = crate::query::read_parquet_bytes(bytes)?;
        Self::from_parquet_table(&table)
    }

    #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm")))]
    fn from_parquet_table(table: &crate::query::QTable) -> Result<Self, String> {
        let col_idx = |names: &[&str]| -> Option<usize> {
            table.columns.iter().position(|c| {
                let h = c.name.trim().to_ascii_lowercase();
                names.iter().any(|n| h == *n)
            })
        };
        let i_lg = col_idx(&["lg_code", "lasdec_code"]).ok_or("ABR Parquet missing lg_code")?;
        let i_machi = col_idx(&["machiaza_id"]).ok_or("ABR Parquet missing machiaza_id")?;
        let i_pref = col_idx(&["pref"]);
        let i_county = col_idx(&["county"]);
        let i_city = col_idx(&["city"]);
        let i_ward = col_idx(&["ward"]);
        let i_oaza = col_idx(&["oaza_cho"]);
        let i_chome = col_idx(&["chome"]);
        let i_koaza = col_idx(&["koaza"]);

        let mut idx = Self::new();
        for row in &table.rows {
            let get = |i: Option<usize>| -> String {
                i.and_then(|k| row.get(k))
                    .map(cell_as_text)
                    .unwrap_or_default()
            };
            idx.push_row(
                &get(Some(i_lg)),
                &get(Some(i_machi)),
                &get(i_pref),
                &get(i_county),
                &get(i_city),
                &get(i_ward),
                &get(i_oaza),
                &get(i_chome),
                &get(i_koaza),
            );
        }
        Ok(idx)
    }

    fn verify_and_build_result(&self, entry_idx: u32, key: &str, remainder: &str) -> Option<AddressLookup> {
        let entry = self.entries[entry_idx as usize];
        let muni = &self.municipalities[entry.muni_id as usize];
        let machiaza_id = &self.arena[entry.machiaza_offset as usize..entry.machiaza_offset as usize + entry.machiaza_len as usize];
        let town_part = &self.arena[entry.town_offset as usize..entry.town_offset as usize + entry.town_len as usize];
        let full = normalize_place_key(&format!("{}{}{}", muni.pref, muni.rest_prefix, town_part));
        let no_pref = normalize_place_key(&format!("{}{}", muni.rest_prefix, town_part));
        if key == full || key == no_pref {
            Some(AddressLookup {
                lasdec_code: muni.lasdec_code.clone(),
                machiaza_id: machiaza_id.to_owned(),
                remainder: remainder.to_owned(),
            })
        } else {
            None
        }
    }

    fn lookup_exact_key(&self, key: &str, remainder: &str) -> AbrKeyMatch {
        let Some(&slot) = self.hash_index.get(&fnv1a64(key)) else {
            return AbrKeyMatch::Missing;
        };
        if slot & COLLISION_BIT == 0 {
            return self
                .verify_and_build_result(slot, key, remainder)
                .map_or(AbrKeyMatch::Missing, AbrKeyMatch::Unique);
        }

        let c_idx = (slot & !COLLISION_BIT) as usize;
        let mut matched: Option<AddressLookup> = None;
        for &entry_idx in &self.collisions[c_idx].1 {
            let Some(candidate) = self.verify_and_build_result(entry_idx, key, remainder) else {
                continue;
            };
            if let Some(previous) = &matched {
                if previous.lasdec_code != candidate.lasdec_code
                    || previous.machiaza_id != candidate.machiaza_id
                {
                    return AbrKeyMatch::Ambiguous;
                }
            } else {
                matched = Some(candidate);
            }
        }
        matched.map_or(AbrKeyMatch::Missing, AbrKeyMatch::Unique)
    }

    fn lookup(&self, address: &str) -> Option<AddressLookup> {
        let norm = normalize_place_key(address);
        if norm.is_empty() {
            return None;
        }
        let boundaries: Vec<usize> = norm
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(norm.len()))
            .filter(|&b| b > 0)
            .collect();
        for &end in boundaries.iter().rev() {
            let prefix = &norm[..end];
            let rem = &norm[end..];
            // Prefer an explicit chome encoded in hyphen notation, e.g. 2-1-2.
            if let Some((chome_num, after_hyphen)) = split_leading_hyphen_number(rem) {
                let specific = format!("{prefix}{chome_num}丁目");
                match self.lookup_exact_key(&specific, after_hyphen) {
                    AbrKeyMatch::Unique(found) => return Some(found),
                    AbrKeyMatch::Ambiguous => return None,
                    AbrKeyMatch::Missing => {}
                }
            }
            match self.lookup_exact_key(prefix, rem) {
                AbrKeyMatch::Unique(found) => return Some(found),
                // Falling back to a shorter town can turn ambiguity into a wrong match.
                AbrKeyMatch::Ambiguous => return None,
                AbrKeyMatch::Missing => {}
            }
        }
        None
    }
}

fn split_leading_hyphen_number(rem: &str) -> Option<(&str, &str)> {
    let digit_end = rem
        .char_indices()
        .find(|(_, c)| !c.is_ascii_digit())
        .map(|(i, _)| i)?;
    if digit_end == 0 {
        return None;
    }
    let after = &rem[digit_end..];
    let after = after.strip_prefix('-')?;
    if after.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        Some((&rem[..digit_end], after))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// In-memory Japan Post Postal Code Index
// ---------------------------------------------------------------------------

struct InMemoryPostalIndex {
    entries: HashMap<String, PostalLookup>,
}

impl InMemoryPostalIndex {
    fn len(&self) -> usize {
        self.entries.len()
    }

    fn estimated_memory_bytes(&self) -> usize {
        self.entries.capacity() * (std::mem::size_of::<String>() + std::mem::size_of::<PostalLookup>() + 48)
    }

    fn insert_row(&mut self, postal: &str, lasdec: &str, pref: &str, city: &str, town: &str) {
        let postal = normalize_postal7(postal);
        if postal.len() != 7 {
            return;
        }
        let town_clean = if town == "以下に掲載がない場合" { "" } else { town };
        let address_prefix = format!("{pref}{city}{town_clean}");
        self.entries.entry(postal.clone()).or_insert(PostalLookup {
            postal_code: postal,
            lasdec_code: lasdec.to_owned(),
            address_prefix,
        });
    }

    fn from_csv_lines<'a>(lines: impl Iterator<Item = &'a str>) -> Result<Self, String> {
        let mut owned = lines.map(str::to_owned);
        Self::from_csv_lines_owned(&mut owned)
    }

    fn from_csv_lines_owned(lines: &mut dyn Iterator<Item = String>) -> Result<Self, String> {
        let mut idx = Self {
            entries: HashMap::new(),
        };
        let mut header_cols: Option<(usize, Option<usize>, Option<usize>, Option<usize>, Option<usize>)> = None;
        let mut first = true;
        for line in lines {
            if line.trim().is_empty() {
                continue;
            }
            let row = parse_csv_row(line.trim_start_matches('\u{feff}'));
            if first {
                first = false;
                let lower: Vec<String> = row.iter().map(|s| s.trim().to_ascii_lowercase()).collect();
                if let Some(p_idx) = lower.iter().position(|h| matches!(h.as_str(), "postal_code" | "zipcode" | "郵便番号")) {
                    let lg_idx = lower.iter().position(|h| matches!(h.as_str(), "lg_code" | "lasdec_code" | "全国地方公共団体コード"));
                    let pref_idx = lower.iter().position(|h| matches!(h.as_str(), "pref" | "都道府県名"));
                    let city_idx = lower.iter().position(|h| matches!(h.as_str(), "city" | "市区町村名"));
                    let town_idx = lower.iter().position(|h| matches!(h.as_str(), "town" | "oaza_cho" | "町域名"));
                    header_cols = Some((p_idx, lg_idx, pref_idx, city_idx, town_idx));
                    continue;
                }
            }
            if let Some((p_idx, lg_idx, pref_idx, city_idx, town_idx)) = header_cols {
                let get = |i: Option<usize>| i.and_then(|k| row.get(k)).map(|s| s.trim()).unwrap_or("");
                idx.insert_row(get(Some(p_idx)), get(lg_idx), get(pref_idx), get(city_idx), get(town_idx));
            } else if row.len() >= 9 {
                // Standard Japan Post `utf_ken_all.csv` 15-column layout (no header).
                idx.insert_row(row[2].trim(), row[0].trim(), row[6].trim(), row[7].trim(), row[8].trim());
            }
        }
        Ok(idx)
    }

    #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    fn from_parquet(path: &Path) -> Result<Self, String> {
        let table = crate::query::read_parquet(path)?;
        Self::from_parquet_table(&table)
    }

    #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm")))]
    fn from_parquet_bytes(bytes: &[u8]) -> Result<Self, String> {
        let table = crate::query::read_parquet_bytes(bytes)?;
        Self::from_parquet_table(&table)
    }

    #[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm")))]
    fn from_parquet_table(table: &crate::query::QTable) -> Result<Self, String> {
        let col_idx = |names: &[&str]| -> Option<usize> {
            table.columns.iter().position(|c| {
                let h = c.name.trim().to_ascii_lowercase();
                names.iter().any(|n| h == *n)
            })
        };
        let i_postal = col_idx(&["postal_code", "zipcode"]).ok_or("Postal Parquet missing postal_code")?;
        let i_lg = col_idx(&["lg_code", "lasdec_code"]);
        let i_pref = col_idx(&["pref"]);
        let i_city = col_idx(&["city"]);
        let i_town = col_idx(&["town", "oaza_cho"]);

        let mut idx = Self {
            entries: HashMap::new(),
        };
        for row in &table.rows {
            let get = |i: Option<usize>| -> String {
                i.and_then(|k| row.get(k)).map(cell_as_text).unwrap_or_default()
            };
            idx.insert_row(&get(Some(i_postal)), &get(i_lg), &get(i_pref), &get(i_city), &get(i_town));
        }
        Ok(idx)
    }

    fn lookup(&self, postal_code: &str) -> Option<PostalLookup> {
        let key = normalize_postal7(postal_code);
        self.entries.get(&key).cloned()
    }
}

fn normalize_postal7(raw: &str) -> String {
    raw.chars()
        .map(fold_width_char)
        .filter(|c| c.is_ascii_digit())
        .collect()
}

#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm")))]
fn cell_as_text(cell: &crate::CellValue) -> String {
    match cell {
        crate::CellValue::Text(s) => s.clone(),
        crate::CellValue::Number(n) => {
            if n.fract() == 0.0 {
                format!("{}", *n as i64)
            } else {
                n.to_string()
            }
        }
        crate::CellValue::Bool(b) => {
            if *b {
                "true".into()
            } else {
                "false".into()
            }
        }
        _ => String::new(),
    }
}

#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm")))]
fn parquet_table_csv_lines(table: &crate::query::QTable) -> Vec<String> {
    fn escape_csv(value: &str) -> String {
        if value.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", value.replace('"', "\"\""))
        } else {
            value.to_owned()
        }
    }
    let mut lines = Vec::with_capacity(table.rows.len() + 1);
    lines.push(
        table
            .columns
            .iter()
            .map(|c| escape_csv(&c.name))
            .collect::<Vec<_>>()
            .join(","),
    );
    for row in &table.rows {
        lines.push(
            (0..table.columns.len())
                .map(|i| {
                    let s = row.get(i).map(cell_as_text).unwrap_or_default();
                    escape_csv(&s)
                })
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    lines
}

// ---------------------------------------------------------------------------
// On-demand SQLite Backends (Turso / turso_core)
// ---------------------------------------------------------------------------

#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
const PREFECTURES: &[&str] = &[
    "北海道", "青森県", "岩手県", "宮城県", "秋田県", "山形県", "福島県",
    "茨城県", "栃木県", "群馬県", "埼玉県", "千葉県", "東京都", "神奈川県",
    "新潟県", "富山県", "石川県", "福井県", "山梨県", "長野県", "岐阜県",
    "静岡県", "愛知県", "三重県", "滋賀県", "京都府", "大阪府", "兵庫県",
    "奈良県", "和歌山県", "鳥取県", "島根県", "岡山県", "広島県", "山口県",
    "徳島県", "香川県", "愛媛県", "高知県", "福岡県", "佐賀県", "長崎県",
    "熊本県", "大分県", "宮崎県", "鹿児島県", "沖縄県",
];

#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn open_turso_readonly(path: &Path) -> Result<(Arc<turso_core::Database>, Arc<turso_core::Connection>), String> {
    let canon = path.canonicalize().map_err(|e| format!("{}: {e}", path.display()))?;
    let path_str = canon.to_str().ok_or("SQLite path is not valid UTF-8")?;
    let io = Arc::new(turso_core::PlatformIO::new().map_err(|e| e.to_string())?);
    let options = turso_core::OpenOptions::new(Arc::new(turso_core::SqliteDialect))
        .flags(turso_core::OpenFlags::ReadOnly);
    let db = turso_core::Database::open(io, path_str, options).map_err(|e| e.to_string())?;
    let conn = db.connect().map_err(|e| e.to_string())?;
    conn.set_query_only(true);
    Ok((db, conn))
}

#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn pick_sqlite_table(path: &Path, requested: Option<&str>, preferred: &[&str]) -> Result<String, String> {
    let tables = crate::query::sqlite_tables(path)?;
    if let Some(req) = requested {
        return tables
            .into_iter()
            .find(|t| t == req)
            .ok_or_else(|| format!("SQLite table not found: {req}"));
    }
    for cand in preferred {
        if let Some(found) = tables.iter().find(|t| t.eq_ignore_ascii_case(cand)) {
            return Ok(found.clone());
        }
    }
    tables
        .into_iter()
        .next()
        .ok_or_else(|| "SQLite database has no user tables".to_owned())
}

#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn turso_value_to_string(v: &turso_core::Value) -> String {
    match v {
        turso_core::Value::Text(t) => t.as_str().to_owned(),
        turso_core::Value::Numeric(turso_core::Numeric::Integer(i)) => i.to_string(),
        turso_core::Value::Numeric(turso_core::Numeric::Float(f)) => f.to_string(),
        _ => String::new(),
    }
}

#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
struct SqliteAbrIndex {
    _db: Arc<turso_core::Database>,
    conn: Mutex<Arc<turso_core::Connection>>,
    table_ident: String,
    col_lg: String,
    col_machi: String,
    col_pref: Option<String>,
    col_county: Option<String>,
    col_city: Option<String>,
    col_ward: Option<String>,
    col_oaza: Option<String>,
    col_chome: Option<String>,
    col_koaza: Option<String>,
    cache: Mutex<HashMap<String, Arc<InMemoryAbrIndex>>>,
}

#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
impl SqliteAbrIndex {
    fn open(path: &Path, table_name: Option<&str>) -> Result<Self, String> {
        let table = pick_sqlite_table(path, table_name, &["town", "abr_town"])?;
        let cols_json = crate::query::sqlite_columns(path, &table)?;
        let col_names: Vec<String> = cols_json
            .iter()
            .filter_map(|v| v.get("name").and_then(|n| n.as_str()).map(str::to_owned))
            .collect();
        let find_col = |names: &[&str]| -> Option<String> {
            col_names
                .iter()
                .find(|c| names.iter().any(|n| c.eq_ignore_ascii_case(n)))
                .cloned()
        };
        let col_lg = find_col(&["lg_code", "lasdec_code"]).ok_or("SQLite ABR table missing lg_code")?;
        let col_machi = find_col(&["machiaza_id"]).ok_or("SQLite ABR table missing machiaza_id")?;
        let (db, conn) = open_turso_readonly(path)?;
        Ok(Self {
            _db: db,
            conn: Mutex::new(conn),
            table_ident: format!("\"{}\"", table.replace('"', "\"\"")),
            col_lg,
            col_machi,
            col_pref: find_col(&["pref"]),
            col_county: find_col(&["county"]),
            col_city: find_col(&["city"]),
            col_ward: find_col(&["ward"]),
            col_oaza: find_col(&["oaza_cho"]),
            col_chome: find_col(&["chome"]),
            col_koaza: find_col(&["koaza"]),
            cache: Mutex::new(HashMap::new()),
        })
    }

    fn lookup(&self, address: &str) -> Option<AddressLookup> {
        let norm = normalize_place_key(address);
        if norm.is_empty() {
            return None;
        }
        // Determine a city/municipality cache key from the address prefix.
        let (pref_opt, after_pref) = if let Some(p) = PREFECTURES.iter().find(|&&p| norm.starts_with(p)) {
            (Some(*p), &norm[p.len()..])
        } else {
            (None, norm.as_str())
        };
        let city_token = extract_municipality_token(after_pref)?;
        let cache_key = format!("{}:{city_token}", pref_opt.unwrap_or(""));

        if let Some(cached) = self.cache.lock().unwrap().get(&cache_key).cloned() {
            return cached.lookup(address);
        }

        let mut select_cols = vec![
            format!("\"{}\"", self.col_lg),
            format!("\"{}\"", self.col_machi),
        ];
        for c in [&self.col_pref, &self.col_county, &self.col_city, &self.col_ward, &self.col_oaza, &self.col_chome, &self.col_koaza] {
            if let Some(col) = c {
                select_cols.push(format!("\"{col}\""));
            } else {
                select_cols.push("''".to_owned());
            }
        }
        let city_col = self.col_city.as_ref()?;
        let (where_clause, binds): (String, Vec<String>) = if let (Some(p), Some(p_col)) = (pref_opt, &self.col_pref) {
            (
                format!("\"{p_col}\" = ?1 AND \"{city_col}\" = ?2"),
                vec![p.to_owned(), city_token.to_owned()],
            )
        } else {
            (format!("\"{city_col}\" = ?1"), vec![city_token.to_owned()])
        };
        let sql = format!("SELECT {} FROM {} WHERE {where_clause}", select_cols.join(", "), self.table_ident);
        let rows = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(sql).ok()?;
            for (i, val) in binds.into_iter().enumerate() {
                stmt.bind_at(
                    std::num::NonZeroUsize::new(i + 1)?,
                    turso_core::Value::from_text(val),
                )
                .ok()?;
            }
            stmt.run_collect_rows().ok()?
        };
        let mut sub_index = InMemoryAbrIndex::new();
        for row in rows {
            if row.len() < 9 {
                continue;
            }
            sub_index.push_row(
                &turso_value_to_string(&row[0]),
                &turso_value_to_string(&row[1]),
                &turso_value_to_string(&row[2]),
                &turso_value_to_string(&row[3]),
                &turso_value_to_string(&row[4]),
                &turso_value_to_string(&row[5]),
                &turso_value_to_string(&row[6]),
                &turso_value_to_string(&row[7]),
                &turso_value_to_string(&row[8]),
            );
        }
        let sub_index = Arc::new(sub_index);
        let mut cache = self.cache.lock().unwrap();
        if cache.len() >= 64 {
            cache.clear();
        }
        cache.insert(cache_key, Arc::clone(&sub_index));
        sub_index.lookup(address)
    }
}

#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn extract_municipality_token(after_pref: &str) -> Option<&str> {
    // Handle optional `郡` prefix (e.g. `西多摩郡瑞穂町` -> `瑞穂町`)
    let s = if let Some(gun_pos) = after_pref.find('郡') {
        if gun_pos < 18 {
            &after_pref[gun_pos + '郡'.len_utf8()..]
        } else {
            after_pref
        }
    } else {
        after_pref
    };
    for suffix in ['市', '区', '町', '村'] {
        if let Some(pos) = s.find(suffix) {
            if pos > 0 && pos < 24 {
                return Some(&s[..pos + suffix.len_utf8()]);
            }
        }
    }
    None
}

#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
struct SqlitePostalIndex {
    _db: Arc<turso_core::Database>,
    conn: Mutex<Arc<turso_core::Connection>>,
    table_ident: String,
    col_postal: String,
    col_lg: Option<String>,
    col_pref: Option<String>,
    col_city: Option<String>,
    col_town: Option<String>,
}

#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
impl SqlitePostalIndex {
    fn open(path: &Path, table_name: Option<&str>) -> Result<Self, String> {
        let table = pick_sqlite_table(path, table_name, &["utf_ken_all", "postal", "zipcode"])?;
        let cols_json = crate::query::sqlite_columns(path, &table)?;
        let col_names: Vec<String> = cols_json
            .iter()
            .filter_map(|v| v.get("name").and_then(|n| n.as_str()).map(str::to_owned))
            .collect();
        let find_col = |names: &[&str]| -> Option<String> {
            col_names
                .iter()
                .find(|c| names.iter().any(|n| c.eq_ignore_ascii_case(n)))
                .cloned()
        };
        let col_postal = find_col(&["postal_code", "zipcode"]).ok_or("SQLite postal table missing postal_code")?;
        let (db, conn) = open_turso_readonly(path)?;
        Ok(Self {
            _db: db,
            conn: Mutex::new(conn),
            table_ident: format!("\"{}\"", table.replace('"', "\"\"")),
            col_postal,
            col_lg: find_col(&["lg_code", "lasdec_code"]),
            col_pref: find_col(&["pref"]),
            col_city: find_col(&["city"]),
            col_town: find_col(&["town", "oaza_cho"]),
        })
    }

    fn lookup(&self, postal_code: &str) -> Option<PostalLookup> {
        let key = normalize_postal7(postal_code);
        if key.len() != 7 {
            return None;
        }
        let col_or_empty = |c: &Option<String>| {
            c.as_ref()
                .map(|n| format!("\"{n}\""))
                .unwrap_or_else(|| "''".to_owned())
        };
        let sql = format!(
            "SELECT {}, {}, {}, {} FROM {} WHERE \"{}\" = ?1 LIMIT 1",
            col_or_empty(&self.col_lg),
            col_or_empty(&self.col_pref),
            col_or_empty(&self.col_city),
            col_or_empty(&self.col_town),
            self.table_ident,
            self.col_postal,
        );
        let rows = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(sql).ok()?;
            stmt.bind_at(std::num::NonZeroUsize::MIN, turso_core::Value::from_text(key.clone()))
                .ok()?;
            stmt.run_collect_rows().ok()?
        };
        let row = rows.into_iter().next()?;
        if row.len() < 4 {
            return None;
        }
        let lasdec_code = turso_value_to_string(&row[0]);
        let pref = turso_value_to_string(&row[1]);
        let city = turso_value_to_string(&row[2]);
        let town = turso_value_to_string(&row[3]);
        let town_clean = if town == "以下に掲載がない場合" { "" } else { town.as_str() };
        Some(PostalLookup {
            postal_code: key,
            lasdec_code,
            address_prefix: format!("{pref}{city}{town_clean}"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_ABR_CSV: &str = "\
lg_code,machiaza_id,pref,county,city,ward,oaza_cho,chome,koaza
131016,0001000,東京都,,千代田区,,霞が関,,
131016,0001002,東京都,,千代田区,,霞が関,二丁目,
131016,0002000,東京都,,千代田区,,永田町,一丁目,
";

    const SAMPLE_POSTAL_CSV: &str = "\
13101,\"100  \",\"1000013\",\"ﾄｳｷｮｳﾄ\",\"ﾁﾖﾀﾞｸ\",\"ｶｽﾐｶﾞｾｷ\",\"東京都\",\"千代田区\",\"霞が関\",0,0,1,0,0,0
13101,\"100  \",\"1000014\",\"ﾄｳｷｮｳﾄ\",\"ﾁﾖﾀﾞｸ\",\"ﾅｶﾞﾀﾁｮｳ\",\"東京都\",\"千代田区\",\"永田町\",0,0,0,0,0,0
";

    #[test]
    fn lazy_registration_does_zero_io_until_first_lookup() {
        let reg = ExternalReconcileRegistry::new();
        let status = reg
            .register_bytes(
                ExternalDatasetKind::AbrTown,
                ExternalDatasetFormat::Csv,
                SAMPLE_ABR_CSV.as_bytes().to_vec(),
                "town.csv".into(),
                ProvenanceOverrides::default(),
            )
            .unwrap();
        assert!(status.registered);
        assert!(!status.loaded);
        assert!(status.provenance.as_ref().unwrap().sha256.is_none());

        // Status check must not trigger loading.
        assert!(!reg.status(ExternalDatasetKind::AbrTown).loaded);

        // First lookup triggers lazy load.
        let lu = reg.address_lookup("千代田区霞が関2-1-2").unwrap();
        assert_eq!(lu.lasdec_code, "131016");
        assert_eq!(lu.machiaza_id, "0001002");
        assert_eq!(lu.remainder, "1-2");

        let loaded_status = reg.status(ExternalDatasetKind::AbrTown);
        assert!(loaded_status.loaded);
        assert_eq!(loaded_status.record_count, Some(3));
        assert!(loaded_status.provenance.unwrap().sha256.is_some());

        assert!(reg.unregister(ExternalDatasetKind::AbrTown));
        assert!(!reg.status(ExternalDatasetKind::AbrTown).registered);
    }

    #[test]
    fn registered_abr_rejects_ambiguous_town_keys_in_either_row_order() {
        let rows = [
            "131016,0001000,東京都,,府中市,,共通町,,",
            "131016,0001002,東京都,,府中市,,共通町,二丁目,",
            "131016,0001001,東京都,,府中市,,共通,,,",
            "342084,0002000,広島県,,府中市,,共通町,,",
            "342084,0002002,広島県,,府中市,,共通町,二丁目,",
            "342084,0002004,広島県,,府中市,,共通町,四丁目,",
            "342084,0002004,広島県,,府中市,,共通町,四丁目,",
        ];
        for reverse in [false, true] {
            let mut rows = rows;
            if reverse {
                rows.reverse();
            }
            let csv = format!(
                "lg_code,machiaza_id,pref,county,city,ward,oaza_cho,chome,koaza\n{}",
                rows.join("\n")
            );
            let reg = ExternalReconcileRegistry::new();
            reg.register_bytes(
                ExternalDatasetKind::AbrTown,
                ExternalDatasetFormat::Csv,
                csv.into_bytes(),
                "synthetic-town.csv".into(),
                ProvenanceOverrides::default(),
            )
            .unwrap();

            assert!(reg.address_lookup("府中市共通町").is_none());
            assert!(reg.address_lookup("府中市共通町二丁目1-2").is_none());
            assert!(reg.address_lookup("府中市共通町2-1-2").is_none());
            let qualified = reg.address_lookup("東京都府中市共通町2-1-2").unwrap();
            assert_eq!(qualified.lasdec_code, "131016");
            assert_eq!(qualified.machiaza_id, "0001002");
            assert_eq!(qualified.remainder, "1-2");
            let duplicate = reg.address_lookup("府中市共通町4-1-2").unwrap();
            assert_eq!(duplicate.lasdec_code, "342084");
            assert_eq!(duplicate.machiaza_id, "0002004");
            assert_eq!(duplicate.remainder, "1-2");
        }
    }

    #[test]
    fn postal_csv_lookup_handles_utf_ken_all_layout() {
        let reg = ExternalReconcileRegistry::new();
        reg.register_bytes(
            ExternalDatasetKind::JapanPostUtfKenAll,
            ExternalDatasetFormat::Csv,
            SAMPLE_POSTAL_CSV.as_bytes().to_vec(),
            "utf_ken_all.csv".into(),
            ProvenanceOverrides::default(),
        )
        .unwrap();
        let pl = reg.postal_lookup("100-0013").unwrap();
        assert_eq!(pl.postal_code, "1000013");
        assert_eq!(pl.lasdec_code, "13101");
        assert_eq!(pl.address_prefix, "東京都千代田区霞が関");
    }

    #[test]
    fn book_view_reconciles_addresses_via_global_registry() {
        use crate::sheet_calc::BookView;
        use ibis_calc::CellValue;

        let reg = ExternalReconcileRegistry::global();
        reg.unregister_all();
        reg.register_bytes(
            ExternalDatasetKind::AbrTown,
            ExternalDatasetFormat::Csv,
            SAMPLE_ABR_CSV.as_bytes().to_vec(),
            "town.csv".into(),
            ProvenanceOverrides::default(),
        )
        .unwrap();
        reg.register_bytes(
            ExternalDatasetKind::JapanPostUtfKenAll,
            ExternalDatasetFormat::Csv,
            SAMPLE_POSTAL_CSV.as_bytes().to_vec(),
            "utf_ken_all.csv".into(),
            ProvenanceOverrides::default(),
        )
        .unwrap();

        let book = crate::Presentation::empty(crate::geometry::EmuSize::WIDESCREEN);
        let view = BookView::new(&book);
        let (val, _) = ibis_calc::recalc::evaluate(
            &view,
            (0, 0, 0),
            r#"SORANE.FIELDMATCH("東京都千代田区霞が関二丁目１番２号","〒100-0013 2-1-2","address")"#,
        );
        assert_eq!(val, CellValue::Number(1.0));
        reg.unregister_all();
    }

    #[test]
    #[ignore = "synthetic 159MB ABR CSV + SQLite on-demand benchmark (run with --ignored --nocapture)"]
    fn bench_large_abr_csv_and_sqlite_on_demand() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let csv_path = dir.path().join("town_large.csv");
        // Generate ~270,000 rows (~159 MB with realistic metadata padding columns).
        let target_rows = 270_000usize;
        let pad = "0123456789abcdef".repeat(32); // ~512 bytes of extra ABR columns per row
        {
            let f = File::create(&csv_path).unwrap();
            let mut w = std::io::BufWriter::with_capacity(1024 * 1024, f);
            writeln!(w, "lg_code,machiaza_id,pref,county,city,ward,oaza_cho,chome,koaza,extra_meta").unwrap();
            writeln!(w, "131016,0001002,東京都,,千代田区,,霞が関,二丁目,,{pad}").unwrap();
            for i in 1..target_rows {
                let lg = format!("{:06}", 10000 + (i % 1900));
                let machi = format!("{:07}", i);
                writeln!(
                    w,
                    "{lg},{machi},テスト県,,テスト市{},,テスト町{i},一丁目,,{pad}",
                    i % 1900
                )
                .unwrap();
            }
        }
        let csv_size = std::fs::metadata(&csv_path).unwrap().len();

        let reg = ExternalReconcileRegistry::new();
        let t_reg = Instant::now();
        reg.register_path(
            ExternalDatasetKind::AbrTown,
            Some(ExternalDatasetFormat::Csv),
            csv_path,
            None,
            ProvenanceOverrides::default(),
        )
        .unwrap();
        let reg_us = t_reg.elapsed().as_micros();

        let t_lookup1 = Instant::now();
        let lu = reg.address_lookup("千代田区霞が関2-1-2").unwrap();
        let first_lookup_ms = t_lookup1.elapsed().as_millis();
        assert_eq!(lu.machiaza_id, "0001002");

        let t_lookup2 = Instant::now();
        let _ = reg.address_lookup("テスト市12テスト町12一丁目1-1");
        let second_lookup_us = t_lookup2.elapsed().as_micros();

        let st = reg.status(ExternalDatasetKind::AbrTown);
        println!(
            "CSV size={:.1} MB, register={}us, first_lookup(lazy_load)={}ms, second_lookup={}us, records={:?}, est_mem={:.1} MB",
            csv_size as f64 / (1024.0 * 1024.0),
            reg_us,
            first_lookup_ms,
            second_lookup_us,
            st.record_count,
            st.estimated_memory_bytes.unwrap_or(0) as f64 / (1024.0 * 1024.0),
        );
    }

    #[test]
    fn registered_phone_prefix_does_not_guess_a_prefecture() {
        let rows = [
            "000001,埼玉県,架空甲市,04",
            "000002,千葉県,架空乙市,04",
            "000003,千葉県,架空丙市,04",
            "000004,北海道,架空丁市,011",
            "000005,北海道,架空戊市,011",
            "000006,東京都,架空己市,03",
            "000007,東京都,架空庚市,042",
        ];
        for reverse in [false, true] {
            let mut csv = String::from("code,prefecture,municipality,area_code\n");
            for i in 0..rows.len() {
                let index = if reverse { rows.len() - 1 - i } else { i };
                csv.push_str(rows[index]);
                csv.push('\n');
            }
            let reg = ExternalReconcileRegistry::new();
            reg.register_bytes(
                ExternalDatasetKind::PhoneMunicipality,
                ExternalDatasetFormat::Csv,
                csv.into_bytes(),
                "phone.csv".to_owned(),
                ProvenanceOverrides::default(),
            )
            .unwrap();

            assert_eq!(
                reg.area_code_prefecture("04-7000-0000"),
                None,
                "reverse={reverse}"
            );
            assert_eq!(
                reg.area_code_prefecture("011-000-0000").as_deref(),
                Some("北海道")
            );
            assert_eq!(
                reg.area_code_prefecture("03-0000-0000").as_deref(),
                Some("東京都")
            );
            assert_eq!(
                reg.area_code_prefecture("042-000-0000").as_deref(),
                Some("東京都")
            );
            assert_eq!(reg.area_code_prefecture("090-0000-0000"), None);
            assert_eq!(
                reg.municipality_by_code("000001"),
                Some(("埼玉県".to_owned(), "架空甲市".to_owned()))
            );
        }
    }

    #[test]
    fn lazy_domain_extensions_corporate_name_variant_and_phone() {
        let reg = ExternalReconcileRegistry::new();

        // 1. Corporate number (NTA style CSV)
        reg.register_bytes(
            ExternalDatasetKind::CorporateNumber,
            ExternalDatasetFormat::Csv,
            "corporate_number,name,address\n1000012010001,架空株式会社,東京都千代田区霞が関1-1-1\n"
                .as_bytes()
                .to_vec(),
            "corp.csv".to_owned(),
            ProvenanceOverrides::default(),
        )
        .unwrap();
        assert!(!reg.status(ExternalDatasetKind::CorporateNumber).loaded);
        assert_eq!(reg.corporate_number_is_listed("1000012010001"), Some(true));
        assert_eq!(reg.corporate_number_is_listed("9999999999999"), Some(false));
        assert_eq!(
            reg.registered_corporate_name("1000012010001").as_deref(),
            Some("架空株式会社")
        );
        assert_eq!(
            reg.registered_corporate_address("1000012010001").as_deref(),
            Some("東京都千代田区霞が関1-1-1")
        );
        assert!(reg.status(ExternalDatasetKind::CorporateNumber).loaded);

        // 2. Name / reading dictionary (Hiragana/Katakana normalization)
        reg.register_bytes(
            ExternalDatasetKind::NameDictionary,
            ExternalDatasetFormat::Csv,
            "surface,reading\n渡邊,ワタナベ\n高橋,タカハシ\n".as_bytes().to_vec(),
            "names.csv".to_owned(),
            ProvenanceOverrides::default(),
        )
        .unwrap();
        assert_eq!(reg.name_reading_matches("渡邊", "わたなべ"), Some(true));
        assert_eq!(reg.name_reading_matches("渡邊", "さとう"), Some(false));
        assert_eq!(reg.lookup_name_readings("高橋"), Some(vec!["タカハシ".to_owned()]));

        // 3. External variant cluster (MJ)
        reg.register_bytes(
            ExternalDatasetKind::VariantCluster,
            ExternalDatasetFormat::Csv,
            "char,cluster_id\n邊,9001\n邉,9001\n".as_bytes().to_vec(),
            "mj.csv".to_owned(),
            ProvenanceOverrides::default(),
        )
        .unwrap();
        assert_eq!(reg.name_variant_cluster('邊'), Some(9001));
        assert_eq!(reg.name_variant_cluster('邉'), Some(9001));

        // 4. Phone area code & JIS municipality master
        reg.register_bytes(
            ExternalDatasetKind::PhoneMunicipality,
            ExternalDatasetFormat::Csv,
            "code,prefecture,municipality,area_code\n131016,東京都,千代田区,03\n011002,北海道,札幌市,011\n"
                .as_bytes()
                .to_vec(),
            "jis_phone.csv".to_owned(),
            ProvenanceOverrides::default(),
        )
        .unwrap();
        assert_eq!(reg.area_code_prefecture("03-1234-5678").as_deref(), Some("東京都"));
        assert_eq!(reg.area_code_prefecture("011-222-3333").as_deref(), Some("北海道"));
        assert_eq!(
            reg.municipality_by_code("131016"),
            Some(("東京都".to_owned(), "千代田区".to_owned()))
        );
    }
}

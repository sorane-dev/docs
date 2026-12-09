// SPDX-License-Identifier: AGPL-3.0-only
use super::{QColumn, QTable, QType};
use crate::CellValue;
use arrow_array::*;
use arrow_ipc::reader::{FileReader, StreamReader, read_footer_length};
use arrow_schema::{DataType, Schema, TimeUnit};
use std::{collections::HashSet, io::Cursor};
#[cfg(not(target_family = "wasm"))]
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_DECODED_BYTES: usize = 128 * 1024 * 1024;
const MAX_ROWS: usize = 1_048_575;
const MAX_COLUMNS: usize = 16_384;
const MAX_CELLS: usize = 5_000_000;
const MAX_TEXT_UNITS: usize = 32_767;

/// Import a local Arrow IPC file or stream into a bounded spreadsheet table.
#[cfg(not(target_family = "wasm"))]
pub fn read_arrow_ipc(path: &Path) -> Result<QTable, String> {
    read_ipc(path, &ReadOptions::spreadsheet())
}

#[cfg(not(target_family = "wasm"))]
pub fn read_arrow_ipc_dataset(
    path: &Path,
    columns: &[String],
    max_cells: usize,
    max_text: usize,
) -> Result<QTable, String> {
    read_ipc(
        path,
        &ReadOptions {
            columns,
            max_cells,
            max_text,
            sql: true,
            max_table_bytes: None,
        },
    )
}

/// Import a browser-selected Arrow IPC file or stream within the SQL input budget.
pub fn read_arrow_ipc_bytes(bytes: &[u8]) -> Result<QTable, String> {
    if bytes.len() > MAX_BYTES {
        return Err("Arrow IPC source exceeds the 64 MiB limit".into());
    }
    read_bytes_with_options(
        bytes,
        &ReadOptions {
            max_table_bytes: Some(super::sql_source::MAX_MEMORY_INPUT_BYTES),
            ..ReadOptions::spreadsheet()
        },
    )
}

struct ReadOptions<'a> {
    columns: &'a [String],
    max_cells: usize,
    max_text: usize,
    sql: bool,
    max_table_bytes: Option<usize>,
}

impl ReadOptions<'_> {
    fn spreadsheet() -> Self {
        Self {
            columns: &[],
            max_cells: MAX_CELLS,
            max_text: MAX_DECODED_BYTES,
            sql: false,
            max_table_bytes: None,
        }
    }

    fn projection(&self, schema: &Schema) -> Result<Option<Vec<usize>>, String> {
        if self.columns.is_empty() {
            return Ok(None);
        }
        let mut projection = Vec::with_capacity(self.columns.len());
        let mut seen = HashSet::new();
        for name in self.columns {
            let mut matches = schema
                .fields()
                .iter()
                .enumerate()
                .filter(|(_, f)| f.name() == name);
            let (index, _) = matches
                .next()
                .ok_or_else(|| format!("Missing Arrow IPC column: {name}"))?;
            if matches.next().is_some() || !seen.insert(index) {
                return Err(format!("Ambiguous or duplicate Arrow IPC column: {name}"));
            }
            projection.push(index);
        }
        Ok(Some(projection))
    }
}

#[cfg(not(target_family = "wasm"))]
fn read_ipc(path: &Path, options: &ReadOptions<'_>) -> Result<QTable, String> {
    if !path.is_file() {
        return Err("Select a local Arrow IPC file".into());
    }
    // Decode the same bytes we validate, even if another process replaces the source file.
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes))
        .map_err(|error| error.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("Arrow IPC source exceeds the 64 MiB limit".into());
    }
    read_bytes_with_options(&bytes, options).map_err(|error| {
        format!(
            "{}: {error}",
            path.file_name().unwrap_or_default().to_string_lossy()
        )
    })
}

/// Reads an Arrow IPC file (not the stream format) batch by batch without holding the table (GitHub issue #263), keeping the checks `read_arrow_ipc`
/// makes: the footer, the blocks and the buffer ranges of every batch are checked (one block in memory at a time) before the decoder reads any of them.
#[cfg(not(target_family = "wasm"))]
pub(super) fn stream_arrow_ipc(path: &Path, on_event: &mut dyn FnMut(super::RowEvent) -> Result<(), String>) -> Result<(), String> {
    use std::io::{BufReader, Seek, SeekFrom};
    if !path.is_file() {
        return Err("Select a local Arrow IPC file".into());
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut run = || -> Result<(), String> {
        let mut file = File::open(path).map_err(|error| error.to_string())?;
        let length = file.metadata().map_err(|error| error.to_string())?.len();
        let mut magic = [0u8; 6];
        file.read_exact(&mut magic).map_err(|_| "Expected an Arrow IPC file".to_string())?;
        if &magic != b"ARROW1" {
            return Err("An Arrow IPC file over 64 MiB must be the file format, not the stream format".into());
        }
        if length < 16 {
            return Err("Missing Arrow IPC footer".into());
        }
        let mut trailer = [0u8; 10];
        file.seek(SeekFrom::Start(length - 10)).and_then(|_| file.read_exact(&mut trailer)).map_err(|error| error.to_string())?;
        let footer_len = read_footer_length(trailer).map_err(|error| error.to_string())?;
        if footer_len == 0 || footer_len > MAX_BYTES || footer_len as u64 + 10 + 8 > length {
            return Err("Invalid Arrow IPC footer length".into());
        }
        let footer_start = length - 10 - footer_len as u64;
        let mut footer_bytes = vec![0u8; footer_len];
        file.seek(SeekFrom::Start(footer_start)).and_then(|_| file.read_exact(&mut footer_bytes)).map_err(|error| error.to_string())?;
        let footer = arrow_ipc::root_as_footer(&footer_bytes).map_err(|error| error.to_string())?;
        if footer.dictionaries().is_some_and(|blocks| !blocks.is_empty()) {
            return Err("Arrow IPC dictionary encoding is unsupported".into());
        }
        let blocks = footer.recordBatches().ok_or("Missing Arrow IPC record batches")?;
        let mut previous_end = 8u64;
        let mut buffer = Vec::new();
        for block in blocks {
            let offset = u64::try_from(block.offset()).map_err(|_| "Invalid Arrow IPC block offset")?;
            let metadata = u64::try_from(block.metaDataLength()).map_err(|_| "Invalid Arrow IPC metadata length")?;
            let body = u64::try_from(block.bodyLength()).map_err(|_| "Invalid Arrow IPC body length")?;
            let end = offset.checked_add(metadata).and_then(|end| end.checked_add(body)).filter(|end| *end <= footer_start).ok_or("Arrow IPC block exceeds the file bounds")?;
            if offset < previous_end {
                return Err("Overlapping or unordered Arrow IPC file blocks".into());
            }
            previous_end = end;
            if end - offset > MAX_BYTES as u64 {
                return Err("An Arrow IPC record batch is over 64 MiB".into());
            }
            buffer.resize((end - offset) as usize, 0);
            file.seek(SeekFrom::Start(offset)).and_then(|_| file.read_exact(&mut buffer)).map_err(|error| error.to_string())?;
            let mut budget = MAX_DECODED_BYTES;
            let (message, remaining) = inspect_message(&buffer, &mut budget)?;
            if message.header_as_record_batch().is_none() || !remaining.is_empty() {
                return Err("Invalid Arrow IPC file block".into());
            }
            if usize::try_from(message.bodyLength()).ok().map(|n| n as u64) != Some(body) {
                return Err("Arrow IPC file block lengths do not match its message".into());
            }
        }
        // Every block is checked: the decoder reads them one at a time.
        let reader = FileReader::try_new(BufReader::new(File::open(path).map_err(|error| error.to_string())?), None).map_err(|error| error.to_string())?;
        let columns = ipc_columns(&reader.schema(), true)?;
        on_event(super::RowEvent::Columns(&columns))?;
        for batch in reader {
            let batch = batch.map_err(|error| error.to_string())?;
            let mut text_budget = MAX_DECODED_BYTES;
            for row in 0..batch.num_rows() {
                let values = batch
                    .columns()
                    .iter()
                    .zip(&columns)
                    .map(|(array, column)| cell(array.as_ref(), row, column.ty, &mut text_budget).map_err(|error| format!("{}: {error}", column.name)))
                    .collect::<Result<Vec<_>, _>>()?;
                on_event(super::RowEvent::Row(values))?;
            }
        }
        Ok(())
    };
    run().map_err(|error| format!("{name}: {error}"))
}

#[cfg(test)]
fn read_bytes(bytes: &[u8]) -> Result<QTable, String> {
    read_bytes_with_options(bytes, &ReadOptions::spreadsheet())
}

fn read_bytes_with_options(bytes: &[u8], options: &ReadOptions<'_>) -> Result<QTable, String> {
    let mut budget = MAX_DECODED_BYTES;
    if bytes.starts_with(b"ARROW1") {
        let (data, trailer) = bytes
            .split_last_chunk::<10>()
            .ok_or("Missing Arrow IPC footer")?;
        let footer_len = read_footer_length(*trailer).map_err(|error| error.to_string())?;
        let start = data
            .len()
            .checked_sub(footer_len)
            .ok_or("Invalid Arrow IPC footer length")?;
        let footer =
            arrow_ipc::root_as_footer(&data[start..]).map_err(|error| error.to_string())?;
        if footer
            .dictionaries()
            .is_some_and(|blocks| !blocks.is_empty())
        {
            return Err("Arrow IPC dictionary encoding is unsupported".into());
        }
        let blocks = footer
            .recordBatches()
            .ok_or("Missing Arrow IPC record batches")?;
        let mut previous_end = 8;
        for block in blocks {
            let offset =
                usize::try_from(block.offset()).map_err(|_| "Invalid Arrow IPC block offset")?;
            let metadata = usize::try_from(block.metaDataLength())
                .map_err(|_| "Invalid Arrow IPC metadata length")?;
            let body =
                usize::try_from(block.bodyLength()).map_err(|_| "Invalid Arrow IPC body length")?;
            let end = offset
                .checked_add(metadata)
                .and_then(|end| end.checked_add(body))
                .filter(|end| *end <= start)
                .ok_or("Arrow IPC block exceeds the file bounds")?;
            if offset < previous_end {
                return Err("Overlapping or unordered Arrow IPC file blocks".into());
            }
            previous_end = end;
            let (message, remaining) = inspect_message(&bytes[offset..end], &mut budget)?;
            if message.header_as_record_batch().is_none() || !remaining.is_empty() {
                return Err("Invalid Arrow IPC file block".into());
            }
            if usize::try_from(message.bodyLength()).ok() != Some(body) {
                return Err("Arrow IPC file block lengths do not match its message".into());
            }
        }
        let reader =
            FileReader::try_new(Cursor::new(bytes), None).map_err(|error| error.to_string())?;
        let reader = match options.projection(&reader.schema())? {
            Some(projection) => FileReader::try_new(Cursor::new(bytes), Some(projection))
                .map_err(|error| error.to_string())?,
            None => reader,
        };
        collect_batches(&reader.schema(), reader, options)
    } else {
        let (schema, mut rest) = inspect_message(bytes, &mut budget)?;
        if schema.header_as_schema().is_none() {
            return Err("Expected an Arrow IPC file or stream".into());
        }
        while !matches!(rest, [] | [0, 0, 0, 0] | [255, 255, 255, 255, 0, 0, 0, 0]) {
            let (message, remaining) = inspect_message(rest, &mut budget)?;
            if message.header_as_record_batch().is_none() {
                return Err(
                    "Expected an Arrow IPC record batch without dictionary encoding".into(),
                );
            }
            rest = remaining;
        }
        let reader = StreamReader::try_new(bytes, None).map_err(|error| error.to_string())?;
        let reader = match options.projection(&reader.schema())? {
            Some(projection) => {
                StreamReader::try_new(bytes, Some(projection)).map_err(|error| error.to_string())?
            }
            None => reader,
        };
        collect_batches(&reader.schema(), reader, options)
    }
}

/// Validate envelope and buffer ranges before handing the data to Arrow's decoder.
fn inspect_message<'a>(
    bytes: &'a [u8],
    budget: &mut usize,
) -> Result<(arrow_ipc::Message<'a>, &'a [u8]), String> {
    let prefix = if bytes.starts_with(&[255; 4]) {
        &bytes[4..]
    } else {
        bytes
    };
    let (len, rest) = prefix
        .split_first_chunk::<4>()
        .ok_or("Truncated Arrow IPC message length")?;
    let len = usize::try_from(i32::from_le_bytes(*len))
        .map_err(|_| "Invalid Arrow IPC message length")?;
    let (metadata, rest) = rest
        .split_at_checked(len)
        .ok_or("Truncated Arrow IPC metadata")?;
    let message = arrow_ipc::root_as_message(metadata).map_err(|error| error.to_string())?;
    let body_len =
        usize::try_from(message.bodyLength()).map_err(|_| "Invalid Arrow IPC body length")?;
    let (body, rest) = rest
        .split_at_checked(body_len)
        .ok_or("Truncated Arrow IPC body")?;
    if let Some(batch) = message.header_as_record_batch() {
        if usize::try_from(batch.length()).map_or(true, |rows| rows > MAX_ROWS) {
            return Err("Arrow IPC record batch exceeds the row limit".into());
        }
        if let Some(buffers) = batch.buffers() {
            for buffer in buffers {
                let offset = usize::try_from(buffer.offset())
                    .map_err(|_| "Invalid Arrow IPC buffer offset")?;
                let length = usize::try_from(buffer.length())
                    .map_err(|_| "Invalid Arrow IPC buffer length")?;
                if offset > body.len() || length > body.len() - offset {
                    return Err("Arrow IPC buffer exceeds the message body".into());
                }
                let decoded = if batch.compression().is_some() && length != 0 {
                    let prefix = body[offset..offset + length]
                        .first_chunk::<8>()
                        .ok_or("Missing Arrow IPC compression length")?;
                    match i64::from_le_bytes(*prefix) {
                        -1 => length - 8,
                        size => usize::try_from(size)
                            .map_err(|_| "Invalid Arrow IPC compression length")?,
                    }
                } else {
                    length
                };
                *budget = budget
                    .checked_sub(decoded)
                    .ok_or("Arrow IPC decoded buffers exceed the 128 MiB limit")?;
            }
        }
    }
    Ok((message, rest))
}

fn ipc_columns(schema: &Schema, sql: bool) -> Result<Vec<QColumn>, String> {
    let max_columns = if sql { 256 } else { MAX_COLUMNS };
    if schema.fields().is_empty() || schema.fields().len() > max_columns {
        return Err("Arrow IPC source has an unsupported number of columns".into());
    }
    let mut seen = HashSet::new();
    let mut columns = Vec::new();
    for field in schema.fields() {
        if !seen.insert(field.name()) {
            return Err(format!("Duplicate Arrow IPC column: {}", field.name()));
        }
        let ty = match field.data_type() {
            DataType::Null => QType::Any,
            DataType::Boolean => QType::Logical,
            DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => QType::Text,
            DataType::Int8
            | DataType::Int16
            | DataType::Int32
            | DataType::Int64
            | DataType::UInt8
            | DataType::UInt16
            | DataType::UInt32
            | DataType::UInt64 => QType::Whole,
            DataType::Float32 | DataType::Float64 => QType::Decimal,
            DataType::Date32 | DataType::Date64 => QType::Date,
            DataType::Timestamp(_, _) => QType::DateTime,
            DataType::List(element) | DataType::LargeList(element)
                if sql
                    && matches!(
                        element.data_type(),
                        DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View
                    ) =>
            {
                QType::Text
            }
            other => {
                return Err(format!(
                    "Unsupported Arrow IPC column {}: {other}",
                    field.name()
                ));
            }
        };
        check_text(field.name())?;
        columns.push(QColumn {
            name: field.name().clone(),
            ty,
        });
    }
    Ok(columns)
}

fn collect_batches(
    schema: &Schema,
    batches: impl Iterator<Item = Result<RecordBatch, arrow_schema::ArrowError>>,
    options: &ReadOptions<'_>,
) -> Result<QTable, String> {
    let columns = ipc_columns(schema, options.sql)?;
    let mut table = QTable {
        columns,
        rows: Vec::new(),
    };
    let width = table.columns.len();
    let mut text_budget = options.max_text;
    let mut table_budget = options.max_table_bytes;
    for batch in batches {
        let batch = batch.map_err(|error| error.to_string())?;
        let height = table.rows.len().saturating_add(batch.num_rows());
        if height > MAX_ROWS || width.saturating_mul(height) > options.max_cells {
            return Err("Arrow IPC source exceeds the query editor's table size limit".into());
        }
        for row in 0..batch.num_rows() {
            let values = batch
                .columns()
                .iter()
                .zip(&table.columns)
                .map(|(array, column)| {
                    cell(array.as_ref(), row, column.ty, &mut text_budget)
                        .map_err(|error| format!("{}: {error}", column.name))
                })
                .collect::<Result<Vec<_>, _>>()?;
            if let Some(remaining) = &mut table_budget {
                *remaining = remaining.checked_sub(super::sql_source::approximate_row_bytes(&values))
                    .ok_or("Arrow IPC table exceeds the browser's 64 MiB limit")?;
            }
            table.rows.push(values);
        }
    }
    Ok(table)
}

// The disk path validates and decodes the very same bytes, one message at a time.
#[cfg(not(target_family = "wasm"))]
const MAX_IPC_MESSAGE: usize = 32 * 1024 * 1024;

#[cfg(not(target_family = "wasm"))]
fn ipc_read_at(file: &mut File, offset: u64, length: usize) -> Result<Vec<u8>, String> {
    if length > MAX_IPC_MESSAGE {
        return Err("Arrow IPC message exceeds the 32 MiB limit".into());
    }
    let mut bytes = vec![0; length];
    file.seek(SeekFrom::Start(offset))
        .and_then(|_| file.read_exact(&mut bytes))
        .map_err(|error| error.to_string())?;
    Ok(bytes)
}

#[cfg(not(target_family = "wasm"))]
fn checked_ipc_message(
    buffer: &arrow_buffer::Buffer,
) -> Result<(arrow_ipc::Message<'_>, usize), String> {
    let mut budget = MAX_DECODED_BYTES;
    let (message, rest) = inspect_message(buffer.as_slice(), &mut budget)?;
    if !rest.is_empty() {
        return Err("Unexpected trailing bytes in Arrow IPC message".into());
    }
    let body =
        usize::try_from(message.bodyLength()).map_err(|_| "Invalid Arrow IPC body length")?;
    Ok((message, buffer.len() - body))
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn visit_arrow_ipc(
    path: &Path,
    selected: &[String],
    schema_only: bool,
    mut visit: impl FnMut(&[QColumn], Option<Vec<CellValue>>) -> Result<(), String>,
) -> Result<(), String> {
    use arrow_ipc::{convert::try_fb_to_schema, reader::RecordBatchDecoder};
    use std::{collections::HashMap, sync::Arc};

    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    let head = ipc_read_at(&mut file, 0, 6)?;
    let read_batch = |schema: Arc<Schema>| -> Result<_, String> {
        let options = ReadOptions {
            columns: selected,
            max_cells: 0,
            max_text: 0,
            sql: true,
            max_table_bytes: None,
        };
        let projection = options.projection(&schema)?;
        let projected = match &projection {
            Some(indices) => schema.project(indices).map_err(|error| error.to_string())?,
            None => schema.as_ref().clone(),
        };
        let columns = ipc_columns(&projected, true)?;
        visit(&columns, None)?;
        Ok(
            move |buffer: arrow_buffer::Buffer,
                  footer: Option<(arrow_ipc::MetadataVersion, usize)>|
                  -> Result<(), String> {
                let (message, body_start) = checked_ipc_message(&buffer)?;
                if let Some((version, metadata_len)) = footer {
                    if version != message.version() || metadata_len != body_start {
                        return Err("Arrow IPC batch does not match its footer block".into());
                    }
                }
                let batch = message
                    .header_as_record_batch()
                    .ok_or("Expected an Arrow IPC record batch without dictionary encoding")?;
                let body = buffer.slice(body_start);
                let data = RecordBatchDecoder::try_new(
                    &body,
                    batch,
                    schema.clone(),
                    &HashMap::new(),
                    &message.version(),
                )
                .and_then(|decoder| {
                    decoder
                        .with_projection(projection.as_deref())
                        .read_record_batch()
                })
                .map_err(|error| error.to_string())?;
                let mut text_budget = MAX_DECODED_BYTES;
                for index in 0..data.num_rows() {
                    let row = data
                        .columns()
                        .iter()
                        .zip(&columns)
                        .map(|(array, column)| {
                            cell(array.as_ref(), index, column.ty, &mut text_budget)
                                .map_err(|error| format!("{}: {error}", column.name))
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    visit(&columns, Some(row))?;
                }
                Ok(())
            },
        )
    };

    if head == b"ARROW1" {
        let trailer_at = size.checked_sub(10).ok_or("Missing Arrow IPC footer")?;
        let trailer = ipc_read_at(&mut file, trailer_at, 10)?;
        let footer_len =
            read_footer_length(trailer.try_into().unwrap()).map_err(|error| error.to_string())?;
        let start = trailer_at
            .checked_sub(footer_len as u64)
            .ok_or("Invalid Arrow IPC footer length")?;
        let bytes = ipc_read_at(&mut file, start, footer_len)?;
        let footer = arrow_ipc::root_as_footer(&bytes).map_err(|error| error.to_string())?;
        if footer
            .dictionaries()
            .is_some_and(|blocks| !blocks.is_empty())
        {
            return Err("Arrow IPC dictionary encoding is unsupported".into());
        }
        let schema = footer.schema().ok_or("Missing Arrow IPC schema")?;
        if !schema.endianness().equals_to_target_endianness() {
            return Err("Arrow IPC endianness differs from the host".into());
        }
        let schema = try_fb_to_schema(schema).map_err(|error| error.to_string())?;
        let mut batch = read_batch(Arc::new(schema))?;
        if schema_only {
            return Ok(());
        }
        let mut previous_end = 8;
        for block in footer
            .recordBatches()
            .ok_or("Missing Arrow IPC record batches")?
        {
            let offset =
                u64::try_from(block.offset()).map_err(|_| "Invalid Arrow IPC block offset")?;
            let metadata = usize::try_from(block.metaDataLength())
                .map_err(|_| "Invalid Arrow IPC metadata length")?;
            let body =
                usize::try_from(block.bodyLength()).map_err(|_| "Invalid Arrow IPC body length")?;
            let length = metadata
                .checked_add(body)
                .ok_or("Invalid Arrow IPC block length")?;
            previous_end = offset
                .checked_add(length as u64)
                .filter(|end| offset >= previous_end && *end <= start)
                .ok_or("Arrow IPC block exceeds the file bounds")?;
            let data = arrow_buffer::Buffer::from(ipc_read_at(&mut file, offset, length)?);
            batch(data, Some((footer.version(), metadata)))?;
        }
    } else {
        let mut offset = 0;
        let schema_buffer = next_ipc_message(&mut file, size, &mut offset)?
            .ok_or("Missing Arrow IPC stream schema")?;
        let (schema, _) = checked_ipc_message(&schema_buffer)?;
        let schema = schema
            .header_as_schema()
            .ok_or("Missing Arrow IPC stream schema")?;
        if !schema.endianness().equals_to_target_endianness() {
            return Err("Arrow IPC endianness differs from the host".into());
        }
        let schema = try_fb_to_schema(schema).map_err(|error| error.to_string())?;
        let mut batch = read_batch(Arc::new(schema))?;
        if schema_only {
            return Ok(());
        }
        while let Some(data) = next_ipc_message(&mut file, size, &mut offset)? {
            batch(data, None)?;
        }
    }
    Ok(())
}

#[cfg(not(target_family = "wasm"))]
fn next_ipc_message(
    file: &mut File,
    size: u64,
    offset: &mut u64,
) -> Result<Option<arrow_buffer::Buffer>, String> {
    if *offset == size {
        return Ok(None);
    }
    let first = ipc_read_at(file, *offset, 4)?;
    let (prefix, length) = if first == [255; 4] {
        (8, ipc_read_at(file, *offset + 4, 4)?)
    } else {
        (4, first)
    };
    let length = usize::try_from(i32::from_le_bytes(length.try_into().unwrap()))
        .map_err(|_| "Invalid Arrow IPC message length")?;
    let envelope = prefix + length;
    let metadata = ipc_read_at(file, *offset, envelope)?;
    if length == 0 {
        if *offset + prefix as u64 != size {
            return Err("Unexpected bytes after Arrow IPC stream end".into());
        }
        *offset = size;
        return Ok(None);
    }
    let message =
        arrow_ipc::root_as_message(&metadata[prefix..]).map_err(|error| error.to_string())?;
    let body =
        usize::try_from(message.bodyLength()).map_err(|_| "Invalid Arrow IPC body length")?;
    let total = envelope
        .checked_add(body)
        .filter(|total| *total <= MAX_IPC_MESSAGE)
        .ok_or("Arrow IPC message exceeds the 32 MiB limit")?;
    let end = offset
        .checked_add(total as u64)
        .filter(|end| *end <= size)
        .ok_or("Arrow IPC message exceeds the file bounds")?;
    let mut bytes = metadata;
    bytes.resize(total, 0);
    file.read_exact(&mut bytes[envelope..])
        .map_err(|error| error.to_string())?;
    *offset = end;
    Ok(Some(arrow_buffer::Buffer::from(bytes)))
}

fn check_text(text: &str) -> Result<(), String> {
    if text.encode_utf16().take(MAX_TEXT_UNITS + 1).count() > MAX_TEXT_UNITS {
        return Err("Text exceeds the spreadsheet cell limit".into());
    }
    Ok(())
}

fn cell(
    array: &dyn Array,
    row: usize,
    ty: QType,
    text_budget: &mut usize,
) -> Result<CellValue, String> {
    if array.is_null(row) || matches!(array.data_type(), DataType::Null) {
        return Ok(CellValue::Empty);
    }
    macro_rules! value {
        ($array:ty) => {
            array
                .as_any()
                .downcast_ref::<$array>()
                .ok_or("Arrow IPC value does not match its type")?
                .value(row)
        };
    }
    let number = match array.data_type() {
        DataType::Boolean => return Ok(CellValue::Bool(value!(BooleanArray))),
        DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => {
            let text = match array.data_type() {
                DataType::Utf8 => value!(StringArray),
                DataType::LargeUtf8 => value!(LargeStringArray),
                _ => value!(StringViewArray),
            };
            check_text(text)?;
            *text_budget = text_budget
                .checked_sub(text.len())
                .ok_or("Arrow IPC text exceeds the 128 MiB limit")?;
            return Ok(CellValue::Text(text.into()));
        }
        DataType::List(_) | DataType::LargeList(_) => {
            let items = match array.data_type() {
                DataType::List(_) => value!(ListArray),
                _ => value!(LargeListArray),
            };
            let text = text_list_json(items.as_ref(), (*text_budget).min(MAX_TEXT_UNITS * 3))?;
            check_text(&text)?;
            *text_budget -= text.len();
            return Ok(CellValue::Text(text.into()));
        }
        DataType::Int8 => f64::from(value!(Int8Array)),
        DataType::Int16 => f64::from(value!(Int16Array)),
        DataType::Int32 => f64::from(value!(Int32Array)),
        DataType::Int64 => value!(Int64Array) as f64,
        DataType::UInt8 => f64::from(value!(UInt8Array)),
        DataType::UInt16 => f64::from(value!(UInt16Array)),
        DataType::UInt32 => f64::from(value!(UInt32Array)),
        DataType::UInt64 => value!(UInt64Array) as f64,
        DataType::Float32 => f64::from(value!(Float32Array)),
        DataType::Float64 => value!(Float64Array),
        DataType::Date32 => f64::from(value!(Date32Array)) + 25_569.,
        DataType::Date64 => value!(Date64Array) as f64 / 86_400_000. + 25_569.,
        DataType::Timestamp(unit, _) => {
            let seconds = match unit {
                TimeUnit::Second => value!(TimestampSecondArray) as f64,
                TimeUnit::Millisecond => value!(TimestampMillisecondArray) as f64 / 1_000.,
                TimeUnit::Microsecond => value!(TimestampMicrosecondArray) as f64 / 1_000_000.,
                TimeUnit::Nanosecond => value!(TimestampNanosecondArray) as f64 / 1_000_000_000.,
            };
            seconds / 86_400. + 25_569.
        }
        _ => return Err("Unsupported Arrow IPC value".into()),
    };
    if !number.is_finite() || ty == QType::Whole && number.abs() >= (1u64 << 53) as f64 {
        return Err("Number exceeds spreadsheet precision".into());
    }
    Ok(CellValue::Number(number))
}

fn text_list_json(items: &dyn Array, limit: usize) -> Result<String, String> {
    let text_at = |row| match items.data_type() {
        DataType::Utf8 => items
            .as_any()
            .downcast_ref::<StringArray>()
            .map(|a| a.value(row)),
        DataType::LargeUtf8 => items
            .as_any()
            .downcast_ref::<LargeStringArray>()
            .map(|a| a.value(row)),
        DataType::Utf8View => items
            .as_any()
            .downcast_ref::<StringViewArray>()
            .map(|a| a.value(row)),
        _ => None,
    };
    let too_large = "Arrow IPC list exceeds the text budget";
    let mut json = String::from("[");
    for index in 0..items.len() {
        if index != 0 {
            json.push(',');
        }
        if items.is_null(index) {
            json.push_str("null");
        } else {
            let text = text_at(index).ok_or("Unsupported Arrow IPC list element")?;
            if text.len() > limit.saturating_sub(json.len()) {
                return Err(too_large.into());
            }
            json.push_str(&serde_json::to_string(text).map_err(|error| error.to_string())?);
        }
        if json.len() >= limit {
            return Err(too_large.into());
        }
    }
    json.push(']');
    if json.len() > limit {
        return Err(too_large.into());
    }
    Ok(json)
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use arrow_ipc::{
        CompressionType,
        writer::{FileWriter, IpcWriteOptions, StreamWriter},
    };
    use std::sync::Arc;

    #[test]
    fn imports_file_and_stream_with_multiple_batches_and_compression() {
        let batch = RecordBatch::try_from_iter([
            (
                "code",
                Arc::new(StringArray::from(vec![Some("001"), None])) as ArrayRef,
            ),
            ("day", Arc::new(Date32Array::from(vec![0, 1])) as ArrayRef),
            (
                "amount",
                Arc::new(Int32Array::from(vec![37, 49])) as ArrayRef,
            ),
        ])
        .unwrap();
        for compression in [
            None,
            Some(CompressionType::LZ4_FRAME),
            Some(CompressionType::ZSTD),
        ] {
            let options = IpcWriteOptions::default()
                .try_with_compression(compression)
                .unwrap();
            let mut file = Vec::new();
            {
                let mut writer =
                    FileWriter::try_new_with_options(&mut file, &batch.schema(), options.clone())
                        .unwrap();
                writer.write(&batch).unwrap();
                writer.write(&batch).unwrap();
                writer.finish().unwrap();
            }
            let mut stream = Vec::new();
            {
                let mut writer =
                    StreamWriter::try_new_with_options(&mut stream, &batch.schema(), options)
                        .unwrap();
                writer.write(&batch).unwrap();
                writer.write(&batch).unwrap();
                writer.finish().unwrap();
            }
            let table = read_bytes(&file).unwrap();
            assert_eq!(table, read_bytes(&stream).unwrap());
            assert_eq!(table.names(), ["code", "day", "amount"]);
            assert_eq!(table.columns[1].ty, QType::Date);
            assert_eq!(table.rows.len(), 4);
            assert_eq!(
                table.rows[0],
                [
                    CellValue::Text("001".into()),
                    CellValue::Number(25_569.),
                    CellValue::Number(37.)
                ]
            );
            assert_eq!(table.rows[3][0], CellValue::Empty);
            assert!(read_bytes(&file[..file.len() - 1]).is_err());
            assert!(read_bytes(&stream[..stream.len() - 1]).is_err());
            // The streamed read of the file gives the same rows, and refuses what the whole read refuses.
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("a.arrow");
            std::fs::write(&path, &file).unwrap();
            let mut streamed = Vec::new();
            let mut names = Vec::new();
            stream_arrow_ipc(&path, &mut |event| {
                match event {
                    super::super::RowEvent::Columns(c) => names = c.iter().map(|c| c.name.clone()).collect(),
                    super::super::RowEvent::Row(r) => streamed.push(r),
                }
                Ok(())
            })
            .unwrap();
            assert_eq!(names, table.names());
            assert_eq!(streamed, table.rows);
            std::fs::write(&path, &file[..file.len() - 1]).unwrap();
            assert!(stream_arrow_ipc(&path, &mut |_| Ok(())).is_err());
            std::fs::write(&path, &stream).unwrap();
            assert!(stream_arrow_ipc(&path, &mut |_| Ok(())).unwrap_err().contains("file format"));
        }
    }

    #[test]
    fn refuses_lossy_integers() {
        let array = UInt64Array::from(vec![9_007_199_254_740_993]);
        let mut text_budget = MAX_DECODED_BYTES;
        assert!(cell(&array, 0, QType::Whole, &mut text_budget).is_err());
    }
}

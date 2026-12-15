// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Shared Parquet and Arrow IPC schema, envelope validation, and value conversion helpers.

use std::fmt::Write as _;

use arrow_array::types::{
    Date32Type, Date64Type, Decimal128Type, Decimal256Type, DurationMicrosecondType,
    DurationMillisecondType, DurationNanosecondType, DurationSecondType, Float16Type,
    Float32Type, Float64Type, Int16Type, Int32Type, Int64Type, Int8Type, Time32MillisecondType,
    Time32SecondType, Time64MicrosecondType, Time64NanosecondType, TimestampMicrosecondType,
    TimestampMillisecondType, TimestampNanosecondType, TimestampSecondType, UInt16Type,
    UInt32Type, UInt64Type, UInt8Type,
};
use arrow_array::cast::AsArray;
use arrow_array::{
    Array, BinaryArray, BinaryViewArray, BooleanArray, FixedSizeBinaryArray, FixedSizeListArray,
    LargeBinaryArray, LargeListArray, LargeStringArray, ListArray, MapArray, PrimitiveArray,
    StringArray, StringViewArray, StructArray,
};
use arrow_ipc::reader::read_footer_length;
use arrow_schema::{DataType, TimeUnit};
use parquet::basic::{ConvertedType, Repetition};
use parquet::file::reader::SerializedFileReader;
use parquet::record::Field as ParquetField;
use parquet::schema::types::Type as ParquetType;

use crate::CellValue;
use crate::columnar_preview::{ColumnarCell, ColumnarCellKind, ColumnarSchemaField};
use crate::query::QType;

pub(crate) const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const MAX_DECODED_BYTES: usize = 128 * 1024 * 1024;
pub(crate) const MAX_IPC_MESSAGE: usize = 32 * 1024 * 1024;
pub(crate) const MAX_ROWS: usize = 1_048_575;
pub(crate) const MAX_COLUMNS: usize = 16_384;
pub(crate) const MAX_CELLS: usize = 5_000_000;
pub(crate) const MAX_TEXT_UNITS: usize = 32_767;
pub(crate) const MAX_SAFE_INT_ABS: u64 = 1u64 << 53;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TemporalUnit {
    Second,
    Millisecond,
    Microsecond,
    Nanosecond,
}

impl TemporalUnit {
    fn from_arrow(unit: TimeUnit) -> Self {
        match unit {
            TimeUnit::Second => Self::Second,
            TimeUnit::Millisecond => Self::Millisecond,
            TimeUnit::Microsecond => Self::Microsecond,
            TimeUnit::Nanosecond => Self::Nanosecond,
        }
    }

    fn subsecond_scale(self) -> i128 {
        match self {
            Self::Second => 1,
            Self::Millisecond => 1_000,
            Self::Microsecond => 1_000_000,
            Self::Nanosecond => 1_000_000_000,
        }
    }

    fn subsecond_digits(self) -> usize {
        match self {
            Self::Second => 0,
            Self::Millisecond => 3,
            Self::Microsecond => 6,
            Self::Nanosecond => 9,
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Self::Second => "s",
            Self::Millisecond => "ms",
            Self::Microsecond => "us",
            Self::Nanosecond => "ns",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ColumnarValue {
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Decimal(String),
    Text(String),
    Bytes(Vec<u8>),
    DateDays(i32),
    DateMillis(i64),
    TimeMillis(i64),
    TimeMicros(i64),
    TimeNanos(i64),
    Timestamp { value: i64, unit: TemporalUnit },
    Duration { value: i64, unit: TemporalUnit },
    Nested(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ArrowIpcEnvelopeSummary {
    pub(crate) is_file: bool,
    pub(crate) total_rows: usize,
    pub(crate) batch_count: usize,
}

pub(crate) fn open_parquet_bytes(
    bytes: &[u8],
    max_input_bytes: usize,
    max_decoded_bytes: usize,
    input_limit_error: &str,
) -> Result<SerializedFileReader<bytes::Bytes>, String> {
    if bytes.len() > max_input_bytes {
        return Err(input_limit_error.to_string());
    }
    let reader = SerializedFileReader::new(bytes::Bytes::copy_from_slice(bytes))
        .map_err(|e| format!("Invalid Parquet: {e}"))?;
    check_parquet_row_group_sizes(&reader, max_decoded_bytes, "Parquet decoded size exceeds the limit")?;
    Ok(reader)
}

pub(crate) fn check_parquet_row_group_sizes(
    reader: &impl parquet::file::reader::FileReader,
    max_decoded_bytes: usize,
    limit_error: &str,
) -> Result<(), String> {
    for group in reader.metadata().row_groups() {
        if u64::try_from(group.total_byte_size())
            .map_or(true, |size| size > max_decoded_bytes as u64)
        {
            return Err(limit_error.to_string());
        }
    }
    Ok(())
}

pub(crate) fn parquet_schema_fields(schema: &ParquetType) -> Vec<ColumnarSchemaField> {
    schema
        .get_fields()
        .iter()
        .map(|field| {
            let name = field.name().to_string();
            let info = field.get_basic_info();
            let nullable = info.repetition() != Repetition::REQUIRED;
            let data_type = if field.is_primitive() {
                if let Some(lt) = info.logical_type_ref() {
                    format!("{:?} ({:?})", field.get_physical_type(), lt)
                } else if info.converted_type() != ConvertedType::NONE {
                    format!("{:?} ({:?})", field.get_physical_type(), info.converted_type())
                } else {
                    format!("{:?}", field.get_physical_type())
                }
            } else if let Some(lt) = info.logical_type_ref() {
                format!("GROUP ({lt:?})")
            } else if info.converted_type() != ConvertedType::NONE {
                format!("GROUP ({:?})", info.converted_type())
            } else {
                format!("GROUP ({} fields)", field.get_fields().len())
            };
            ColumnarSchemaField {
                name,
                data_type,
                nullable,
            }
        })
        .collect()
}

pub(crate) fn inspect_arrow_ipc_message<'a>(
    bytes: &'a [u8],
    budget: &mut usize,
    max_message_bytes: usize,
) -> Result<(arrow_ipc::Message<'a>, &'a [u8]), String> {
    let (prefix_len, prefix) = if bytes.starts_with(&[255; 4]) {
        (4usize, &bytes[4..])
    } else {
        (0usize, bytes)
    };
    let (len_bytes, rest) = prefix
        .split_first_chunk::<4>()
        .ok_or("Truncated Arrow IPC message length")?;
    let len = usize::try_from(i32::from_le_bytes(*len_bytes))
        .map_err(|_| "Invalid Arrow IPC message length")?;
    if prefix_len.saturating_add(4).saturating_add(len) > max_message_bytes {
        return Err("Arrow IPC message exceeds the size limit".into());
    }
    let (metadata, rest) = rest
        .split_at_checked(len)
        .ok_or("Truncated Arrow IPC metadata")?;
    let message = arrow_ipc::root_as_message(metadata).map_err(|error| error.to_string())?;
    let body_len =
        usize::try_from(message.bodyLength()).map_err(|_| "Invalid Arrow IPC body length")?;
    if prefix_len
        .saturating_add(4)
        .saturating_add(len)
        .saturating_add(body_len)
        > max_message_bytes
    {
        return Err("Arrow IPC message exceeds the size limit".into());
    }
    let (body, rest) = rest
        .split_at_checked(body_len)
        .ok_or("Truncated Arrow IPC body")?;
    if let Some(batch) = message.header_as_record_batch() {
        let rows = usize::try_from(batch.length())
            .map_err(|_| "Arrow IPC record batch exceeds the row limit".to_string())?;
        if rows > MAX_ROWS {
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
                    .ok_or("Arrow IPC decoded buffers exceed the size limit")?;
            }
        }
    } else if let Some(dict_batch) = message.header_as_dictionary_batch()
        && let Some(batch) = dict_batch.data()
        && let Some(buffers) = batch.buffers()
    {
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
                .ok_or("Arrow IPC decoded buffers exceed the size limit")?;
        }
    }
    Ok((message, rest))
}

pub(crate) fn inspect_arrow_ipc_bytes_envelope(
    bytes: &[u8],
    max_decoded_bytes: usize,
    max_message_bytes: usize,
    allow_dictionaries: bool,
) -> Result<ArrowIpcEnvelopeSummary, String> {
    let mut budget = max_decoded_bytes;
    let mut total_rows = 0usize;
    let mut batch_count = 0usize;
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
        if let Some(dict_blocks) = footer.dictionaries()
            && !dict_blocks.is_empty()
        {
            if !allow_dictionaries {
                return Err("Arrow IPC dictionary encoding is unsupported".into());
            }
            for block in dict_blocks {
                let offset = usize::try_from(block.offset())
                    .map_err(|_| "Invalid Arrow IPC dictionary block offset")?;
                let metadata = usize::try_from(block.metaDataLength())
                    .map_err(|_| "Invalid Arrow IPC dictionary metadata length")?;
                let body = usize::try_from(block.bodyLength())
                    .map_err(|_| "Invalid Arrow IPC dictionary body length")?;
                let end = offset
                    .checked_add(metadata)
                    .and_then(|end| end.checked_add(body))
                    .filter(|end| *end <= start)
                    .ok_or("Arrow IPC dictionary block exceeds the file bounds")?;
                let (message, remaining) =
                    inspect_arrow_ipc_message(&bytes[offset..end], &mut budget, max_message_bytes)?;
                if message.header_as_dictionary_batch().is_none() || !remaining.is_empty() {
                    return Err("Invalid Arrow IPC dictionary block".into());
                }
            }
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
            let (message, remaining) =
                inspect_arrow_ipc_message(&bytes[offset..end], &mut budget, max_message_bytes)?;
            let Some(batch) = message.header_as_record_batch() else {
                return Err("Invalid Arrow IPC file block".into());
            };
            if !remaining.is_empty() {
                return Err("Invalid Arrow IPC file block".into());
            }
            if usize::try_from(message.bodyLength()).ok() != Some(body) {
                return Err("Arrow IPC file block lengths do not match its message".into());
            }
            let batch_rows = usize::try_from(batch.length())
                .map_err(|_| "Arrow IPC record batch exceeds the row limit".to_string())?;
            total_rows = total_rows.saturating_add(batch_rows);
            batch_count += 1;
        }
        Ok(ArrowIpcEnvelopeSummary {
            is_file: true,
            total_rows,
            batch_count,
        })
    } else {
        let (schema, mut rest) = inspect_arrow_ipc_message(bytes, &mut budget, max_message_bytes)?;
        if schema.header_as_schema().is_none() {
            return Err("Expected an Arrow IPC file or stream".into());
        }
        while !matches!(rest, [] | [0, 0, 0, 0] | [255, 255, 255, 255, 0, 0, 0, 0]) {
            let (message, remaining) =
                inspect_arrow_ipc_message(rest, &mut budget, max_message_bytes)?;
            if let Some(batch) = message.header_as_record_batch() {
                let batch_rows = usize::try_from(batch.length())
                    .map_err(|_| "Arrow IPC record batch exceeds the row limit".to_string())?;
                total_rows = total_rows.saturating_add(batch_rows);
                batch_count += 1;
            } else if message.header_as_dictionary_batch().is_some() {
                if !allow_dictionaries {
                    return Err(
                        "Expected an Arrow IPC record batch without dictionary encoding".into(),
                    );
                }
            } else {
                return Err(
                    "Expected an Arrow IPC record batch without dictionary encoding".into(),
                );
            }
            rest = remaining;
        }
        Ok(ArrowIpcEnvelopeSummary {
            is_file: false,
            total_rows,
            batch_count,
        })
    }
}

pub(crate) fn extract_parquet_value(field: &ParquetField) -> ColumnarValue {
    match field {
        ParquetField::Null => ColumnarValue::Null,
        ParquetField::Bool(v) => ColumnarValue::Bool(*v),
        ParquetField::Byte(v) => ColumnarValue::Int(i64::from(*v)),
        ParquetField::Short(v) => ColumnarValue::Int(i64::from(*v)),
        ParquetField::Int(v) => ColumnarValue::Int(i64::from(*v)),
        ParquetField::Long(v) => ColumnarValue::Int(*v),
        ParquetField::UByte(v) => ColumnarValue::UInt(u64::from(*v)),
        ParquetField::UShort(v) => ColumnarValue::UInt(u64::from(*v)),
        ParquetField::UInt(v) => ColumnarValue::UInt(u64::from(*v)),
        ParquetField::ULong(v) => ColumnarValue::UInt(*v),
        ParquetField::Float16(v) => ColumnarValue::Float(v.to_f64()),
        ParquetField::Float(v) => ColumnarValue::Float(f64::from(*v)),
        ParquetField::Double(v) => ColumnarValue::Float(*v),
        ParquetField::Decimal(d) => {
            if d.scale() >= 0 && d.precision() >= d.scale() && !d.data().is_empty() {
                ColumnarValue::Decimal(format!("{field}"))
            } else {
                ColumnarValue::Decimal(format!("{d:?}"))
            }
        }
        ParquetField::Str(s) => ColumnarValue::Text(s.clone()),
        ParquetField::Bytes(b) => ColumnarValue::Bytes(b.data().to_vec()),
        ParquetField::Date(v) => ColumnarValue::DateDays(*v),
        ParquetField::TimeMillis(v) => ColumnarValue::TimeMillis(i64::from(*v)),
        ParquetField::TimeMicros(v) => ColumnarValue::TimeMicros(*v),
        ParquetField::TimestampMillis(v) => ColumnarValue::Timestamp {
            value: *v,
            unit: TemporalUnit::Millisecond,
        },
        ParquetField::TimestampMicros(v) => ColumnarValue::Timestamp {
            value: *v,
            unit: TemporalUnit::Microsecond,
        },
        other => ColumnarValue::Nested(format!("{other}")),
    }
}

pub(crate) fn parquet_field_into_value(field: ParquetField) -> ColumnarValue {
    match field {
        ParquetField::Str(s) => ColumnarValue::Text(s),
        other => extract_parquet_value(&other),
    }
}

pub(crate) fn extract_arrow_value(array: &dyn Array, row: usize) -> Result<ColumnarValue, String> {
    extract_arrow_value_depth(array, row, 0)
}

fn extract_arrow_value_depth(
    array: &dyn Array,
    row: usize,
    depth: usize,
) -> Result<ColumnarValue, String> {
    const MAX_PREVIEW_DEPTH: usize = 4;
    const MAX_PREVIEW_ITEMS: usize = 32;

    if row >= array.len() {
        return Err("Arrow IPC row index out of bounds".into());
    }
    if array.is_null(row) || matches!(array.data_type(), DataType::Null) {
        return Ok(ColumnarValue::Null);
    }

    macro_rules! down {
        ($ty:ty) => {
            array
                .as_any()
                .downcast_ref::<$ty>()
                .ok_or_else(|| "Arrow IPC value does not match its type".to_string())?
        };
    }

    match array.data_type() {
        DataType::Boolean => Ok(ColumnarValue::Bool(down!(BooleanArray).value(row))),
        DataType::Int8 => Ok(ColumnarValue::Int(i64::from(
            down!(PrimitiveArray<Int8Type>).value(row),
        ))),
        DataType::Int16 => Ok(ColumnarValue::Int(i64::from(
            down!(PrimitiveArray<Int16Type>).value(row),
        ))),
        DataType::Int32 => Ok(ColumnarValue::Int(i64::from(
            down!(PrimitiveArray<Int32Type>).value(row),
        ))),
        DataType::Int64 => Ok(ColumnarValue::Int(
            down!(PrimitiveArray<Int64Type>).value(row),
        )),
        DataType::UInt8 => Ok(ColumnarValue::UInt(u64::from(
            down!(PrimitiveArray<UInt8Type>).value(row),
        ))),
        DataType::UInt16 => Ok(ColumnarValue::UInt(u64::from(
            down!(PrimitiveArray<UInt16Type>).value(row),
        ))),
        DataType::UInt32 => Ok(ColumnarValue::UInt(u64::from(
            down!(PrimitiveArray<UInt32Type>).value(row),
        ))),
        DataType::UInt64 => Ok(ColumnarValue::UInt(
            down!(PrimitiveArray<UInt64Type>).value(row),
        )),
        DataType::Float16 => Ok(ColumnarValue::Float(
            down!(PrimitiveArray<Float16Type>).value(row).to_f64(),
        )),
        DataType::Float32 => Ok(ColumnarValue::Float(f64::from(
            down!(PrimitiveArray<Float32Type>).value(row),
        ))),
        DataType::Float64 => Ok(ColumnarValue::Float(
            down!(PrimitiveArray<Float64Type>).value(row),
        )),
        DataType::Utf8 => Ok(ColumnarValue::Text(down!(StringArray).value(row).to_string())),
        DataType::LargeUtf8 => Ok(ColumnarValue::Text(
            down!(LargeStringArray).value(row).to_string(),
        )),
        DataType::Utf8View => Ok(ColumnarValue::Text(
            down!(StringViewArray).value(row).to_string(),
        )),
        DataType::Binary => Ok(ColumnarValue::Bytes(down!(BinaryArray).value(row).to_vec())),
        DataType::LargeBinary => Ok(ColumnarValue::Bytes(
            down!(LargeBinaryArray).value(row).to_vec(),
        )),
        DataType::FixedSizeBinary(_) => Ok(ColumnarValue::Bytes(
            down!(FixedSizeBinaryArray).value(row).to_vec(),
        )),
        DataType::BinaryView => Ok(ColumnarValue::Bytes(
            down!(BinaryViewArray).value(row).to_vec(),
        )),
        DataType::Date32 => Ok(ColumnarValue::DateDays(
            down!(PrimitiveArray<Date32Type>).value(row),
        )),
        DataType::Date64 => Ok(ColumnarValue::DateMillis(
            down!(PrimitiveArray<Date64Type>).value(row),
        )),
        DataType::Time32(TimeUnit::Second) => Ok(ColumnarValue::TimeMillis(
            i64::from(down!(PrimitiveArray<Time32SecondType>).value(row)) * 1_000,
        )),
        DataType::Time32(TimeUnit::Millisecond) => Ok(ColumnarValue::TimeMillis(i64::from(
            down!(PrimitiveArray<Time32MillisecondType>).value(row),
        ))),
        DataType::Time64(TimeUnit::Microsecond) => Ok(ColumnarValue::TimeMicros(
            down!(PrimitiveArray<Time64MicrosecondType>).value(row),
        )),
        DataType::Time64(TimeUnit::Nanosecond) => Ok(ColumnarValue::TimeNanos(
            down!(PrimitiveArray<Time64NanosecondType>).value(row),
        )),
        DataType::Timestamp(unit, _) => {
            let value = match unit {
                TimeUnit::Second => down!(PrimitiveArray<TimestampSecondType>).value(row),
                TimeUnit::Millisecond => down!(PrimitiveArray<TimestampMillisecondType>).value(row),
                TimeUnit::Microsecond => down!(PrimitiveArray<TimestampMicrosecondType>).value(row),
                TimeUnit::Nanosecond => down!(PrimitiveArray<TimestampNanosecondType>).value(row),
            };
            Ok(ColumnarValue::Timestamp {
                value,
                unit: TemporalUnit::from_arrow(*unit),
            })
        }
        DataType::Duration(unit) => {
            let value = match unit {
                TimeUnit::Second => down!(PrimitiveArray<DurationSecondType>).value(row),
                TimeUnit::Millisecond => down!(PrimitiveArray<DurationMillisecondType>).value(row),
                TimeUnit::Microsecond => down!(PrimitiveArray<DurationMicrosecondType>).value(row),
                TimeUnit::Nanosecond => down!(PrimitiveArray<DurationNanosecondType>).value(row),
            };
            Ok(ColumnarValue::Duration {
                value,
                unit: TemporalUnit::from_arrow(*unit),
            })
        }
        DataType::Decimal128(_, _) => Ok(ColumnarValue::Decimal(
            down!(PrimitiveArray<Decimal128Type>).value_as_string(row),
        )),
        DataType::Decimal256(_, _) => Ok(ColumnarValue::Decimal(
            down!(PrimitiveArray<Decimal256Type>).value_as_string(row),
        )),
        DataType::Dictionary(_, _) => {
            let dict = array
                .as_any_dictionary_opt()
                .ok_or_else(|| "Arrow IPC value does not match its type".to_string())?;
            if dict.keys().is_null(row) {
                return Ok(ColumnarValue::Null);
            }
            let key_index = dictionary_key_index(dict.keys(), row)?;
            extract_arrow_value_depth(dict.values().as_ref(), key_index, depth)
        }
        DataType::List(_) => {
            let items = down!(ListArray).value(row);
            format_arrow_list_preview(items.as_ref(), depth, MAX_PREVIEW_DEPTH, MAX_PREVIEW_ITEMS)
        }
        DataType::LargeList(_) => {
            let items = down!(LargeListArray).value(row);
            format_arrow_list_preview(items.as_ref(), depth, MAX_PREVIEW_DEPTH, MAX_PREVIEW_ITEMS)
        }
        DataType::FixedSizeList(_, _) => {
            let items = down!(FixedSizeListArray).value(row);
            format_arrow_list_preview(items.as_ref(), depth, MAX_PREVIEW_DEPTH, MAX_PREVIEW_ITEMS)
        }
        DataType::Struct(_) => {
            let s = down!(StructArray);
            if depth >= MAX_PREVIEW_DEPTH {
                return Ok(ColumnarValue::Nested("{…}".into()));
            }
            let mut out = String::from("{");
            for (idx, (field, col)) in s.fields().iter().zip(s.columns()).take(MAX_PREVIEW_ITEMS).enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                let v = extract_arrow_value_depth(col.as_ref(), row, depth + 1)?;
                let cell = columnar_value_to_preview(&v, 64);
                let _ = write!(out, "{}: {}", field.name(), cell.text);
            }
            if s.columns().len() > MAX_PREVIEW_ITEMS {
                out.push_str(", …");
            }
            out.push('}');
            Ok(ColumnarValue::Nested(out))
        }
        DataType::Map(_, _) => {
            let m = down!(MapArray);
            let entries = m.value(row);
            if depth >= MAX_PREVIEW_DEPTH {
                return Ok(ColumnarValue::Nested("{…}".into()));
            }
            let mut out = String::from("{");
            let keys = entries.column(0);
            let vals = entries.column(1);
            for idx in 0..entries.len().min(MAX_PREVIEW_ITEMS) {
                if idx > 0 {
                    out.push_str(", ");
                }
                let k = extract_arrow_value_depth(keys.as_ref(), idx, depth + 1)?;
                let v = extract_arrow_value_depth(vals.as_ref(), idx, depth + 1)?;
                let _ = write!(
                    out,
                    "{}: {}",
                    columnar_value_to_preview(&k, 48).text,
                    columnar_value_to_preview(&v, 48).text
                );
            }
            if entries.len() > MAX_PREVIEW_ITEMS {
                out.push_str(", …");
            }
            out.push('}');
            Ok(ColumnarValue::Nested(out))
        }
        other => Ok(ColumnarValue::Nested(format!("<{other}>"))),
    }
}

fn dictionary_key_index(keys: &dyn Array, row: usize) -> Result<usize, String> {
    macro_rules! signed_key {
        ($ty:ty) => {
            keys.as_any()
                .downcast_ref::<PrimitiveArray<$ty>>()
                .and_then(|arr| usize::try_from(arr.value(row)).ok())
        };
    }
    macro_rules! unsigned_key {
        ($ty:ty) => {
            keys.as_any()
                .downcast_ref::<PrimitiveArray<$ty>>()
                .and_then(|arr| usize::try_from(arr.value(row)).ok())
        };
    }
    match keys.data_type() {
        DataType::Int8 => signed_key!(Int8Type),
        DataType::Int16 => signed_key!(Int16Type),
        DataType::Int32 => signed_key!(Int32Type),
        DataType::Int64 => signed_key!(Int64Type),
        DataType::UInt8 => unsigned_key!(UInt8Type),
        DataType::UInt16 => unsigned_key!(UInt16Type),
        DataType::UInt32 => unsigned_key!(UInt32Type),
        DataType::UInt64 => unsigned_key!(UInt64Type),
        _ => None,
    }
    .ok_or_else(|| "Unsupported Arrow IPC dictionary key".into())
}

fn format_arrow_list_preview(
    items: &dyn Array,
    depth: usize,
    max_depth: usize,
    max_items: usize,
) -> Result<ColumnarValue, String> {
    if depth >= max_depth {
        return Ok(ColumnarValue::Nested("[…]".into()));
    }
    let mut out = String::from("[");
    let count = items.len().min(max_items);
    for idx in 0..count {
        if idx > 0 {
            out.push_str(", ");
        }
        let v = extract_arrow_value_depth(items, idx, depth + 1)?;
        out.push_str(&columnar_value_to_preview(&v, 64).text);
    }
    if items.len() > max_items {
        out.push_str(", …");
    }
    out.push(']');
    Ok(ColumnarValue::Nested(out))
}

pub(crate) fn extract_arrow_text_list_json(
    array: &dyn Array,
    row: usize,
    limit: usize,
) -> Result<Option<String>, String> {
    if array.is_null(row) {
        return Ok(None);
    }
    let items: arrow_array::ArrayRef = match array.data_type() {
        DataType::List(_) => array
            .as_any()
            .downcast_ref::<ListArray>()
            .ok_or("Arrow IPC value does not match its type")?
            .value(row),
        DataType::LargeList(_) => array
            .as_any()
            .downcast_ref::<LargeListArray>()
            .ok_or("Arrow IPC value does not match its type")?
            .value(row),
        _ => return Err("Unsupported Arrow IPC value".into()),
    };
    let text_at = |index| match items.data_type() {
        DataType::Utf8 => items
            .as_any()
            .downcast_ref::<StringArray>()
            .map(|a| a.value(index)),
        DataType::LargeUtf8 => items
            .as_any()
            .downcast_ref::<LargeStringArray>()
            .map(|a| a.value(index)),
        DataType::Utf8View => items
            .as_any()
            .downcast_ref::<StringViewArray>()
            .map(|a| a.value(index)),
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
    Ok(Some(json))
}

pub(crate) fn check_excel_safe_integer(value: i128, err: &str) -> Result<f64, String> {
    if value.unsigned_abs() >= u128::from(MAX_SAFE_INT_ABS) {
        return Err(err.to_string());
    }
    Ok(value as f64)
}

pub(crate) fn columnar_value_to_cell(
    value: ColumnarValue,
    expected_ty: Option<QType>,
    text_budget: &mut usize,
    enforce_text_utf16_limit: bool,
    non_finite_error: &str,
    int_precision_error: &str,
    text_budget_error: &str,
    unsupported_error: &str,
) -> Result<(CellValue, QType), String> {
    let finite = |n: f64, ty: QType| -> Result<(CellValue, QType), String> {
        if !n.is_finite() {
            return Err(non_finite_error.to_string());
        }
        if expected_ty == Some(QType::Whole) && n.abs() >= MAX_SAFE_INT_ABS as f64 {
            return Err(int_precision_error.to_string());
        }
        Ok((CellValue::Number(n), ty))
    };

    match value {
        ColumnarValue::Null => Ok((CellValue::Empty, QType::Any)),
        ColumnarValue::Bool(b) => Ok((CellValue::Bool(b), QType::Logical)),
        ColumnarValue::Int(i) => {
            let n = check_excel_safe_integer(i128::from(i), int_precision_error)?;
            finite(n, QType::Whole)
        }
        ColumnarValue::UInt(u) => {
            let n = check_excel_safe_integer(i128::from(u), int_precision_error)?;
            finite(n, QType::Whole)
        }
        ColumnarValue::Float(f) => finite(f, QType::Decimal),
        ColumnarValue::Text(text) => {
            if enforce_text_utf16_limit
                && text.encode_utf16().take(MAX_TEXT_UNITS + 1).count() > MAX_TEXT_UNITS
            {
                return Err("Text exceeds the spreadsheet cell limit".into());
            }
            *text_budget = text_budget
                .checked_sub(text.len())
                .ok_or_else(|| text_budget_error.to_string())?;
            Ok((CellValue::Text(text.into()), QType::Text))
        }
        ColumnarValue::DateDays(days) => finite(f64::from(days) + 25_569., QType::Date),
        ColumnarValue::DateMillis(ms) => finite(ms as f64 / 86_400_000. + 25_569., QType::Date),
        ColumnarValue::TimeMillis(ms) => finite(ms as f64 / 86_400_000., QType::Time),
        ColumnarValue::TimeMicros(us) => finite(us as f64 / 86_400_000_000., QType::Time),
        ColumnarValue::Timestamp { value, unit } => {
            let serial = match unit {
                TemporalUnit::Second => value as f64 / 86_400. + 25_569.,
                TemporalUnit::Millisecond => value as f64 / 86_400_000. + 25_569.,
                TemporalUnit::Microsecond => value as f64 / 86_400_000_000. + 25_569.,
                TemporalUnit::Nanosecond => value as f64 / 86_400_000_000_000. + 25_569.,
            };
            finite(serial, QType::DateTime)
        }
        ColumnarValue::Decimal(_)
        | ColumnarValue::Bytes(_)
        | ColumnarValue::TimeNanos(_)
        | ColumnarValue::Duration { .. }
        | ColumnarValue::Nested(_) => Err(unsupported_error.to_string()),
    }
}

pub(crate) fn columnar_value_to_preview(
    value: &ColumnarValue,
    max_cell_chars: usize,
) -> ColumnarCell {
    match value {
        ColumnarValue::Null => ColumnarCell {
            text: "null".into(),
            kind: ColumnarCellKind::Null,
        },
        ColumnarValue::Bool(b) => ColumnarCell {
            text: b.to_string(),
            kind: ColumnarCellKind::Boolean,
        },
        ColumnarValue::Int(i) => ColumnarCell {
            text: i.to_string(),
            kind: ColumnarCellKind::Number,
        },
        ColumnarValue::UInt(u) => ColumnarCell {
            text: u.to_string(),
            kind: ColumnarCellKind::Number,
        },
        ColumnarValue::Float(f) => ColumnarCell {
            text: f.to_string(),
            kind: ColumnarCellKind::Number,
        },
        ColumnarValue::Decimal(d) => ColumnarCell {
            text: truncate_preview_chars(d, max_cell_chars),
            kind: ColumnarCellKind::Number,
        },
        ColumnarValue::Text(s) => ColumnarCell {
            text: truncate_preview_chars(s, max_cell_chars),
            kind: ColumnarCellKind::String,
        },
        ColumnarValue::Bytes(bytes) => {
            let formatted = format_bytes_preview(bytes);
            ColumnarCell {
                text: truncate_preview_chars(&formatted, max_cell_chars),
                kind: ColumnarCellKind::String,
            }
        }
        ColumnarValue::DateDays(days) => ColumnarCell {
            text: format_iso_date(i64::from(*days)),
            kind: ColumnarCellKind::String,
        },
        ColumnarValue::DateMillis(ms) => {
            let days = ms.div_euclid(86_400_000);
            let rem_ms = ms.rem_euclid(86_400_000);
            let text = if rem_ms == 0 {
                format_iso_date(days)
            } else {
                format_iso_timestamp(i128::from(*ms), TemporalUnit::Millisecond)
            };
            ColumnarCell {
                text,
                kind: ColumnarCellKind::String,
            }
        }
        ColumnarValue::TimeMillis(ms) => ColumnarCell {
            text: format_iso_time(i128::from(*ms), TemporalUnit::Millisecond),
            kind: ColumnarCellKind::String,
        },
        ColumnarValue::TimeMicros(us) => ColumnarCell {
            text: format_iso_time(i128::from(*us), TemporalUnit::Microsecond),
            kind: ColumnarCellKind::String,
        },
        ColumnarValue::TimeNanos(ns) => ColumnarCell {
            text: format_iso_time(i128::from(*ns), TemporalUnit::Nanosecond),
            kind: ColumnarCellKind::String,
        },
        ColumnarValue::Timestamp { value, unit } => ColumnarCell {
            text: format_iso_timestamp(i128::from(*value), *unit),
            kind: ColumnarCellKind::String,
        },
        ColumnarValue::Duration { value, unit } => ColumnarCell {
            text: format!("{value} {}", unit.suffix()),
            kind: ColumnarCellKind::String,
        },
        ColumnarValue::Nested(s) => ColumnarCell {
            text: truncate_preview_chars(s, max_cell_chars),
            kind: ColumnarCellKind::String,
        },
    }
}

fn truncate_preview_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.len() <= max_chars {
        return text.to_string();
    }
    let mut chars = text.chars();
    let keep = max_chars.saturating_sub(1);
    let prefix: String = chars.by_ref().take(keep).collect();
    if chars.next().is_none() {
        prefix
    } else {
        format!("{prefix}…")
    }
}

fn format_bytes_preview(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "<0 bytes>".into();
    }
    let mut hex = String::with_capacity(bytes.len().min(16) * 2);
    for b in bytes.iter().take(16) {
        let _ = write!(hex, "{b:02x}");
    }
    if bytes.len() <= 16 {
        format!("0x{hex}")
    } else {
        format!("<{} bytes: 0x{}…>", bytes.len(), &hex[..16])
    }
}

fn format_year(year: i64) -> String {
    if year < 0 {
        format!("-{:04}", year.unsigned_abs())
    } else {
        format!("{year:04}")
    }
}

fn format_iso_date(days: i64) -> String {
    let (year, month, day) = ibis_calc::eval::convert::civil_from_days(days);
    format!("{}-{month:02}-{day:02}", format_year(year))
}

fn format_subsecond(sub: i128, digits: usize) -> String {
    if sub == 0 || digits == 0 {
        return String::new();
    }
    let padded = format!("{sub:0digits$}");
    let trimmed = padded.trim_end_matches('0');
    format!(".{trimmed}")
}

fn format_iso_time(value: i128, unit: TemporalUnit) -> String {
    let scale = unit.subsecond_scale();
    let day_units = 86_400_i128 * scale;
    if value < 0 || value >= day_units {
        return format!("{value} {}", unit.suffix());
    }
    let total_secs = value / scale;
    let sub = value % scale;
    let hh = total_secs / 3_600;
    let mm = (total_secs % 3_600) / 60;
    let ss = total_secs % 60;
    let frac = format_subsecond(sub, unit.subsecond_digits());
    format!("{hh:02}:{mm:02}:{ss:02}{frac}")
}

fn format_iso_timestamp(value: i128, unit: TemporalUnit) -> String {
    let scale = unit.subsecond_scale();
    let total_secs = value.div_euclid(scale);
    let sub = value.rem_euclid(scale);
    let days = total_secs.div_euclid(86_400);
    let Ok(days_i64) = i64::try_from(days) else {
        return format!("{value} {}", unit.suffix());
    };
    let sec_of_day = total_secs.rem_euclid(86_400);
    let hh = sec_of_day / 3_600;
    let mm = (sec_of_day % 3_600) / 60;
    let ss = sec_of_day % 60;
    let (year, month, day) = ibis_calc::eval::convert::civil_from_days(days_i64);
    let frac = format_subsecond(sub, unit.subsecond_digits());
    format!(
        "{}-{month:02}-{day:02}T{hh:02}:{mm:02}:{ss:02}{frac}Z",
        format_year(year)
    )
}

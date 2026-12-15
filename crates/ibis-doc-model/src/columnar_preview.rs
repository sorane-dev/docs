// SPDX-License-Identifier: AGPL-3.0-only
//! Read-only metadata and head-row inspection for Parquet and Arrow IPC / Feather files.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnarSchemaField {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnarCellKind {
    String,
    Number,
    Boolean,
    Null,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnarCell {
    pub text: String,
    pub kind: ColumnarCellKind,
}

#[derive(Clone, Debug)]
pub struct ColumnarPreviewData {
    pub format_label: &'static str,
    pub total_rows: usize,
    pub row_groups: Option<usize>,
    pub created_by: Option<String>,
    pub geo_metadata: Option<String>,
    pub schema: Vec<ColumnarSchemaField>,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<ColumnarCell>>,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColumnarPreviewLimits {
    pub max_input_bytes: usize,
    pub max_decoded_bytes: usize,
    pub max_columns: usize,
    pub max_cells: usize,
    pub max_cell_chars: usize,
    pub max_message_bytes: usize,
}

impl Default for ColumnarPreviewLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: 64 * 1024 * 1024,
            max_decoded_bytes: 128 * 1024 * 1024,
            max_columns: 16_384,
            max_cells: 5_000_000,
            max_cell_chars: 4_096,
            max_message_bytes: 32 * 1024 * 1024,
        }
    }
}

pub fn inspect_parquet(bytes: &[u8], max_rows: usize) -> Result<ColumnarPreviewData, String> {
    inspect_parquet_with_limits(bytes, max_rows, ColumnarPreviewLimits::default())
}

#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm")))]
pub fn inspect_parquet_with_limits(
    bytes: &[u8],
    max_rows: usize,
    limits: ColumnarPreviewLimits,
) -> Result<ColumnarPreviewData, String> {
    use parquet::file::reader::FileReader;

    use crate::columnar_core::{
        columnar_value_to_preview, extract_parquet_value, open_parquet_bytes,
        parquet_schema_fields,
    };

    let reader = open_parquet_bytes(
        bytes,
        limits.max_input_bytes,
        limits.max_decoded_bytes,
        "Parquet input exceeds the preview size limit",
    )?;
    let meta = reader.metadata();
    let file_meta = meta.file_metadata();
    let total_rows = usize::try_from(file_meta.num_rows()).unwrap_or(0);
    let row_groups = Some(meta.num_row_groups());
    let created_by = file_meta.created_by().map(str::to_string);
    let geo_metadata = file_meta
        .key_value_metadata()
        .and_then(|kvs| kvs.iter().find(|kv| kv.key == "geo"))
        .and_then(|kv| kv.value.clone());

    let schema = parquet_schema_fields(file_meta.schema());
    if schema.len() > limits.max_columns {
        return Err("Parquet schema exceeds the preview column limit".into());
    }
    let width = schema.len();
    if width > 0 && limits.max_cells < width {
        return Err("Parquet preview exceeds the cell limit".into());
    }
    let effective_max_rows = max_rows.min(limits.max_cells.checked_div(width).unwrap_or(max_rows));
    let headers: Vec<String> = schema.iter().map(|f| f.name.clone()).collect();

    let mut rows = Vec::new();
    let mut truncated = false;
    if effective_max_rows > 0 {
        let iter = reader
            .get_row_iter(None)
            .map_err(|e| format!("Parquet row reader error: {e}"))?;
        for row_res in iter {
            if rows.len() >= effective_max_rows {
                truncated = true;
                break;
            }
            let row = row_res.map_err(|e| format!("Parquet row decode error: {e}"))?;
            let mut cells = Vec::with_capacity(row.len());
            for (_, field) in row.get_column_iter() {
                let value = extract_parquet_value(field);
                cells.push(columnar_value_to_preview(&value, limits.max_cell_chars));
            }
            rows.push(cells);
        }
    }
    if total_rows > rows.len() {
        truncated = true;
    }

    let format_label = if geo_metadata.is_some() {
        "GeoParquet"
    } else {
        "Apache Parquet"
    };

    Ok(ColumnarPreviewData {
        format_label,
        total_rows,
        row_groups,
        created_by,
        geo_metadata,
        schema,
        headers,
        rows,
        truncated,
    })
}

#[cfg(not(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm"))))]
pub fn inspect_parquet_with_limits(
    _bytes: &[u8],
    _max_rows: usize,
    _limits: ColumnarPreviewLimits,
) -> Result<ColumnarPreviewData, String> {
    Err("Parquet preview is not supported on this target".into())
}

pub fn inspect_arrow_ipc(bytes: &[u8], max_rows: usize) -> Result<ColumnarPreviewData, String> {
    inspect_arrow_ipc_with_limits(bytes, max_rows, ColumnarPreviewLimits::default())
}

#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm")))]
pub fn inspect_arrow_ipc_with_limits(
    bytes: &[u8],
    max_rows: usize,
    limits: ColumnarPreviewLimits,
) -> Result<ColumnarPreviewData, String> {
    use arrow_ipc::reader::{FileReader, StreamReader};
    use std::io::Cursor;

    use crate::columnar_core::{
        columnar_value_to_preview, extract_arrow_value, inspect_arrow_ipc_bytes_envelope,
    };

    if bytes.len() > limits.max_input_bytes {
        return Err("Arrow IPC input exceeds the preview size limit".into());
    }
    let summary = inspect_arrow_ipc_bytes_envelope(
        bytes,
        limits.max_decoded_bytes,
        limits.max_message_bytes,
        true,
    )?;

    let mut rows = Vec::new();
    let mut truncated = false;
    let arrow_schema = if summary.is_file {
        let reader = FileReader::try_new(Cursor::new(bytes), None)
            .map_err(|_| "Invalid Arrow IPC / Feather file".to_string())?;
        let arrow_schema = reader.schema();
        let width = arrow_schema.fields().len();
        if width > limits.max_columns {
            return Err("Arrow IPC schema exceeds the preview column limit".into());
        }
        if width > 0 && limits.max_cells < width {
            return Err("Arrow IPC preview exceeds the cell limit".into());
        }
        let effective_max_rows =
            max_rows.min(limits.max_cells.checked_div(width).unwrap_or(max_rows));
        if effective_max_rows > 0 {
            'file_rows: for batch_res in reader {
                let batch = batch_res.map_err(|e| format!("Arrow IPC batch error: {e}"))?;
                for r in 0..batch.num_rows() {
                    if rows.len() >= effective_max_rows {
                        truncated = true;
                        break 'file_rows;
                    }
                    let mut row_cells = Vec::with_capacity(batch.num_columns());
                    for c in 0..batch.num_columns() {
                        let value = extract_arrow_value(batch.column(c).as_ref(), r)?;
                        row_cells.push(columnar_value_to_preview(&value, limits.max_cell_chars));
                    }
                    rows.push(row_cells);
                }
            }
        }
        arrow_schema
    } else {
        let reader = StreamReader::try_new(Cursor::new(bytes), None)
            .map_err(|_| "Invalid Arrow IPC / Feather file".to_string())?;
        let arrow_schema = reader.schema();
        let width = arrow_schema.fields().len();
        if width > limits.max_columns {
            return Err("Arrow IPC schema exceeds the preview column limit".into());
        }
        if width > 0 && limits.max_cells < width {
            return Err("Arrow IPC preview exceeds the cell limit".into());
        }
        let effective_max_rows =
            max_rows.min(limits.max_cells.checked_div(width).unwrap_or(max_rows));
        if effective_max_rows > 0 {
            'stream_rows: for batch_res in reader {
                let batch = batch_res.map_err(|e| format!("Arrow stream batch error: {e}"))?;
                for r in 0..batch.num_rows() {
                    if rows.len() >= effective_max_rows {
                        truncated = true;
                        break 'stream_rows;
                    }
                    let mut row_cells = Vec::with_capacity(batch.num_columns());
                    for c in 0..batch.num_columns() {
                        let value = extract_arrow_value(batch.column(c).as_ref(), r)?;
                        row_cells.push(columnar_value_to_preview(&value, limits.max_cell_chars));
                    }
                    rows.push(row_cells);
                }
            }
        }
        arrow_schema
    };

    let schema: Vec<ColumnarSchemaField> = arrow_schema
        .fields()
        .iter()
        .map(|f| ColumnarSchemaField {
            name: f.name().clone(),
            data_type: format!("{}", f.data_type()),
            nullable: f.is_nullable(),
        })
        .collect();
    let headers: Vec<String> = schema.iter().map(|f| f.name.clone()).collect();
    let total_rows = summary.total_rows;
    if total_rows > rows.len() {
        truncated = true;
    }

    Ok(ColumnarPreviewData {
        format_label: "Apache Arrow IPC",
        total_rows,
        row_groups: Some(summary.batch_count),
        created_by: None,
        geo_metadata: None,
        schema,
        headers,
        rows,
        truncated,
    })
}

#[cfg(not(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm"))))]
pub fn inspect_arrow_ipc_with_limits(
    _bytes: &[u8],
    _max_rows: usize,
    _limits: ColumnarPreviewLimits,
) -> Result<ColumnarPreviewData, String> {
    Err("Arrow IPC preview is not supported on this target".into())
}

#[cfg(all(
    test,
    feature = "data-sources",
    any(target_os = "macos", target_os = "windows", target_os = "linux")
))]
mod tests {
    use super::*;

    fn build_arrow_file_and_stream(
        schema: &arrow_schema::SchemaRef,
        batches: &[arrow_array::RecordBatch],
        compression: Option<arrow_ipc::CompressionType>,
    ) -> (Vec<u8>, Vec<u8>) {
        let options = arrow_ipc::writer::IpcWriteOptions::default()
            .try_with_compression(compression)
            .unwrap();
        let mut file_buf = Vec::new();
        {
            let mut writer =
                arrow_ipc::writer::FileWriter::try_new_with_options(&mut file_buf, schema, options.clone())
                    .unwrap();
            for b in batches {
                writer.write(b).unwrap();
            }
            writer.finish().unwrap();
        }
        let mut stream_buf = Vec::new();
        {
            let mut writer =
                arrow_ipc::writer::StreamWriter::try_new_with_options(&mut stream_buf, schema, options)
                    .unwrap();
            for b in batches {
                writer.write(b).unwrap();
            }
            writer.finish().unwrap();
        }
        (file_buf, stream_buf)
    }

    #[test]
    fn inspects_parquet_and_arrow_ipc_roundtrip() {
        use arrow_array::{Int64Array, RecordBatch, StringArray};
        use arrow_schema::{DataType, Field, Schema};
        use std::sync::Arc;

        let schema = Arc::new(Schema::new(vec![
            Field::new("id", DataType::Int64, false),
            Field::new("name", DataType::Utf8, true),
        ]));
        let batch = RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(Int64Array::from(vec![1, 2, 3])),
                Arc::new(StringArray::from(vec![Some("alpha"), None, Some("gamma")])),
            ],
        )
        .unwrap();

        let (arrow_buf, _) = build_arrow_file_and_stream(&schema, &[batch], None);
        let arrow_prev = inspect_arrow_ipc(&arrow_buf, 50).unwrap();
        assert_eq!(arrow_prev.total_rows, 3);
        assert_eq!(arrow_prev.schema.len(), 2);
        assert_eq!(arrow_prev.rows[0][0].text, "1");
        assert_eq!(arrow_prev.rows[1][1].kind, ColumnarCellKind::Null);

        use parquet::data_type::{ByteArray, ByteArrayType, Int64Type};
        use parquet::file::{properties::WriterProperties, writer::SerializedFileWriter};
        use parquet::schema::parser::parse_message_type;

        let pq_schema = Arc::new(
            parse_message_type(
                "message row { REQUIRED INT64 id; OPTIONAL BYTE_ARRAY label (UTF8); }",
            )
            .unwrap(),
        );
        let props = Arc::new(WriterProperties::builder().build());
        let mut pq_buf = Vec::new();
        {
            let mut writer = SerializedFileWriter::new(&mut pq_buf, pq_schema, props).unwrap();
            let mut rg = writer.next_row_group().unwrap();
            {
                let mut col = rg.next_column().unwrap().unwrap();
                col.typed::<Int64Type>().write_batch(&[10, 20], None, None).unwrap();
                col.close().unwrap();
            }
            {
                let mut col = rg.next_column().unwrap().unwrap();
                col.typed::<ByteArrayType>()
                    .write_batch(
                        &[ByteArray::from("ok"), ByteArray::from("done")],
                        Some(&[1, 1]),
                        None,
                    )
                    .unwrap();
                col.close().unwrap();
            }
            rg.close().unwrap();
            writer.close().unwrap();
        }
        let pq_prev = inspect_parquet(&pq_buf, 50).unwrap();
        assert_eq!(pq_prev.total_rows, 2);
        assert_eq!(pq_prev.schema.len(), 2);
        assert_eq!(pq_prev.rows[0][0].text, "10");
        assert_eq!(pq_prev.rows[1][1].text, "done");
    }

    #[test]
    fn arrow_ipc_stops_lazily_and_formats_rich_types() {
        use arrow_array::builder::{Int32Builder, ListBuilder, StringBuilder};
        use arrow_array::{
            ArrayRef, BinaryArray, Date32Array, Decimal128Array, DictionaryArray, Int32Array,
            RecordBatch, StringArray, StringViewArray, TimestampMillisecondArray,
        };
        use arrow_schema::{DataType, Field, Schema, TimeUnit};
        use std::sync::Arc;

        let mut list_builder = ListBuilder::new(StringBuilder::new());
        list_builder.values().append_value("a");
        list_builder.values().append_value("b");
        list_builder.append(true);
        list_builder.values().append_value("c");
        list_builder.append(true);
        let list_arr: ArrayRef = Arc::new(list_builder.finish());

        let dict_keys = Int32Array::from(vec![Some(0), Some(1)]);
        let dict_vals = StringArray::from(vec!["north", "south"]);
        let dict_arr: ArrayRef = Arc::new(DictionaryArray::new(dict_keys, Arc::new(dict_vals)));

        let mut dec_builder = Decimal128Array::builder(2).with_precision_and_scale(10, 2).unwrap();
        dec_builder.append_value(12345);
        dec_builder.append_value(-99);
        let dec_arr: ArrayRef = Arc::new(dec_builder.finish());

        let batch = RecordBatch::try_from_iter([
            ("d", Arc::new(Date32Array::from(vec![0, 19_723])) as ArrayRef),
            (
                "ts",
                Arc::new(TimestampMillisecondArray::from(vec![0, 1_704_067_200_500])) as ArrayRef,
            ),
            ("dec", dec_arr),
            ("bin", Arc::new(BinaryArray::from_vec(vec![b"\xde\xad\xbe\xef", b""])) as ArrayRef),
            ("sv", Arc::new(StringViewArray::from(vec!["hello-view", "world-long-text"])) as ArrayRef),
            ("tags", list_arr),
            ("region", dict_arr),
        ])
        .unwrap();

        let schema = batch.schema();
        let (file_buf, stream_buf) = build_arrow_file_and_stream(
            &schema,
            &[batch.clone(), batch.clone(), batch.clone()],
            Some(arrow_ipc::CompressionType::ZSTD),
        );

        for buf in [&file_buf, &stream_buf] {
            let prev = inspect_arrow_ipc(buf, 3).unwrap();
            assert_eq!(prev.total_rows, 6);
            assert_eq!(prev.row_groups, Some(3));
            assert_eq!(prev.rows.len(), 3);
            assert!(prev.truncated);
            assert_eq!(prev.rows[0][0].text, "1970-01-01");
            assert_eq!(prev.rows[1][0].text, "2024-01-01");
            assert_eq!(prev.rows[0][1].text, "1970-01-01T00:00:00Z");
            assert_eq!(prev.rows[1][1].text, "2024-01-01T00:00:00.5Z");
            assert_eq!(prev.rows[0][2].text, "123.45");
            assert_eq!(prev.rows[0][2].kind, ColumnarCellKind::Number);
            assert_eq!(prev.rows[1][2].text, "-0.99");
            assert_eq!(prev.rows[0][3].text, "0xdeadbeef");
            assert_eq!(prev.rows[1][3].text, "<0 bytes>");
            assert_eq!(prev.rows[0][4].text, "hello-view");
            assert_eq!(prev.rows[0][5].text, "[a, b]");
            assert_eq!(prev.rows[0][6].text, "north");
        }

        // Enforce limits: char truncation, cell cap, decoded limit, input limit, message limit, column limit
        let limited = inspect_arrow_ipc_with_limits(
            &file_buf,
            50,
            ColumnarPreviewLimits {
                max_cells: 14,
                max_cell_chars: 6,
                ..ColumnarPreviewLimits::default()
            },
        )
        .unwrap();
        assert_eq!(limited.rows.len(), 2);
        assert!(limited.truncated);
        assert_eq!(limited.rows[0][4].text, "hello…");

        assert!(
            inspect_arrow_ipc_with_limits(
                &file_buf,
                50,
                ColumnarPreviewLimits {
                    max_input_bytes: 16,
                    ..ColumnarPreviewLimits::default()
                },
            )
            .is_err()
        );
        assert!(
            inspect_arrow_ipc_with_limits(
                &file_buf,
                50,
                ColumnarPreviewLimits {
                    max_decoded_bytes: 16,
                    ..ColumnarPreviewLimits::default()
                },
            )
            .is_err()
        );
        assert!(
            inspect_arrow_ipc_with_limits(
                &file_buf,
                50,
                ColumnarPreviewLimits {
                    max_columns: 3,
                    ..ColumnarPreviewLimits::default()
                },
            )
            .is_err()
        );
        assert!(
            inspect_arrow_ipc_with_limits(
                &file_buf,
                50,
                ColumnarPreviewLimits {
                    max_message_bytes: 32,
                    ..ColumnarPreviewLimits::default()
                },
            )
            .is_err()
        );
        assert!(
            inspect_arrow_ipc_with_limits(
                &file_buf,
                50,
                ColumnarPreviewLimits {
                    max_cells: 2,
                    ..ColumnarPreviewLimits::default()
                },
            )
            .is_err()
        );
        let _ = (Int32Builder::new(), TimeUnit::Millisecond, DataType::Null, Field::new("x", DataType::Null, true), Schema::empty());
    }

    #[test]
    fn nested_parquet_aligns_top_level_schema_and_enforces_limits() {
        use parquet::data_type::{Int32Type, Int64Type};
        use parquet::file::{properties::WriterProperties, writer::SerializedFileWriter};
        use parquet::schema::parser::parse_message_type;
        use std::sync::Arc;

        let pq_schema = Arc::new(
            parse_message_type(
                "message row {
                    REQUIRED INT64 id;
                    REQUIRED GROUP extra { REQUIRED INT32 a; REQUIRED INT32 b; }
                    OPTIONAL INT32 d (DATE);
                }",
            )
            .unwrap(),
        );
        let props = Arc::new(WriterProperties::builder().build());
        let mut pq_buf = Vec::new();
        {
            let mut writer = SerializedFileWriter::new(&mut pq_buf, pq_schema, props).unwrap();
            let mut rg = writer.next_row_group().unwrap();
            {
                let mut col = rg.next_column().unwrap().unwrap();
                col.typed::<Int64Type>().write_batch(&[42, 43], None, None).unwrap();
                col.close().unwrap();
            }
            {
                let mut col = rg.next_column().unwrap().unwrap();
                col.typed::<Int32Type>().write_batch(&[7, 8], None, None).unwrap();
                col.close().unwrap();
            }
            {
                let mut col = rg.next_column().unwrap().unwrap();
                col.typed::<Int32Type>().write_batch(&[9, 10], None, None).unwrap();
                col.close().unwrap();
            }
            {
                let mut col = rg.next_column().unwrap().unwrap();
                col.typed::<Int32Type>().write_batch(&[0, 19_723], Some(&[1, 1]), None).unwrap();
                col.close().unwrap();
            }
            rg.close().unwrap();
            writer.close().unwrap();
        }

        let prev = inspect_parquet(&pq_buf, 50).unwrap();
        assert_eq!(prev.headers, vec!["id", "extra", "d"]);
        assert_eq!(prev.schema.len(), 3);
        assert_eq!(prev.rows[0].len(), 3);
        assert_eq!(prev.rows[0][0].text, "42");
        assert!(prev.rows[0][1].text.contains("7"));
        assert_eq!(prev.rows[0][2].text, "1970-01-01");
        assert_eq!(prev.rows[1][2].text, "2024-01-01");

        assert!(
            inspect_parquet_with_limits(
                &pq_buf,
                50,
                ColumnarPreviewLimits {
                    max_decoded_bytes: 8,
                    ..ColumnarPreviewLimits::default()
                },
            )
            .is_err()
        );
        assert!(
            inspect_parquet_with_limits(
                &pq_buf,
                50,
                ColumnarPreviewLimits {
                    max_columns: 2,
                    ..ColumnarPreviewLimits::default()
                },
            )
            .is_err()
        );
    }
}

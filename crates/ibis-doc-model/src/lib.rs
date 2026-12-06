// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! ibisOffice presentation engine: the document model and its editing commands.
//!
//! This crate has no UI or platform dependencies so it can be shared by the
//! browser client (wasm), the server and native builds, and published as OSS.

pub mod test_fixture;
mod depth;
pub use depth::MAX_PARSE_DEPTH;
pub mod ai_sheet;
pub mod analysis;
pub mod comparison_view;
pub mod diagram;
pub mod grid_size;
pub mod sheet_limits;
pub mod app_temp;
pub mod cmyk;
pub mod ibis_text;
pub mod animation;
pub mod animation_color;
pub mod animation_preset;
pub mod transition_catalog;
pub mod transition_plan;
pub mod slide_comment;
pub mod chart;
pub mod chart_refresh;
pub mod columnar_preview;
pub mod command;
pub mod compare;
pub mod connector;
pub mod cover;
pub mod data_cleanse;
pub mod date_field;
pub mod doc_proofread;
pub mod japanese_date_review;
pub mod eq_field;
pub mod field_format;
pub mod drawing;
pub mod error_check;
pub mod external_reconcile;
mod external_reconcile_domains;
pub mod flow;
pub mod flow_command;
pub mod data_table;
pub mod geometry;
pub mod math;
pub mod machine_readability;
pub mod latex;
pub mod forecast_sheet;
pub mod goal_seek;
pub mod merge;
pub mod model;
pub mod pup_compat;
mod pup_compat_table;
pub mod pivot;
pub mod query;
pub mod shape_arrange;
pub mod shape_group;
pub mod shape_geometry;
pub mod shape_merge;
pub mod sheet;
pub mod reconcile_datasets;
pub mod sheet_calc;
pub mod sheet_command;
pub mod sheet_ops;
pub mod civ_dc;
pub mod ecdsa_sd_2023;
pub mod form_control;
pub mod sd_jwt;
pub mod sd_jwt_binding;
pub mod sd_jwt_import;
pub mod sd_jwt_mdoc;
pub mod sd_jwt_schema;
pub mod timeline;
pub mod slicer;
pub mod solver;
pub mod table;
pub mod theme_color;
pub mod transparency;
pub mod text;
pub mod typeset;

pub use chart::{ExFormat, ExLabels, View3D, 
    Axis, AxisCrosses, AxisKind, AxisSourceKind, BoxStats, Chart, ChartDataTable, ChartEx, TreeNode, ChartGroup, ChartText, ChartTitle, ChartType, DataLabels, DispBlanksAs, FractionRect, Grouping, MermaidFence,
    LabelPiece, LabelPosition, Legend, LegendPosition, Marker, MarkerSource, MarkerSourceSymbol, MarkerSymbol, Number, OfPieKind, OfPieSettings, OfPieSplit, PointLabel, RadarStyle, Series, SeriesCells, ChartExOptions, ChartExSource, ExCells, ExSourceRef, BinBy, Side, TimeScale, TimeUnit,
    Trendline, TrendlineType,
    ErrorBarDirection, ErrorBarType, ErrorBarValueType, ErrorBars,
    format_number,
};
pub use field_format::{AdvanceFieldInfo, HyperlinkFieldInfo, apply_instruction_text_switches, apply_text_switches, compare_field_text, default_listnum_format, evaluate_with_resolver, expand_nested_fields, format_ask, format_autonum, format_autotext, format_autotextlist, format_bibliography, format_citation, format_doc_variable, format_filesize, format_fillin, format_hyperlink_field, format_listnum, format_quote, format_symbol, format_template_field, format_user_address, format_user_initials, format_user_name, formula_text_with_resolver, if_field_text, initials_from_name, parse_advance_field, parse_ask_field, parse_hyperlink_field, parse_info_field, parse_set_field, TableCellResolver};
pub use command::{Command, Document, EditError, GestureMark, ViewChange};
pub use flow_command::{CaptionNumberFormat, CaseConversion, Container, CrossReferenceKind, CrossReferenceTarget, CrossReferenceType, FlowCommand, FlowPos, FlowTableCellResolver, InsertFormat, ParaChange, RunChange, RunReset, TableEdit, TocInstruction, all_paragraphs, caption_description_text, caption_labels, comment_at_pos, comment_marks, comment_range, cross_reference_targets, edit_field_at, entire_caption_text, find_table_cell_for_paragraph, flow_cell_text, get_field_at, get_table_cell_at, insert_caption_detailed, insert_cross_reference_target, insert_field_at_range, parse_cell_number, parse_listnum, parse_toc_instruction, relative_paragraph_position, table_of_figures_entries, toc_caption_label, toc_entries_with_instruction, updated_fields_in_range};
pub use sheet_command::{calculate_missing_values, calculate_volatile_on_open, ReportCell, CellEdit, CellInput, CellSlot, ChartMoveTarget, Edge, PutCell, SheetCommand, SheetPatch, SortBy, StyleChange};
pub use theme_color::{ThemeRef, ThemeMod, ThemeSlot, apply_color_modifiers};
pub use drawing::{
    Bevel, BevelPreset, BlipFill, Color, EndSize, Fill, Geometry, GradientPath, GradientStop, LineAlignment, LineCap, LineCompound, LineDash, LineEnd, LineJoin, Reflection, Rgb, Shadow, Stroke, TileAlign, TileFlip, pattern_tile, spreadsheet_pattern_of_preset, spreadsheet_pattern_tile,
};
pub use flow::{
    OPTIONAL_HYPHEN,
    SubdocumentInfo,
    ControlInfo, FontTableEntry, ControlLock, TextEffects, TextShadow, ArtBorder, Block, BorderStyle, CellAnchor, CellDirection, Combine, CustomProperty, CustomPropertyValue, DocProperties, DocumentInteractionMode, DocumentProtection, DocumentViewMode, DropCap, DropCapLocation, EmphasisMark, RubyAlign, TableAlign, TableAnchor, TableCondition, TableFloat, TableLook, TextFrame, FrameWrap, FrameHeightRule, TableRegion, TableStyleRef, FlowAlign, FlowBorder, FlowCell, FlowDocument, FlowParagraph, FlowRow, FlowRowLine, FlowRun, FlowRunKind, FlowRunStyle, PictureLook,
    FormFieldData, FormFieldKind,
    AbstractList, AutoFit, DocGridType, DrawingGrid, FlowStyle, FlowStyles, FlowTable, Link, PreferredWidth, LineHeight, ListInstance, ListLevel, ListRef, ListSuffix, LineNumbers, LineNumberRestart, MultiplePages, Numbering, PageColumns, PageSetup, PageVAlign, NoteSettings, NoteFormat, NoteRestart, NotePosition, ParaFormat, ParagraphSpacingPreset, StyleSetPreset, Watermark, GenkoPaper, GenkoPart, GenkoStyle,
    Comment, Note, PartKind, Revision, RevisionKind, RowHeight, RunFormat, SectionBreak, SectionSetup, ShadingPattern, StyleKind, TabAlign, TabChange, TabLeader, TabStop, UnderlineStyle, VerticalMerge, VerticalPosition, FlowThemeColor, NoteSeparator, format_list_number, format_page_number, list_labels, chapter_numbers,
    Ligatures, NumberForm, NumberSpacing,
    ThemeFontLang,
    DEFAULT_PICTURE_CONTROL_PLACEHOLDER_PNG, DEFAULT_PICTURE_CONTROL_WIDTH_EMU, DEFAULT_PICTURE_CONTROL_HEIGHT_EMU,
    DEFAULT_BUILDING_BLOCK_GALLERY_PROMPT, DEFAULT_BUILDING_BLOCK_GALLERY_NAME, DEFAULT_BUILDING_BLOCK_GALLERY_CATEGORY,
    DEFAULT_REPEATING_SECTION_TITLE, DEFAULT_REPEATING_SECTION_ITEM_PROMPT,
    DEFAULT_GROUP_PROMPT,
};
pub use merge::{
    FieldMapData, StandardMergeField, STANDARD_MERGE_FIELDS, auto_match_fields, default_address_format_with_mapping,
    default_greeting_format_with_mapping, resolve_merge_value,
};
pub use geometry::{EMU_PER_INCH, EMU_PER_POINT, Emu, EmuPoint, EmuRect, EmuSize, ResizeHandle};
pub use slide_comment::{Author, CommentReply, SlideComment};
pub use cmyk::{Cmyk, CmykConverter, CmykMode, OpenCmykConverter};
pub use animation_preset::{AnimBehavior, BehaviorKind};
pub use animation::{Animation, AnimationAfterEffect, AnimationClass, AnimationLook, AnimationRepeat, AnimationSide, AnimationStart, AnimationTrigger, ChartAnimationElement, ChartBuildStep, DiagramAnimationElement, DiagramBuildStep, MediaCommand, TextUnit, UnitGap};
pub use ibis_text::{IbisShapeExt, ObjectWrap, ObjectWrapKind, TextChain};
pub use model::{PdfProtection, ZoomObject, ZoomTarget,
    Glue, SlideGuide,
    AltText, ArtisticEffect, AutoShape, BlipEffects, Clip, PictureTile, ClipOptions, Crop, CustomShow, EmbeddedFont, FloatingAnchor, Layout, LayoutId, LayoutPlaceholder, LayoutScale, Master, MasterId, NotesDate, NotesMarks, NotesPaneOpening, NotesPaneSave, MediaBookmark, MediaCaptionTrack, MediaStart, MediaVolume, PlaceholderRef, SlidePlaceholder, Media, MediaFormat, MediaId, Picture, PictureWrapType, Placeholder, Presentation, Shape, TypefaceTraits,
    WrapPoint, WrapPolygon,
    Section, ShapeGroup, GroupMember, ShapeId, ShapeKind, ShowProperties, ShowSlideRange, ShowType, Slide, SlideId, Tilt, CameraPreset, Transition, TransitionSound,
    ModifyVerifier, ObjectDefaults, ObjectPlacement, ShapeDefault, ViewGrid,
    PhotoAlbum, PhotoAlbumFrame, PhotoAlbumLayout,
};
pub use ecdsa_sd_2023::{
    DATA_INTEGRITY_PROOF_TYPE, ECDSA_SD_2023_CRYPTOSUITE, EcdsaSd2023BaseProof,
    EcdsaSd2023DerivedProof, EcdsaSd2023ProofOptions, EcdsaSd2023Verification,
    derive_ecdsa_sd_2023_proof, issue_civ_ecdsa_sd_2023, issue_ecdsa_sd_2023_base_proof,
    verify_ecdsa_sd_2023_derived_proof,
};
pub use form_control::{ControlHit, ControlKind, FormControl};
pub use civ_dc::{
    BindingProofVerification, DRIVERS_LICENSE_MDOC_DOCTYPE, DRIVERS_LICENSE_MDOC_NAMESPACE,
    DRIVERS_LICENSE_VC_DEFAULT_VCT, DriversLicenseClaims, HOLDER_PASSKEY_BINDING_PURPOSE,
    HolderPasskeyBindingPayload, HolderPasskeyBindingProof, MYNUMBER_MDOC_DOCTYPE,
    MYNUMBER_MDOC_NAMESPACE, MYNUMBER_VC_DEFAULT_VCT, MyNumberCardClaims, PASSPORT_MDOC_DOCTYPE,
    PASSPORT_MDOC_NAMESPACE, PASSPORT_VC_DEFAULT_VCT, PassportClaims, SHA256_DIGEST_INFO_PREFIX,
    VcCredentialSummary, VcTreeNode, build_vc_claim_tree, build_vc_claim_tree_from_parsed,
    claim_display_label, compute_p256_jwk_thumbprint, credential_type_label,
    extract_rsa_pubkey_from_x509_der, issue_drivers_license_mdoc, issue_drivers_license_sd_jwt,
    issue_mynumber_mdoc, issue_mynumber_sd_jwt, issue_passport_mdoc, issue_passport_sd_jwt,
    rsa_public_jwk, sha256_digest_info, summarize_vc_claim_value, verify_rsa_pkcs1v15_sha256,
};
pub use sd_jwt::{
    DcqlCredentialQuery, DcqlCredentialSet, Es256KeyPair, ExistingSdJwtPresentation,
    KeyBindingJwtOutput, Oid4vpRequest, PLACEHOLDER_VERIFIER_CLIENT_ID, SdJwtDisclosure,
    SdJwtOptions, SdJwtOutput, SplitWalletPartition, assemble_kb_jwt_from_raw_sig,
    base64url_decode, base64url_encode, build_kb_jwt_signing_input, hmac_sha256, issue_kb_jwt,
    issue_sd_jwt, issue_sheet_sd_jwt, p256_base_mul_uncompressed, p256_point_add_uncompressed,
    p256_point_mul_uncompressed, PreparedExternalSdJwtPresentation, list_sd_jwt_disclosure_paths,
    percent_encode_form_component, prepare_existing_sd_jwt_for_external_signer,
    present_existing_sd_jwt, sha256, verify_es256,
};
pub use sd_jwt_binding::{
    BindingSource, BoundClaim, ClaimValue, DiscloseBinding, SdJwtTemplateKind, SheetClaimBindings,
    bind_range_as_sd_claim_commands, build_sd_jwt_template_commands, extract_sheet_claims,
};
pub use sd_jwt_import::{
    CborValue, ParsedClaim, ParsedCredential, ParsedCredentialFormat, decode_cbor, encode_cbor,
    parse_mdoc_bytes, parse_mdoc_text, parse_sd_jwt,
};
pub use sd_jwt_mdoc::{MdocOptions, MdocOutput, issue_mdoc, issue_sheet_mdoc};
pub use sd_jwt_schema::{
    SdJwtSchema, SdJwtSchemaClaim, SdJwtSchemaTableColumn, SdJwtSchemaValueType,
};
pub use shape_geometry::{FormulaGeometry, GeometryDef, GeometryPath, Guide, Outline, PathFill, PathOp, Subpath};
pub use sheet::{
    cell_name, CellImage, ExternalBook, ExternalSheet, CalculationCompatibilityVersion, CalcMode, Border, BorderLine, CellUnderline, CellAlign, CellError, CellGradient, sorted_stops, CellKind, CellRange, CellStyle, CellValue, CellVerticalAlign, CustomCellStyle, DefinedName, Sheet,
    SheetCell, CellRun, DataTable, ConsolidateFunction, DataConsolidate, SubtotalParams, ScenarioInputCell, SheetScenario, SheetScenarios, SheetComment, NoteRect, ThemeColor, Unsaved, DefaultRowRule, SheetHeaderFooter, SheetPrint, SheetProtection, ProtectedRange, WorkbookProtection, PasswordHash, ProtectionAllowed, SheetState, Workbook, WorkbookSheet, SheetFloat, ConditionalFormat, CfRule, CfKind, CfValue, CfStyle, CfIcon, DataBarAxisPosition, DataBarDirection, Validation, Hyperlink, AutoFilter, ColumnFilter, DateGroup, SheetTable, TableStyleInfo, TableTotal, ThreadPost, ThreadedComment, Sparkline, SparklineAxis, SparklineEmpty, SparklineGroup, SparklineKind,
    CustomWorkbookView, CustomSheetView, SheetViewPosition,
    PhoneticType, PhoneticAlignment, PhoneticProperties, PhoneticPart, PhoneticDetail, PhoneticInfo,
};
pub use pivot::{DateGroupBy, PivotAliases, item_key as pivot_item_key, PivotAxis, PivotDataField, PivotDetails, PivotField, PivotFieldGrouping, PivotFilter, PivotItem, PivotLine, PivotPageField, PivotSort, PivotSource, PivotStyleInfo, PivotTable, chart_from_pivot, update_chart_from_pivot};
pub use sheet_calc::{BookView, ensure_calc_index, warmup_calc_index_ahead};
pub use table::{CellBorders, Table, TableCell, TableRow, TableStyleOptions};
pub use text::{east_asian_language, EastAsianLang, tate_chu_yoko_fit_scale, KernMin, TateChuYoko, TATE_CHU_YOKO_FIT_WIDTH_EM, NumberScheme, AutoNumber, 
    Bullet, SymbolBullet, FONT_SIZE_STEPS, FontAlign, FontSet, CharacterFormat, ListKind, ParagraphFormat, ThemeFonts, is_east_asian, Insets, LineSpacing, Paragraph, Run, RunStyle, TextAlign, TextAutofit, TextBody,
    SlideLink, TextField, TextStyle, VerticalAnchor, step_font_size, autofit_font_size_pt, Strike, Caps, Underline, VerticalKind,
    TextTabAlign, TextTabStop,
};

pub mod variant_clusters;
/// The deepest table in a table that is read as a table, one limit for every format that reads tables (docx, doc, hwp, hwpx and the others; GitHub issue #351). A table deeper than this has its text,
/// in order, in the cell of the one at the limit (hwp and hwpx refuse the file).
/// The value comes from measuring the whole way a document goes (`shell::limits_nested_tables_measure`, a docx of tables nested to a depth, with the limit lifted, 2026-12-01, Windows release build):
/// opening it in a window 0.14 s at 200 deep, 0.42 s at 500; drawing it 0.07 s at both; writing its PDF 0.24 s at 200, 0.56 s at 500 (the time is nearly flat, then grows with the depth); at 1000
/// deep the program overflowed its stack in the layout or the drawing, after the reader. So up to 500 everything ends in under a second, and the limit is placed well inside that: 64 is 8 times
/// less than the deepest depth measured to finish, and more than any document is made with (Word 365 opens 10 deep at once and takes minutes for 63 deep, through COM).
pub const MAX_TABLE_NESTING: usize = 64;

/// The deepest nest of wrappers inside a paragraph (tracked changes, smart tags, links, content controls ...) whose contents are read (GitHub issue #351). The reader of a paragraph calls itself for
/// each level with a frame of about 8 KiB (measured: 244 levels overflowed a 2 MiB stack); 32 levels take 256 KiB, and Word's own documents nest 4 at most (a change in a link in a smart tag).
pub const MAX_INLINE_NESTING: usize = 32;

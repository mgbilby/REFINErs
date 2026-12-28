//! # refiners-core
//!
//! Target-agnostic core data model and cleaning engine for REFINErs.
//! Shared by the browser/WASM shell (`refiners-app` / `refiners-web`) and
//! the optional authenticated native server (`refiners-srv`).
//!
//! Includes cell values (string / number / boolean / date / error /
//! null), rows, columns, rows-vs-records mode, bounded importers
//! (CSV/TSV/JSON/XML/fixed-width/text/multi-file/XLS/XLSX/ODS/archive/
//! RDF/SQL-dump/MARC), facets, sorting, search, profiling, GREL
//! expressions (via rhai), clustering (fingerprint, n-gram, Cologne,
//! Daitch-Mokotoff, Beider-Morse, Metaphone3, and kNN), undo/redo
//! operation history, reconciliation clients/server, data extension,
//! personal-data protection, fetch-URL planning, opt-in AI client
//! helpers, RDF export, and optional Arrow IPC / native DuckDB bridges.
//! See `docs/parity.md` for the current-state feature matrix.

mod beider_morse;
mod bm_rules;
#[cfg(feature = "arrow-ipc")]
pub mod arrow_ipc;
pub mod ai_client;
pub mod case;
pub mod cell;
pub mod cast;
pub mod cluster;
pub mod column;
mod dm_rules;
#[cfg(feature = "duckdb-native")]
pub mod duckdb_native;
pub mod data_extend;
pub mod data_protection;
pub mod dedup;
pub mod error;
pub mod fetch_url;
pub mod fill;
pub mod recon;
pub mod recon_client;
pub mod recon_v1;
pub mod recon_server;
pub mod facet;
pub mod grid;
pub mod grel;
pub mod history;
pub mod http_headers;
pub mod importer;
pub mod join;
pub mod merge;
pub mod orcid;
mod phonetic;
#[cfg(feature = "parquet")]
pub mod parquet_io;
pub mod profiling;
pub mod replace;
pub mod row;
pub mod search;
pub mod sort;
pub mod sparql;
pub mod split;
pub mod transforms;
pub mod value;
pub mod value_json;
pub mod bench_support;
pub mod grel_reference;
pub mod progress;
pub mod rdf_export;
#[cfg(test)]
mod integration_tests;

pub use case::{to_uppercase, to_lowercase, to_titlecase};
pub use cell::Cell;
pub use cluster::{cluster_column, cluster_column_knn, levenshtein_distance, merge_cluster_edits, Cluster, Distance, Keyer};
pub use column::ColumnModel;
pub use data_extend::{CellExtData, DataExtProperty, DataExtendOperation};
pub use data_protection::{
    protect_grid, protect_grid_with_mapping, DatePrecision, ProtectionAction, ProtectionError,
    ProtectionMapping,
    ProtectionPolicy, ProtectionReport, ProtectionResult, SmallGroupSuppression,
    MAX_PROTECTION_CHANGES, MAX_RANDOM_STRING_CHARS, PSEUDONYM_BYTES,
};
pub use error::RefineError;
pub use fetch_url::{
    fetch_url_values, is_allowed_url, next_redirect, plan_url_fetches, resolve_redirect_url,
    DEFAULT_MAX_RESPONSE_BYTES, FetchError, FetchOnError, FetchReport, FetchUrlOptions,
    UrlFetcher, MAX_REDIRECTS,
};
pub use facet::{
    best_score_facet, best_score_facet_with_buckets, blank_facet, duplicates_facet,
    judgment_facet, numeric_facet, numeric_facet_with_buckets, text_facet, text_length_facet,
    word_facet, BlankFacetStats, JudgmentFacetStats, NumericFacetStats,
};
pub use grid::{
    split_multi_valued_cells, transpose_columns_into_rows, transpose_columns_into_rows_combined,
    transpose_rows_into_columns, Grid, GridMode, Record, SplitMode, SplitMultiValuedParams,
    TransposeColumnsParams, TransposeCombinedParams, TransposeRowsParams,
};
pub use grel::{eval, transform_column, transform_column_with_options, OnError, TransformOptions};
pub use history::{CellChange, History, MassRenameChange, Operation, ReconChange, RemovedColumn, RowFlagChange};
pub use http_headers::{
    parse_session_headers, validate_session_headers, HeaderError, MAX_HEADER_NAME_BYTES,
    MAX_HEADER_TOTAL_BYTES, MAX_HEADER_VALUE_BYTES, MAX_SESSION_HEADERS,
};
pub use importer::MAX_HISTORY_ROW_INDEX;
pub use importer::{
    import_archive, import_csv, import_csv_bytes, import_csv_bytes_with_progress, import_fixed_width, import_json, import_marc, import_multiple,
    import_rdf, import_sql, import_text, import_xls, import_xml, ArchiveFormat, ArchiveOptions,
    CsvOptions, FixedWidthOptions, ImportFormat, JsonOptions, MarcEncoding, MarcFormat,
    MarcOptions, MultiFileOptions, RdfFormat, RdfOptions,
    SqlDialect, SqlOptions, XlsOptions, XmlOptions, EncodingOption, decode_import_bytes,
    detect_encoding,
    MAX_ARCHIVE_COMPRESSION_RATIO, MAX_ARCHIVE_ENTRIES,
    import_project_archive, extract_project_archive_entries, parse_project_grid_json,
    parse_project_history_json, restore_project_history, apply_project_ext_data_json,
    ProjectHistoryLog, PROJECT_ARCHIVE_EXT_DATA_JSON, PROJECT_ARCHIVE_GRID_JSON,
    PROJECT_ARCHIVE_HISTORY_JSON, MAX_PROJECT_HISTORY_OPS,
};
pub use recon::{Recon, ReconCandidate, ReconError, ReconJudgment};
pub use recon_client::{
    build_query_batch, extend_column_with_headers, fetch_manifest, fetch_manifest_with_headers,
    form_decode, form_encode, parse_response_batch, reconcile_column,
    reconcile_column_with_headers, BoxFuture, PreviewMetadata, QueryOptions, ReconTransport,
    ServiceManifest, ServiceType, SuggestEndpoints,
};
pub use recon_v1::{
    ReconAuthentication, ReconServiceManifest, ReconV1Manifest, ReconV1QueryBatch,
    ReconVersionChoice, RECON_V1_ACCEPT, RECON_V1_VERSION,
};
pub use recon_server::{
    ReconEntity, ReconRegistry, ReconServerError, ReconService, MAX_RECON_ENTITIES_PER_SERVICE,
    MAX_RECON_EXTENSION_IDS, MAX_RECON_EXTENSION_PROPERTIES, MAX_RECON_QUERIES_PER_BATCH,
    MAX_RECON_QUERY_BYTES, MAX_RECON_SERVICES, MAX_RECON_SUGGESTIONS,
};
pub use row::Row;
pub use sort::{
    compare_cell_values, sort_grid, sort_rows, sorted_grid_row_indices, sorted_row_indices,
    SortDirection, SortKey,
};
pub use sparql::{
    parse_select_query, sparql_to_sql, SparqlQuerySummary, SparqlSql, TripleShape,
    MAX_SPARQL_QUERY_BYTES, RDF_TRIPLES_TABLE,
};
pub use value::CellValue;
pub use value_json::{json_to_value, value_to_json};
pub use progress::{Progress, ProgressCallback};
pub use rdf_export::{
    grid_to_jsonld, grid_to_ntriples, grid_to_rdf, grid_to_rdfxml, grid_to_turtle,
    RdfExportOptions, RdfSyntax,
};
pub use facet::{cross_column_search, FacetValueLabels, text_facet_with_labels};
pub use facet::{flag_facet, star_facet, FlagFacetStats, StarFacetStats};

#[cfg(feature = "arrow-ipc")]
pub use arrow_ipc::{
    grid_to_record_batch, infer_column_kind, read_ipc_file, record_batch_to_grid,
    write_ipc_file, ColumnKind,
};

#[cfg(feature = "parquet")]
pub use parquet_io::{
    parquet_metadata, read_parquet, write_parquet, ParquetInfo,
};

#[cfg(feature = "duckdb-native")]
pub use duckdb_native::{validate_read_only_query, DuckDbBridge, MAX_SQL_QUERY_BYTES};

pub use profiling::{
    format_profile, profile_column, profile_grid, ColumnProfile, DEFAULT_TOP_N,
};

// Module re-exports (`MAX_JOIN_OUTPUT_ROWS` re-exported; split caps stay
// function-local consts).
pub use cast::{cast_column, CastParams, CastResult, CastTarget, OnCastError};
pub use dedup::{deduplicate, find_duplicates, DuplicateGroup, DuplicateParams, DuplicateResult};
pub use fill::{fill_empty, FillParams, FillResult, FillStrategy};
pub use join::{cross_grid_join, CrossGridJoinParams, JoinType, MAX_JOIN_OUTPUT_ROWS};
pub use merge::{merge_columns, MergeColumnsParams};
pub use replace::{find_replace, ReplaceMode, ReplaceParams, ReplaceResult};
pub use search::{search_rows, filter_rows, SearchMode, MatchScope, SearchParams, SearchResult};
pub use split::{split_column, SplitColumnParams};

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
pub mod bib_formats;
pub mod bibliometrics;
pub mod bibliometrics_io;
pub mod bool_search;
pub mod bundle_manifest;
pub mod canonical_cites;
pub mod case;
pub mod cell;
pub mod cast;
pub mod citation_formats;
pub mod cluster;
pub mod column;
pub mod column_store;
mod dm_rules;
#[cfg(feature = "duckdb-native")]
pub mod duckdb_native;
pub mod data_extend;
pub mod data_protection;
pub mod db_schema;
pub mod dedup;
pub mod domain_logs;
pub mod domain_text;
pub mod editions_ldif;
pub mod edtf;
pub mod error;
pub mod fetch_url;
pub mod filename_refine;
pub mod fill;
pub mod gedcom;
pub mod geo_astro;
pub mod geo_text_tools;
pub mod google_ngrams;
pub mod recon;
pub mod recon_client;
pub mod recon_v1;
pub mod recon_server;
pub mod facet;
pub mod grid;
pub mod grel;
pub mod history;
pub mod http_headers;
pub mod identifiers;
pub mod importer;
pub mod join;
pub mod media_archive;
pub mod merge;
pub mod ngram_formats;
pub mod orcid;
mod phonetic;
#[cfg(feature = "parquet")]
pub mod parquet_io;
pub mod pivot_diff;
pub mod profiling;
pub mod replace;
pub mod row;
pub mod scholar_ids;
pub mod search;
pub mod sort;
pub mod sparql;
pub mod split;
pub mod stmt_envelope;
pub mod svg_charts;
pub mod tabular_formats;
pub mod tei_xml;
pub mod transforms;
pub mod unicode_norm;
pub mod unit_parse;
pub mod url_hash;
pub mod value;
pub mod value_json;
pub mod vcard_hr;
pub mod vocab_spell;
pub mod xml_tree;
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
pub use column_store::{
    BackendExportFormat, BackendKind, ColumnData, ColumnStore, ColumnValues, DataBackend,
    RowPage, ROW_FLAG_FLAGGED, ROW_FLAG_STARRED,
};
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
pub use filename_refine::{
    format_date_for_filename, preview_filename_column, preview_filename_column_with_dates,
    refine_filename, refine_filename_batch, refine_filename_batch_with_metadata,
    refine_filename_column_values, refine_filename_column_values_with_dates,
    refine_filename_with_metadata, split_filename_stem_ext, tokenize_stem, DateEmbedPosition,
    DateFormat, DateSource, ExtensionAction, FileMetadata, FilenameBatchReport, FilenameCase,
    FilenameOptions, FilenamePreviewItem, SplitStrategy,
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
pub use grel::{
    eval, preview_column_with_options, transform_column, transform_column_diff_with_options,
    transform_column_with_options, validate_syntax, OnError, TransformOptions,
};
pub use history::{
    CellChange, History, HistoryFuture, MassRenameChange, Operation, OperationRecipe, ReconChange,
    RemovedColumn, RowFlagChange,
};
pub use http_headers::{
    parse_session_headers, validate_session_headers, HeaderError, MAX_HEADER_NAME_BYTES,
    MAX_HEADER_TOTAL_BYTES, MAX_HEADER_VALUE_BYTES, MAX_SESSION_HEADERS,
};
pub use importer::MAX_HISTORY_ROW_INDEX;
pub use importer::{
    import_archive, import_csv, import_csv_bytes, import_csv_bytes_with_progress, import_fixed_width, import_json, import_marc, import_multiple,
    import_pc_axis, import_rdf, import_sql, import_text, import_wikitext, import_xls, import_xml, import_zst, ArchiveFormat, ArchiveOptions,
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

pub use bib_formats::{import_csl_json, import_endnote_xml, import_nbib};
pub use bibliometrics::{
    bradford_zones, build_coauthorship_edges, citations_per_paper, compute_citation_impact,
    export_edges_gexf, export_edges_graphml, g_index, h_index, i10_index, lotka_distribution,
    uncited_ratio, zipf_terms, BradfordZones, CitationImpactSummary, CoauthorshipGraph,
    NetworkEdge, MAX_COAUTHORSHIP_EDGES, MAX_COAUTHORS_PER_ROW,
};
pub use canonical_cites::{
    lookup_bible_book, normalize_canonical_cite, normalize_classical_locus, normalize_cts_urn,
    parse_bible_cite, parse_cts_urn, parse_dss_siglum, parse_roman_numeral, BibleBook, BibleCite,
    CanonicalCite, CiteTradition, CtsUrn, BIBLE_BOOKS,
};
pub use citation_formats::{
    build_bib_coupling_edges, build_cocitation_edges, import_mods_xml, normalize_citation_link,
    CitationLink,
};
pub use domain_logs::{import_access_log, import_conllu, import_hl7_v2};
pub use domain_text::{import_bibtex, import_fasta, import_ris};
pub use editions_ldif::{import_jcamp_dx, import_ldif, import_qif};
pub use edtf::{edtf_year_span, is_valid_edtf, normalize_edtf, parse_edtf, EdtfDate, EdtfPrecision};
pub use gedcom::{import_gedcom, validate_gedcom_integrity, GedcomIntegrityReport};
pub use geo_astro::{
    detect_swapped_lat_lon, format_decimal_to_dms, iso_utc_to_jd, jd_to_iso_utc, jd_to_mjd,
    mjd_to_jd, parse_dec_sexagesimal_to_deg, parse_dms_to_decimal, parse_ra_sexagesimal_to_deg,
    SwappedCoordCheck, MJD_EPOCH_OFFSET,
};
pub use geo_text_tools::{
    extract_dois, extract_emails, extract_hex_colors, extract_host, extract_urls,
    grid_to_geojson, haversine_km, is_valid_icd10, is_valid_loinc, is_valid_npi,
    parse_binomial_name, wkt_centroid, BinomialName,
};
pub use google_ngrams::{import_google_ngrams, parse_ngram_line, NgramRow};
pub use vocab_spell::{
    SpellDict, SpellHit, VocabIndex, VocabMatch, VocabTerm, MAX_DICT_WORDS, MAX_VOCAB_TERMS,
};
pub use vcard_hr::{
    detect_effective_date_overlaps, import_vcard, validate_org_chart, DateOverlapReport,
    OrgChartReport,
};
pub use identifiers::{
    is_valid_doi, is_valid_email_basic, is_valid_isbn, is_valid_isni, is_valid_issn,
    is_valid_lei, is_valid_ror, isbn10_to_isbn13, normalize_doi, normalize_e164_phone,
    normalize_isbn, normalize_isni, normalize_issn, normalize_lei, normalize_ror,
    parse_affiliation, ParsedAffiliation,
};
pub use pivot_diff::{
    cell_text_diff, compute_pivot, trim_all_cells, validate_facet_preset, DiffOp, PivotAgg,
    PivotTable, SavedFacetPreset, MAX_PRESET_KIND_BYTES, MAX_PRESET_NAME_BYTES,
    MAX_PRESET_PARAMS_BYTES,
};
pub use profiling::{
    detect_ambiguous_dates, detect_excel_corrupted_ids, detect_missing_sentinels,
    detect_mixed_units, format_profile, profile_column, profile_grid, ColumnProfile,
    DateAmbiguityReport, IdCorruptionReport, MixedUnitReport, SentinelReport, DEFAULT_TOP_N,
};

// Module re-exports (`MAX_JOIN_OUTPUT_ROWS` re-exported; split caps stay
// function-local consts).
pub use cast::{cast_column, CastParams, CastResult, CastTarget, OnCastError};
pub use dedup::{deduplicate, find_duplicates, DuplicateGroup, DuplicateParams, DuplicateResult};
pub use fill::{fill_empty, FillParams, FillResult, FillStrategy};
pub use join::{
    cross_grid_join, cross_lookup, CrossGridJoinParams, CrossLookupIndex, JoinType,
    MAX_CROSS_LOOKUP_MATCHES, MAX_JOIN_OUTPUT_ROWS,
};
pub use media_archive::{
    import_cdx, import_eac_cpf_xml, normalize_ia_identifier, normalize_imdb_id,
    normalize_musicbrainz_uuid, normalize_openalex_id,
};
pub use merge::{merge_columns, MergeColumnsParams};
pub use replace::{find_replace, ReplaceMode, ReplaceParams, ReplaceResult};
pub use scholar_ids::{
    is_valid_oci, is_valid_omid, is_valid_pmid, normalize_arxiv, normalize_pmid,
    reconstruct_openalex_abstract, MAX_ABSTRACT_POS,
};
pub use bool_search::{
    bool_query_to_json, eval_bool_expr, eval_bool_query, filter_grid_bool, parse_bool_query,
    BoolCmpOp, BoolExpr, BoolSearchResult, BoolStatePred, MAX_BOOL_DEPTH, MAX_BOOL_NODES,
    MAX_BOOL_QUERY_CHARS,
};
pub use search::{search_rows, filter_rows, SearchMode, MatchScope, SearchParams, SearchResult};
pub use split::{split_column, SplitColumnParams};
pub use tabular_formats::{import_arff, import_geojson, import_gff3, import_vcf};
pub use tei_xml::{
    import_tei_bibl, import_tei_correspondence, import_tei_headers, import_tei_persons,
    import_tei_speeches,
};
pub use unit_parse::{
    convert_measure, normalize_measure_to_si, parse_measure, ParsedMeasure, UnitCategory,
};
pub use bibliometrics_io::{
    flag_retracted_dois, normalize_bib_column_names, summarize_counter_grid, BibSchemaKind,
    CounterSummary, RetractionHit,
};
pub use ngram_formats::{
    import_gdelt_ngrams, import_ngram_counts, import_syntactic_ngrams, parse_gdelt_filename,
    split_syntactic_tokens,
};
pub use svg_charts::{
    render_scatterplot_svg, render_timeline_svg, ChartOpts, MAX_SCATTER_POINTS, MAX_TIMELINE_BARS,
};
pub use url_hash::{decode_view_hash, encode_view_hash, ViewPermalink, MAX_HASH_BYTES};
pub use bundle_manifest::{
    blake2b_256_bytes, blake2b_256_cid, blake2b_256_hex, build_manifest, chunk_artifact,
    manifest_from_json, manifest_to_json, verify_artifact, ArtifactKind, BundleManifest,
    ChunkRef, ManifestEntry, DEFAULT_CHUNK_SIZE, MANIFEST_SCHEMA_V1, MAX_MANIFEST_BYTES,
    MAX_MANIFEST_CHUNKS, MAX_MANIFEST_ENTRIES,
};
pub use stmt_envelope::{
    envelope_from_json, envelope_to_json, generate_signing_key, issuer_matches_pubkey,
    pubkey_hex_from_seed, sign_envelope, verify_envelope, ReviewScore, SignedStmtEnvelope,
    StmtBody, StmtPayload, StmtReconJudgment, ENVELOPE_SCHEMA_V1, MAX_ENVELOPE_BYTES,
    MAX_JUDGMENTS_PER_ENVELOPE, MAX_RECIPES_PER_ENVELOPE, MAX_REVIEWS_PER_ENVELOPE,
};
pub use db_schema::{
    convert_table_ddl_and_data, infer_col_type, infer_fk_candidates, render_create_table_ddl,
    render_table_insert_sql, summarize_table, validate_foreign_key, validate_primary_key,
    DbColSpec, DbColType, DbDialect, DbForeignKey, DbTableSummary, FkCandidate,
    FkValidationReport, PkValidationReport, MAX_BATCH_SIZE, MAX_KEY_SAMPLES,
};
pub use xml_tree::{
    expand_xml_tree, extract_xml_subtree_text, summarize_xml_tree, xml_node_children, XmlAttr,
    XmlChildrenPage, XmlNodeSummary, XmlOutline, XmlPathStat, XmlSiblingGroup, XmlTreeOptions,
    DEFAULT_MAX_CHILDREN_PER_NODE, DEFAULT_MAX_OUTLINE_DEPTH, DEFAULT_MAX_OUTLINE_NODES,
    DEFAULT_MAX_SAMPLE_CHARS,
};

mod imports_ops;
mod mcp;

use crate::ai::{chat_completion, ChatRequest};
use crate::auth::authenticate;
use crate::db_hub;
use crate::quotas::QuotaError;
use crate::state::{AppState, Project};
use crate::transport::fetch_text;
use refiners_core::db_schema;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use refiners_core::cluster::{
    cluster_column, cluster_column_knn, merge_cluster_edits, Cluster, Distance, Keyer,
};
use refiners_core::facet::{
    best_score_facet_with_buckets, blank_facet, boolean_facet, cell_type_facet, duplicates_facet,
    flag_facet, hidden_char_facet, judgment_facet, numeric_facet_with_buckets, star_facet,
    text_facet, text_length_facet, word_facet, DEFAULT_BUCKET_COUNT,
};
use refiners_core::bib_formats::{
    import_csl_json as core_import_csl_json, import_endnote_xml as core_import_endnote_xml,
    import_nbib as core_import_nbib,
};
use refiners_core::bibliometrics::{
    bradford_zones, build_coauthorship_edges, compute_citation_impact, export_edges_gexf,
    export_edges_graphml, lotka_distribution, zipf_terms, MAX_COAUTHORSHIP_EDGES,
    MAX_COAUTHORS_PER_ROW,
};
use refiners_core::bibliometrics_io::{
    flag_retracted_dois, normalize_bib_column_names, summarize_counter_grid, BibSchemaKind,
};
use refiners_core::canonical_cites::normalize_canonical_cite;
use refiners_core::citation_formats::{
    build_bib_coupling_edges, build_cocitation_edges, import_mods_xml as core_import_mods_xml,
    normalize_citation_link,
};
use refiners_core::domain_logs::{import_access_log, import_conllu, import_hl7_v2};
use refiners_core::domain_text::{
    import_bibtex as core_import_bibtex, import_fasta as core_import_fasta,
    import_ris as core_import_ris,
};
use refiners_core::editions_ldif::{import_jcamp_dx, import_ldif, import_qif};
use refiners_core::edtf::{edtf_year_span, is_valid_edtf, normalize_edtf, parse_edtf};
use refiners_core::filename_refine::{
    preview_filename_column_with_dates, DateEmbedPosition, DateFormat, DateSource, ExtensionAction,
    FilenameCase, FilenameOptions,
};
use refiners_core::gedcom::{import_gedcom as core_import_gedcom, validate_gedcom_integrity};
use refiners_core::geo_astro::{
    detect_swapped_lat_lon, format_decimal_to_dms, iso_utc_to_jd, jd_to_iso_utc, jd_to_mjd,
    mjd_to_jd, parse_dec_sexagesimal_to_deg, parse_dms_to_decimal, parse_ra_sexagesimal_to_deg,
    SwappedCoordCheck,
};
use refiners_core::geo_text_tools::{
    extract_dois, extract_emails, extract_hex_colors, extract_host, extract_urls,
    grid_to_geojson, haversine_km, is_valid_icd10, is_valid_loinc, is_valid_npi,
    parse_binomial_name, wkt_centroid,
};
use refiners_core::google_ngrams::import_google_ngrams;
use refiners_core::grel::{
    preview_column_with_options, transform_column_with_cross, OnError, TransformOptions,
};
use refiners_core::identifiers::{
    is_valid_email_basic, isbn10_to_isbn13, normalize_doi, normalize_e164_phone, normalize_isbn,
    normalize_isni, normalize_issn, normalize_lei, normalize_ror, parse_affiliation,
};
use refiners_core::importer::{
    import_pc_axis as core_import_pc_axis, import_wikitext as core_import_wikitext, MarcEncoding,
};
use refiners_core::join::{CrossLookupIndex, CrossLookupRegistry, MAX_CROSS_LOOKUP_MATCHES};
use refiners_core::media_archive::{
    import_cdx as core_import_cdx, import_eac_cpf_xml as core_import_eac_cpf_xml,
    normalize_ia_identifier, normalize_imdb_id, normalize_musicbrainz_uuid, normalize_openalex_id,
};
use refiners_core::ngram_formats::{
    import_gdelt_ngrams, import_ngram_counts, import_syntactic_ngrams, parse_gdelt_filename,
};
use refiners_core::orcid::{import_orcid_json, import_orcid_xml, OrcidSection};
use refiners_core::pivot_diff::{cell_text_diff, compute_pivot, trim_all_cells, DiffOp, PivotAgg};
use refiners_core::profiling::{profile_column as core_profile_column, DEFAULT_TOP_N};
use refiners_core::replace::{find_replace as core_find_replace, ReplaceMode, ReplaceParams};
use refiners_core::scholar_ids::{
    is_valid_oci, is_valid_omid, normalize_arxiv, normalize_pmid, reconstruct_openalex_abstract,
};
use refiners_core::svg_charts::{
    render_scatterplot_svg, render_timeline_svg, ChartOpts, MAX_SCATTER_POINTS, MAX_TIMELINE_BARS,
};
use refiners_core::url_hash::{decode_view_hash, encode_view_hash, ViewPermalink, MAX_HASH_BYTES};
use refiners_core::sort::{sorted_grid_row_indices, SortDirection, SortKey};
#[cfg(feature = "duckdb-native")]
use refiners_core::sparql::{sparql_to_sql, MAX_SPARQL_QUERY_BYTES, RDF_TRIPLES_TABLE};
use refiners_core::tabular_formats::{import_arff, import_geojson, import_gff3, import_vcf};
use refiners_core::tei_xml::{
    import_tei_bibl, import_tei_correspondence, import_tei_headers, import_tei_persons,
    import_tei_speeches,
};
use refiners_core::transforms::JoinMultiValuedParams;
use refiners_core::unit_parse::{
    convert_measure, normalize_measure_to_si, parse_measure, UnitCategory,
};
use refiners_core::vcard_hr::{
    detect_effective_date_overlaps, import_vcard as core_import_vcard, validate_org_chart,
};
use refiners_core::vocab_spell::{SpellDict, VocabIndex};
use refiners_core::xml_tree::{
    expand_xml_tree, extract_xml_subtree_text, summarize_xml_tree, xml_node_children,
    XmlTreeOptions, DEFAULT_MAX_CHILDREN_PER_NODE, DEFAULT_MAX_OUTLINE_DEPTH,
    DEFAULT_MAX_OUTLINE_NODES, DEFAULT_MAX_SAMPLE_CHARS,
};
use refiners_core::{
    import_csv_bytes, json_to_value, parse_project_history_json, protect_grid_with_mapping,
    value_to_json, CsvOptions, DatePrecision as CoreDatePrecision, History, Operation,
    ProtectionAction as CoreProtectionAction, ProtectionPolicy, RdfExportOptions, RdfSyntax,
    ReconServerError, ReconService, Row, SmallGroupSuppression as CoreSmallGroupSuppression,
    SplitMode, SplitMultiValuedParams, TransposeColumnsParams, TransposeCombinedParams,
    TransposeRowsParams, DEFAULT_MAX_RESPONSE_BYTES, MAX_RECON_EXTENSION_IDS,
    MAX_RECON_QUERIES_PER_BATCH, MAX_RECON_SUGGESTIONS,
};
use refiners_export::archive_exporter::history_to_json;
use refiners_export::{
    export_csv, export_facets_csv, export_facets_json, export_json, export_marc_alephseq,
    export_marc_iso2709, export_marc_unimarc, export_markdown, export_ods, export_project_archive,
    export_quarto, export_scatterplot_svg, export_sql, export_template_with_cap, export_xlsx,
    NATIVE_MAX_OUTPUT_BYTES,
    try_export_html, CsvExportOptions, MarcExportOptions, OdsExportOptions, QuartoExportOptions,
    ScatterplotSvgOptions, SqlExportOptions, TemplateExportOptions, XlsxExportOptions,
    MAX_EXPORT_OUTPUT_BYTES,
};
use refiners_web::projects::validate_project_name;
use refiners_web::{grid_from_dto, grid_to_dto, GridDto};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::time::Duration;

pub const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    fn bad_request(message: impl fmt::Display) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message.to_string())
    }

    #[cfg(feature = "duckdb-native")]
    fn forbidden(message: impl fmt::Display) -> Self {
        Self::new(StatusCode::FORBIDDEN, message.to_string())
    }

    fn not_found(message: impl fmt::Display) -> Self {
        Self::new(StatusCode::NOT_FOUND, message.to_string())
    }

    fn conflict(message: impl fmt::Display) -> Self {
        Self::new(StatusCode::CONFLICT, message.to_string())
    }

    fn internal(message: impl fmt::Display) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

pub fn router(state: AppState) -> Router {
    let auth = state.auth.clone();
    let app = Router::new()
        .route("/mcp", post(mcp::handle_mcp))
        .route("/api/health", get(health))
        .route("/api/projects", get(list_projects).post(create_project))
        .route(
            "/api/projects/{name}/grid",
            get(get_grid).put(put_grid).delete(delete_project),
        )
        .route("/api/projects/{name}/rows", get(get_rows).post(query_rows))
        .route("/api/projects/{name}/import/orcid", post(import_orcid))
        .route("/api/projects/{name}/import/parquet", post(import_parquet))
        .route("/api/projects/{name}/import/duckdb", post(import_duckdb))
        .route("/api/projects/{name}/import/pc-axis", post(import_pc_axis_route))
        .route(
            "/api/projects/{name}/import/wikitext",
            post(import_wikitext_route),
        )
        .route("/api/projects/{name}/import/bibtex", post(import_bibtex_route))
        .route("/api/projects/{name}/import/ris", post(import_ris_route))
        .route("/api/projects/{name}/import/fasta", post(import_fasta_route))
        .route(
            "/api/projects/{name}/import/csl-json",
            post(import_csl_json_route),
        )
        .route(
            "/api/projects/{name}/import/endnote-xml",
            post(import_endnote_xml_route),
        )
        .route("/api/projects/{name}/import/nbib", post(import_nbib_route))
        .route("/api/projects/{name}/import/gedcom", post(import_gedcom_route))
        .route("/api/projects/{name}/import/vcard", post(import_vcard_route))
        .route(
            "/api/projects/{name}/validate/gedcom",
            post(validate_gedcom_route),
        )
        .route(
            "/api/projects/{name}/validate/org-chart",
            post(validate_org_chart_route),
        )
        .route(
            "/api/projects/{name}/validate/effective-dates",
            post(validate_effective_dates_route),
        )
        .route(
            "/api/projects/{name}/refine/filenames",
            post(refine_filenames_route),
        )
        .route(
            "/api/projects/{name}/bibliometrics/impact",
            post(bib_impact_rt),
        )
        .route(
            "/api/projects/{name}/bibliometrics/distributions",
            post(bib_dist_rt),
        )
        .route(
            "/api/projects/{name}/bibliometrics/coauthorship",
            post(bib_coauth_rt),
        )
        .route(
            "/api/projects/{name}/validate/identifiers",
            post(val_ids_rt),
        )
        .route("/api/projects/{name}/convert/geo-astro", post(conv_geo_rt))
        .route(
            "/api/projects/{name}/import/mods-xml",
            post(import_mods_xml_rt),
        )
        .route(
            "/api/projects/{name}/bibliometrics/citation-links",
            post(bib_cite_links_rt),
        )
        .route(
            "/api/projects/{name}/bibliometrics/citation-graph",
            post(bib_cite_graph_rt),
        )
        .route(
            "/api/projects/{name}/normalize/canonical-cites",
            post(norm_cites_rt),
        )
        .route(
            "/api/projects/{name}/import/eac-cpf",
            post(import_eac_cpf_rt),
        )
        .route("/api/projects/{name}/import/cdx", post(import_cdx_rt))
        .route(
            "/api/projects/{name}/normalize/media-ids",
            post(norm_media_ids_rt),
        )
        .route("/api/projects/{name}/pivot", post(pivot_rt))
        .route("/api/projects/{name}/diff", post(diff_rt))
        .route("/api/projects/{name}/trim-all", post(trim_all_rt))
        .route("/api/projects/{name}/vocab/spell", post(vocab_spell_rt))
        .route("/api/projects/{name}/vocab/match", post(vocab_match_rt))
        .route("/api/projects/{name}/geo/tools", post(geo_tools_rt))
        .route(
            "/api/projects/{name}/export/geojson",
            post(export_geojson_rt),
        )
        .route(
            "/api/projects/{name}/import/tei-headers",
            post(import_tei_headers_rt),
        )
        .route(
            "/api/projects/{name}/import/tei-persons",
            post(import_tei_persons_rt),
        )
        .route(
            "/api/projects/{name}/import/tei-correspondence",
            post(import_tei_corresp_rt),
        )
        .route(
            "/api/projects/{name}/import/tei-bibl",
            post(import_tei_bibl_rt),
        )
        .route(
            "/api/projects/{name}/import/tei-speeches",
            post(import_tei_speeches_rt),
        )
        .route("/api/projects/{name}/import/arff", post(import_arff_rt))
        .route(
            "/api/projects/{name}/import/geojson",
            post(import_geojson_rt),
        )
        .route("/api/projects/{name}/import/vcf", post(import_vcf_rt))
        .route("/api/projects/{name}/import/gff3", post(import_gff3_rt))
        .route("/api/projects/{name}/import/conllu", post(import_conllu_rt))
        .route(
            "/api/projects/{name}/import/access-log",
            post(import_access_log_rt),
        )
        .route("/api/projects/{name}/import/hl7-v2", post(import_hl7_v2_rt))
        .route("/api/projects/{name}/import/ldif", post(import_ldif_rt))
        .route("/api/projects/{name}/import/qif", post(import_qif_rt))
        .route(
            "/api/projects/{name}/import/jcamp-dx",
            post(import_jcamp_dx_rt),
        )
        .route("/api/projects/{name}/validate/edtf", post(val_edtf_rt))
        .route(
            "/api/projects/{name}/import/google-ngrams",
            post(import_ngrams_rt),
        )
        .route("/api/projects/{name}/convert/units", post(conv_units_rt))
        .route(
            "/api/projects/{name}/validate/scholar-ids",
            post(val_scholar_ids_rt),
        )
        .route(
            "/api/projects/{name}/normalize/openalex-abstract",
            post(oa_abstract_rt),
        )
        .route(
            "/api/projects/{name}/import/syntactic-ngrams",
            post(import_syntactic_ngrams_rt),
        )
        .route(
            "/api/projects/{name}/import/gdelt-ngrams",
            post(import_gdelt_ngrams_rt),
        )
        .route(
            "/api/projects/{name}/import/ngram-counts",
            post(import_ngram_counts_rt),
        )
        .route(
            "/api/projects/{name}/bibliometrics/retractions",
            post(bib_retractions_rt),
        )
        .route(
            "/api/projects/{name}/bibliometrics/counter-summary",
            post(bib_counter_summary_rt),
        )
        .route(
            "/api/projects/{name}/bibliometrics/normalize-headers",
            post(bib_normalize_headers_rt),
        )
        .route(
            "/api/projects/{name}/charts/timeline",
            post(chart_timeline_rt),
        )
        .route(
            "/api/projects/{name}/charts/scatterplot",
            post(chart_scatterplot_rt),
        )
        .route("/api/permalinks", post(permalinks_rt))
        .route("/api/xml/outline", post(xml_outline_route))
        .route("/api/xml/children", post(xml_children_route))
        .route("/api/xml/subtree", post(xml_subtree_route))
        .route("/api/projects/{name}/preview", post(preview_transform))
        .route("/api/projects/{name}/replace", post(replace_rt))
        .route(
            "/api/projects/{name}/transform/cross",
            post(xform_cross_rt),
        )
        .route("/api/projects/{name}/profile", post(profile_column_route))
        .route("/api/projects/{name}/recon", get(get_project_recon))
        .route("/api/projects/{name}/cross-lookup", post(cross_lookup_route))
        .route("/api/projects/{name}/sparql", post(sparql_query))
        .route("/api/projects/{name}/facets", post(compute_facet))
        .route("/api/projects/{name}/cluster", post(compute_clusters))
        .route("/api/projects/{name}/cluster/merge", post(merge_clusters))
        .route("/api/projects/{name}/operations", post(apply_operations))
        .route("/api/projects/{name}/ops", post(apply_op))
        .route("/api/projects/{name}/mode", post(imports_ops::set_mode))
        .route("/api/projects/{name}/export", post(export_project))
        .route(
            "/api/projects/{name}/export/scatterplot.svg",
            post(export_scatterplot_svg_route),
        )
        .route("/api/projects/{name}/history", get(get_history))
        .route("/api/projects/{name}/history/revert", post(revert_history))
        .route("/api/projects/{name}/status", get(project_status))
        .route("/api/projects/{name}/checkpoints", post(create_checkpoint))
        .route("/api/projects/{name}/undo", post(undo))
        .route("/api/projects/{name}/redo", post(redo))
        .route("/api/projects/{name}/duckdb/query", post(duckdb_query))
        .route("/api/projects/{name}/protect", post(protect_project))
        .route(
            "/api/projects/{name}/protection/pseudonymize",
            post(pseudonymize_values),
        )
        .route("/api/db/backends", get(db_backends_rt))
        .route("/api/db/tables", post(db_tables_rt))
        .route("/api/db/read", post(db_read_rt))
        .route("/api/db/write", post(db_write_rt))
        .route("/api/db/keys", post(db_keys_rt))
        .route("/api/db/convert", post(db_convert_rt))
        .route("/api/db/schema/validate", post(db_schema_val_rt))
        .route("/api/db/schema/infer-fk", post(db_infer_fk_rt))
        .route("/api/fetch", post(fetch_url))
        .route("/api/ai/chat", post(ai_chat))
        .route("/api/recon/services/{id}", put(register_recon))
        .route("/recon/{service}", get(recon_manifest).post(reconcile))
        .route("/recon/{service}/suggest/entity", get(recon_suggest))
        .route("/recon/{service}/extend", post(recon_extend));
    #[cfg(feature = "differential-snapshots")]
    let app = app.route(
        "/api/projects/{name}/snapshots",
        get(list_snaps_rt).post(manage_snap_rt),
    );
    let ui_dir = state.ui_dir.clone();
    let csv_import = Router::new()
        .route("/api/projects/{name}/import/csv", post(import_csv))
        .merge(imports_ops::import_routes())
        .layer(DefaultBodyLimit::max(
            refiners_core::importer::MAX_IMPORT_BYTES,
        ));
    let api_router = app
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .merge(csv_import)
        .layer(axum::middleware::from_fn_with_state(auth, authenticate))
        .with_state(state);
    if let Some(dir) = ui_dir {
        let dir = std::sync::Arc::new(dir);
        api_router.fallback(move |uri: axum::http::Uri, method: axum::http::Method| {
            let dir = dir.clone();
            async move { serve_ui_asset(&dir, &method, uri.path()).await }
        })
    } else {
        api_router
    }
}

const UI_CSP: &str = concat!(
    "default-src 'self'; ",
    "script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval' blob:; ",
    "style-src 'self' 'unsafe-inline'; ",
    "img-src 'self' data: blob:; ",
    "worker-src 'self' blob:; ",
    "connect-src 'self' blob: https: http:; ",
    "object-src 'none'; ",
    "base-uri 'self'; ",
    "frame-ancestors 'none'",
);

fn ui_content_type(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn with_ui_headers(mut res: Response) -> Response {
    let headers = res.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::X_FRAME_OPTIONS,
        axum::http::HeaderValue::from_static("DENY"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        axum::http::HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        axum::http::HeaderValue::from_static(UI_CSP),
    );
    res
}

async fn serve_ui_asset(
    root: &std::path::Path,
    method: &axum::http::Method,
    raw_path: &str,
) -> Response {
    if *method != axum::http::Method::GET && *method != axum::http::Method::HEAD {
        return with_ui_headers(StatusCode::METHOD_NOT_ALLOWED.into_response());
    }
    if raw_path == "/api"
        || raw_path.starts_with("/api/")
        || raw_path == "/mcp"
        || raw_path == "/recon"
        || raw_path.starts_with("/recon/")
    {
        return with_ui_headers(StatusCode::NOT_FOUND.into_response());
    }
    let rel = raw_path.trim_start_matches('/');
    if rel.contains('\\') || rel.contains('\0') {
        return with_ui_headers(StatusCode::BAD_REQUEST.into_response());
    }
    let rel = if rel.is_empty() { "index.html" } else { rel };
    let mut candidate = root.to_path_buf();
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return with_ui_headers(StatusCode::BAD_REQUEST.into_response());
        }
        candidate.push(seg);
    }
    let canonical = match std::fs::canonicalize(&candidate) {
        Ok(p) if p.starts_with(root) && p.is_file() => p,
        _ => return with_ui_headers(StatusCode::NOT_FOUND.into_response()),
    };
    let ct = ui_content_type(&canonical);
    let body = if *method == axum::http::Method::HEAD {
        Vec::new()
    } else {
        match tokio::fs::read(&canonical).await {
            Ok(bytes) => bytes,
            Err(_) => return with_ui_headers(StatusCode::NOT_FOUND.into_response()),
        }
    };
    with_ui_headers(([(header::CONTENT_TYPE, ct)], body).into_response())
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "status": "ok",
        "duckdb": if cfg!(feature = "duckdb-native") { "2.0.1" } else { "disabled" },
        "ai": state.ai.status(),
        "active_tasks": state.quotas.active_tasks(),
        "persistent_storage": state.storage.is_persistent(),
        "loopback_only": true,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateProject {
    name: String,
    grid: GridDto,
}

async fn list_projects(State(state): State<AppState>) -> Json<Value> {
    let inner = state.inner.read().await;
    let projects = inner
        .projects
        .iter()
        .map(|(name, project)| {
            json!({
                "name": name,
                "rows": project.grid.len(),
                "columns": project.grid.column_model().len(),
            })
        })
        .collect::<Vec<_>>();
    Json(json!(projects))
}

async fn create_project(
    State(state): State<AppState>,
    Json(input): Json<CreateProject>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&input.name)?;
    let grid = grid_from_dto(&input.grid).map_err(ApiError::bad_request)?;
    let mut inner = state.inner.write().await;
    if inner.projects.contains_key(&name) {
        return Err(ApiError::conflict(format!(
            "project {name:?} already exists"
        )));
    }
    let project = Project {
        grid,
        history: History::new(),
        protection_mapping: None,
    };
    state
        .save_project(&name, &project)
        .await
        .map_err(ApiError::internal)?;
    inner.projects.insert(name.clone(), project);
    Ok((StatusCode::CREATED, Json(json!({ "name": name }))))
}

async fn get_grid(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<GridDto>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    Ok(Json(grid_to_dto(&project.grid)))
}

async fn put_grid(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(dto): Json<GridDto>,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let grid = grid_from_dto(&dto).map_err(ApiError::bad_request)?;
    let project = Project {
        grid,
        history: History::new(),
        protection_mapping: None,
    };
    let mut inner = state.inner.write().await;
    state
        .save_project(&name, &project)
        .await
        .map_err(ApiError::internal)?;
    inner.projects.insert(name.clone(), project);
    Ok(Json(json!({ "name": name, "history_reset": true })))
}

async fn delete_project(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<StatusCode> {
    let name = norm_proj(&name)?;
    let mut inner = state.inner.write().await;
    if !inner.projects.contains_key(&name) {
        return Err(ApiError::not_found(format!(
            "project {name:?} does not exist"
        )));
    }
    state
        .delete_project(&name)
        .await
        .map_err(ApiError::internal)?;
    inner.projects.remove(&name);
    Ok(StatusCode::NO_CONTENT)
}

async fn import_csv(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    let grid = import_csv_bytes(&body, &CsvOptions::default()).map_err(ApiError::bad_request)?;
    let mut inner = state.inner.write().await;
    if inner.projects.contains_key(&name) {
        return Err(ApiError::conflict(format!(
            "project {name:?} already exists"
        )));
    }
    let rows = grid.len();
    let columns = grid.column_model().len();
    let project = Project {
        grid,
        history: History::new(),
        protection_mapping: None,
    };
    state
        .save_project(&name, &project)
        .await
        .map_err(ApiError::internal)?;
    inner.projects.insert(name.clone(), project);
    Ok((
        StatusCode::CREATED,
        Json(json!({ "name": name, "rows": rows, "columns": columns })),
    ))
}

/// Validates that an operation's captured prior state belongs to the
/// current grid. Applying and reverting on a scratch clone must restore
/// that grid exactly; otherwise undo after Apply could restore values
/// captured from a different source project.
fn validate_operation_base_state(
    operation: &refiners_core::Operation,
    grid: &refiners_core::Grid,
) -> Result<(), String> {
    let mut scratch = grid.clone();
    operation
        .apply(&mut scratch)
        .map_err(|error| format!("operation does not apply to the current grid: {error}"))?;
    operation
        .revert(&mut scratch)
        .map_err(|error| format!("operation cannot be reverted on the current grid: {error}"))?;
    if scratch != *grid {
        return Err("operation's captured prior state does not match the current grid".to_string());
    }
    Ok(())
}

async fn apply_operations(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: String,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let mut inner = state.inner.write().await;
    let project = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let log = parse_project_history_json(&body, &project.grid).map_err(ApiError::bad_request)?;
    let previous = project.clone();
    for operation in log.past {
        if let Err(error) = validate_operation_base_state(&operation, &project.grid) {
            *project = previous.clone();
            return Err(ApiError::bad_request(format!(
                "operation base-state check failed; no changes kept: {error}"
            )));
        }
        if let Err(error) = project.history.execute(operation, &mut project.grid) {
            *project = previous.clone();
            return Err(ApiError::bad_request(error));
        }
    }
    if let Err(error) = state.save_project(&name, project).await {
        *project = previous;
        return Err(ApiError::internal(error));
    }
    Ok(Json(history_to_json(&project.history)))
}

async fn get_history(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    Ok(Json(history_to_json(&project.history)))
}

async fn project_status(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let (rows, columns, past, future) = {
        let inner = state.inner.read().await;
        let project = inner
            .projects
            .get(&name)
            .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
        (
            project.grid.len(),
            project.grid.column_model().len(),
            project.history.past().len(),
            project.history.future().len(),
        )
    };
    let storage = state
        .storage_status(&name)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({
        "name": name,
        "rows": rows,
        "columns": columns,
        "undo_operations": past,
        "redo_operations": future,
        "active_tasks": state.quotas.active_tasks(),
        "persistent": storage.persistent,
        "engine_version": storage.engine_version,
        "file_bytes": storage.file_bytes,
        "modified_unix_ms": storage.modified_unix_ms,
    })))
}

async fn create_checkpoint(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = norm_proj(&name)?;
    let project = {
        let inner = state.inner.read().await;
        inner
            .projects
            .get(&name)
            .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?
            .clone()
    };
    state
        .save_project(&name, &project)
        .await
        .map_err(ApiError::internal)?;
    let storage = state
        .storage_status(&name)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({
        "name": name,
        "checkpoint": if storage.persistent { "saved" } else { "memory_only" },
        "persistent": storage.persistent,
        "engine_version": storage.engine_version,
        "file_bytes": storage.file_bytes,
        "modified_unix_ms": storage.modified_unix_ms,
    })))
}

async fn undo(State(state): State<AppState>, Path(name): Path<String>) -> ApiResult<Json<Value>> {
    change_history(state, name, true).await
}

async fn redo(State(state): State<AppState>, Path(name): Path<String>) -> ApiResult<Json<Value>> {
    change_history(state, name, false).await
}

#[derive(Deserialize)]
struct RevertRequest {
    past_len: usize,
}

async fn revert_history(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<RevertRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    revert_history_impl(state, name, input.past_len).await
}

async fn revert_history_impl(
    state: AppState,
    name: String,
    target_past_len: usize,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let mut inner = state.inner.write().await;
    let project = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let total = project
        .history
        .past()
        .len()
        .saturating_add(project.history.future().len());
    if target_past_len > total {
        return Err(ApiError::bad_request(format!(
            "past_len {target_past_len} exceeds total history length {total}"
        )));
    }
    let previous = project.clone();
    let mut steps = 0usize;
    while project.history.past().len() > target_past_len {
        if !project.history.undo(&mut project.grid) {
            *project = previous;
            return Err(ApiError::internal("failed to undo history entry"));
        }
        steps += 1;
    }
    while project.history.past().len() < target_past_len {
        if !project.history.redo(&mut project.grid) {
            *project = previous;
            return Err(ApiError::internal("failed to redo history entry"));
        }
        steps += 1;
    }
    if steps > 0 {
        if let Err(error) = state.save_project(&name, project).await {
            *project = previous;
            return Err(ApiError::internal(error));
        }
    }
    Ok(Json(json!({
        "changed": steps > 0,
        "steps": steps,
        "past_len": project.history.past().len(),
        "history": history_to_json(&project.history),
    })))
}

// ----- Offline ORCID & Parquet import routes -----

#[derive(Deserialize)]
struct OrcidImportQuery {
    #[serde(default = "default_orcid_format")]
    format: String,
    #[serde(default = "default_orcid_kind")]
    kind: String,
    #[serde(default = "default_orcid_section")]
    section: String,
}

fn default_orcid_format() -> String {
    "xml".to_string()
}

fn default_orcid_kind() -> String {
    "record".to_string()
}

fn default_orcid_section() -> String {
    "works".to_string()
}

fn parse_orcid_section(section: &str) -> ApiResult<OrcidSection> {
    match section.to_ascii_lowercase().as_str() {
        "works" => Ok(OrcidSection::Works),
        "fundings" => Ok(OrcidSection::Fundings),
        "affiliations" => Ok(OrcidSection::Affiliations),
        "peer_reviews" | "peer-reviews" => Ok(OrcidSection::PeerReviews),
        "research_resources" | "research-resources" => Ok(OrcidSection::ResearchResources),
        "research_resource_items" | "research-resource-items" => {
            Ok(OrcidSection::ResearchResourceItems)
        }
        "research_resource_hosts" | "research-resource-hosts" => {
            Ok(OrcidSection::ResearchResourceHosts)
        }
        "contributors" => Ok(OrcidSection::Contributors),
        "external_ids" | "external-ids" => Ok(OrcidSection::ExternalIds),
        "person" => Ok(OrcidSection::Person),
        "person_items" | "person-items" => Ok(OrcidSection::PersonItems),
        "history" => Ok(OrcidSection::History),
        "search_results" | "search-results" => Ok(OrcidSection::SearchResults),
        "errors" => Ok(OrcidSection::Errors),
        other => Err(ApiError::bad_request(format!(
            "unknown ORCID section {other:?}"
        ))),
    }
}

async fn ins_imp_proj(
    state: AppState,
    name: String,
    grid: refiners_core::Grid,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let mut inner = state.inner.write().await;
    if inner.projects.contains_key(&name) {
        return Err(ApiError::conflict(format!(
            "project {name:?} already exists"
        )));
    }
    let rows = grid.len();
    let columns = grid.column_model().len();
    let project = Project {
        grid,
        history: History::new(),
        protection_mapping: None,
    };
    state
        .save_project(&name, &project)
        .await
        .map_err(ApiError::internal)?;
    inner.projects.insert(name.clone(), project);
    Ok((
        StatusCode::CREATED,
        Json(json!({ "name": name, "rows": rows, "columns": columns })),
    ))
}

async fn import_pc_axis_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    if body.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let text = std::str::from_utf8(&body)
        .map_err(|error| ApiError::bad_request(format!("PC-Axis input is not valid UTF-8: {error}")))?;
    import_pc_axis_impl(state, name, text).await
}

async fn import_pc_axis_impl(
    state: AppState,
    name: String,
    text: &str,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let grid = core_import_pc_axis(text).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_wikitext_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    if body.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let text = std::str::from_utf8(&body).map_err(|error| {
        ApiError::bad_request(format!("Wikitext input is not valid UTF-8: {error}"))
    })?;
    import_wikitext_impl(state, name, text).await
}

async fn import_wikitext_impl(
    state: AppState,
    name: String,
    text: &str,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let grid = core_import_wikitext(text).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

fn read_utf8_imp_body<'a>(body: &'a Bytes, label: &str) -> ApiResult<&'a str> {
    if body.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    std::str::from_utf8(body)
        .map_err(|error| ApiError::bad_request(format!("{label} input is not valid UTF-8: {error}")))
}

async fn import_bibtex_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let text = read_utf8_imp_body(&body, "BibTeX")?;
    import_bibtex_impl(state, name, text).await
}

async fn import_bibtex_impl(
    state: AppState,
    name: String,
    text: &str,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let grid = core_import_bibtex(text).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_ris_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let text = read_utf8_imp_body(&body, "RIS")?;
    import_ris_impl(state, name, text).await
}

async fn import_ris_impl(
    state: AppState,
    name: String,
    text: &str,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let grid = core_import_ris(text).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_fasta_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let text = read_utf8_imp_body(&body, "FASTA")?;
    import_fasta_impl(state, name, text).await
}

async fn import_fasta_impl(
    state: AppState,
    name: String,
    text: &str,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let grid = core_import_fasta(text).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_csl_json_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let text = read_utf8_imp_body(&body, "CSL-JSON")?;
    import_csl_json_impl(state, name, text).await
}

async fn import_csl_json_impl(
    state: AppState,
    name: String,
    text: &str,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let grid = core_import_csl_json(text).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_endnote_xml_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let text = read_utf8_imp_body(&body, "EndNote XML")?;
    import_endnote_xml_impl(state, name, text).await
}

async fn import_endnote_xml_impl(
    state: AppState,
    name: String,
    text: &str,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let grid = core_import_endnote_xml(text).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_nbib_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let text = read_utf8_imp_body(&body, "NBIB")?;
    import_nbib_impl(state, name, text).await
}

async fn import_nbib_impl(
    state: AppState,
    name: String,
    text: &str,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let grid = core_import_nbib(text).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_gedcom_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let text = read_utf8_imp_body(&body, "GEDCOM")?;
    import_gedcom_impl(state, name, text).await
}

async fn import_gedcom_impl(
    state: AppState,
    name: String,
    text: &str,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let grid = core_import_gedcom(text).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_vcard_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let text = read_utf8_imp_body(&body, "vCard")?;
    import_vcard_impl(state, name, text).await
}

async fn import_vcard_impl(
    state: AppState,
    name: String,
    text: &str,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let grid = core_import_vcard(text).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

// ----- Read-only GEDCOM / HR validators -----

async fn validate_gedcom_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    validate_gedcom_impl(state, name).await
}

async fn validate_gedcom_impl(state: AppState, name: String) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    Ok(Json(validate_gedcom_integrity(&project.grid).to_json()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrgChartRequest {
    id_column: usize,
    manager_column: usize,
}

async fn validate_org_chart_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<OrgChartRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    validate_org_chart_impl(state, name, input).await
}

async fn validate_org_chart_impl(
    state: AppState,
    name: String,
    input: OrgChartRequest,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let report = validate_org_chart(&project.grid, input.id_column, input.manager_column)
        .map_err(ApiError::bad_request)?;
    Ok(Json(report.to_json()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EffectiveDatesRequest {
    entity_column: usize,
    start_column: usize,
    end_column: usize,
}

async fn validate_effective_dates_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<EffectiveDatesRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    validate_effective_dates_impl(state, name, input).await
}

async fn validate_effective_dates_impl(
    state: AppState,
    name: String,
    input: EffectiveDatesRequest,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let report = detect_effective_date_overlaps(
        &project.grid,
        input.entity_column,
        input.start_column,
        input.end_column,
    )
    .map_err(ApiError::bad_request)?;
    Ok(Json(report.to_json()))
}

// ----- Non-mutating batch filename refiner -----

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum FilenameCaseParam {
    Preserve,
    Lower,
    Upper,
    Title,
    Camel,
    Snake,
    Kebab,
}

impl FilenameCaseParam {
    fn into_core(self) -> FilenameCase {
        match self {
            Self::Preserve => FilenameCase::Preserve,
            Self::Lower => FilenameCase::Lower,
            Self::Upper => FilenameCase::Upper,
            Self::Title => FilenameCase::Title,
            Self::Camel => FilenameCase::Camel,
            Self::Snake => FilenameCase::Snake,
            Self::Kebab => FilenameCase::Kebab,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ExtensionActionParam {
    Keep,
    Remove,
    Add(String),
    Replace(String),
    Ensure(String),
}

impl ExtensionActionParam {
    fn into_core(self) -> ExtensionAction {
        match self {
            Self::Keep => ExtensionAction::Keep,
            Self::Remove => ExtensionAction::Remove,
            Self::Add(e) => ExtensionAction::Add(e),
            Self::Replace(e) => ExtensionAction::Replace(e),
            Self::Ensure(e) => ExtensionAction::Ensure(e),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum DateEmbedPositionParam {
    None,
    Prefix,
    Suffix,
}

impl DateEmbedPositionParam {
    fn into_core(self) -> DateEmbedPosition {
        match self {
            Self::None => DateEmbedPosition::None,
            Self::Prefix => DateEmbedPosition::Prefix,
            Self::Suffix => DateEmbedPosition::Suffix,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum DateSourceParam {
    Created,
    Modified,
}

impl DateSourceParam {
    fn into_core(self) -> DateSource {
        match self {
            Self::Created => DateSource::Created,
            Self::Modified => DateSource::Modified,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum DateFormatParam {
    IsoDate,
    CompactDate,
    YearMonth,
    Year,
    IsoDateTimeSafe,
}

impl DateFormatParam {
    fn into_core(self) -> DateFormat {
        match self {
            Self::IsoDate => DateFormat::IsoDate,
            Self::CompactDate => DateFormat::CompactDate,
            Self::YearMonth => DateFormat::YearMonth,
            Self::Year => DateFormat::Year,
            Self::IsoDateTimeSafe => DateFormat::IsoDateTimeSafe,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefineFilenamesRequest {
    column: usize,
    created_column: Option<usize>,
    modified_column: Option<usize>,
    join_delimiter: Option<String>,
    case: Option<FilenameCaseParam>,
    prefix: Option<String>,
    suffix: Option<String>,
    pattern: Option<String>,
    pad_numbers_to: Option<usize>,
    preserve_extension: Option<bool>,
    lowercase_extension: Option<bool>,
    extension_action: Option<ExtensionActionParam>,
    date_position: Option<DateEmbedPositionParam>,
    date_source: Option<DateSourceParam>,
    date_format: Option<DateFormatParam>,
    sanitize_cross_platform: Option<bool>,
    max_length: Option<usize>,
    dedupe_collisions: Option<bool>,
    case_insensitive_collisions: Option<bool>,
    include_shell_script: Option<bool>,
}

async fn refine_filenames_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<RefineFilenamesRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    refine_filenames_impl(state, name, input).await
}

async fn refine_filenames_impl(
    state: AppState,
    name: String,
    input: RefineFilenamesRequest,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;

    let mut opts = FilenameOptions::default();
    if let Some(d) = input.join_delimiter {
        opts.join_delimiter = d;
    }
    if let Some(c) = input.case {
        opts.case = c.into_core();
    }
    if let Some(p) = input.prefix {
        opts.prefix = p;
    }
    if let Some(s) = input.suffix {
        opts.suffix = s;
    }
    if let Some(pat) = input.pattern {
        opts.pattern = Some(pat);
    }
    if let Some(pad) = input.pad_numbers_to {
        opts.pad_numbers_to = Some(pad);
    }
    if let Some(pe) = input.preserve_extension {
        opts.preserve_extension = pe;
    }
    if let Some(le) = input.lowercase_extension {
        opts.lowercase_extension = le;
    }
    if let Some(ea) = input.extension_action {
        opts.extension_action = ea.into_core();
    }
    if let Some(dp) = input.date_position {
        opts.date_position = dp.into_core();
    }
    if let Some(ds) = input.date_source {
        opts.date_source = ds.into_core();
    }
    if let Some(df) = input.date_format {
        opts.date_format = df.into_core();
    }
    if let Some(san) = input.sanitize_cross_platform {
        opts.sanitize_cross_platform = san;
    }
    if let Some(ml) = input.max_length {
        opts.max_length = Some(ml);
    }
    if let Some(dc) = input.dedupe_collisions {
        opts.dedupe_collisions = dc;
    }
    if let Some(ci) = input.case_insensitive_collisions {
        opts.case_insensitive_collisions = ci;
    }

    let report = preview_filename_column_with_dates(
        &project.grid,
        input.column,
        input.created_column,
        input.modified_column,
        &opts,
    )
    .map_err(ApiError::bad_request)?;
    let mut out = report.to_json();
    if input.include_shell_script.unwrap_or(false) {
        out["shell_script"] = Value::String(report.to_shell_script());
    }
    Ok(Json(out))
}

// ----- Offline bibliometrics, identifier validation, and geo/astro routes -----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BibImpactReq {
    column: usize,
}

async fn bib_impact_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<BibImpactReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    bib_impact_impl(state, name, input).await
}

async fn bib_impact_impl(
    state: AppState,
    name: String,
    input: BibImpactReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let width = project.grid.column_model().len();
    if input.column >= width {
        return Err(ApiError::bad_request(format!(
            "column {} out of bounds (len {width})",
            input.column
        )));
    }
    let mut cites = Vec::new();
    let mut skipped = 0usize;
    for row in project.grid.rows() {
        let Some(cell) = row.get(input.column) else {
            skipped += 1;
            continue;
        };
        match cell.value() {
            refiners_core::CellValue::Number(n)
                if n.is_finite() && *n >= 0.0 && n.fract() == 0.0 =>
            {
                cites.push(*n as u64);
            }
            refiners_core::CellValue::String(s) => match s.trim().parse::<u64>() {
                Ok(v) => cites.push(v),
                Err(_) => skipped += 1,
            },
            _ => skipped += 1,
        }
    }
    let mut out = compute_citation_impact(&cites).to_json();
    out["column"] = json!(input.column);
    out["skipped"] = json!(skipped);
    Ok(Json(out))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum BibDistKind {
    Bradford,
    Lotka,
    Zipf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BibDistReq {
    column: usize,
    kind: BibDistKind,
    top_n: Option<usize>,
}

async fn bib_dist_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<BibDistReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    bib_dist_impl(state, name, input).await
}

async fn bib_dist_impl(
    state: AppState,
    name: String,
    input: BibDistReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let width = project.grid.column_model().len();
    if input.column >= width {
        return Err(ApiError::bad_request(format!(
            "column {} out of bounds (len {width})",
            input.column
        )));
    }
    let texts: Vec<&str> = project
        .grid
        .rows()
        .iter()
        .filter_map(|r| match r.get(input.column).map(|c| c.value()) {
            Some(refiners_core::CellValue::String(s)) => {
                let t = s.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t)
                }
            }
            _ => None,
        })
        .collect();
    let top_n = input.top_n.unwrap_or(20).clamp(1, 500);
    let body = match input.kind {
        BibDistKind::Bradford => json!({
            "kind": "bradford",
            "result": bradford_zones(&texts).to_json(),
        }),
        BibDistKind::Lotka => {
            let pairs: Vec<Value> = lotka_distribution(&texts)
                .into_iter()
                .map(|(articles, authors)| json!({ "articles": articles, "authors": authors }))
                .collect();
            json!({ "kind": "lotka", "result": pairs })
        }
        BibDistKind::Zipf => {
            let terms: Vec<Value> = zipf_terms(&texts, top_n)
                .into_iter()
                .map(|(term, count)| json!({ "term": term, "count": count }))
                .collect();
            json!({ "kind": "zipf", "top_n": top_n, "result": terms })
        }
    };
    Ok(Json(body))
}

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum CoauthFmt {
    #[default]
    Json,
    Graphml,
    Gexf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BibCoauthReq {
    author_column: usize,
    doi_column: Option<usize>,
    delimiter: Option<String>,
    max_authors_per_row: Option<usize>,
    max_edges: Option<usize>,
    format: Option<CoauthFmt>,
}

async fn bib_coauth_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<BibCoauthReq>,
) -> ApiResult<Response> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let delim = input.delimiter.as_deref().unwrap_or(";");
    let max_a = input.max_authors_per_row.unwrap_or(MAX_COAUTHORS_PER_ROW);
    let max_e = input.max_edges.unwrap_or(MAX_COAUTHORSHIP_EDGES);
    let graph = build_coauthorship_edges(
        &project.grid,
        input.author_column,
        input.doi_column,
        delim,
        max_a,
        max_e,
    )
    .map_err(ApiError::bad_request)?;
    match input.format.unwrap_or_default() {
        CoauthFmt::Json => Ok(Json(graph.to_json()).into_response()),
        CoauthFmt::Graphml | CoauthFmt::Gexf => {
            let xml = match input.format.unwrap_or_default() {
                CoauthFmt::Graphml => export_edges_graphml(&graph.edges),
                _ => export_edges_gexf(&graph.edges),
            };
            if xml.len() > MAX_EXPORT_OUTPUT_BYTES {
                return Err(ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    format!("network XML exceeds {MAX_EXPORT_OUTPUT_BYTES} bytes"),
                ));
            }
            Ok((
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                xml.into_bytes(),
            )
                .into_response())
        }
    }
}

async fn bib_coauth_summary_impl(
    state: AppState,
    name: String,
    input: BibCoauthReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let delim = input.delimiter.as_deref().unwrap_or(";");
    let max_a = input.max_authors_per_row.unwrap_or(MAX_COAUTHORS_PER_ROW);
    let max_e = input.max_edges.unwrap_or(MAX_COAUTHORSHIP_EDGES);
    let graph = build_coauthorship_edges(
        &project.grid,
        input.author_column,
        input.doi_column,
        delim,
        max_a,
        max_e,
    )
    .map_err(ApiError::bad_request)?;
    let mut out = graph.to_json();
    if matches!(input.format, Some(CoauthFmt::Graphml | CoauthFmt::Gexf)) {
        out["http_export"] = json!(format!("/api/projects/{name}/bibliometrics/coauthorship"));
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum IdKind {
    Doi,
    Isbn,
    Isbn10ToIsbn13,
    Issn,
    Isni,
    Ror,
    Lei,
    Email,
    E164Phone,
    Affiliation,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ValIdsReq {
    column: usize,
    kind: IdKind,
    offset: Option<usize>,
    limit: Option<usize>,
}

async fn val_ids_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<ValIdsReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    val_ids_impl(state, name, input).await
}

async fn val_ids_impl(
    state: AppState,
    name: String,
    input: ValIdsReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let width = project.grid.column_model().len();
    if input.column >= width {
        return Err(ApiError::bad_request(format!(
            "column {} out of bounds (len {width})",
            input.column
        )));
    }
    let rows = project.grid.rows();
    let total_rows = rows.len();
    let offset = input.offset.unwrap_or(0);
    let limit = input
        .limit
        .unwrap_or(DEFAULT_ROWS_PAGE_LIMIT)
        .clamp(1, MAX_ROWS_PAGE_LIMIT);
    let start = offset.min(total_rows);
    let end = start.saturating_add(limit).min(total_rows);

    let mut valid_count = 0usize;
    let mut invalid_count = 0usize;
    let mut blank_count = 0usize;
    let mut results = Vec::with_capacity(end.saturating_sub(start));

    for (row_idx, row) in rows.iter().enumerate() {
        let raw_opt = match row.get(input.column).map(|c| c.value()) {
            None | Some(refiners_core::CellValue::Null) => None,
            Some(refiners_core::CellValue::String(s)) => {
                if s.trim().is_empty() {
                    None
                } else {
                    Some(s.clone())
                }
            }
            Some(other) => Some(other.to_string()),
        };
        let Some(raw) = raw_opt else {
            blank_count += 1;
            if row_idx >= start && row_idx < end {
                results.push(json!({ "row": row_idx, "status": "blank" }));
            }
            continue;
        };
        let (is_ok, payload) = match input.kind {
            IdKind::Doi => match normalize_doi(&raw) {
                Some(n) => (true, Value::String(n)),
                None => (false, Value::Null),
            },
            IdKind::Isbn => match normalize_isbn(&raw) {
                Some(n) => (true, Value::String(n)),
                None => (false, Value::Null),
            },
            IdKind::Isbn10ToIsbn13 => match isbn10_to_isbn13(&raw) {
                Some(n) => (true, Value::String(n)),
                None => (false, Value::Null),
            },
            IdKind::Issn => match normalize_issn(&raw) {
                Some(n) => (true, Value::String(n)),
                None => (false, Value::Null),
            },
            IdKind::Isni => match normalize_isni(&raw) {
                Some(n) => (true, Value::String(n)),
                None => (false, Value::Null),
            },
            IdKind::Ror => match normalize_ror(&raw) {
                Some(n) => (true, Value::String(n)),
                None => (false, Value::Null),
            },
            IdKind::Lei => match normalize_lei(&raw) {
                Some(n) => (true, Value::String(n)),
                None => (false, Value::Null),
            },
            IdKind::Email => {
                let ok = is_valid_email_basic(&raw);
                (ok, if ok { Value::String(raw.clone()) } else { Value::Null })
            }
            IdKind::E164Phone => match normalize_e164_phone(&raw) {
                Some(n) => (true, Value::String(n)),
                None => (false, Value::Null),
            },
            IdKind::Affiliation => {
                let p = parse_affiliation(&raw);
                (
                    true,
                    json!({
                        "department": p.department,
                        "institution": p.institution,
                        "city": p.city,
                        "postcode": p.postcode,
                        "country": p.country,
                        "raw": p.raw,
                    }),
                )
            }
        };
        if is_ok {
            valid_count += 1;
        } else {
            invalid_count += 1;
        }
        if row_idx >= start && row_idx < end {
            results.push(json!({
                "row": row_idx,
                "valid": is_ok,
                "value": raw,
                "normalized": payload,
            }));
        }
    }

    Ok(Json(json!({
        "column": input.column,
        "total_rows": total_rows,
        "valid_count": valid_count,
        "invalid_count": invalid_count,
        "blank_count": blank_count,
        "offset": offset,
        "limit": limit,
        "results": results,
    })))
}

// ----- Wave P: MODS XML, citation links/graphs, and canonical cites -----

const MAX_ALIAS_ENTRIES: usize = 2_000;
const MAX_ALIAS_BYTES: usize = 128;

fn err_col_oob(label: &str, col: usize, len: usize) -> ApiError {
    ApiError::bad_request(format!("{label} {col} out of bounds (len {len})"))
}

fn err_proj_missing(name: &str) -> ApiError {
    ApiError::not_found(format!("project {name:?} does not exist"))
}

async fn import_mods_xml_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let text = read_utf8_imp_body(&body, "MODS XML")?;
    import_mods_xml_impl(state, name, text).await
}

async fn import_mods_xml_impl(
    state: AppState,
    name: String,
    text: &str,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let grid = core_import_mods_xml(text).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CiteLinksReq {
    citing_col: usize,
    cited_col: usize,
    timespan_col: Option<usize>,
    offset: Option<usize>,
    limit: Option<usize>,
}

async fn bib_cite_links_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<CiteLinksReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    bib_cite_links_impl(state, name, input).await
}

async fn bib_cite_links_impl(
    state: AppState,
    name: String,
    input: CiteLinksReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let width = project.grid.column_model().len();
    if input.citing_col >= width {
        return Err(err_col_oob("citing_col", input.citing_col, width));
    }
    if input.cited_col >= width {
        return Err(err_col_oob("cited_col", input.cited_col, width));
    }
    if let Some(tc) = input.timespan_col {
        if tc >= width {
            return Err(err_col_oob("timespan_col", tc, width));
        }
    }

    let rows = project.grid.rows();
    let total_rows = rows.len();
    let offset = input.offset.unwrap_or(0);
    let limit = input
        .limit
        .unwrap_or(DEFAULT_ROWS_PAGE_LIMIT)
        .clamp(1, MAX_ROWS_PAGE_LIMIT);
    let start = offset.min(total_rows);
    let end = start.saturating_add(limit).min(total_rows);

    let mut valid_count = 0usize;
    let mut self_citation_count = 0usize;
    let mut invalid_count = 0usize;
    let mut blank_count = 0usize;
    let mut results = Vec::with_capacity(end.saturating_sub(start));

    let text_at = |r: &Row, col: usize| -> Option<String> {
        match r.get(col).map(|c| c.value()) {
            None | Some(refiners_core::CellValue::Null) => None,
            Some(refiners_core::CellValue::String(s)) => {
                let t = s.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                }
            }
            Some(other) => Some(other.to_string()),
        }
    };

    for (row_idx, row) in rows.iter().enumerate() {
        let (Some(citing), Some(cited)) = (
            text_at(row, input.citing_col),
            text_at(row, input.cited_col),
        ) else {
            blank_count += 1;
            if row_idx >= start && row_idx < end {
                results.push(json!({ "row": row_idx, "status": "blank" }));
            }
            continue;
        };
        let ts = input.timespan_col.and_then(|tc| text_at(row, tc));
        match normalize_citation_link(&citing, &cited, ts.as_deref()) {
            Some(link) => {
                valid_count += 1;
                if link.self_citation {
                    self_citation_count += 1;
                }
                if row_idx >= start && row_idx < end {
                    results.push(json!({
                        "row": row_idx,
                        "valid": true,
                        "citing": link.citing,
                        "cited": link.cited,
                        "timespan": link.timespan,
                        "self_citation": link.self_citation,
                    }));
                }
            }
            None => {
                invalid_count += 1;
                if row_idx >= start && row_idx < end {
                    results.push(json!({
                        "row": row_idx,
                        "valid": false,
                        "citing": citing,
                        "cited": cited,
                    }));
                }
            }
        }
    }

    Ok(Json(json!({
        "total_rows": total_rows,
        "valid_count": valid_count,
        "self_citation_count": self_citation_count,
        "invalid_count": invalid_count,
        "blank_count": blank_count,
        "offset": offset,
        "limit": limit,
        "results": results,
    })))
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum CiteGraphKind {
    Cocitation,
    BibCoupling,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CiteGraphReq {
    citing_col: usize,
    cited_col: usize,
    kind: CiteGraphKind,
    max_degree: Option<usize>,
    max_edges: Option<usize>,
    format: Option<CoauthFmt>,
}

fn build_cite_graph_edges(
    grid: &refiners_core::Grid,
    input: &CiteGraphReq,
) -> ApiResult<(Vec<refiners_core::bibliometrics::NetworkEdge>, usize)> {
    let width = grid.column_model().len();
    if input.citing_col >= width {
        return Err(err_col_oob("citing_col", input.citing_col, width));
    }
    if input.cited_col >= width {
        return Err(err_col_oob("cited_col", input.cited_col, width));
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut skipped = 0usize;
    for row in grid.rows() {
        let get_str = |col: usize| match row.get(col).map(|c| c.value()) {
            Some(refiners_core::CellValue::String(s)) => {
                let t = s.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                }
            }
            Some(refiners_core::CellValue::Null) | None => None,
            Some(other) => Some(other.to_string()),
        };
        let (Some(a), Some(b)) = (get_str(input.citing_col), get_str(input.cited_col)) else {
            skipped += 1;
            continue;
        };
        pairs.push((a, b));
    }
    let max_deg = input.max_degree.unwrap_or(MAX_COAUTHORS_PER_ROW);
    let max_edges = input.max_edges.unwrap_or(MAX_COAUTHORSHIP_EDGES);
    let edges = match input.kind {
        CiteGraphKind::Cocitation => build_cocitation_edges(&pairs, max_deg, max_edges),
        CiteGraphKind::BibCoupling => build_bib_coupling_edges(&pairs, max_deg, max_edges),
    };
    Ok((edges, skipped))
}

async fn bib_cite_graph_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<CiteGraphReq>,
) -> ApiResult<Response> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let (edges, skipped) = build_cite_graph_edges(&project.grid, &input)?;
    let fmt = input.format.unwrap_or_default();
    match fmt {
        CoauthFmt::Json => {
            let edge_json: Vec<Value> = edges
                .iter()
                .map(|e| json!({ "source": e.source, "target": e.target, "weight": e.weight }))
                .collect();
            Ok(Json(json!({
                "edge_count": edges.len(),
                "skipped_rows": skipped,
                "edges": edge_json,
            }))
            .into_response())
        }
        CoauthFmt::Graphml | CoauthFmt::Gexf => {
            let xml = match fmt {
                CoauthFmt::Graphml => export_edges_graphml(&edges),
                _ => export_edges_gexf(&edges),
            };
            if xml.len() > MAX_EXPORT_OUTPUT_BYTES {
                return Err(ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    format!("network XML exceeds {MAX_EXPORT_OUTPUT_BYTES} bytes"),
                ));
            }
            Ok((
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                xml.into_bytes(),
            )
                .into_response())
        }
    }
}

async fn bib_cite_graph_sum_impl(
    state: AppState,
    name: String,
    input: CiteGraphReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let (edges, skipped) = build_cite_graph_edges(&project.grid, &input)?;
    let edge_json: Vec<Value> = edges
        .iter()
        .map(|e| json!({ "source": e.source, "target": e.target, "weight": e.weight }))
        .collect();
    let mut out = json!({
        "edge_count": edges.len(),
        "skipped_rows": skipped,
        "edges": edge_json,
    });
    if matches!(input.format, Some(CoauthFmt::Graphml | CoauthFmt::Gexf)) {
        out["http_export"] = json!(format!("/api/projects/{name}/bibliometrics/citation-graph"));
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NormCitesReq {
    column: usize,
    custom_aliases: Option<HashMap<String, String>>,
    offset: Option<usize>,
    limit: Option<usize>,
}

async fn norm_cites_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<NormCitesReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    norm_cites_impl(state, name, input).await
}

async fn norm_cites_impl(
    state: AppState,
    name: String,
    input: NormCitesReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    if let Some(aliases) = &input.custom_aliases {
        if aliases.len() > MAX_ALIAS_ENTRIES {
            return Err(ApiError::bad_request(format!(
                "custom_aliases exceeds {MAX_ALIAS_ENTRIES} entries (got {})",
                aliases.len()
            )));
        }
        for (k, v) in aliases {
            if k.len() > MAX_ALIAS_BYTES || v.len() > MAX_ALIAS_BYTES {
                return Err(ApiError::bad_request(format!(
                    "custom_aliases key/value exceeds {MAX_ALIAS_BYTES} bytes"
                )));
            }
        }
    }

    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let width = project.grid.column_model().len();
    if input.column >= width {
        return Err(err_col_oob("column", input.column, width));
    }

    let rows = project.grid.rows();
    let total_rows = rows.len();
    let offset = input.offset.unwrap_or(0);
    let limit = input
        .limit
        .unwrap_or(DEFAULT_ROWS_PAGE_LIMIT)
        .clamp(1, MAX_ROWS_PAGE_LIMIT);
    let start = offset.min(total_rows);
    let end = start.saturating_add(limit).min(total_rows);

    let mut matched_count = 0usize;
    let mut unmatched_count = 0usize;
    let mut blank_count = 0usize;
    let mut results = Vec::with_capacity(end.saturating_sub(start));
    let alias_ref = input.custom_aliases.as_ref();

    for (row_idx, row) in rows.iter().enumerate() {
        let raw_opt = match row.get(input.column).map(|c| c.value()) {
            None | Some(refiners_core::CellValue::Null) => None,
            Some(refiners_core::CellValue::String(s)) => {
                if s.trim().is_empty() {
                    None
                } else {
                    Some(s.clone())
                }
            }
            Some(other) => Some(other.to_string()),
        };
        let Some(raw) = raw_opt else {
            blank_count += 1;
            if row_idx >= start && row_idx < end {
                results.push(json!({ "row": row_idx, "status": "blank" }));
            }
            continue;
        };
        match normalize_canonical_cite(&raw, alias_ref) {
            Some(cite) => {
                matched_count += 1;
                if row_idx >= start && row_idx < end {
                    results.push(json!({
                        "row": row_idx,
                        "matched": true,
                        "value": raw,
                        "tradition": cite.tradition.as_str(),
                        "work_key": cite.work_key,
                        "locus": cite.locus,
                        "osis": cite.osis,
                        "usfm": cite.usfm,
                        "cts_urn": cite.cts_urn,
                        "canonical": cite.canonical,
                    }));
                }
            }
            None => {
                unmatched_count += 1;
                if row_idx >= start && row_idx < end {
                    results.push(json!({
                        "row": row_idx,
                        "matched": false,
                        "value": raw,
                    }));
                }
            }
        }
    }

    Ok(Json(json!({
        "column": input.column,
        "total_rows": total_rows,
        "matched_count": matched_count,
        "unmatched_count": unmatched_count,
        "blank_count": blank_count,
        "offset": offset,
        "limit": limit,
        "results": results,
    })))
}

// ----- Wave Q: EAC-CPF, CDX imports, and media/archive IDs -----

async fn import_eac_cpf_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let text = read_utf8_imp_body(&body, "EAC-CPF XML")?;
    import_eac_cpf_impl(state, name, text).await
}

async fn import_eac_cpf_impl(
    state: AppState,
    name: String,
    text: &str,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let grid = core_import_eac_cpf_xml(text).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_cdx_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let text = read_utf8_imp_body(&body, "CDX")?;
    import_cdx_impl(state, name, text).await
}

async fn import_cdx_impl(
    state: AppState,
    name: String,
    text: &str,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let grid = core_import_cdx(text).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum MediaIdKind {
    Openalex,
    Imdb,
    Musicbrainz,
    Ia,
}

impl MediaIdKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Openalex => "openalex",
            Self::Imdb => "imdb",
            Self::Musicbrainz => "musicbrainz",
            Self::Ia => "ia",
        }
    }

    fn normalize(self, raw: &str) -> Option<String> {
        match self {
            Self::Openalex => normalize_openalex_id(raw),
            Self::Imdb => normalize_imdb_id(raw),
            Self::Musicbrainz => normalize_musicbrainz_uuid(raw),
            Self::Ia => normalize_ia_identifier(raw),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MediaIdsReq {
    column: usize,
    kind: MediaIdKind,
    offset: Option<usize>,
    limit: Option<usize>,
}

async fn norm_media_ids_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<MediaIdsReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    norm_media_ids_impl(state, name, input).await
}

async fn norm_media_ids_impl(
    state: AppState,
    name: String,
    input: MediaIdsReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let width = project.grid.column_model().len();
    if input.column >= width {
        return Err(err_col_oob("column", input.column, width));
    }

    let rows = project.grid.rows();
    let total_rows = rows.len();
    let offset = input.offset.unwrap_or(0);
    let limit = input
        .limit
        .unwrap_or(DEFAULT_ROWS_PAGE_LIMIT)
        .clamp(1, MAX_ROWS_PAGE_LIMIT);
    let start = offset.min(total_rows);
    let end = start.saturating_add(limit).min(total_rows);

    let mut valid_count = 0usize;
    let mut invalid_count = 0usize;
    let mut blank_count = 0usize;
    let mut results = Vec::with_capacity(end.saturating_sub(start));

    for (row_idx, row) in rows.iter().enumerate() {
        let raw_opt = match row.get(input.column).map(|c| c.value()) {
            None | Some(refiners_core::CellValue::Null) => None,
            Some(refiners_core::CellValue::String(s)) => {
                if s.trim().is_empty() {
                    None
                } else {
                    Some(s.clone())
                }
            }
            Some(other) => Some(other.to_string()),
        };
        let Some(raw) = raw_opt else {
            blank_count += 1;
            if row_idx >= start && row_idx < end {
                results.push(json!({ "row": row_idx, "status": "blank" }));
            }
            continue;
        };
        match input.kind.normalize(&raw) {
            Some(norm) => {
                valid_count += 1;
                if row_idx >= start && row_idx < end {
                    results.push(json!({
                        "row": row_idx,
                        "valid": true,
                        "value": raw,
                        "normalized": norm,
                    }));
                }
            }
            None => {
                invalid_count += 1;
                if row_idx >= start && row_idx < end {
                    results.push(json!({
                        "row": row_idx,
                        "valid": false,
                        "value": raw,
                    }));
                }
            }
        }
    }

    Ok(Json(json!({
        "column": input.column,
        "kind": input.kind.as_str(),
        "total_rows": total_rows,
        "valid_count": valid_count,
        "invalid_count": invalid_count,
        "blank_count": blank_count,
        "offset": offset,
        "limit": limit,
        "results": results,
    })))
}

// ----- Wave R: pivot, cell text diff, and transactional trim-all -----

const DEFAULT_PIVOT_MAX_ROWS: usize = 50;
const DEFAULT_PIVOT_MAX_COLS: usize = 50;
const MAX_PIVOT_ROWS: usize = 200;
const MAX_PIVOT_COLS: usize = 100;
const MAX_DIFF_TEXT_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PivotAggParam {
    Count,
    Sum,
    Mean,
    Min,
    Max,
}

impl PivotAggParam {
    fn into_core(self) -> PivotAgg {
        match self {
            Self::Count => PivotAgg::Count,
            Self::Sum => PivotAgg::Sum,
            Self::Mean => PivotAgg::Mean,
            Self::Min => PivotAgg::Min,
            Self::Max => PivotAgg::Max,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PivotReq {
    row_col: usize,
    pivot_col: usize,
    val_col: Option<usize>,
    agg: PivotAggParam,
    max_rows: Option<usize>,
    max_cols: Option<usize>,
}

async fn pivot_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<PivotReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    pivot_impl(state, name, input).await
}

async fn pivot_impl(
    state: AppState,
    name: String,
    input: PivotReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let max_rows = input
        .max_rows
        .unwrap_or(DEFAULT_PIVOT_MAX_ROWS)
        .clamp(1, MAX_PIVOT_ROWS);
    let max_cols = input
        .max_cols
        .unwrap_or(DEFAULT_PIVOT_MAX_COLS)
        .clamp(1, MAX_PIVOT_COLS);
    let table = compute_pivot(
        &project.grid,
        input.row_col,
        input.pivot_col,
        input.val_col,
        input.agg.into_core(),
        max_rows,
        max_cols,
    )
    .map_err(ApiError::bad_request)?;
    Ok(Json(table.to_json()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiffReq {
    left: String,
    right: String,
}

async fn diff_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<DiffReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let _ = norm_proj(&name)?;
    diff_impl(input)
}

fn diff_impl(input: DiffReq) -> ApiResult<Json<Value>> {
    if input.left.len() > MAX_DIFF_TEXT_BYTES || input.right.len() > MAX_DIFF_TEXT_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("diff text exceeds {MAX_DIFF_TEXT_BYTES} bytes per side"),
        ));
    }
    let ops = cell_text_diff(&input.left, &input.right);
    let op_json: Vec<Value> = ops
        .into_iter()
        .map(|op| match op {
            DiffOp::Eq(text) => json!({ "op": "eq", "text": text }),
            DiffOp::Del(text) => json!({ "op": "del", "text": text }),
            DiffOp::Ins(text) => json!({ "op": "ins", "text": text }),
        })
        .collect();
    let op_count = op_json.len();
    Ok(Json(json!({
        "op_count": op_count,
        "ops": op_json,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyObj {}

async fn trim_all_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    if !body.is_empty() {
        let _: EmptyObj = serde_json::from_slice(&body)
            .map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    }
    trim_all_impl(state, name).await
}

async fn trim_all_impl(state: AppState, name: String) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let mut inner = state.inner.write().await;
    let project = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let previous = project.clone();
    let changed_cells = trim_all_cells(&mut project.grid);
    if changed_cells > 0 {
        if let Err(error) = state.save_project(&name, project).await {
            *project = previous;
            return Err(ApiError::internal(error));
        }
    }
    Ok(Json(json!({
        "name": name,
        "changed_cells": changed_cells,
    })))
}

const MAX_SPELL_DICT_BYTES: usize = 2 * 1024 * 1024;
const MAX_VOCAB_BYTES: usize = 4 * 1024 * 1024;
const MAX_BATCH_QUERIES: usize = 500;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpellMember {
    text: String,
    count: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpellReq {
    dict_text: String,
    max_edit: Option<usize>,
    limit: Option<usize>,
    queries: Option<Vec<String>>,
    members: Option<Vec<SpellMember>>,
}

async fn vocab_spell_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<SpellReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let _ = norm_proj(&name)?;
    vocab_spell_impl(input)
}

fn vocab_spell_impl(input: SpellReq) -> ApiResult<Json<Value>> {
    if input.dict_text.len() > MAX_SPELL_DICT_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("dictionary exceeds {MAX_SPELL_DICT_BYTES} bytes"),
        ));
    }
    let queries = input.queries.unwrap_or_default();
    let members = input.members.unwrap_or_default();
    if queries.len() > MAX_BATCH_QUERIES || members.len() > MAX_BATCH_QUERIES {
        return Err(ApiError::bad_request(format!(
            "queries and members capped at {MAX_BATCH_QUERIES}"
        )));
    }
    let max_edit = input.max_edit.unwrap_or(2).clamp(1, 2);
    let limit = input.limit.unwrap_or(5).clamp(1, 20);
    let dict = SpellDict::from_text(&input.dict_text, max_edit);
    let suggestions: Vec<Value> = queries
        .iter()
        .map(|q| {
            let hits: Vec<Value> = dict
                .suggest(q, limit)
                .into_iter()
                .map(|h| json!({ "word": h.word, "dist": h.dist, "freq": h.freq }))
                .collect();
            json!({ "query": q, "hits": hits })
        })
        .collect();
    let member_refs: Vec<(&str, usize)> =
        members.iter().map(|m| (m.text.as_str(), m.count)).collect();
    let cluster_rep = if member_refs.is_empty() {
        None
    } else {
        dict.rank_cluster_rep(&member_refs).map(str::to_owned)
    };
    Ok(Json(json!({
        "dict_words": dict.len(),
        "max_edit": max_edit,
        "suggestions": suggestions,
        "cluster_rep": cluster_rep,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum VocabFmt {
    Tsv,
    SkosNtriples,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VocabMatchReq {
    vocab_text: String,
    format: VocabFmt,
    min_score: Option<f64>,
    limit: Option<usize>,
    queries: Vec<String>,
}

async fn vocab_match_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<VocabMatchReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let _ = norm_proj(&name)?;
    vocab_match_impl(input)
}

fn vocab_match_impl(input: VocabMatchReq) -> ApiResult<Json<Value>> {
    if input.vocab_text.len() > MAX_VOCAB_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("vocabulary exceeds {MAX_VOCAB_BYTES} bytes"),
        ));
    }
    if input.queries.len() > MAX_BATCH_QUERIES {
        return Err(ApiError::bad_request(format!(
            "queries capped at {MAX_BATCH_QUERIES}"
        )));
    }
    let min_score = input
        .min_score
        .filter(|s| s.is_finite())
        .unwrap_or(0.6)
        .clamp(0.0, 1.0);
    let limit = input.limit.unwrap_or(5).clamp(1, 20);
    let idx = match input.format {
        VocabFmt::Tsv => VocabIndex::from_tsv(&input.vocab_text),
        VocabFmt::SkosNtriples => VocabIndex::from_skos_ntriples(&input.vocab_text),
    };
    let matches: Vec<Value> = input
        .queries
        .iter()
        .map(|q| {
            let hits: Vec<Value> = idx
                .match_term(q, min_score, limit)
                .into_iter()
                .map(|m| {
                    json!({
                        "id": m.id,
                        "pref_label": m.pref_label,
                        "matched_label": m.matched_label,
                        "score": m.score,
                        "exact": m.exact,
                    })
                })
                .collect();
            json!({ "query": q, "hits": hits })
        })
        .collect();
    Ok(Json(json!({
        "term_count": idx.len(),
        "matches": matches,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum GeoToolOp {
    HaversineKm,
    WktCentroid,
    ExtractHost,
    ExtractHexColors,
    ExtractEmails,
    ExtractUrls,
    ExtractDois,
    ParseBinomialName,
    IsValidIcd10,
    IsValidLoinc,
    IsValidNpi,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GeoToolReq {
    column: usize,
    op: GeoToolOp,
    second_col: Option<usize>,
    lat2_col: Option<usize>,
    lon2_col: Option<usize>,
    offset: Option<usize>,
    limit: Option<usize>,
}

fn cell_as_f64(val: Option<&refiners_core::CellValue>) -> Option<f64> {
    match val {
        Some(refiners_core::CellValue::Number(n)) if n.is_finite() => Some(*n),
        Some(refiners_core::CellValue::String(s)) => {
            s.trim().parse::<f64>().ok().filter(|n| n.is_finite())
        }
        _ => None,
    }
}

async fn geo_tools_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<GeoToolReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    geo_tools_impl(state, name, input).await
}

async fn geo_tools_impl(
    state: AppState,
    name: String,
    input: GeoToolReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let grid = &project.grid;
    let width = grid.column_model().len();
    if input.column >= width {
        return Err(err_col_oob("column", input.column, width));
    }
    let hav_cols = if matches!(input.op, GeoToolOp::HaversineKm) {
        let lon1 = input
            .second_col
            .ok_or_else(|| ApiError::bad_request("haversine_km requires second_col (lon1)"))?;
        let lat2 = input
            .lat2_col
            .ok_or_else(|| ApiError::bad_request("haversine_km requires lat2_col"))?;
        let lon2 = input
            .lon2_col
            .ok_or_else(|| ApiError::bad_request("haversine_km requires lon2_col"))?;
        for (label, c) in [("second_col", lon1), ("lat2_col", lat2), ("lon2_col", lon2)] {
            if c >= width {
                return Err(err_col_oob(label, c, width));
            }
        }
        Some((lon1, lat2, lon2))
    } else {
        None
    };
    let offset = input.offset.unwrap_or(0);
    let limit = input.limit.unwrap_or(100).clamp(1, 1_000);
    let total = grid.len();
    let end = offset.saturating_add(limit).min(total);
    let mut results = Vec::with_capacity(end.saturating_sub(offset));
    for (row_idx, row) in grid.rows().iter().enumerate().take(end).skip(offset) {
        let raw_val = row.get(input.column).map(|c| c.value());
        let owned;
        let text: &str = match raw_val {
            Some(refiners_core::CellValue::String(s)) => s.as_str(),
            Some(refiners_core::CellValue::Null) | None => "",
            Some(other) => {
                owned = other.to_string();
                owned.as_str()
            }
        };
        let out = match input.op {
            GeoToolOp::HaversineKm => {
                let (lon1_c, lat2_c, lon2_c) = hav_cols.expect("checked");
                match (
                    cell_as_f64(raw_val),
                    cell_as_f64(row.get(lon1_c).map(|c| c.value())),
                    cell_as_f64(row.get(lat2_c).map(|c| c.value())),
                    cell_as_f64(row.get(lon2_c).map(|c| c.value())),
                ) {
                    (Some(a), Some(b), Some(c), Some(d)) => json!(haversine_km(a, b, c, d)),
                    _ => Value::Null,
                }
            }
            GeoToolOp::WktCentroid => match wkt_centroid(text) {
                Some((lon, lat)) => json!({ "lon": lon, "lat": lat }),
                None => Value::Null,
            },
            GeoToolOp::ExtractHost => json!(extract_host(text)),
            GeoToolOp::ExtractHexColors => json!(extract_hex_colors(text)),
            GeoToolOp::ExtractEmails => json!(extract_emails(text)),
            GeoToolOp::ExtractUrls => json!(extract_urls(text)),
            GeoToolOp::ExtractDois => json!(extract_dois(text)),
            GeoToolOp::ParseBinomialName => match parse_binomial_name(text) {
                Some(b) => json!({
                    "genus": b.genus,
                    "species": b.species,
                    "rank": b.rank,
                    "infraspecific": b.infraspecific,
                    "canonical": b.canonical,
                    "authorship": b.authorship,
                }),
                None => Value::Null,
            },
            GeoToolOp::IsValidIcd10 => json!(is_valid_icd10(text)),
            GeoToolOp::IsValidLoinc => json!(is_valid_loinc(text)),
            GeoToolOp::IsValidNpi => json!(is_valid_npi(text)),
        };
        results.push(json!({ "row": row_idx, "value": out }));
    }
    Ok(Json(json!({
        "name": name,
        "total_rows": total,
        "offset": offset,
        "results": results,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GeoJsonReq {
    lat_col: usize,
    lon_col: usize,
    prop_cols: Option<Vec<usize>>,
}

async fn export_geojson_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<GeoJsonReq>,
) -> ApiResult<Response> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let (_, body) = export_geojson_bytes(state, name.clone(), input).await?;
    let mut resp = (StatusCode::OK, body).into_response();
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/geo+json; charset=utf-8"),
    );
    if let Ok(disp) = header::HeaderValue::from_str(&format!(
        "attachment; filename=\"{}.geojson\"",
        norm_proj(&name)?
    )) {
        headers.insert(header::CONTENT_DISPOSITION, disp);
    }
    Ok(resp)
}

async fn export_geojson_bytes(
    state: AppState,
    name: String,
    input: GeoJsonReq,
) -> ApiResult<(String, Vec<u8>)> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let props = input.prop_cols.unwrap_or_default();
    let text = grid_to_geojson(&project.grid, input.lat_col, input.lon_col, &props)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let bytes = text.into_bytes();
    if bytes.len() > MAX_EXPORT_OUTPUT_BYTES {
        return Err(ApiError::bad_request(format!(
            "export exceeds the {MAX_EXPORT_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok((name, bytes))
}

// ----- Wave U: Wave S & Wave T importers + EDTF validator -----

async fn import_text_impl(
    state: AppState,
    name: String,
    text: &str,
    parser: fn(&str) -> Result<refiners_core::Grid, refiners_core::RefineError>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let grid = parser(text).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_text_rt(
    state: AppState,
    name: String,
    body: &Bytes,
    label: &str,
    parser: fn(&str) -> Result<refiners_core::Grid, refiners_core::RefineError>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let text = read_utf8_imp_body(body, label)?;
    import_text_impl(state, name, text, parser).await
}

async fn import_tei_headers_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "TEI headers", import_tei_headers).await
}
async fn import_tei_persons_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "TEI persons", import_tei_persons).await
}
async fn import_tei_corresp_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "TEI correspondence", import_tei_correspondence).await
}
async fn import_tei_bibl_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "TEI bibl", import_tei_bibl).await
}
async fn import_tei_speeches_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "TEI speeches", import_tei_speeches).await
}
async fn import_arff_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "ARFF", import_arff).await
}
async fn import_geojson_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "GeoJSON", import_geojson).await
}
async fn import_vcf_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "VCF", import_vcf).await
}
async fn import_gff3_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "GFF3", import_gff3).await
}
async fn import_conllu_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "CoNLL-U", import_conllu).await
}
async fn import_access_log_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "access log", import_access_log).await
}
async fn import_hl7_v2_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "HL7 v2", import_hl7_v2).await
}
async fn import_ldif_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "LDIF", import_ldif).await
}
async fn import_qif_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "QIF", import_qif).await
}
async fn import_jcamp_dx_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "JCAMP-DX", import_jcamp_dx).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EdtfValReq {
    column: usize,
    offset: Option<usize>,
    limit: Option<usize>,
}

async fn val_edtf_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<EdtfValReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    val_edtf_impl(state, name, input).await
}

async fn val_edtf_impl(
    state: AppState,
    name: String,
    input: EdtfValReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let width = project.grid.column_model().len();
    if input.column >= width {
        return Err(err_col_oob("column", input.column, width));
    }

    let rows = project.grid.rows();
    let total_rows = rows.len();
    let offset = input.offset.unwrap_or(0);
    let limit = input
        .limit
        .unwrap_or(DEFAULT_ROWS_PAGE_LIMIT)
        .clamp(1, MAX_ROWS_PAGE_LIMIT);
    let start = offset.min(total_rows);
    let end = start.saturating_add(limit).min(total_rows);

    let mut valid_count = 0usize;
    let mut invalid_count = 0usize;
    let mut blank_count = 0usize;
    let mut results = Vec::with_capacity(end.saturating_sub(start));

    for (row_idx, row) in rows.iter().enumerate() {
        let raw_opt = match row.get(input.column).map(|c| c.value()) {
            None | Some(refiners_core::CellValue::Null) => None,
            Some(refiners_core::CellValue::String(s)) => {
                if s.trim().is_empty() {
                    None
                } else {
                    Some(s.clone())
                }
            }
            Some(other) => Some(other.to_string()),
        };
        let Some(raw) = raw_opt else {
            blank_count += 1;
            if row_idx >= start && row_idx < end {
                results.push(json!({ "row": row_idx, "status": "blank" }));
            }
            continue;
        };
        let valid = is_valid_edtf(&raw);
        if valid {
            valid_count += 1;
            if row_idx >= start && row_idx < end {
                let parsed = parse_edtf(&raw);
                let norm = normalize_edtf(&raw);
                let span = edtf_year_span(&raw).map(|(lo, hi)| json!([lo, hi]));
                results.push(json!({
                    "row": row_idx,
                    "valid": true,
                    "value": raw,
                    "normalized": norm,
                    "year_span": span,
                    "parsed": parsed.map(|d| d.to_json()),
                }));
            }
        } else {
            invalid_count += 1;
            if row_idx >= start && row_idx < end {
                results.push(json!({
                    "row": row_idx,
                    "valid": false,
                    "value": raw,
                }));
            }
        }
    }

    Ok(Json(json!({
        "column": input.column,
        "total_rows": total_rows,
        "valid_count": valid_count,
        "invalid_count": invalid_count,
        "blank_count": blank_count,
        "offset": offset,
        "limit": limit,
        "results": results,
    })))
}

// ----- Wave V: Google Ngrams import & unit parser/converter -----

async fn import_ngrams_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "Google Ngrams", import_google_ngrams).await
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum UnitConvMode {
    Parse,
    ToSi,
    Convert,
}

impl UnitConvMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Parse => "parse",
            Self::ToSi => "to_si",
            Self::Convert => "convert",
        }
    }
}

fn unit_cat_str(cat: UnitCategory) -> &'static str {
    match cat {
        UnitCategory::Length => "length",
        UnitCategory::Mass => "mass",
        UnitCategory::Temp => "temp",
        UnitCategory::Volume => "volume",
        UnitCategory::Area => "area",
        UnitCategory::Speed => "speed",
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConvertUnitsReq {
    column: usize,
    mode: UnitConvMode,
    target_unit: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
}

async fn conv_units_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<ConvertUnitsReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    conv_units_impl(state, name, input).await
}

async fn conv_units_impl(
    state: AppState,
    name: String,
    input: ConvertUnitsReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let target = match input.mode {
        UnitConvMode::Convert => {
            let t = input
                .target_unit
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ApiError::bad_request("mode 'convert' requires non-empty target_unit")
                })?;
            Some(t.to_string())
        }
        _ => input.target_unit.clone(),
    };

    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let width = project.grid.column_model().len();
    if input.column >= width {
        return Err(err_col_oob("column", input.column, width));
    }

    let rows = project.grid.rows();
    let total_rows = rows.len();
    let offset = input.offset.unwrap_or(0);
    let limit = input
        .limit
        .unwrap_or(DEFAULT_ROWS_PAGE_LIMIT)
        .clamp(1, MAX_ROWS_PAGE_LIMIT);
    let start = offset.min(total_rows);
    let end = start.saturating_add(limit).min(total_rows);

    let mut converted_count = 0usize;
    let mut invalid_count = 0usize;
    let mut blank_count = 0usize;
    let mut results = Vec::with_capacity(end.saturating_sub(start));

    for (row_idx, row) in rows.iter().enumerate() {
        let raw_opt = match row.get(input.column).map(|c| c.value()) {
            None | Some(refiners_core::CellValue::Null) => None,
            Some(refiners_core::CellValue::String(s)) => {
                if s.trim().is_empty() {
                    None
                } else {
                    Some(s.clone())
                }
            }
            Some(other) => Some(other.to_string()),
        };
        let Some(raw) = raw_opt else {
            blank_count += 1;
            if row_idx >= start && row_idx < end {
                results.push(json!({ "row": row_idx, "status": "blank" }));
            }
            continue;
        };

        let in_page = row_idx >= start && row_idx < end;
        match input.mode {
            UnitConvMode::Parse => match parse_measure(&raw) {
                Some(m) => {
                    converted_count += 1;
                    if in_page {
                        results.push(json!({
                            "row": row_idx,
                            "valid": true,
                            "raw": raw,
                            "value": m.value,
                            "unit": m.unit,
                            "category": unit_cat_str(m.category),
                        }));
                    }
                }
                None => {
                    invalid_count += 1;
                    if in_page {
                        results.push(json!({ "row": row_idx, "valid": false, "raw": raw }));
                    }
                }
            },
            UnitConvMode::ToSi => match normalize_measure_to_si(&raw) {
                Some((v, u)) => {
                    converted_count += 1;
                    if in_page {
                        results.push(json!({
                            "row": row_idx,
                            "valid": true,
                            "raw": raw,
                            "value": v,
                            "unit": u,
                        }));
                    }
                }
                None => {
                    invalid_count += 1;
                    if in_page {
                        results.push(json!({ "row": row_idx, "valid": false, "raw": raw }));
                    }
                }
            },
            UnitConvMode::Convert => {
                let to_unit = target.as_deref().expect("validated above");
                let converted = parse_measure(&raw)
                    .and_then(|m| convert_measure(m.value, &m.unit, to_unit));
                match converted {
                    Some(v) => {
                        converted_count += 1;
                        if in_page {
                            results.push(json!({
                                "row": row_idx,
                                "valid": true,
                                "raw": raw,
                                "value": v,
                                "unit": to_unit,
                            }));
                        }
                    }
                    None => {
                        invalid_count += 1;
                        if in_page {
                            results.push(json!({ "row": row_idx, "valid": false, "raw": raw }));
                        }
                    }
                }
            }
        }
    }

    Ok(Json(json!({
        "column": input.column,
        "mode": input.mode.as_str(),
        "target_unit": target,
        "total_rows": total_rows,
        "converted_count": converted_count,
        "invalid_count": invalid_count,
        "blank_count": blank_count,
        "offset": offset,
        "limit": limit,
        "results": results,
    })))
}

// ----- Wave W: scholar_ids validators & OpenAlex abstract reconstruction -----

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ScholarIdKind {
    Oci,
    Omid,
    Pmid,
    Arxiv,
}

impl ScholarIdKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Oci => "oci",
            Self::Omid => "omid",
            Self::Pmid => "pmid",
            Self::Arxiv => "arxiv",
        }
    }

    fn validate_norm(self, raw: &str) -> Option<String> {
        match self {
            Self::Oci => is_valid_oci(raw).then(|| raw.trim().to_string()),
            Self::Omid => is_valid_omid(raw).then(|| raw.trim().to_string()),
            Self::Pmid => normalize_pmid(raw),
            Self::Arxiv => normalize_arxiv(raw),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScholarIdsReq {
    column: usize,
    kind: ScholarIdKind,
    offset: Option<usize>,
    limit: Option<usize>,
}

async fn val_scholar_ids_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<ScholarIdsReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    val_scholar_ids_impl(state, name, input).await
}

async fn val_scholar_ids_impl(
    state: AppState,
    name: String,
    input: ScholarIdsReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let width = project.grid.column_model().len();
    if input.column >= width {
        return Err(err_col_oob("column", input.column, width));
    }

    let rows = project.grid.rows();
    let total_rows = rows.len();
    let offset = input.offset.unwrap_or(0);
    let limit = input
        .limit
        .unwrap_or(DEFAULT_ROWS_PAGE_LIMIT)
        .clamp(1, MAX_ROWS_PAGE_LIMIT);
    let start = offset.min(total_rows);
    let end = start.saturating_add(limit).min(total_rows);

    let mut valid_count = 0usize;
    let mut invalid_count = 0usize;
    let mut blank_count = 0usize;
    let mut results = Vec::with_capacity(end.saturating_sub(start));

    for (row_idx, row) in rows.iter().enumerate() {
        let raw_opt = match row.get(input.column).map(|c| c.value()) {
            None | Some(refiners_core::CellValue::Null) => None,
            Some(refiners_core::CellValue::String(s)) => {
                if s.trim().is_empty() {
                    None
                } else {
                    Some(s.clone())
                }
            }
            Some(other) => Some(other.to_string()),
        };
        let Some(raw) = raw_opt else {
            blank_count += 1;
            if row_idx >= start && row_idx < end {
                results.push(json!({ "row": row_idx, "status": "blank" }));
            }
            continue;
        };
        match input.kind.validate_norm(&raw) {
            Some(norm) => {
                valid_count += 1;
                if row_idx >= start && row_idx < end {
                    results.push(json!({
                        "row": row_idx,
                        "valid": true,
                        "value": raw,
                        "normalized": norm,
                    }));
                }
            }
            None => {
                invalid_count += 1;
                if row_idx >= start && row_idx < end {
                    results.push(json!({
                        "row": row_idx,
                        "valid": false,
                        "value": raw,
                    }));
                }
            }
        }
    }

    Ok(Json(json!({
        "column": input.column,
        "kind": input.kind.as_str(),
        "total_rows": total_rows,
        "valid_count": valid_count,
        "invalid_count": invalid_count,
        "blank_count": blank_count,
        "offset": offset,
        "limit": limit,
        "results": results,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OaAbstractReq {
    column: usize,
    offset: Option<usize>,
    limit: Option<usize>,
}

async fn oa_abstract_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<OaAbstractReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    oa_abstract_impl(state, name, input).await
}

async fn oa_abstract_impl(
    state: AppState,
    name: String,
    input: OaAbstractReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let width = project.grid.column_model().len();
    if input.column >= width {
        return Err(err_col_oob("column", input.column, width));
    }

    let rows = project.grid.rows();
    let total_rows = rows.len();
    let offset = input.offset.unwrap_or(0);
    let limit = input
        .limit
        .unwrap_or(DEFAULT_ROWS_PAGE_LIMIT)
        .clamp(1, MAX_ROWS_PAGE_LIMIT);
    let start = offset.min(total_rows);
    let end = start.saturating_add(limit).min(total_rows);

    let mut valid_count = 0usize;
    let mut invalid_count = 0usize;
    let mut blank_count = 0usize;
    let mut results = Vec::with_capacity(end.saturating_sub(start));

    for (row_idx, row) in rows.iter().enumerate() {
        let raw_opt = match row.get(input.column).map(|c| c.value()) {
            None | Some(refiners_core::CellValue::Null) => None,
            Some(refiners_core::CellValue::String(s)) => {
                if s.trim().is_empty() {
                    None
                } else {
                    Some(s.clone())
                }
            }
            Some(other) => Some(other.to_string()),
        };
        let Some(raw) = raw_opt else {
            blank_count += 1;
            if row_idx >= start && row_idx < end {
                results.push(json!({ "row": row_idx, "status": "blank" }));
            }
            continue;
        };
        match reconstruct_openalex_abstract(&raw) {
            Some(text) => {
                valid_count += 1;
                if row_idx >= start && row_idx < end {
                    results.push(json!({
                        "row": row_idx,
                        "valid": true,
                        "abstract": text,
                    }));
                }
            }
            None => {
                invalid_count += 1;
                if row_idx >= start && row_idx < end {
                    results.push(json!({
                        "row": row_idx,
                        "valid": false,
                        "value": raw,
                    }));
                }
            }
        }
    }

    Ok(Json(json!({
        "column": input.column,
        "total_rows": total_rows,
        "valid_count": valid_count,
        "invalid_count": invalid_count,
        "blank_count": blank_count,
        "offset": offset,
        "limit": limit,
        "results": results,
    })))
}

// ----- Wave X: ngram_formats, bibliometrics_io, svg_charts, url_hash -----

const MAX_RETRACTED_DOI_ENTRIES: usize = 50_000;
const MIN_CHART_WIDTH: usize = 160;
const MIN_CHART_HEIGHT: usize = 120;
const MAX_CHART_DIMENSION: usize = 4_096;

async fn import_syntactic_ngrams_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "syntactic ngrams", import_syntactic_ngrams).await
}

async fn import_ngram_counts_rt(
    State(s): State<AppState>,
    Path(n): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    import_text_rt(s, n, &b, "ngram counts", import_ngram_counts).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GdeltImportQuery {
    source: Option<String>,
    date: Option<String>,
    filename: Option<String>,
}

async fn import_gdelt_impl(
    state: AppState,
    name: String,
    text: &str,
    source: Option<String>,
    date: Option<String>,
    filename: Option<String>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    if text.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let (parsed_source, parsed_date) = filename
        .as_deref()
        .map(parse_gdelt_filename)
        .unwrap_or((None, None));
    let eff_source = source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(parsed_source.as_deref());
    let eff_date = date
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(parsed_date.as_deref());
    let grid = import_gdelt_ngrams(text, eff_source, eff_date).map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

async fn import_gdelt_ngrams_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Query(query): Query<GdeltImportQuery>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let text = read_utf8_imp_body(&body, "GDELT ngrams")?;
    import_gdelt_impl(state, name, text, query.source, query.date, query.filename).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BibRetractionsReq {
    doi_column: usize,
    retracted_dois: HashMap<String, String>,
    offset: Option<usize>,
    limit: Option<usize>,
}

async fn bib_retractions_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<BibRetractionsReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    bib_retractions_impl(state, name, input).await
}

async fn bib_retractions_impl(
    state: AppState,
    name: String,
    input: BibRetractionsReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    if input.retracted_dois.len() > MAX_RETRACTED_DOI_ENTRIES {
        return Err(ApiError::bad_request(format!(
            "retracted_dois exceeds {MAX_RETRACTED_DOI_ENTRIES} entries"
        )));
    }
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let width = project.grid.column_model().len();
    if input.doi_column >= width {
        return Err(err_col_oob("doi_column", input.doi_column, width));
    }
    let all_hits = flag_retracted_dois(&project.grid, input.doi_column, &input.retracted_dois)
        .map_err(ApiError::bad_request)?;
    let total_hits = all_hits.len();
    let offset = input.offset.unwrap_or(0);
    let limit = input
        .limit
        .unwrap_or(DEFAULT_ROWS_PAGE_LIMIT)
        .clamp(1, MAX_ROWS_PAGE_LIMIT);
    let start = offset.min(total_hits);
    let end = start.saturating_add(limit).min(total_hits);
    let hits: Vec<Value> = all_hits[start..end]
        .iter()
        .map(|h| {
            json!({
                "row": h.row,
                "doi": h.doi,
                "reason": h.reason,
            })
        })
        .collect();
    Ok(Json(json!({
        "doi_column": input.doi_column,
        "total_hits": total_hits,
        "offset": offset,
        "limit": limit,
        "hits": hits,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BibCounterSummaryReq {
    title_column: usize,
    metric_column: usize,
    count_column: usize,
    offset: Option<usize>,
    limit: Option<usize>,
}

async fn bib_counter_summary_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<BibCounterSummaryReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    bib_counter_summary_impl(state, name, input).await
}

async fn bib_counter_summary_impl(
    state: AppState,
    name: String,
    input: BibCounterSummaryReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let width = project.grid.column_model().len();
    if input.title_column >= width {
        return Err(err_col_oob("title_column", input.title_column, width));
    }
    if input.metric_column >= width {
        return Err(err_col_oob("metric_column", input.metric_column, width));
    }
    if input.count_column >= width {
        return Err(err_col_oob("count_column", input.count_column, width));
    }
    let all = summarize_counter_grid(
        &project.grid,
        input.title_column,
        input.metric_column,
        input.count_column,
    )
    .map_err(ApiError::bad_request)?;
    let total_titles = all.len();
    let offset = input.offset.unwrap_or(0);
    let limit = input
        .limit
        .unwrap_or(DEFAULT_ROWS_PAGE_LIMIT)
        .clamp(1, MAX_ROWS_PAGE_LIMIT);
    let start = offset.min(total_titles);
    let end = start.saturating_add(limit).min(total_titles);
    let summaries: Vec<Value> = all[start..end]
        .iter()
        .map(|s| {
            json!({
                "title": s.title,
                "total_requests": s.total_requests,
                "unique_items": s.unique_items,
                "months": s.months,
            })
        })
        .collect();
    Ok(Json(json!({
        "total_titles": total_titles,
        "offset": offset,
        "limit": limit,
        "summaries": summaries,
    })))
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum BibSchemaParam {
    WebOfScience,
    Scopus,
    #[serde(alias = "openalex_csv")]
    OpenAlexCsv,
    Dimensions,
}

impl BibSchemaParam {
    fn into_core(self) -> (BibSchemaKind, &'static str) {
        match self {
            Self::WebOfScience => (BibSchemaKind::WebOfScience, "web_of_science"),
            Self::Scopus => (BibSchemaKind::Scopus, "scopus"),
            Self::OpenAlexCsv => (BibSchemaKind::OpenAlexCsv, "openalex_csv"),
            Self::Dimensions => (BibSchemaKind::Dimensions, "dimensions"),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BibNormalizeHeadersReq {
    schema: BibSchemaParam,
    headers: Option<Vec<String>>,
}

async fn bib_normalize_headers_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<BibNormalizeHeadersReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    bib_normalize_headers_impl(state, name, input).await
}

async fn bib_normalize_headers_impl(
    state: AppState,
    name: String,
    input: BibNormalizeHeadersReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let original: Vec<String> = match input.headers {
        Some(h) => {
            if h.len() > MAX_ROWS_PAGE_LIMIT {
                return Err(ApiError::bad_request(format!(
                    "headers exceeds {MAX_ROWS_PAGE_LIMIT} entries"
                )));
            }
            h
        }
        None => project.grid.column_model().names().to_vec(),
    };
    let (kind, schema_name) = input.schema.into_core();
    let normalized = normalize_bib_column_names(&original, kind);
    Ok(Json(json!({
        "schema": schema_name,
        "original": original,
        "normalized": normalized,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TimelineChartReq {
    column: usize,
    width: Option<usize>,
    height: Option<usize>,
    title: Option<String>,
}

async fn chart_timeline_svg_impl(
    state: AppState,
    name: String,
    input: TimelineChartReq,
) -> ApiResult<(String, ChartOpts)> {
    let name = norm_proj(&name)?;
    let defaults = ChartOpts::default();
    let opts = ChartOpts {
        width: input
            .width
            .unwrap_or(defaults.width)
            .clamp(MIN_CHART_WIDTH, MAX_CHART_DIMENSION),
        height: input
            .height
            .unwrap_or(defaults.height)
            .clamp(MIN_CHART_HEIGHT, MAX_CHART_DIMENSION),
        title: input.title,
        max_points: defaults.max_points,
    };
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let width = project.grid.column_model().len();
    if input.column >= width {
        return Err(err_col_oob("column", input.column, width));
    }
    let svg = render_timeline_svg(&project.grid, input.column, &opts)
        .map_err(ApiError::bad_request)?;
    if svg.len() > MAX_EXPORT_OUTPUT_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("SVG output exceeds {MAX_EXPORT_OUTPUT_BYTES} bytes"),
        ));
    }
    Ok((svg, opts))
}

async fn chart_timeline_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<TimelineChartReq>,
) -> ApiResult<Response> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let (svg, _) = chart_timeline_svg_impl(state, name, input).await?;
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, "image/svg+xml; charset=utf-8")],
        svg.into_bytes(),
    )
        .into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScatterChartReq {
    x_column: usize,
    y_column: usize,
    width: Option<usize>,
    height: Option<usize>,
    title: Option<String>,
    max_points: Option<usize>,
}

async fn chart_scatterplot_svg_impl(
    state: AppState,
    name: String,
    input: ScatterChartReq,
) -> ApiResult<(String, ChartOpts)> {
    let name = norm_proj(&name)?;
    let defaults = ChartOpts::default();
    let opts = ChartOpts {
        width: input
            .width
            .unwrap_or(defaults.width)
            .clamp(MIN_CHART_WIDTH, MAX_CHART_DIMENSION),
        height: input
            .height
            .unwrap_or(defaults.height)
            .clamp(MIN_CHART_HEIGHT, MAX_CHART_DIMENSION),
        title: input.title,
        max_points: input
            .max_points
            .unwrap_or(defaults.max_points)
            .clamp(1, MAX_SCATTER_POINTS),
    };
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let width = project.grid.column_model().len();
    if input.x_column >= width {
        return Err(err_col_oob("x_column", input.x_column, width));
    }
    if input.y_column >= width {
        return Err(err_col_oob("y_column", input.y_column, width));
    }
    let svg = render_scatterplot_svg(&project.grid, input.x_column, input.y_column, &opts)
        .map_err(ApiError::bad_request)?;
    if svg.len() > MAX_EXPORT_OUTPUT_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("SVG output exceeds {MAX_EXPORT_OUTPUT_BYTES} bytes"),
        ));
    }
    Ok((svg, opts))
}

async fn chart_scatterplot_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<ScatterChartReq>,
) -> ApiResult<Response> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let (svg, _) = chart_scatterplot_svg_impl(state, name, input).await?;
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, "image/svg+xml; charset=utf-8")],
        svg.into_bytes(),
    )
        .into_response())
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PermalinkMode {
    Encode,
    Decode,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ViewPermalinkDto {
    project: Option<String>,
    tab: Option<String>,
    facet_col: Option<usize>,
    sort_col: Option<usize>,
    #[serde(default)]
    sort_desc: bool,
    #[serde(default)]
    page: usize,
    persona: Option<String>,
    mode: Option<String>,
}

impl ViewPermalinkDto {
    fn into_core(self) -> ViewPermalink {
        ViewPermalink {
            project: self.project,
            tab: self.tab,
            facet_col: self.facet_col,
            sort_col: self.sort_col,
            sort_desc: self.sort_desc,
            page: self.page,
            persona: self.persona,
            mode: self.mode,
        }
    }
}

fn view_permalink_json(st: &ViewPermalink) -> Value {
    json!({
        "project": st.project,
        "tab": st.tab,
        "facet_col": st.facet_col,
        "sort_col": st.sort_col,
        "sort_desc": st.sort_desc,
        "page": st.page,
        "persona": st.persona,
        "mode": st.mode,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PermalinkReq {
    mode: PermalinkMode,
    hash: Option<String>,
    state: Option<ViewPermalinkDto>,
}

fn permalinks_impl(input: PermalinkReq) -> ApiResult<Json<Value>> {
    match input.mode {
        PermalinkMode::Encode => {
            let state = input
                .state
                .unwrap_or_default()
                .into_core();
            let hash = encode_view_hash(&state);
            Ok(Json(json!({
                "mode": "encode",
                "hash": hash,
                "bytes": hash.len(),
                "max_bytes": MAX_HASH_BYTES,
                "state": view_permalink_json(&state),
            })))
        }
        PermalinkMode::Decode => {
            let hash = input
                .hash
                .ok_or_else(|| ApiError::bad_request("mode 'decode' requires hash"))?;
            let state = decode_view_hash(&hash).map_err(ApiError::bad_request)?;
            Ok(Json(json!({
                "mode": "decode",
                "hash": hash,
                "max_bytes": MAX_HASH_BYTES,
                "state": view_permalink_json(&state),
            })))
        }
    }
}

async fn permalinks_rt(
    State(state): State<AppState>,
    Json(input): Json<PermalinkReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    permalinks_impl(input)
}


#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum GeoKind {
    DmsToDecimal,
    DecimalToDms,
    SwappedLatLon,
    RaToDeg,
    DecToDeg,
    JdToMjd,
    MjdToJd,
    JdToIsoUtc,
    IsoUtcToJd,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConvGeoReq {
    column: usize,
    second_column: Option<usize>,
    kind: GeoKind,
    is_lat: Option<bool>,
    precision: Option<usize>,
    offset: Option<usize>,
    limit: Option<usize>,
}

fn cell_f64(val: &refiners_core::CellValue) -> Option<f64> {
    match val {
        refiners_core::CellValue::Number(n) if n.is_finite() => Some(*n),
        refiners_core::CellValue::String(s) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()),
        _ => None,
    }
}

async fn conv_geo_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<ConvGeoReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    conv_geo_impl(state, name, input).await
}

async fn conv_geo_impl(
    state: AppState,
    name: String,
    input: ConvGeoReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let width = project.grid.column_model().len();
    if input.column >= width {
        return Err(ApiError::bad_request(format!(
            "column {} out of bounds (len {width})",
            input.column
        )));
    }
    if matches!(input.kind, GeoKind::SwappedLatLon) {
        let Some(sc) = input.second_column else {
            return Err(ApiError::bad_request(
                "swapped_lat_lon requires second_column",
            ));
        };
        if sc >= width {
            return Err(ApiError::bad_request(format!(
                "second_column {sc} out of bounds (len {width})"
            )));
        }
    }

    let rows = project.grid.rows();
    let total_rows = rows.len();
    let offset = input.offset.unwrap_or(0);
    let limit = input
        .limit
        .unwrap_or(DEFAULT_ROWS_PAGE_LIMIT)
        .clamp(1, MAX_ROWS_PAGE_LIMIT);
    let start = offset.min(total_rows);
    let end = start.saturating_add(limit).min(total_rows);
    let is_lat = input.is_lat.unwrap_or(true);
    let prec = input.precision.unwrap_or(2);

    let mut converted_count = 0usize;
    let mut error_count = 0usize;
    let mut blank_count = 0usize;
    let mut results = Vec::with_capacity(end.saturating_sub(start));

    for (row_idx, row) in rows.iter().enumerate() {
        let c1 = row
            .get(input.column)
            .map(|c| c.value())
            .unwrap_or(&refiners_core::CellValue::Null);
        if matches!(c1, refiners_core::CellValue::Null)
            || matches!(c1, refiners_core::CellValue::String(s) if s.trim().is_empty())
        {
            blank_count += 1;
            if row_idx >= start && row_idx < end {
                results.push(json!({ "row": row_idx, "status": "blank" }));
            }
            continue;
        }
        let conv: Result<Value, String> = match input.kind {
            GeoKind::DmsToDecimal => parse_dms_to_decimal(&c1.to_string())
                .map(|v| json!(v))
                .map_err(|e| e.to_string()),
            GeoKind::DecimalToDms => cell_f64(c1)
                .ok_or_else(|| "expected finite numeric degree".to_string())
                .and_then(|d| format_decimal_to_dms(d, is_lat, prec).map_err(|e| e.to_string()))
                .map(Value::String),
            GeoKind::SwappedLatLon => {
                let c2 = row
                    .get(input.second_column.expect("validated"))
                    .map(|c| c.value())
                    .unwrap_or(&refiners_core::CellValue::Null);
                match (cell_f64(c1), cell_f64(c2)) {
                    (Some(lat), Some(lon)) => {
                        let status = match detect_swapped_lat_lon(lat, lon) {
                            SwappedCoordCheck::Valid => "valid",
                            SwappedCoordCheck::LikelySwapped => "likely_swapped",
                            SwappedCoordCheck::OutOfRange => "out_of_range",
                        };
                        Ok(Value::String(status.to_string()))
                    }
                    _ => Err("expected finite lat/lon numbers".to_string()),
                }
            }
            GeoKind::RaToDeg => parse_ra_sexagesimal_to_deg(&c1.to_string())
                .map(|v| json!(v))
                .map_err(|e| e.to_string()),
            GeoKind::DecToDeg => parse_dec_sexagesimal_to_deg(&c1.to_string())
                .map(|v| json!(v))
                .map_err(|e| e.to_string()),
            GeoKind::JdToMjd => cell_f64(c1)
                .map(|jd| json!(jd_to_mjd(jd)))
                .ok_or_else(|| "expected finite JD number".to_string()),
            GeoKind::MjdToJd => cell_f64(c1)
                .map(|mjd| json!(mjd_to_jd(mjd)))
                .ok_or_else(|| "expected finite MJD number".to_string()),
            GeoKind::JdToIsoUtc => cell_f64(c1)
                .ok_or_else(|| "expected finite JD number".to_string())
                .and_then(|jd| jd_to_iso_utc(jd).map_err(|e| e.to_string()))
                .map(Value::String),
            GeoKind::IsoUtcToJd => iso_utc_to_jd(&c1.to_string())
                .map(|jd| json!(jd))
                .map_err(|e| e.to_string()),
        };
        match conv {
            Ok(out) => {
                converted_count += 1;
                if row_idx >= start && row_idx < end {
                    results.push(json!({ "row": row_idx, "ok": true, "value": out }));
                }
            }
            Err(err) => {
                error_count += 1;
                if row_idx >= start && row_idx < end {
                    results.push(json!({ "row": row_idx, "ok": false, "error": err }));
                }
            }
        }
    }

    Ok(Json(json!({
        "column": input.column,
        "total_rows": total_rows,
        "converted_count": converted_count,
        "error_count": error_count,
        "blank_count": blank_count,
        "offset": offset,
        "limit": limit,
        "results": results,
    })))
}

// ----- Lazy XML tree inspection (DTD-disabled) -----

const MAX_XML_OUTLINE_DEPTH: usize = 32;
const MAX_XML_CHILDREN_PER_NODE: usize = 500;
const MAX_XML_OUTLINE_NODES: usize = 50_000;
const MAX_XML_SAMPLE_CHARS: usize = 1_000;
const MAX_XML_EXPANDED_IDS: usize = 2_000;
const MAX_XML_SUBTREE_CHARS: usize = 256 * 1024;

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct XmlOptionsParam {
    max_depth: Option<usize>,
    max_children_per_node: Option<usize>,
    max_nodes: Option<usize>,
    group_repeated_siblings: Option<bool>,
    tag_filter: Option<String>,
    sample_chars: Option<usize>,
}

impl XmlOptionsParam {
    fn into_core(self) -> XmlTreeOptions {
        XmlTreeOptions {
            max_depth: self
                .max_depth
                .unwrap_or(DEFAULT_MAX_OUTLINE_DEPTH)
                .min(MAX_XML_OUTLINE_DEPTH),
            max_children_per_node: self
                .max_children_per_node
                .unwrap_or(DEFAULT_MAX_CHILDREN_PER_NODE)
                .clamp(1, MAX_XML_CHILDREN_PER_NODE),
            max_nodes: self
                .max_nodes
                .unwrap_or(DEFAULT_MAX_OUTLINE_NODES)
                .clamp(1, MAX_XML_OUTLINE_NODES),
            group_repeated_siblings: self.group_repeated_siblings.unwrap_or(true),
            tag_filter: self.tag_filter,
            sample_chars: self
                .sample_chars
                .unwrap_or(DEFAULT_MAX_SAMPLE_CHARS)
                .min(MAX_XML_SAMPLE_CHARS),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct XmlOutlineRequest {
    xml: String,
    expanded_ids: Option<Vec<u32>>,
    options: Option<XmlOptionsParam>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct XmlChildrenRequest {
    xml: String,
    node_id: u32,
    offset: Option<usize>,
    limit: Option<usize>,
    options: Option<XmlOptionsParam>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct XmlSubtreeRequest {
    xml: String,
    node_id: u32,
    max_chars: Option<usize>,
}

async fn xml_outline_route(
    State(state): State<AppState>,
    Json(input): Json<XmlOutlineRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    xml_outline_impl(input)
}

fn xml_outline_impl(input: XmlOutlineRequest) -> ApiResult<Json<Value>> {
    if input.xml.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("XML payload exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let opts = input.options.unwrap_or_default().into_core();
    let outline = match input.expanded_ids {
        Some(ids) if !ids.is_empty() => {
            if ids.len() > MAX_XML_EXPANDED_IDS {
                return Err(ApiError::bad_request(format!(
                    "expanded_ids accepts at most {MAX_XML_EXPANDED_IDS} entries (got {})",
                    ids.len()
                )));
            }
            expand_xml_tree(&input.xml, &ids, &opts).map_err(ApiError::bad_request)?
        }
        _ => summarize_xml_tree(&input.xml, &opts).map_err(ApiError::bad_request)?,
    };
    Ok(Json(outline.to_json()))
}

async fn xml_children_route(
    State(state): State<AppState>,
    Json(input): Json<XmlChildrenRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    if input.xml.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("XML payload exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let opts = input.options.unwrap_or_default().into_core();
    let offset = input.offset.unwrap_or(0);
    let limit = match input.limit {
        Some(0) | None => 0,
        Some(n) => n.min(MAX_XML_CHILDREN_PER_NODE),
    };
    let page = xml_node_children(&input.xml, input.node_id, offset, limit, &opts)
        .map_err(ApiError::bad_request)?;
    Ok(Json(page.to_json()))
}

async fn xml_subtree_route(
    State(state): State<AppState>,
    Json(input): Json<XmlSubtreeRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    if input.xml.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("XML payload exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let max_chars = input.max_chars.unwrap_or(65_536).min(MAX_XML_SUBTREE_CHARS);
    let text = extract_xml_subtree_text(&input.xml, input.node_id, max_chars)
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({
        "node_id": input.node_id,
        "text": text,
    })))
}

// ----- Scatterplot SVG export -----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScatterplotExportRequest {
    x_column: usize,
    y_column: usize,
    width: Option<u32>,
    height: Option<u32>,
    title: Option<String>,
    x_label: Option<String>,
    y_label: Option<String>,
    max_points: Option<usize>,
}

async fn export_scatterplot_svg_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<ScatterplotExportRequest>,
) -> ApiResult<Response> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let defaults = ScatterplotSvgOptions::default();
    let opts = ScatterplotSvgOptions {
        width: input.width.unwrap_or(defaults.width),
        height: input.height.unwrap_or(defaults.height),
        title: input.title,
        x_label: input.x_label,
        y_label: input.y_label,
        max_points: input.max_points.unwrap_or(defaults.max_points),
    };
    let svg = export_scatterplot_svg(&project.grid, input.x_column, input.y_column, &opts)
        .map_err(|err| match err {
            refiners_export::ExportError::OutputLimit { .. } => {
                ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, err.to_string())
            }
            refiners_export::ExportError::Core(_) => ApiError::bad_request(err),
            other => ApiError::internal(other),
        })?;
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, "image/svg+xml; charset=utf-8")],
        svg.into_bytes(),
    )
        .into_response())
}

async fn import_orcid(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Query(query): Query<OrcidImportQuery>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    import_orcid_impl(state, name, &query.format, &query.kind, &query.section, &body).await
}

async fn import_orcid_impl(
    state: AppState,
    name: String,
    format: &str,
    kind: &str,
    section: &str,
    body: &[u8],
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = norm_proj(&name)?;
    let section = parse_orcid_section(section)?;
    // Offline upload only: yorc runs with no network/HTTP client features enabled.
    let grid = match format.to_ascii_lowercase().as_str() {
        "xml" => import_orcid_xml(body, section).map_err(ApiError::bad_request)?,
        "json" => import_orcid_json(kind, body, section).map_err(ApiError::bad_request)?,
        other => {
            return Err(ApiError::bad_request(format!(
                "unsupported ORCID format {other:?}; expected 'xml' or 'json'"
            )))
        }
    };
    let mut inner = state.inner.write().await;
    if inner.projects.contains_key(&name) {
        return Err(ApiError::conflict(format!(
            "project {name:?} already exists"
        )));
    }
    let rows = grid.len();
    let columns = grid.column_model().len();
    let project = Project {
        grid,
        history: History::new(),
        protection_mapping: None,
    };
    state
        .save_project(&name, &project)
        .await
        .map_err(ApiError::internal)?;
    inner.projects.insert(name.clone(), project);
    Ok((
        StatusCode::CREATED,
        Json(json!({ "name": name, "rows": rows, "columns": columns })),
    ))
}

#[cfg(feature = "parquet")]
fn unique_temp_parquet_path(prefix: &str) -> ApiResult<std::path::PathBuf> {
    let mut random = [0u8; 12];
    getrandom::fill(&mut random).map_err(ApiError::internal)?;
    let mut hex = String::with_capacity(24);
    for byte in random {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(std::env::temp_dir().join(format!(
        "refiners-srv-{prefix}-{}-{hex}.parquet",
        std::process::id()
    )))
}

#[cfg(feature = "parquet")]
async fn import_parquet(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = norm_proj(&name)?;
    if body.len() > refiners_core::importer::MAX_IMPORT_BYTES {
        return Err(ApiError::bad_request(format!(
            "Parquet payload exceeds the {}-byte import limit",
            refiners_core::importer::MAX_IMPORT_BYTES
        )));
    }
    let path = unique_temp_parquet_path("import")?;
    let bytes = body.to_vec();
    let grid = tokio::task::spawn_blocking(move || {
        struct TempGuard(std::path::PathBuf);
        impl Drop for TempGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let guard = TempGuard(path);
        std::fs::write(&guard.0, &bytes).map_err(|e| format!("temp parquet write: {e}"))?;
        let grid = refiners_core::parquet_io::read_parquet(&guard.0).map_err(|e| e.to_string())?;
        if grid.len() > refiners_core::importer::MAX_IMPORT_ROWS {
            return Err(format!(
                "Parquet file has {} rows, exceeding the {}-row limit",
                grid.len(),
                refiners_core::importer::MAX_IMPORT_ROWS
            ));
        }
        let total_cells = (grid.len() as u64).saturating_mul(grid.column_model().len() as u64);
        if total_cells > refiners_core::importer::MAX_TOTAL_CELLS {
            return Err(format!(
                "Parquet file has {total_cells} cells, exceeding the {}-cell limit",
                refiners_core::importer::MAX_TOTAL_CELLS
            ));
        }
        Ok::<refiners_core::Grid, String>(grid)
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::bad_request)?;
    let mut inner = state.inner.write().await;
    if inner.projects.contains_key(&name) {
        return Err(ApiError::conflict(format!(
            "project {name:?} already exists"
        )));
    }
    let rows = grid.len();
    let columns = grid.column_model().len();
    let project = Project {
        grid,
        history: History::new(),
        protection_mapping: None,
    };
    state
        .save_project(&name, &project)
        .await
        .map_err(ApiError::internal)?;
    inner.projects.insert(name.clone(), project);
    Ok((
        StatusCode::CREATED,
        Json(json!({ "name": name, "rows": rows, "columns": columns })),
    ))
}

#[cfg(not(feature = "parquet"))]
async fn import_parquet() -> ApiResult<Json<Value>> {
    Err(ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        "Parquet import requires enabling refiners-core/parquet (--features parquet)",
    ))
}

#[cfg(feature = "duckdb-native")]
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct DuckDbImportQuery {
    table: Option<String>,
}

#[cfg(feature = "duckdb-native")]
fn unique_temp_duckdb_path(prefix: &str) -> ApiResult<std::path::PathBuf> {
    let mut random = [0u8; 12];
    getrandom::fill(&mut random).map_err(ApiError::internal)?;
    let mut hex = String::with_capacity(24);
    for byte in random {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(std::env::temp_dir().join(format!(
        "refiners-srv-{prefix}-{}-{hex}.duckdb",
        std::process::id()
    )))
}

#[cfg(feature = "duckdb-native")]
fn validate_import_table_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 128 {
        return Err("table name must contain 1..=128 characters".to_string());
    }
    if !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Err(format!(
            "invalid table name {name:?} (only alphanumeric and underscore allowed)"
        ));
    }
    Ok(())
}

#[cfg(feature = "duckdb-native")]
async fn import_duckdb(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Query(query): Query<DuckDbImportQuery>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = norm_proj(&name)?;
    if body.is_empty() {
        return Err(ApiError::bad_request("DuckDB upload body is empty"));
    }
    if body.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("DuckDB payload exceeds the {MAX_REQUEST_BYTES}-byte limit"),
        ));
    }
    let path = unique_temp_duckdb_path("import")?;
    let bytes = body.to_vec();
    let requested_table = query.table;
    let grid = tokio::task::spawn_blocking(move || {
        struct TempGuard(std::path::PathBuf);
        impl Drop for TempGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
                let mut wal = self.0.as_os_str().to_os_string();
                wal.push(".wal");
                let _ = std::fs::remove_file(wal);
            }
        }
        let file = {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                opts.mode(0o600);
            }
            opts.open(&path)
                .map_err(|e| format!("temp duckdb create: {e}"))?
        };
        let guard = TempGuard(path);
        {
            use std::io::Write as _;
            let mut file = file;
            file.write_all(&bytes)
                .map_err(|e| format!("temp duckdb write: {e}"))?;
            file.flush()
                .map_err(|e| format!("temp duckdb flush: {e}"))?;
        }
        let bridge =
            refiners_core::DuckDbBridge::open_read_only(&guard.0).map_err(|e| e.to_string())?;
        let tables = bridge.list_tables().map_err(|e| e.to_string())?;
        let selected = match requested_table {
            Some(table) => {
                validate_import_table_name(&table)?;
                if !tables.iter().any(|t| t == &table) {
                    return Err(format!("table {table:?} not found in DuckDB file"));
                }
                table
            }
            None => match tables.as_slice() {
                [] => return Err("DuckDB file contains no tables in schema 'main'".to_string()),
                [only] => {
                    validate_import_table_name(only)?;
                    only.clone()
                }
                many => {
                    return Err(format!(
                        "DuckDB file contains {} tables ({}); specify ?table=<name>",
                        many.len(),
                        many.join(", ")
                    ));
                }
            },
        };
        let max_cells =
            usize::try_from(refiners_core::importer::MAX_TOTAL_CELLS).unwrap_or(usize::MAX);
        let sql = format!("SELECT * FROM \"{selected}\"");
        let grid = bridge
            .query_with_limits(
                &sql,
                refiners_core::duckdb_native::DEFAULT_SQL_QUERY_TIMEOUT,
                refiners_core::importer::MAX_IMPORT_ROWS,
                max_cells,
                refiners_core::duckdb_native::MAX_SQL_RESULT_BYTES,
            )
            .map_err(|e| e.to_string())?;
        if grid.len() > refiners_core::importer::MAX_IMPORT_ROWS {
            return Err(format!(
                "DuckDB table has {} rows, exceeding the {}-row limit",
                grid.len(),
                refiners_core::importer::MAX_IMPORT_ROWS
            ));
        }
        let total_cells = (grid.len() as u64).saturating_mul(grid.column_model().len() as u64);
        if total_cells > refiners_core::importer::MAX_TOTAL_CELLS {
            return Err(format!(
                "DuckDB table has {total_cells} cells, exceeding the {}-cell limit",
                refiners_core::importer::MAX_TOTAL_CELLS
            ));
        }
        Ok::<refiners_core::Grid, String>(grid)
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::bad_request)?;
    ins_imp_proj(state, name, grid).await
}

#[cfg(not(feature = "duckdb-native"))]
async fn import_duckdb() -> ApiResult<Json<Value>> {
    Err(ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        "DuckDB import requires enabling refiners-core/duckdb-native (--features duckdb-native)",
    ))
}

// ----- GREL preview (no mutation) -----

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum OnErrorParam {
    FailFast,
    KeepOriginal,
    StoreError,
    StoreBlank,
}

impl OnErrorParam {
    fn into_core(self) -> OnError {
        match self {
            Self::FailFast => OnError::FailFast,
            Self::KeepOriginal => OnError::KeepOriginal,
            Self::StoreError => OnError::StoreError,
            Self::StoreBlank => OnError::StoreBlank,
        }
    }
}

#[derive(Deserialize)]
struct PreviewRequest {
    column: usize,
    expression: String,
    on_error: Option<OnErrorParam>,
    limit: Option<usize>,
}

async fn preview_transform(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<PreviewRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    preview_transform_impl(state, name, input).await
}

async fn preview_transform_impl(
    state: AppState,
    name: String,
    input: PreviewRequest,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let limit = input.limit.unwrap_or(10).clamp(1, 100);
    let on_error = input
        .on_error
        .unwrap_or(OnErrorParam::FailFast)
        .into_core();
    let values = preview_column_with_options(
        &project.grid,
        input.column,
        &input.expression,
        &TransformOptions { on_error },
        limit,
    )
    .map_err(ApiError::bad_request)?;
    let mut rows = Vec::with_capacity(values.len());
    for (row_idx, after) in values.into_iter().enumerate() {
        let before = project.grid.rows()[row_idx]
            .get(input.column)
            .expect("validated column")
            .value();
        rows.push(json!({
            "row": row_idx,
            "before": value_to_json(before),
            "after": value_to_json(&after),
        }));
    }
    Ok(Json(json!({
        "column": input.column,
        "expression": input.expression,
        "rows": rows,
    })))
}

// ----- Find & Replace, GREL cross() transform, and differential snapshots -----

const MAX_PRV_DIFF_ROWS: usize = 100;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplaceReq {
    column: usize,
    find: String,
    replace: String,
    #[serde(default)]
    regex: bool,
    #[serde(default = "default_true")]
    case_sensitive: bool,
    #[serde(default)]
    whole_cell: bool,
    #[serde(default)]
    dry_run: bool,
}

fn esc_regex_lit(txt: &str) -> String {
    let mut out = String::with_capacity(txt.len());
    for ch in txt.chars() {
        if matches!(
            ch,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn build_replace_params(input: &ReplaceReq) -> ApiResult<ReplaceParams> {
    if input.find.is_empty() {
        return Err(ApiError::bad_request("find string must not be empty"));
    }
    let (search, replace, mode, case_insensitive, first_only) =
        match (input.regex, input.whole_cell) {
            (false, false) => (
                input.find.clone(),
                input.replace.clone(),
                ReplaceMode::Literal,
                !input.case_sensitive,
                false,
            ),
            (true, false) => {
                let pat = if input.case_sensitive {
                    input.find.clone()
                } else {
                    format!("(?i:{})", input.find)
                };
                (pat, input.replace.clone(), ReplaceMode::Regex, false, false)
            }
            (false, true) => {
                let lit = esc_regex_lit(&input.find);
                let pat = if input.case_sensitive {
                    format!(r"\A{lit}\z")
                } else {
                    format!(r"(?i:\A{lit}\z)")
                };
                (
                    pat,
                    input.replace.replace('$', "$$"),
                    ReplaceMode::Regex,
                    false,
                    true,
                )
            }
            (true, true) => {
                let pat = if input.case_sensitive {
                    format!(r"\A(?:{})\z", input.find)
                } else {
                    format!(r"(?i:\A(?:{})\z)", input.find)
                };
                (pat, input.replace.clone(), ReplaceMode::Regex, false, true)
            }
        };
    Ok(ReplaceParams {
        search,
        replace,
        columns: vec![input.column],
        mode,
        case_insensitive,
        first_only,
        include_errors: false,
    })
}

async fn replace_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<ReplaceReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    replace_impl(state, name, input).await
}

async fn replace_impl(
    state: AppState,
    name: String,
    input: ReplaceReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let params = build_replace_params(&input)?;
    if input.dry_run {
        let inner = state.inner.read().await;
        let proj = inner
            .projects
            .get(&name)
            .ok_or_else(|| err_proj_missing(&name))?;
        let width = proj.grid.column_model().len();
        if input.column >= width {
            return Err(err_col_oob("column", input.column, width));
        }
        let res = core_find_replace(&proj.grid, &params).map_err(ApiError::bad_request)?;
        let mut changed_cells = 0usize;
        let mut matches = Vec::new();
        for (row_idx, (old_row, new_row)) in proj
            .grid
            .rows()
            .iter()
            .zip(res.grid.rows().iter())
            .enumerate()
        {
            let before = old_row.get(input.column).expect("validated col").value();
            let after = new_row.get(input.column).expect("validated col").value();
            if before != after {
                changed_cells += 1;
                if matches.len() < MAX_PRV_DIFF_ROWS {
                    matches.push(json!({
                        "row": row_idx,
                        "before": value_to_json(before),
                        "after": value_to_json(after),
                    }));
                }
            }
        }
        return Ok(Json(json!({
            "column": input.column,
            "dry_run": true,
            "replacements": res.replacements,
            "cells_affected": res.cells_affected,
            "changed_cells": changed_cells,
            "truncated": changed_cells > matches.len(),
            "matches": matches,
        })));
    }
    let mut inner = state.inner.write().await;
    let proj = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let width = proj.grid.column_model().len();
    if input.column >= width {
        return Err(err_col_oob("column", input.column, width));
    }
    let res = core_find_replace(&proj.grid, &params).map_err(ApiError::bad_request)?;
    let mut changes = Vec::new();
    for (row_idx, (old_row, new_row)) in proj
        .grid
        .rows()
        .iter()
        .zip(res.grid.rows().iter())
        .enumerate()
    {
        let before = old_row.get(input.column).expect("validated col").value();
        let after = new_row.get(input.column).expect("validated col").value();
        if before != after {
            changes.push((row_idx, after.clone()));
        }
    }
    let changed_cells = changes.len();
    if !changes.is_empty() {
        let prev = proj.clone();
        let op = Operation::mass_edit(&proj.grid, input.column, changes)
            .map_err(ApiError::bad_request)?;
        proj.history
            .execute(op, &mut proj.grid)
            .map_err(ApiError::bad_request)?;
        if let Err(err) = state.save_project(&name, proj).await {
            *proj = prev;
            return Err(ApiError::internal(err));
        }
    }
    Ok(Json(json!({
        "column": input.column,
        "dry_run": false,
        "replacements": res.replacements,
        "cells_affected": res.cells_affected,
        "changed_cells": changed_cells,
        "history": history_to_json(&proj.history),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CrossXformReq {
    column: usize,
    expression: String,
    target_project: String,
    target_key_column: usize,
    on_error: Option<OnErrorParam>,
    #[serde(default)]
    dry_run: bool,
}

fn build_cross_reg(
    target_name: &str,
    target_grid: &refiners_core::Grid,
    target_key_col: usize,
) -> ApiResult<CrossLookupRegistry> {
    let tgt_width = target_grid.column_model().len();
    if target_key_col >= tgt_width {
        return Err(err_col_oob("target_key_column", target_key_col, tgt_width));
    }
    let mut grid = target_grid.clone();
    grid.column_model_mut()
        .set_key_column_index(target_key_col)
        .map_err(ApiError::bad_request)?;
    let mut reg = CrossLookupRegistry::new();
    reg.register(target_name.to_string(), grid);
    Ok(reg)
}

async fn xform_cross_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<CrossXformReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    xform_cross_impl(state, name, input).await
}

async fn xform_cross_impl(
    state: AppState,
    name: String,
    input: CrossXformReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let target_name = norm_proj(&input.target_project)?;
    let on_error = input
        .on_error
        .unwrap_or(OnErrorParam::FailFast)
        .into_core();
    let opts = TransformOptions { on_error };
    if input.dry_run {
        let inner = state.inner.read().await;
        let src = inner
            .projects
            .get(&name)
            .ok_or_else(|| err_proj_missing(&name))?;
        let tgt = inner
            .projects
            .get(&target_name)
            .ok_or_else(|| err_proj_missing(&target_name))?;
        let src_width = src.grid.column_model().len();
        if input.column >= src_width {
            return Err(err_col_oob("column", input.column, src_width));
        }
        let reg = build_cross_reg(&target_name, &tgt.grid, input.target_key_column)?;
        let vals = transform_column_with_cross(&src.grid, input.column, &input.expression, &opts, &reg)
            .map_err(ApiError::bad_request)?;
        let total_rows = vals.len();
        let mut changed_cells = 0usize;
        let mut rows = Vec::with_capacity(total_rows.min(MAX_PRV_DIFF_ROWS));
        for (row_idx, after) in vals.into_iter().enumerate() {
            let before = src.grid.rows()[row_idx]
                .get(input.column)
                .expect("validated col")
                .value();
            if before != &after {
                changed_cells += 1;
            }
            if rows.len() < MAX_PRV_DIFF_ROWS {
                rows.push(json!({
                    "row": row_idx,
                    "before": value_to_json(before),
                    "after": value_to_json(&after),
                }));
            }
        }
        return Ok(Json(json!({
            "column": input.column,
            "expression": input.expression,
            "target_project": target_name,
            "target_key_column": input.target_key_column,
            "dry_run": true,
            "changed_cells": changed_cells,
            "total_rows": total_rows,
            "truncated": total_rows > rows.len(),
            "rows": rows,
        })));
    }
    let mut inner = state.inner.write().await;
    if !inner.projects.contains_key(&name) {
        return Err(err_proj_missing(&name));
    }
    let tgt_grid = inner
        .projects
        .get(&target_name)
        .ok_or_else(|| err_proj_missing(&target_name))?
        .grid
        .clone();
    let reg = build_cross_reg(&target_name, &tgt_grid, input.target_key_column)?;
    let proj = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| err_proj_missing(&name))?;
    let src_width = proj.grid.column_model().len();
    if input.column >= src_width {
        return Err(err_col_oob("column", input.column, src_width));
    }
    let vals = transform_column_with_cross(&proj.grid, input.column, &input.expression, &opts, &reg)
        .map_err(ApiError::bad_request)?;
    let mut changes = Vec::new();
    for (row_idx, after) in vals.into_iter().enumerate() {
        let before = proj.grid.rows()[row_idx]
            .get(input.column)
            .expect("validated col")
            .value();
        if before != &after {
            changes.push((row_idx, after));
        }
    }
    let changed_cells = changes.len();
    if !changes.is_empty() {
        let prev = proj.clone();
        let op = Operation::mass_edit(&proj.grid, input.column, changes)
            .map_err(ApiError::bad_request)?;
        proj.history
            .execute(op, &mut proj.grid)
            .map_err(ApiError::bad_request)?;
        if let Err(err) = state.save_project(&name, proj).await {
            *proj = prev;
            return Err(ApiError::internal(err));
        }
    }
    Ok(Json(json!({
        "column": input.column,
        "expression": input.expression,
        "target_project": target_name,
        "target_key_column": input.target_key_column,
        "dry_run": false,
        "changed_cells": changed_cells,
        "history": history_to_json(&proj.history),
    })))
}

#[cfg(feature = "differential-snapshots")]
const MAX_SNAP_NAME_LEN: usize = 128;
#[cfg(feature = "differential-snapshots")]
const MAX_SNAP_MSG_BYTES: usize = 1024;

#[cfg(feature = "differential-snapshots")]
fn vld_diff_id(txt: &str, label: &str) -> ApiResult<()> {
    if txt.is_empty() || txt.len() > MAX_SNAP_NAME_LEN {
        return Err(ApiError::bad_request(format!(
            "{label} must be 1..={MAX_SNAP_NAME_LEN} characters"
        )));
    }
    if !txt.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
        return Err(ApiError::bad_request(format!(
            "{label} must contain only ASCII alphanumeric characters and underscores"
        )));
    }
    Ok(())
}

#[cfg(feature = "differential-snapshots")]
fn vld_snap_name(txt: &str) -> ApiResult<()> {
    if txt.is_empty() || txt.len() > MAX_SNAP_NAME_LEN {
        return Err(ApiError::bad_request(format!(
            "snapshot name must be 1..={MAX_SNAP_NAME_LEN} characters"
        )));
    }
    if txt.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "snapshot name must not contain control characters",
        ));
    }
    Ok(())
}

#[cfg(feature = "differential-snapshots")]
fn vld_snap_msg(txt: &str) -> ApiResult<()> {
    if txt.len() > MAX_SNAP_MSG_BYTES {
        return Err(ApiError::bad_request(format!(
            "snapshot message exceeds {MAX_SNAP_MSG_BYTES} bytes"
        )));
    }
    if txt.as_bytes().contains(&0) {
        return Err(ApiError::bad_request(
            "snapshot message must not contain NUL bytes",
        ));
    }
    Ok(())
}

#[cfg(feature = "differential-snapshots")]
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum SnapshotReq {
    Create {
        name: String,
        #[serde(default)]
        message: Option<String>,
    },
    Restore {
        snapshot_id: i64,
    },
}

#[cfg(feature = "differential-snapshots")]
fn open_diff_bridge() -> Result<refiners_core::DuckDbBridge, (StatusCode, String)> {
    let db = refiners_core::DuckDbBridge::new()
        .map_err(|err| (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    db.diff_load_extension()
        .map_err(|err| (StatusCode::NOT_IMPLEMENTED, err.to_string()))?;
    Ok(db)
}

#[cfg(feature = "differential-snapshots")]
async fn list_snaps_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    list_snaps_impl(state, name).await
}

#[cfg(feature = "differential-snapshots")]
async fn list_snaps_impl(state: AppState, name: String) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    {
        let inner = state.inner.read().await;
        if !inner.projects.contains_key(&name) {
            return Err(err_proj_missing(&name));
        }
    }
    vld_diff_id(&name, "project name")?;
    let db_name = name.clone();
    let snaps = tokio::task::spawn_blocking(move || {
        let db = open_diff_bridge()?;
        let grid = db
            .diff_list_snapshots(&db_name)
            .map_err(|err| (StatusCode::BAD_REQUEST, err.to_string()))?;
        Ok::<GridDto, (StatusCode, String)>(grid_to_dto(&grid))
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(|(sts, msg)| ApiError::new(sts, msg))?;
    Ok(Json(json!({
        "project": name,
        "snapshots": snaps,
    })))
}

#[cfg(feature = "differential-snapshots")]
async fn manage_snap_rt(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<SnapshotReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    manage_snap_impl(state, name, input).await
}

#[cfg(feature = "differential-snapshots")]
async fn manage_snap_impl(
    state: AppState,
    name: String,
    input: SnapshotReq,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    {
        let inner = state.inner.read().await;
        if !inner.projects.contains_key(&name) {
            return Err(err_proj_missing(&name));
        }
    }
    vld_diff_id(&name, "project name")?;
    match input {
        SnapshotReq::Create {
            name: snap_name,
            message,
        } => {
            vld_snap_name(&snap_name)?;
            if let Some(ref msg) = message {
                vld_snap_msg(msg)?;
            }
            let db_name = name.clone();
            let snap_copy = snap_name.clone();
            let msg_copy = message.clone();
            tokio::task::spawn_blocking(move || {
                let db = open_diff_bridge()?;
                db.diff_create_snapshot(&db_name, &snap_copy, msg_copy.as_deref())
                    .map_err(|err| (StatusCode::BAD_REQUEST, err.to_string()))
            })
            .await
            .map_err(ApiError::internal)?
            .map_err(|(sts, msg)| ApiError::new(sts, msg))?;
            Ok(Json(json!({
                "project": name,
                "action": "create",
                "name": snap_name,
                "message": message,
                "status": "created",
            })))
        }
        SnapshotReq::Restore { snapshot_id } => {
            if snapshot_id < 0 {
                return Err(ApiError::bad_request("snapshot_id must be non-negative"));
            }
            let db_name = name.clone();
            tokio::task::spawn_blocking(move || {
                let db = open_diff_bridge()?;
                db.diff_restore(&db_name, snapshot_id)
                    .map_err(|err| (StatusCode::BAD_REQUEST, err.to_string()))
            })
            .await
            .map_err(ApiError::internal)?
            .map_err(|(sts, msg)| ApiError::new(sts, msg))?;
            Ok(Json(json!({
                "project": name,
                "action": "restore",
                "snapshot_id": snapshot_id,
                "status": "restored",
            })))
        }
    }
}

// ----- Database hub & relational schema routes -----

const DEFAULT_DB_MIN_OVERLAP: f64 = 0.5;
const DEFAULT_DB_MAX_FK_CANDS: usize = 50;
const MAX_DB_FK_CANDS: usize = 500;
#[cfg(not(feature = "duckdb-native"))]
const ERR_DUCKDB_DISABLED: &str = "native DuckDB support is disabled in this build";

fn dfl_db_limit() -> usize {
    db_hub::MAX_DB_LIMIT
}

fn dfl_db_min_overlap() -> f64 {
    DEFAULT_DB_MIN_OVERLAP
}

fn dfl_db_max_fk_cands() -> usize {
    DEFAULT_DB_MAX_FK_CANDS
}

#[cfg(feature = "duckdb-native")]
fn has_duckdb_ext(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("duckdb") || ext.eq_ignore_ascii_case("db"))
}

#[cfg(feature = "duckdb-native")]
fn vld_duckdb_path(state: &AppState, raw: &str) -> ApiResult<std::path::PathBuf> {
    let root = state
        .db_dir
        .as_deref()
        .ok_or_else(|| ApiError::forbidden("db_dir not configured; pass --db-dir <DIR>"))?;
    let path = std::path::Path::new(raw);
    db_hub::vld_table_path(path).map_err(ApiError::bad_request)?;
    if raw.ends_with('/') || raw.ends_with('\\') {
        return Err(ApiError::bad_request(
            "database path must refer to a file, not a directory",
        ));
    }
    if !has_duckdb_ext(path) {
        return Err(ApiError::bad_request(
            "database path must have a .duckdb or .db extension",
        ));
    }
    let canonical_root = std::fs::canonicalize(root)
        .map_err(|_| ApiError::forbidden("configured db_dir is unavailable"))?;
    if !canonical_root.is_dir() {
        return Err(ApiError::forbidden("configured db_dir is not a directory"));
    }
    let rel = if path.is_absolute() {
        path.strip_prefix(&canonical_root)
            .or_else(|_| path.strip_prefix(root))
            .map_err(|_| ApiError::forbidden("database path is outside configured db_dir"))?
    } else {
        path
    };
    if rel.as_os_str().is_empty() {
        return Err(ApiError::bad_request(
            "database path must refer to a file, not a directory",
        ));
    }
    let mut cur = canonical_root.clone();
    for comp in rel.components() {
        match comp {
            std::path::Component::CurDir => continue,
            std::path::Component::Normal(seg) => {
                cur.push(seg);
                match std::fs::symlink_metadata(&cur) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        return Err(ApiError::forbidden("database path must not contain symlinks"));
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => {
                        return Err(ApiError::bad_request(format!(
                            "cannot inspect database path: {err}"
                        )));
                    }
                }
            }
            _ => return Err(ApiError::bad_request("invalid database path component")),
        }
    }
    let parent = cur
        .parent()
        .ok_or_else(|| ApiError::bad_request("database path has no parent directory"))?;
    let file_name = cur
        .file_name()
        .ok_or_else(|| ApiError::bad_request("database path has no file name"))?;
    let canonical_parent = std::fs::canonicalize(parent)
        .map_err(|_| ApiError::bad_request("database parent directory does not exist"))?;
    if !canonical_parent.starts_with(&canonical_root) {
        return Err(ApiError::forbidden(
            "database path is outside configured db_dir",
        ));
    }
    let resolved = canonical_parent.join(file_name);
    if !resolved.starts_with(&canonical_root) {
        return Err(ApiError::forbidden(
            "database path is outside configured db_dir",
        ));
    }
    if !has_duckdb_ext(&resolved) {
        return Err(ApiError::bad_request(
            "resolved database path must have a .duckdb or .db extension",
        ));
    }
    if let Ok(meta) = std::fs::symlink_metadata(&resolved) {
        if meta.file_type().is_symlink() {
            return Err(ApiError::forbidden("database path must not be a symlink"));
        }
        if !meta.file_type().is_file() {
            return Err(ApiError::bad_request("database path is not a regular file"));
        }
    }
    Ok(resolved)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(feature = "duckdb-native"), allow(dead_code))]
struct DbTablesReq {
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(feature = "duckdb-native"), allow(dead_code))]
struct DbReadReq {
    path: String,
    table: String,
    project: String,
    #[serde(default = "dfl_db_limit")]
    limit: usize,
    #[serde(default)]
    overwrite: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(feature = "duckdb-native"), allow(dead_code))]
struct DbWriteReq {
    project: String,
    path: String,
    table: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(feature = "duckdb-native"), allow(dead_code))]
struct DbKeysReq {
    path: String,
    table: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(feature = "duckdb-native"), allow(dead_code))]
struct DbConvertReq {
    path: String,
    table: String,
    #[serde(default)]
    dst_path: Option<String>,
    #[serde(default)]
    dst_table: Option<String>,
    #[serde(default)]
    target_dialect: Option<String>,
    #[serde(default = "dfl_db_limit")]
    limit: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DbFkCheckReq {
    child_cols: Vec<String>,
    parent_project: String,
    #[serde(default)]
    parent_table_name: Option<String>,
    parent_cols: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DbSchemaValReq {
    project: String,
    #[serde(default)]
    table_name: Option<String>,
    #[serde(default)]
    pk_cols: Vec<String>,
    #[serde(default)]
    fk: Option<DbFkCheckReq>,
    #[serde(default)]
    dialect: Option<String>,
    #[serde(default)]
    include_ddl: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DbInferFkReq {
    project_a: String,
    project_b: String,
    #[serde(default = "dfl_db_min_overlap")]
    min_overlap: f64,
    #[serde(default = "dfl_db_max_fk_cands")]
    max_candidates: usize,
}

fn db_col_type_str(col_type: db_schema::DbColType) -> &'static str {
    match col_type {
        db_schema::DbColType::Text => "text",
        db_schema::DbColType::Integer => "integer",
        db_schema::DbColType::Double => "double",
        db_schema::DbColType::Boolean => "boolean",
        db_schema::DbColType::Timestamp => "timestamp",
    }
}

fn resolve_col_idxs(grid: &refiners_core::Grid, names: &[String]) -> ApiResult<Vec<usize>> {
    let model = grid.column_model();
    let mut idxs = Vec::with_capacity(names.len());
    for name in names {
        let idx = model
            .index_of(name)
            .map_err(|err| ApiError::bad_request(err.to_string()))?;
        idxs.push(idx);
    }
    Ok(idxs)
}

async fn db_backends_rt() -> Json<Value> {
    db_backends_impl()
}

fn db_backends_impl() -> Json<Value> {
    let backends: Vec<Value> = db_hub::enabled_db_backends()
        .into_iter()
        .map(|(name, enabled)| json!({ "name": name, "enabled": enabled }))
        .collect();
    Json(json!({
        "backends": backends,
        "loopback_only": true,
    }))
}

async fn db_tables_rt(
    State(state): State<AppState>,
    Json(req): Json<DbTablesReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    db_tables_impl(state, req).await
}

#[cfg(feature = "duckdb-native")]
async fn db_tables_impl(state: AppState, req: DbTablesReq) -> ApiResult<Json<Value>> {
    let path = vld_duckdb_path(&state, &req.path)?;
    let tables = tokio::task::spawn_blocking(move || db_hub::duckdb_list_tables(&path))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({
        "path": req.path,
        "tables": tables,
    })))
}

#[cfg(not(feature = "duckdb-native"))]
async fn db_tables_impl(_state: AppState, _req: DbTablesReq) -> ApiResult<Json<Value>> {
    Err(ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        ERR_DUCKDB_DISABLED,
    ))
}

async fn db_read_rt(
    State(state): State<AppState>,
    Json(req): Json<DbReadReq>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    db_read_impl(state, req).await
}

#[cfg(feature = "duckdb-native")]
async fn db_read_impl(
    state: AppState,
    req: DbReadReq,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let path = vld_duckdb_path(&state, &req.path)?;
    db_hub::vld_db_ident(&req.table).map_err(ApiError::bad_request)?;
    let proj_name = norm_proj(&req.project)?;
    let eff_limit = req.limit.min(db_hub::MAX_DB_LIMIT);
    let tbl_copy = req.table.clone();
    let grid =
        tokio::task::spawn_blocking(move || db_hub::duckdb_read_table(&path, &tbl_copy, eff_limit))
            .await
            .map_err(ApiError::internal)?
            .map_err(ApiError::bad_request)?;
    let rows = grid.len();
    let cols = grid.column_model().len();
    let mut inner = state.inner.write().await;
    let existed = inner.projects.contains_key(&proj_name);
    if existed && !req.overwrite {
        return Err(ApiError::conflict(format!(
            "project {proj_name:?} already exists"
        )));
    }
    let proj = Project {
        grid,
        history: History::new(),
        protection_mapping: None,
    };
    state
        .save_project(&proj_name, &proj)
        .await
        .map_err(ApiError::internal)?;
    inner.projects.insert(proj_name.clone(), proj);
    let sts = if existed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((
        sts,
        Json(json!({
            "project": proj_name,
            "table": req.table,
            "rows": rows,
            "columns": cols,
            "limit": eff_limit,
            "overwritten": existed,
        })),
    ))
}

#[cfg(not(feature = "duckdb-native"))]
async fn db_read_impl(
    _state: AppState,
    _req: DbReadReq,
) -> ApiResult<(StatusCode, Json<Value>)> {
    Err(ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        ERR_DUCKDB_DISABLED,
    ))
}

async fn db_write_rt(
    State(state): State<AppState>,
    Json(req): Json<DbWriteReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    db_write_impl(state, req).await
}

#[cfg(feature = "duckdb-native")]
async fn db_write_impl(state: AppState, req: DbWriteReq) -> ApiResult<Json<Value>> {
    let proj_name = norm_proj(&req.project)?;
    let path = vld_duckdb_path(&state, &req.path)?;
    db_hub::vld_db_ident(&req.table).map_err(ApiError::bad_request)?;
    let grid = {
        let inner = state.inner.read().await;
        inner
            .projects
            .get(&proj_name)
            .ok_or_else(|| err_proj_missing(&proj_name))?
            .grid
            .clone()
    };
    let tbl_copy = req.table.clone();
    let written = tokio::task::spawn_blocking(move || {
        db_hub::duckdb_write_table(&path, &tbl_copy, &grid)
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::bad_request)?;
    Ok(Json(json!({
        "project": proj_name,
        "path": req.path,
        "table": req.table,
        "rows_written": written,
    })))
}

#[cfg(not(feature = "duckdb-native"))]
async fn db_write_impl(_state: AppState, _req: DbWriteReq) -> ApiResult<Json<Value>> {
    Err(ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        ERR_DUCKDB_DISABLED,
    ))
}

async fn db_keys_rt(
    State(state): State<AppState>,
    Json(req): Json<DbKeysReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    db_keys_impl(state, req).await
}

#[cfg(feature = "duckdb-native")]
async fn db_keys_impl(state: AppState, req: DbKeysReq) -> ApiResult<Json<Value>> {
    let path = vld_duckdb_path(&state, &req.path)?;
    db_hub::vld_db_ident(&req.table).map_err(ApiError::bad_request)?;
    let tbl_copy = req.table.clone();
    let keys =
        tokio::task::spawn_blocking(move || db_hub::duckdb_introspect_keys(&path, &tbl_copy))
            .await
            .map_err(ApiError::internal)?
            .map_err(ApiError::bad_request)?;
    let val = serde_json::to_value(keys).map_err(ApiError::internal)?;
    Ok(Json(val))
}

#[cfg(not(feature = "duckdb-native"))]
async fn db_keys_impl(_state: AppState, _req: DbKeysReq) -> ApiResult<Json<Value>> {
    Err(ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        ERR_DUCKDB_DISABLED,
    ))
}

async fn db_convert_rt(
    State(state): State<AppState>,
    Json(req): Json<DbConvertReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    db_convert_impl(state, req).await
}

#[cfg(feature = "duckdb-native")]
async fn db_convert_impl(state: AppState, req: DbConvertReq) -> ApiResult<Json<Value>> {
    let src_path = vld_duckdb_path(&state, &req.path)?;
    db_hub::vld_db_ident(&req.table).map_err(ApiError::bad_request)?;
    let eff_limit = req.limit.min(db_hub::MAX_DB_LIMIT);
    let has_dst = req.dst_path.is_some() || req.dst_table.is_some();
    match (has_dst, req.target_dialect) {
        (true, Some(_)) => Err(ApiError::bad_request(
            "specify either target_dialect or dst_path/dst_table, not both",
        )),
        (true, None) => {
            let dst_raw = req
                .dst_path
                .ok_or_else(|| ApiError::bad_request("dst_path is required with dst_table"))?;
            let dst_tbl = req
                .dst_table
                .ok_or_else(|| ApiError::bad_request("dst_table is required with dst_path"))?;
            let dst_path = vld_duckdb_path(&state, &dst_raw)?;
            db_hub::vld_db_ident(&dst_tbl).map_err(ApiError::bad_request)?;
            let src_tbl = req.table.clone();
            let dst_tbl_copy = dst_tbl.clone();
            let written = tokio::task::spawn_blocking(move || {
                db_hub::duckdb_convert_table(&src_path, &src_tbl, &dst_path, &dst_tbl_copy, eff_limit)
            })
            .await
            .map_err(ApiError::internal)?
            .map_err(ApiError::bad_request)?;
            Ok(Json(json!({
                "mode": "table",
                "src_table": req.table,
                "dst_path": dst_raw,
                "dst_table": dst_tbl,
                "rows_written": written,
                "limit": eff_limit,
            })))
        }
        (false, Some(dialect)) => {
            let kind = db_hub::DbKind::parse(&dialect).map_err(ApiError::bad_request)?;
            let src_tbl = req.table.clone();
            let sql = tokio::task::spawn_blocking(move || {
                db_hub::duckdb_export_table_sql(&src_path, &src_tbl, kind.as_str(), eff_limit)
            })
            .await
            .map_err(ApiError::internal)?
            .map_err(ApiError::bad_request)?;
            Ok(Json(json!({
                "mode": "sql",
                "table": req.table,
                "target_dialect": kind.as_str(),
                "limit": eff_limit,
                "sql": sql,
            })))
        }
        (false, None) => Err(ApiError::bad_request(
            "specify either target_dialect for SQL export or both dst_path and dst_table for table conversion",
        )),
    }
}

#[cfg(not(feature = "duckdb-native"))]
async fn db_convert_impl(_state: AppState, _req: DbConvertReq) -> ApiResult<Json<Value>> {
    Err(ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        ERR_DUCKDB_DISABLED,
    ))
}

async fn db_schema_val_rt(
    State(state): State<AppState>,
    Json(req): Json<DbSchemaValReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    db_schema_val_impl(state, req).await
}

async fn db_schema_val_impl(state: AppState, req: DbSchemaValReq) -> ApiResult<Json<Value>> {
    let proj_name = norm_proj(&req.project)?;
    let parent_name = match &req.fk {
        Some(fk) => Some(norm_proj(&fk.parent_project)?),
        None => None,
    };
    let (grid, parent_grid) = {
        let inner = state.inner.read().await;
        let child = inner
            .projects
            .get(&proj_name)
            .ok_or_else(|| err_proj_missing(&proj_name))?
            .grid
            .clone();
        let parent = match &parent_name {
            Some(pname) => Some(
                inner
                    .projects
                    .get(pname)
                    .ok_or_else(|| err_proj_missing(pname))?
                    .grid
                    .clone(),
            ),
            None => None,
        };
        (child, parent)
    };
    let tbl_name = req.table_name.unwrap_or_else(|| proj_name.clone());
    let summary = db_schema::summarize_table(&tbl_name, &grid, &req.pk_cols)
        .map_err(ApiError::bad_request)?;
    let pk_val = if req.pk_cols.is_empty() {
        Value::Null
    } else {
        let pk_idxs = resolve_col_idxs(&grid, &req.pk_cols)?;
        let rpt = db_schema::validate_primary_key(&tbl_name, &grid, &pk_idxs)
            .map_err(ApiError::bad_request)?;
        json!({
            "table_name": rpt.table_name,
            "pk_cols": rpt.pk_cols,
            "total_rows": rpt.total_rows,
            "null_rows": rpt.null_rows,
            "dup_groups": rpt.dup_groups,
            "dup_rows": rpt.dup_rows,
            "sample_dup_keys": rpt.sample_dup_keys,
            "is_valid": rpt.is_valid,
        })
    };
    let fk_val = match (req.fk, parent_name, parent_grid) {
        (Some(fk_req), Some(pname), Some(pgrid)) => {
            let child_idxs = resolve_col_idxs(&grid, &fk_req.child_cols)?;
            let parent_idxs = resolve_col_idxs(&pgrid, &fk_req.parent_cols)?;
            let ptbl_name = fk_req.parent_table_name.unwrap_or(pname);
            let rpt = db_schema::validate_foreign_key(
                &tbl_name,
                &grid,
                &child_idxs,
                &ptbl_name,
                &pgrid,
                &parent_idxs,
            )
            .map_err(ApiError::bad_request)?;
            json!({
                "child_table": rpt.fk.child_table,
                "child_cols": rpt.fk.child_cols,
                "parent_table": rpt.fk.parent_table,
                "parent_cols": rpt.fk.parent_cols,
                "child_rows": rpt.child_rows,
                "null_rows": rpt.null_rows,
                "matched_rows": rpt.matched_rows,
                "orphan_rows": rpt.orphan_rows,
                "sample_orphans": rpt.sample_orphans,
                "is_valid": rpt.is_valid,
            })
        }
        _ => Value::Null,
    };
    let (dialect_out, ddl_out) = if req.include_ddl || req.dialect.is_some() {
        let dialect = db_schema::DbDialect::parse(req.dialect.as_deref().unwrap_or("duckdb"))
            .map_err(ApiError::bad_request)?;
        let ddl = db_schema::render_create_table_ddl(&summary, dialect)
            .map_err(ApiError::bad_request)?;
        (json!(dialect.as_str()), json!(ddl))
    } else {
        (Value::Null, Value::Null)
    };
    let cols_json: Vec<Value> = summary
        .columns
        .iter()
        .map(|col| {
            json!({
                "name": col.name,
                "col_type": db_col_type_str(col.col_type),
                "nullable": col.nullable,
            })
        })
        .collect();
    Ok(Json(json!({
        "project": proj_name,
        "summary": {
            "name": summary.name,
            "row_count": summary.row_count,
            "columns": cols_json,
            "primary_key": summary.primary_key,
        },
        "pk_validation": pk_val,
        "fk_validation": fk_val,
        "dialect": dialect_out,
        "ddl": ddl_out,
    })))
}

async fn db_infer_fk_rt(
    State(state): State<AppState>,
    Json(req): Json<DbInferFkReq>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    db_infer_fk_impl(state, req).await
}

async fn db_infer_fk_impl(state: AppState, req: DbInferFkReq) -> ApiResult<Json<Value>> {
    let name_a = norm_proj(&req.project_a)?;
    let name_b = norm_proj(&req.project_b)?;
    if name_a == name_b {
        return Err(ApiError::bad_request(
            "project_a and project_b must be different projects",
        ));
    }
    if !req.min_overlap.is_finite() || !(0.0..=1.0).contains(&req.min_overlap) {
        return Err(ApiError::bad_request(
            "min_overlap must be a finite number between 0.0 and 1.0",
        ));
    }
    let eff_max = req.max_candidates.min(MAX_DB_FK_CANDS);
    let (grid_a, grid_b) = {
        let inner = state.inner.read().await;
        let ga = inner
            .projects
            .get(&name_a)
            .ok_or_else(|| err_proj_missing(&name_a))?
            .grid
            .clone();
        let gb = inner
            .projects
            .get(&name_b)
            .ok_or_else(|| err_proj_missing(&name_b))?
            .grid
            .clone();
        (ga, gb)
    };
    let cands = db_schema::infer_fk_candidates(
        &[(&name_a, &grid_a), (&name_b, &grid_b)],
        req.min_overlap,
        eff_max,
    );
    let cands_json: Vec<Value> = cands
        .into_iter()
        .map(|cand| {
            json!({
                "child_table": cand.child_table,
                "child_col": cand.child_col,
                "parent_table": cand.parent_table,
                "parent_col": cand.parent_col,
                "matched_unique": cand.matched_unique,
                "total_unique": cand.total_unique,
                "overlap_ratio": cand.overlap_ratio,
            })
        })
        .collect();
    Ok(Json(json!({
        "projects": [name_a, name_b],
        "min_overlap": req.min_overlap,
        "max_candidates": eff_max,
        "candidates": cands_json,
    })))
}

// ----- Paged rows with single- and multi-key sorting -----

const DEFAULT_ROWS_PAGE_LIMIT: usize = 50;
const MAX_ROWS_PAGE_LIMIT: usize = 1_000;
const MAX_SORT_KEYS: usize = 16;

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum SortDirectionParam {
    #[default]
    #[serde(alias = "ascending")]
    Asc,
    #[serde(alias = "descending")]
    Desc,
}

impl SortDirectionParam {
    fn into_core(self) -> SortDirection {
        match self {
            Self::Asc => SortDirection::Ascending,
            Self::Desc => SortDirection::Descending,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SortKeyParam {
    column: usize,
    #[serde(default)]
    direction: SortDirectionParam,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RowsQuery {
    offset: Option<usize>,
    limit: Option<usize>,
    sort_column: Option<usize>,
    sort_dir: Option<SortDirectionParam>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RowsRequest {
    offset: Option<usize>,
    limit: Option<usize>,
    sort_column: Option<usize>,
    sort_dir: Option<SortDirectionParam>,
    sorting: Option<Vec<SortKeyParam>>,
}

async fn get_rows(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Query(query): Query<RowsQuery>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    query_rows_impl(
        state,
        name,
        RowsRequest {
            offset: query.offset,
            limit: query.limit,
            sort_column: query.sort_column,
            sort_dir: query.sort_dir,
            sorting: None,
        },
    )
    .await
}

async fn query_rows(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<RowsRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    query_rows_impl(state, name, input).await
}

async fn query_rows_impl(
    state: AppState,
    name: String,
    input: RowsRequest,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;

    let keys: Vec<SortKey> = match input.sorting {
        Some(list) if !list.is_empty() => {
            if list.len() > MAX_SORT_KEYS {
                return Err(ApiError::bad_request(format!(
                    "sorting accepts at most {MAX_SORT_KEYS} keys (got {})",
                    list.len()
                )));
            }
            list.into_iter()
                .map(|k| SortKey {
                    column: k.column,
                    direction: k.direction.into_core(),
                })
                .collect()
        }
        _ => match input.sort_column {
            Some(column) => vec![SortKey {
                column,
                direction: input.sort_dir.unwrap_or_default().into_core(),
            }],
            None => Vec::new(),
        },
    };

    let grid = &project.grid;
    let total_rows = grid.len();
    let offset = input.offset.unwrap_or(0);
    let limit = input
        .limit
        .unwrap_or(DEFAULT_ROWS_PAGE_LIMIT)
        .clamp(1, MAX_ROWS_PAGE_LIMIT);

    let grid_rows = grid.rows();
    let rows: Vec<Value> = if keys.is_empty() {
        let start = offset.min(total_rows);
        let end = start.saturating_add(limit).min(total_rows);
        (start..end)
            .map(|row_idx| {
                let cells: Vec<Value> = grid_rows[row_idx]
                    .cells()
                    .iter()
                    .map(|c| value_to_json(c.value()))
                    .collect();
                json!({ "row": row_idx, "cells": cells })
            })
            .collect()
    } else {
        let ordered = sorted_grid_row_indices(grid, &keys).map_err(ApiError::bad_request)?;
        ordered
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|row_idx| {
                let cells: Vec<Value> = grid_rows[row_idx]
                    .cells()
                    .iter()
                    .map(|c| value_to_json(c.value()))
                    .collect();
                json!({ "row": row_idx, "cells": cells })
            })
            .collect()
    };

    Ok(Json(json!({
        "columns": grid.column_model().names(),
        "total_rows": total_rows,
        "offset": offset,
        "limit": limit,
        "rows": rows,
    })))
}

// ----- Column profiling & read-only project recon summary -----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileRequest {
    column: usize,
    top_n: Option<usize>,
}

async fn profile_column_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<ProfileRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    profile_column_impl(state, name, input).await
}

async fn profile_column_impl(
    state: AppState,
    name: String,
    input: ProfileRequest,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let top_n = input.top_n.unwrap_or(DEFAULT_TOP_N).clamp(1, 100);
    let profile = core_profile_column(&project.grid, input.column, top_n)
        .map_err(ApiError::bad_request)?;
    let null_percent = profile.null_percent();
    let blank_percent = profile.blank_percent();
    let error_percent = profile.error_percent();
    let has_issues = profile.has_issues();
    Ok(Json(json!({
        "name": profile.name,
        "index": profile.index,
        "total_rows": profile.total_rows,
        "null_count": profile.null_count,
        "empty_count": profile.empty_count,
        "whitespace_count": profile.whitespace_count,
        "error_count": profile.error_count,
        "distinct_count": profile.distinct_count,
        "null_percent": null_percent,
        "blank_percent": blank_percent,
        "error_percent": error_percent,
        "has_issues": has_issues,
        "inferred_type": profile.inferred_type,
        "top_values": profile
            .top_values
            .into_iter()
            .map(|(value, count)| json!({ "value": value, "count": count }))
            .collect::<Vec<_>>(),
        "numeric_stats": profile.numeric_stats.map(numeric_stats_json),
    })))
}

async fn get_project_recon(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    get_project_recon_impl(state, name).await
}

async fn get_project_recon_impl(state: AppState, name: String) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let col_names = project.grid.column_model().names();
    let mut columns = Vec::with_capacity(col_names.len());
    for (col_idx, col_name) in col_names.iter().enumerate() {
        let j = judgment_facet(&project.grid, col_idx).map_err(ApiError::bad_request)?;
        let scores = best_score_facet_with_buckets(&project.grid, col_idx, DEFAULT_BUCKET_COUNT)
            .map_err(ApiError::bad_request)?;
        columns.push(json!({
            "column": col_idx,
            "name": col_name,
            "judgment": {
                "no_recon": j.no_recon,
                "none": j.none,
                "matched": j.matched,
                "new": j.new,
                "error": j.error,
            },
            "best_score": numeric_stats_json(scores),
        }));
    }
    Ok(Json(json!({
        "name": name,
        "read_only": true,
        "columns": columns,
    })))
}

// ----- Bounded cross-project hash lookup -----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CrossLookupRequest {
    source_column: usize,
    target_project: String,
    target_key_column: usize,
    target_value_column: usize,
    offset: Option<usize>,
    limit: Option<usize>,
}

async fn cross_lookup_route(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<CrossLookupRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    cross_lookup_impl(state, name, input).await
}

async fn cross_lookup_impl(
    state: AppState,
    name: String,
    input: CrossLookupRequest,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let target_name = norm_proj(&input.target_project)?;
    let inner = state.inner.read().await;
    let source = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let target = inner
        .projects
        .get(&target_name)
        .ok_or_else(|| ApiError::not_found(format!("project {target_name:?} does not exist")))?;

    let src_width = source.grid.column_model().len();
    if input.source_column >= src_width {
        return Err(ApiError::bad_request(format!(
            "source_column {} out of bounds (len {src_width})",
            input.source_column
        )));
    }
    let tgt_width = target.grid.column_model().len();
    if input.target_value_column >= tgt_width {
        return Err(ApiError::bad_request(format!(
            "target_value_column {} out of bounds (len {tgt_width})",
            input.target_value_column
        )));
    }

    let index = CrossLookupIndex::build(&target.grid, input.target_key_column)
        .map_err(ApiError::bad_request)?;

    let src_rows = source.grid.rows();
    let total_rows = src_rows.len();
    let offset = input.offset.unwrap_or(0);
    let limit = input
        .limit
        .unwrap_or(DEFAULT_ROWS_PAGE_LIMIT)
        .clamp(1, MAX_ROWS_PAGE_LIMIT);
    let start = offset.min(total_rows);
    let end = start.saturating_add(limit).min(total_rows);

    let mut results = Vec::with_capacity(end.saturating_sub(start));
    for (row_idx, row) in src_rows[start..end].iter().enumerate() {
        let key = row
            .get(input.source_column)
            .map(|c| c.value())
            .unwrap_or(&refiners_core::CellValue::Null);
        let matches = index
            .lookup_values(&target.grid, key, input.target_value_column)
            .map_err(ApiError::bad_request)?;
        results.push(json!({
            "row": start + row_idx,
            "key": value_to_json(key),
            "matches": matches.iter().map(value_to_json).collect::<Vec<_>>(),
        }));
    }

    Ok(Json(json!({
        "source_project": name,
        "target_project": target_name,
        "source_column": input.source_column,
        "target_key_column": input.target_key_column,
        "target_value_column": input.target_value_column,
        "max_matches_per_key": MAX_CROSS_LOOKUP_MATCHES,
        "total_rows": total_rows,
        "offset": offset,
        "limit": limit,
        "results": results,
    })))
}

// ----- Core facet engines -----

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum FacetRequest {
    Text { column: usize, limit: Option<usize> },
    Numeric { column: usize, buckets: Option<usize> },
    Boolean { column: usize },
    Judgment { column: usize },
    BestScore { column: usize, buckets: Option<usize> },
    Blank { column: usize },
    Duplicates { column: usize, limit: Option<usize> },
    Word { column: usize, limit: Option<usize> },
    TextLength { column: usize },
    CellType { column: usize },
    HiddenChar { column: usize },
    Star,
    Flag,
}

fn numeric_stats_json(stats: refiners_core::facet::NumericFacetStats) -> Value {
    json!({
        "count": stats.count,
        "null_count": stats.null_count,
        "non_numeric_count": stats.non_numeric_count,
        "min": if stats.min.is_finite() { json!(stats.min) } else { Value::Null },
        "max": if stats.max.is_finite() { json!(stats.max) } else { Value::Null },
        "mean": if stats.mean.is_finite() { json!(stats.mean) } else { Value::Null },
        "buckets": stats.buckets.into_iter().map(|(lo, hi, c)| json!({"lo": lo, "hi": hi, "count": c})).collect::<Vec<_>>(),
    })
}

async fn compute_facet(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<FacetRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    compute_facet_impl(state, name, input).await
}

async fn compute_facet_impl(
    state: AppState,
    name: String,
    input: FacetRequest,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let grid = &project.grid;
    let payload = match input {
        FacetRequest::Text { column, limit } => {
            let mut items = text_facet(grid, column).map_err(ApiError::bad_request)?;
            let total_choices = items.len();
            if let Some(cap) = limit {
                items.truncate(cap.clamp(1, 10_000));
            }
            json!({
                "type": "text",
                "column": column,
                "total_choices": total_choices,
                "choices": items.into_iter().map(|(v, c)| json!({"value": v, "count": c})).collect::<Vec<_>>(),
            })
        }
        FacetRequest::Numeric { column, buckets } => {
            let count = buckets.unwrap_or(DEFAULT_BUCKET_COUNT).clamp(1, 1_000);
            let stats = numeric_facet_with_buckets(grid, column, count)
                .map_err(ApiError::bad_request)?;
            json!({ "type": "numeric", "column": column, "stats": numeric_stats_json(stats) })
        }
        FacetRequest::Boolean { column } => {
            let stats = boolean_facet(grid, column).map_err(ApiError::bad_request)?;
            json!({
                "type": "boolean",
                "column": column,
                "true_count": stats.true_count,
                "false_count": stats.false_count,
                "null_count": stats.null_count,
                "other_count": stats.other_count,
            })
        }
        FacetRequest::Judgment { column } => {
            let stats = judgment_facet(grid, column).map_err(ApiError::bad_request)?;
            json!({
                "type": "judgment",
                "column": column,
                "no_recon": stats.no_recon,
                "none": stats.none,
                "matched": stats.matched,
                "new": stats.new,
                "error": stats.error,
            })
        }
        FacetRequest::BestScore { column, buckets } => {
            let count = buckets.unwrap_or(DEFAULT_BUCKET_COUNT).clamp(1, 1_000);
            let stats = best_score_facet_with_buckets(grid, column, count)
                .map_err(ApiError::bad_request)?;
            json!({ "type": "best_score", "column": column, "stats": numeric_stats_json(stats) })
        }
        FacetRequest::Blank { column } => {
            let stats = blank_facet(grid, column).map_err(ApiError::bad_request)?;
            json!({
                "type": "blank",
                "column": column,
                "null_count": stats.null_count,
                "empty_count": stats.empty_count,
                "whitespace_count": stats.whitespace_count,
                "non_blank_count": stats.non_blank_count,
                "total_blank": stats.total_blank(),
            })
        }
        FacetRequest::Duplicates { column, limit } => {
            let mut items = duplicates_facet(grid, column).map_err(ApiError::bad_request)?;
            let total_choices = items.len();
            if let Some(cap) = limit {
                items.truncate(cap.clamp(1, 10_000));
            }
            json!({
                "type": "duplicates",
                "column": column,
                "total_choices": total_choices,
                "choices": items.into_iter().map(|(v, c)| json!({"value": v, "count": c})).collect::<Vec<_>>(),
            })
        }
        FacetRequest::Word { column, limit } => {
            let mut items = word_facet(grid, column).map_err(ApiError::bad_request)?;
            let total_choices = items.len();
            if let Some(cap) = limit {
                items.truncate(cap.clamp(1, 10_000));
            }
            json!({
                "type": "word",
                "column": column,
                "total_choices": total_choices,
                "choices": items.into_iter().map(|(v, c)| json!({"value": v, "count": c})).collect::<Vec<_>>(),
            })
        }
        FacetRequest::TextLength { column } => {
            let stats = text_length_facet(grid, column).map_err(ApiError::bad_request)?;
            json!({ "type": "text_length", "column": column, "stats": numeric_stats_json(stats) })
        }
        FacetRequest::CellType { column } => {
            let stats = cell_type_facet(grid, column).map_err(ApiError::bad_request)?;
            json!({
                "type": "cell_type",
                "column": column,
                "null_count": stats.null_count,
                "string_count": stats.string_count,
                "number_count": stats.number_count,
                "boolean_count": stats.boolean_count,
                "date_count": stats.date_count,
                "error_count": stats.error_count,
            })
        }
        FacetRequest::HiddenChar { column } => {
            let stats = hidden_char_facet(grid, column).map_err(ApiError::bad_request)?;
            json!({
                "type": "hidden_char",
                "column": column,
                "with_hidden": stats.with_hidden,
                "without_hidden": stats.without_hidden,
                "null_count": stats.null_count,
            })
        }
        FacetRequest::Star => {
            let stats = star_facet(grid);
            json!({ "type": "star", "starred": stats.starred, "unstarred": stats.unstarred })
        }
        FacetRequest::Flag => {
            let stats = flag_facet(grid);
            json!({ "type": "flag", "flagged": stats.flagged, "unflagged": stats.unflagged })
        }
    };
    Ok(Json(payload))
}

// ----- Clustering & merge -----

#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
enum ClusterRequest {
    Fingerprint {
        column: usize,
        #[serde(default)]
        include_singletons: bool,
    },
    NgramFingerprint {
        column: usize,
        n: Option<usize>,
        #[serde(default)]
        include_singletons: bool,
    },
    Cologne {
        column: usize,
        #[serde(default)]
        include_singletons: bool,
    },
    DaitchMokotoff {
        column: usize,
        #[serde(default)]
        include_singletons: bool,
    },
    BeiderMorse {
        column: usize,
        #[serde(default)]
        include_singletons: bool,
    },
    Metaphone3 {
        column: usize,
        #[serde(default)]
        include_singletons: bool,
    },
    Knn {
        column: usize,
        distance: String,
        max_distance: f64,
        block_size: Option<usize>,
        #[serde(default)]
        include_singletons: bool,
    },
}

async fn compute_clusters(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<ClusterRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    compute_clusters_impl(state, name, input).await
}

async fn compute_clusters_impl(
    state: AppState,
    name: String,
    input: ClusterRequest,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let (column, include_singletons, clusters) = match input {
        ClusterRequest::Fingerprint {
            column,
            include_singletons,
        } => (
            column,
            include_singletons,
            cluster_column(&project.grid, column, &Keyer::Fingerprint)
                .map_err(ApiError::bad_request)?,
        ),
        ClusterRequest::NgramFingerprint {
            column,
            n,
            include_singletons,
        } => (
            column,
            include_singletons,
            cluster_column(&project.grid, column, &Keyer::NGramFingerprint(n.unwrap_or(2)))
                .map_err(ApiError::bad_request)?,
        ),
        ClusterRequest::Cologne {
            column,
            include_singletons,
        } => (
            column,
            include_singletons,
            cluster_column(&project.grid, column, &Keyer::Cologne)
                .map_err(ApiError::bad_request)?,
        ),
        ClusterRequest::DaitchMokotoff {
            column,
            include_singletons,
        } => (
            column,
            include_singletons,
            cluster_column(&project.grid, column, &Keyer::DaitchMokotoff)
                .map_err(ApiError::bad_request)?,
        ),
        ClusterRequest::BeiderMorse {
            column,
            include_singletons,
        } => (
            column,
            include_singletons,
            cluster_column(&project.grid, column, &Keyer::BeiderMorse)
                .map_err(ApiError::bad_request)?,
        ),
        ClusterRequest::Metaphone3 {
            column,
            include_singletons,
        } => (
            column,
            include_singletons,
            cluster_column(&project.grid, column, &Keyer::Metaphone3)
                .map_err(ApiError::bad_request)?,
        ),
        ClusterRequest::Knn {
            column,
            distance,
            max_distance,
            block_size,
            include_singletons,
        } => {
            let dist = match distance.to_ascii_lowercase().as_str() {
                "levenshtein" => Distance::Levenshtein,
                "jaro_winkler" | "jaro-winkler" => Distance::JaroWinkler,
                "sorensen_dice" | "sorensen-dice" => Distance::SorensenDice,
                "ppm" => Distance::Ppm,
                other => {
                    return Err(ApiError::bad_request(format!(
                        "unknown distance metric {other:?} (expected levenshtein, jaro_winkler, sorensen_dice, or ppm)"
                    )))
                }
            };
            (
                column,
                include_singletons,
                cluster_column_knn(
                    &project.grid,
                    column,
                    &dist,
                    max_distance,
                    block_size.unwrap_or(6),
                )
                .map_err(ApiError::bad_request)?,
            )
        }
    };
    let out: Vec<Value> = clusters
        .into_iter()
        .filter(|c| include_singletons || c.members.len() > 1)
        .map(|c| {
            json!({
                "key": c.key,
                "representative": c.representative,
                "members": c.members.into_iter().map(|(r, v)| json!({"row": r, "value": v})).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(Json(json!({ "column": column, "clusters": out })))
}

#[derive(Deserialize)]
struct ClusterMemberDto {
    row: usize,
    value: String,
}

#[derive(Deserialize)]
struct ClusterMergeItemDto {
    #[serde(default)]
    key: String,
    representative: String,
    members: Vec<ClusterMemberDto>,
}

#[derive(Deserialize)]
struct MergeClustersRequest {
    column: usize,
    clusters: Vec<ClusterMergeItemDto>,
}

async fn merge_clusters(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<MergeClustersRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    merge_clusters_impl(state, name, input).await
}

async fn merge_clusters_impl(
    state: AppState,
    name: String,
    input: MergeClustersRequest,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let mut inner = state.inner.write().await;
    let project = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let mut all_edits = Vec::new();
    for item in input.clusters {
        let cluster = Cluster {
            key: item.key,
            representative: item.representative,
            members: item.members.into_iter().map(|m| (m.row, m.value)).collect(),
        };
        let edits = merge_cluster_edits(&project.grid, input.column, &cluster)
            .map_err(ApiError::bad_request)?;
        all_edits.extend(edits);
    }
    let changed_cells = all_edits.len();
    if !all_edits.is_empty() {
        let previous = project.clone();
        let op = Operation::mass_edit(&project.grid, input.column, all_edits)
            .map_err(ApiError::bad_request)?;
        project
            .history
            .execute(op, &mut project.grid)
            .map_err(ApiError::bad_request)?;
        if let Err(error) = state.save_project(&name, project).await {
            *project = previous;
            return Err(ApiError::internal(error));
        }
    }
    Ok(Json(json!({
        "changed_cells": changed_cells,
        "history": history_to_json(&project.history),
    })))
}

// ----- Structured undoable ops (/api/projects/{name}/ops + MCP) -----

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum OpRequest {
    TransposeColumnsIntoRows {
        start_column: usize,
        #[serde(default)]
        column_count: usize,
        #[serde(default = "default_true")]
        ignore_blank_cells: bool,
        #[serde(default)]
        fill_down: bool,
        key_column_name: String,
        value_column_name: String,
    },
    TransposeRowsIntoColumns {
        column: usize,
        row_count: usize,
    },
    TransposeColumnsIntoRowsCombined {
        start_column: usize,
        #[serde(default)]
        column_count: usize,
        #[serde(default = "default_true")]
        ignore_blank_cells: bool,
        #[serde(default)]
        fill_down: bool,
        combined_column_name: String,
        #[serde(default)]
        prepend_column_name: bool,
        #[serde(default)]
        separator: String,
    },
    FillDown {
        column: String,
    },
    BlankDown {
        column: String,
    },
    SplitMultiValuedCells {
        column: usize,
        key_column: usize,
        separator: Option<String>,
        #[serde(default)]
        regex: bool,
        field_lengths: Option<Vec<usize>>,
    },
    JoinMultiValuedCells {
        column: usize,
        key_column: usize,
        separator: String,
    },
    AppendRows {
        rows: Vec<Vec<Value>>,
    },
    SetCell {
        row: usize,
        column: usize,
        value: Value,
    },
    AddColumn {
        name: String,
        #[serde(default)]
        column: Option<usize>,
        #[serde(default)]
        expression: Option<String>,
        #[serde(default)]
        insert_at: Option<usize>,
    },
    RemoveColumn {
        column: usize,
    },
}

fn default_true() -> bool {
    true
}

async fn apply_op(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<OpRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    apply_op_impl(state, name, input).await
}

async fn apply_op_impl(
    state: AppState,
    name: String,
    input: OpRequest,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let mut inner = state.inner.write().await;
    let project = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let op = match input {
        OpRequest::TransposeColumnsIntoRows {
            start_column,
            column_count,
            ignore_blank_cells,
            fill_down,
            key_column_name,
            value_column_name,
        } => Operation::transpose_columns_into_rows(
            &project.grid,
            TransposeColumnsParams {
                start_column,
                column_count,
                ignore_blank_cells,
                fill_down,
                key_column_name,
                value_column_name,
            },
        ),
        OpRequest::TransposeRowsIntoColumns { column, row_count } => {
            Operation::transpose_rows_into_columns(
                &project.grid,
                TransposeRowsParams { column, row_count },
            )
        }
        OpRequest::TransposeColumnsIntoRowsCombined {
            start_column,
            column_count,
            ignore_blank_cells,
            fill_down,
            combined_column_name,
            prepend_column_name,
            separator,
        } => Operation::transpose_columns_into_rows_combined(
            &project.grid,
            TransposeCombinedParams {
                start_column,
                column_count,
                ignore_blank_cells,
                fill_down,
                combined_column_name,
                prepend_column_name,
                separator,
            },
        ),
        OpRequest::FillDown { column } => Operation::fill_down(&project.grid, &column),
        OpRequest::BlankDown { column } => Operation::blank_down(&project.grid, &column),
        OpRequest::SplitMultiValuedCells {
            column,
            key_column,
            separator,
            regex,
            field_lengths,
        } => {
            let mode = match (field_lengths, separator) {
                (Some(field_lengths), _) => SplitMode::Lengths { field_lengths },
                (None, Some(separator)) => SplitMode::Separator { separator, regex },
                (None, None) => {
                    return Err(ApiError::bad_request(
                        "split_multi_valued_cells requires either 'separator' or 'field_lengths'",
                    ))
                }
            };
            Operation::split_multi_valued_cells(
                &project.grid,
                SplitMultiValuedParams {
                    column,
                    key_column,
                    mode,
                },
            )
        }
        OpRequest::JoinMultiValuedCells {
            column,
            key_column,
            separator,
        } => Operation::join_multi_valued_cells(
            &project.grid,
            JoinMultiValuedParams {
                column,
                key_column,
                separator,
            },
        ),
        OpRequest::AppendRows { rows } => {
            let mut built = Vec::with_capacity(rows.len());
            for row in rows {
                let mut cells = Vec::with_capacity(row.len());
                for v in row {
                    cells.push(json_to_value(&v).map_err(ApiError::bad_request)?);
                }
                built.push(Row::from_values(cells));
            }
            Operation::append_rows(&project.grid, built)
        }
        OpRequest::SetCell { row, column, value } => {
            let new = json_to_value(&value).map_err(ApiError::bad_request)?;
            Operation::set_cell(&project.grid, row, column, new)
        }
        OpRequest::AddColumn {
            name: col_name,
            column,
            expression,
            insert_at,
        } => imports_ops::build_add_column_op(&project.grid, col_name, column, expression, insert_at),
        OpRequest::RemoveColumn { column } => Operation::remove_column(&project.grid, column),
    }
    .map_err(ApiError::bad_request)?;
    let previous = project.clone();
    project
        .history
        .execute(op, &mut project.grid)
        .map_err(ApiError::bad_request)?;
    if let Err(error) = state.save_project(&name, project).await {
        *project = previous;
        return Err(ApiError::internal(error));
    }
    Ok(Json(json!({
        "rows": project.grid.len(),
        "columns": project.grid.column_model().len(),
        "history": history_to_json(&project.history),
    })))
}

// ----- Full-format export (1 GiB native cap via refiners-export) -----

#[derive(Deserialize)]
struct ExportRequest {
    format: String,
    rows: Option<Vec<usize>>,
    column: Option<usize>,
    template: Option<String>,
    #[serde(default)]
    html: bool,
    #[serde(default)]
    skip_blank: bool,
    title: Option<String>,
    quarto_format: Option<String>,
    table_name: Option<String>,
    #[serde(default = "default_true")]
    include_create_table: bool,
    #[serde(default)]
    include_drop_table: bool,
    sheet_name: Option<String>,
    #[serde(default = "default_true")]
    include_header: bool,
    #[serde(default = "default_true")]
    sanitize_formulas: bool,
    marc_variant: Option<String>,
    marc_encoding: Option<String>,
    repeat_separator: Option<String>,
    rdf_syntax: Option<String>,
    subject_prefix: Option<String>,
    predicate_prefix: Option<String>,
    facets_format: Option<String>,
}

fn export_bytes_for(
    project: &Project,
    input: &ExportRequest,
) -> ApiResult<(&'static str, &'static str, Vec<u8>)> {
    let rows = input.rows.as_deref();
    let grid = &project.grid;
    let map_err = |e: refiners_export::ExportError| ApiError::bad_request(e.to_string());
    let (content_type, ext, bytes) = match input.format.to_ascii_lowercase().as_str() {
        "csv" => {
            let opts = CsvExportOptions {
                delimiter: b',',
                include_header: input.include_header,
                sanitize_formulas: input.sanitize_formulas,
                rows,
            };
            ("text/csv; charset=utf-8", "csv", export_csv(grid, &opts).map_err(map_err)?.into_bytes())
        }
        "tsv" => {
            let opts = CsvExportOptions {
                delimiter: b'\t',
                include_header: input.include_header,
                sanitize_formulas: input.sanitize_formulas,
                rows,
            };
            (
                "text/tab-separated-values; charset=utf-8",
                "tsv",
                export_csv(grid, &opts).map_err(map_err)?.into_bytes(),
            )
        }
        "json" => (
            "application/json; charset=utf-8",
            "json",
            export_json(grid, rows).map_err(map_err)?.into_bytes(),
        ),
        "sql" => {
            let opts = SqlExportOptions {
                table_name: input
                    .table_name
                    .clone()
                    .unwrap_or_else(|| "refiners_export".to_string()),
                include_create_table: input.include_create_table,
                include_drop_table: input.include_drop_table,
                rows,
            };
            ("application/sql; charset=utf-8", "sql", export_sql(grid, &opts).map_err(map_err)?.into_bytes())
        }
        "html" => (
            "text/html; charset=utf-8",
            "html",
            try_export_html(grid, rows).map_err(map_err)?.into_bytes(),
        ),
        "md" | "markdown" => (
            "text/markdown; charset=utf-8",
            "md",
            export_markdown(grid, rows).map_err(map_err)?.into_bytes(),
        ),
        "qmd" | "quarto" => {
            let opts = QuartoExportOptions {
                title: input.title.as_deref().unwrap_or("REFINErs export"),
                format: input.quarto_format.as_deref().unwrap_or("html"),
                rows,
            };
            ("text/markdown; charset=utf-8", "qmd", export_quarto(grid, &opts).map_err(map_err)?.into_bytes())
        }
        "template" => {
            let tmpl = input
                .template
                .as_deref()
                .ok_or_else(|| ApiError::bad_request("template export requires 'template'"))?;
            let opts = TemplateExportOptions {
                template: tmpl,
                rows,
                html: input.html,
                skip_blank: input.skip_blank,
            };
            (
                "text/plain; charset=utf-8",
                "txt",
                export_template_with_cap(grid, &opts, NATIVE_MAX_OUTPUT_BYTES)
                    .map_err(map_err)?
                    .into_bytes(),
            )
        }
        "xlsx" => {
            let opts = XlsxExportOptions {
                include_header: input.include_header,
                sheet_name: input
                    .sheet_name
                    .clone()
                    .unwrap_or_else(|| "Sheet1".to_string()),
                rows,
            };
            (
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                "xlsx",
                export_xlsx(grid, &opts).map_err(map_err)?,
            )
        }
        "ods" => {
            let opts = OdsExportOptions {
                include_header: input.include_header,
                sheet_name: input
                    .sheet_name
                    .clone()
                    .unwrap_or_else(|| "Sheet1".to_string()),
                rows,
            };
            (
                "application/vnd.oasis.opendocument.spreadsheet",
                "ods",
                export_ods(grid, &opts).map_err(map_err)?,
            )
        }
        "archive" => (
            "application/gzip",
            "tar.gz",
            export_project_archive(grid, &project.history, rows).map_err(map_err)?,
        ),
        "marc" => {
            let encoding = match input
                .marc_encoding
                .as_deref()
                .unwrap_or("auto")
                .to_ascii_lowercase()
                .as_str()
            {
                "auto" => MarcEncoding::Auto,
                "utf8" | "utf-8" => MarcEncoding::Utf8,
                "marc8" | "marc-8" => MarcEncoding::Marc8,
                other => {
                    return Err(ApiError::bad_request(format!(
                        "unknown marc_encoding {other:?}"
                    )))
                }
            };
            let opts = MarcExportOptions {
                encoding,
                repeat_separator: input.repeat_separator.as_deref(),
                rows,
            };
            match input
                .marc_variant
                .as_deref()
                .unwrap_or("iso2709")
                .to_ascii_lowercase()
                .as_str()
            {
                "iso2709" => (
                    "application/marc",
                    "mrc",
                    export_marc_iso2709(grid, &opts).map_err(map_err)?,
                ),
                "unimarc" => (
                    "application/marc",
                    "mrc",
                    export_marc_unimarc(grid, &opts).map_err(map_err)?,
                ),
                "alephseq" => (
                    "text/plain; charset=utf-8",
                    "seq",
                    export_marc_alephseq(grid, &opts)
                        .map_err(map_err)?
                        .into_bytes(),
                ),
                other => {
                    return Err(ApiError::bad_request(format!(
                        "unknown marc_variant {other:?}"
                    )))
                }
            }
        }
        "rdf" => {
            let defaults = RdfExportOptions::default();
            let opts = RdfExportOptions {
                subject_prefix: input
                    .subject_prefix
                    .clone()
                    .unwrap_or(defaults.subject_prefix),
                predicate_prefix: input
                    .predicate_prefix
                    .clone()
                    .unwrap_or(defaults.predicate_prefix),
            };
            let (ct, ext, syntax) = match input
                .rdf_syntax
                .as_deref()
                .unwrap_or("ntriples")
                .to_ascii_lowercase()
                .as_str()
            {
                "ntriples" | "nt" => ("application/n-triples; charset=utf-8", "nt", RdfSyntax::NTriples),
                "turtle" | "ttl" => ("text/turtle; charset=utf-8", "ttl", RdfSyntax::Turtle),
                "rdfxml" | "xml" => ("application/rdf+xml; charset=utf-8", "rdf", RdfSyntax::RdfXml),
                "jsonld" | "json-ld" => ("application/ld+json; charset=utf-8", "jsonld", RdfSyntax::JsonLd),
                other => {
                    return Err(ApiError::bad_request(format!(
                        "unknown rdf_syntax {other:?}"
                    )))
                }
            };
            let rendered = refiners_core::grid_to_rdf(grid, &opts, syntax)
                .map_err(ApiError::bad_request)?;
            (ct, ext, rendered.into_bytes())
        }
        "facets" => {
            let col = input
                .column
                .ok_or_else(|| ApiError::bad_request("facets export requires 'column'"))?;
            match input
                .facets_format
                .as_deref()
                .unwrap_or("json")
                .to_ascii_lowercase()
                .as_str()
            {
                "csv" => (
                    "text/csv; charset=utf-8",
                    "csv",
                    export_facets_csv(grid, col).map_err(map_err)?.into_bytes(),
                ),
                "json" => (
                    "application/json; charset=utf-8",
                    "json",
                    export_facets_json(grid, col).map_err(map_err)?.into_bytes(),
                ),
                other => {
                    return Err(ApiError::bad_request(format!(
                        "unknown facets_format {other:?}"
                    )))
                }
            }
        }
        #[cfg(feature = "parquet")]
        "parquet" => {
            let subset_grid: Option<refiners_core::Grid> = match rows {
                None => None,
                Some(indices) => {
                    let mut selected = Vec::with_capacity(indices.len());
                    for &idx in indices {
                        let row = grid.row(idx).map_err(ApiError::bad_request)?;
                        selected.push(row.clone());
                    }
                    let mut filtered =
                        refiners_core::Grid::with_rows(grid.column_model().clone(), selected)
                            .map_err(ApiError::bad_request)?;
                    filtered.set_mode(grid.mode());
                    Some(filtered)
                }
            };
            let target = subset_grid.as_ref().unwrap_or(grid);
            let path = unique_temp_parquet_path("export")?;
            struct TempGuard(std::path::PathBuf);
            impl Drop for TempGuard {
                fn drop(&mut self) {
                    let _ = std::fs::remove_file(&self.0);
                }
            }
            let guard = TempGuard(path);
            refiners_core::parquet_io::write_parquet(target, &guard.0)
                .map_err(ApiError::bad_request)?;
            let meta = std::fs::metadata(&guard.0).map_err(ApiError::internal)?;
            if meta.len() > MAX_EXPORT_OUTPUT_BYTES as u64 {
                return Err(ApiError::bad_request(format!(
                    "export exceeds the {MAX_EXPORT_OUTPUT_BYTES}-byte limit"
                )));
            }
            let bytes = std::fs::read(&guard.0).map_err(ApiError::internal)?;
            ("application/vnd.apache.parquet", "parquet", bytes)
        }
        #[cfg(not(feature = "parquet"))]
        "parquet" => {
            return Err(ApiError::new(
                StatusCode::NOT_IMPLEMENTED,
                "Parquet export requires enabling refiners-core/parquet (--features parquet)",
            ))
        }
        other => {
            return Err(ApiError::bad_request(format!(
                "unsupported export format {other:?}"
            )))
        }
    };
    if bytes.len() > MAX_EXPORT_OUTPUT_BYTES {
        return Err(ApiError::bad_request(format!(
            "export exceeds the {MAX_EXPORT_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok((content_type, ext, bytes))
}

async fn export_project(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<ExportRequest>,
) -> ApiResult<Response> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let name = norm_proj(&name)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let (content_type, ext, bytes) = export_bytes_for(project, &input)?;
    let filename = format!("{name}.{ext}");
    let mut response = (StatusCode::OK, bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static(content_type),
    );
    if let Ok(disp) = header::HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
    {
        headers.insert(header::CONTENT_DISPOSITION, disp);
    }
    Ok(response)
}

async fn change_history(state: AppState, name: String, undo: bool) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let mut inner = state.inner.write().await;
    let project = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let previous = project.clone();
    let changed = if undo {
        project.history.undo(&mut project.grid)
    } else {
        project.history.redo(&mut project.grid)
    };
    if changed {
        if let Err(error) = state.save_project(&name, project).await {
            *project = previous;
            return Err(ApiError::internal(error));
        }
    }
    Ok(Json(json!({
        "changed": changed,
        "history": history_to_json(&project.history),
    })))
}

#[cfg(feature = "duckdb-native")]
#[derive(Deserialize)]
struct SqlQuery {
    sql: String,
}

#[cfg(feature = "duckdb-native")]
async fn duckdb_query(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<SqlQuery>,
) -> ApiResult<Json<GridDto>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    duckdb_query_impl(state, name, input).await
}

#[cfg(feature = "duckdb-native")]
async fn duckdb_query_impl(
    state: AppState,
    name: String,
    input: SqlQuery,
) -> ApiResult<Json<GridDto>> {
    let name = norm_proj(&name)?;
    let grid = {
        let inner = state.inner.read().await;
        inner
            .projects
            .get(&name)
            .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?
            .grid
            .clone()
    };
    let result = tokio::task::spawn_blocking(move || {
        let mut bridge =
            refiners_core::DuckDbBridge::new_restricted().map_err(|error| error.to_string())?;
        bridge
            .load_grid(&grid, "refine_grid")
            .map_err(|error| error.to_string())?;
        let result = bridge
            .query_restricted(&input.sql)
            .map_err(|error| error.to_string())?;
        Ok::<GridDto, String>(grid_to_dto(&result))
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::bad_request)?;
    Ok(Json(result))
}

#[cfg(not(feature = "duckdb-native"))]
async fn duckdb_query() -> ApiResult<Json<GridDto>> {
    Err(ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        "native DuckDB support is disabled in this build",
    ))
}

#[cfg(feature = "duckdb-native")]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SparqlRequest {
    query: String,
}

/// Converts a project grid into the `(subject, predicate, object)`
/// triple table expected by `sparql_to_sql`. Grids that already have
/// those exact three columns are passed through directly; wider grids
/// are unpivoted per `refiners_core::sparql` rules (one triple row per
/// non-null predicate cell).
#[cfg(feature = "duckdb-native")]
fn grid_to_triples_grid(grid: &refiners_core::Grid) -> Result<refiners_core::Grid, String> {
    let names = grid.column_model().names();
    if names.len() == 3
        && names[0] == "subject"
        && names[1] == "predicate"
        && names[2] == "object"
    {
        return Ok(grid.clone());
    }
    let subj_col = names.iter().position(|n| n == "subject").unwrap_or(0);
    let cm = refiners_core::ColumnModel::new(vec![
        "subject".to_string(),
        "predicate".to_string(),
        "object".to_string(),
    ])
    .map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    for row in grid.rows() {
        let Some(subj_cell) = row.get(subj_col) else {
            continue;
        };
        if matches!(subj_cell.value(), refiners_core::CellValue::Null) {
            continue;
        }
        let subj = subj_cell.value().to_string();
        for (col_idx, pred) in names.iter().enumerate() {
            if col_idx == subj_col {
                continue;
            }
            let Some(cell) = row.get(col_idx) else {
                continue;
            };
            if matches!(cell.value(), refiners_core::CellValue::Null) {
                continue;
            }
            rows.push(Row::from_values(vec![
                refiners_core::CellValue::String(subj.clone()),
                refiners_core::CellValue::String(pred.clone()),
                refiners_core::CellValue::String(cell.value().to_string()),
            ]));
        }
    }
    refiners_core::Grid::with_rows(cm, rows).map_err(|e| e.to_string())
}

#[cfg(feature = "duckdb-native")]
async fn sparql_query(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<SparqlRequest>,
) -> ApiResult<Json<GridDto>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    sparql_query_impl(state, name, input).await
}

#[cfg(feature = "duckdb-native")]
async fn sparql_query_impl(
    state: AppState,
    name: String,
    input: SparqlRequest,
) -> ApiResult<Json<GridDto>> {
    let name = norm_proj(&name)?;
    if input.query.len() > MAX_SPARQL_QUERY_BYTES {
        return Err(ApiError::bad_request(format!(
            "SPARQL query exceeds {MAX_SPARQL_QUERY_BYTES} bytes"
        )));
    }
    let translated = sparql_to_sql(&input.query).map_err(ApiError::bad_request)?;
    if translated.params.iter().any(|p| p.as_bytes().contains(&0)) {
        return Err(ApiError::bad_request("SPARQL literal contains a NUL byte"));
    }
    let grid = {
        let inner = state.inner.read().await;
        inner
            .projects
            .get(&name)
            .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?
            .grid
            .clone()
    };
    let result = tokio::task::spawn_blocking(move || {
        let triples = grid_to_triples_grid(&grid)?;
        let mut bridge =
            refiners_core::DuckDbBridge::new_restricted().map_err(|error| error.to_string())?;
        bridge
            .load_grid(&triples, RDF_TRIPLES_TABLE)
            .map_err(|error| error.to_string())?;
        let param_refs: Vec<&str> = translated.params.iter().map(String::as_str).collect();
        let result = bridge
            .query_restricted_with_params(&translated.sql, &param_refs)
            .map_err(|error| error.to_string())?;
        Ok::<GridDto, String>(grid_to_dto(&result))
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::bad_request)?;
    Ok(Json(result))
}

#[cfg(not(feature = "duckdb-native"))]
async fn sparql_query() -> ApiResult<Json<GridDto>> {
    Err(ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        "native DuckDB support is disabled in this build",
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum DatePrecisionDto {
    Year,
    Month,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ProtectionActionDto {
    Redact,
    Mask { keep_start: usize, keep_end: usize },
    GeneralizeDate { precision: DatePrecisionDto },
    RandomString { length: Option<usize> },
    RandomNumber { min: f64, max: f64 },
    Shuffle,
    Pseudonymize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SmallGroupSuppressionDto {
    columns: Vec<usize>,
    threshold: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProtectionRequest {
    #[serde(default)]
    actions: BTreeMap<usize, ProtectionActionDto>,
    suppression: Option<SmallGroupSuppressionDto>,
    #[serde(default)]
    seal_history: bool,
}

impl ProtectionRequest {
    fn into_policy(self) -> ProtectionPolicy {
        ProtectionPolicy {
            actions: self
                .actions
                .into_iter()
                .map(|(column, action)| {
                    let action = match action {
                        ProtectionActionDto::Redact => CoreProtectionAction::Redact,
                        ProtectionActionDto::Mask {
                            keep_start,
                            keep_end,
                        } => CoreProtectionAction::Mask {
                            keep_start,
                            keep_end,
                        },
                        ProtectionActionDto::GeneralizeDate { precision } => {
                            CoreProtectionAction::GeneralizeDate(match precision {
                                DatePrecisionDto::Year => CoreDatePrecision::Year,
                                DatePrecisionDto::Month => CoreDatePrecision::Month,
                            })
                        }
                        ProtectionActionDto::RandomString { length } => {
                            CoreProtectionAction::RandomString { length }
                        }
                        ProtectionActionDto::RandomNumber { min, max } => {
                            CoreProtectionAction::RandomNumber { min, max }
                        }
                        ProtectionActionDto::Shuffle => CoreProtectionAction::Shuffle,
                        ProtectionActionDto::Pseudonymize => CoreProtectionAction::Pseudonymize,
                    };
                    (column, action)
                })
                .collect(),
            suppression: self
                .suppression
                .map(|suppression| CoreSmallGroupSuppression {
                    columns: suppression.columns,
                    threshold: suppression.threshold,
                }),
        }
    }
}

async fn protect_project(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<ProtectionRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(true).map_err(quota_error)?;
    protect_project_impl(state, name, input).await
}

async fn protect_project_impl(
    state: AppState,
    name: String,
    input: ProtectionRequest,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    let seal_history = input.seal_history;
    let policy = input.into_policy();
    let mut inner = state.inner.write().await;
    let project = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    let previous = project.clone();
    let result = (|| {
        let mapping = project.protection_mapping.take();
        let result = protect_grid_with_mapping(&project.grid, &policy, mapping)
            .map_err(ApiError::bad_request)?;
        let report = json!({
            "changed_cells": result.report.changed_cells,
            "suppressed_rows": result.report.suppressed_rows,
            "pseudonymized_values": result.report.pseudonymized_values,
            "shuffled_columns": result.report.shuffled_columns,
            "residual_risk": result.report.residual_risk,
            "history_cleared": seal_history,
        });
        if let Some(operation) = result.operation {
            project
                .history
                .execute(operation, &mut project.grid)
                .map_err(ApiError::bad_request)?;
        }
        if seal_history {
            project.history.clear();
        }
        project.protection_mapping = result.mapping;
        Ok::<Json<Value>, ApiError>(Json(report))
    })();
    let report = match result {
        Ok(report) => report,
        Err(error) => {
            *project = previous;
            return Err(error);
        }
    };
    if let Err(error) = state.save_project(&name, project).await {
        *project = previous;
        return Err(ApiError::internal(error));
    }
    Ok(report)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PseudonymizeRequest {
    column: usize,
    values: Vec<String>,
}

async fn pseudonymize_values(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<PseudonymizeRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(true).map_err(quota_error)?;
    pseudonymize_values_impl(state, name, input).await
}

async fn pseudonymize_values_impl(
    state: AppState,
    name: String,
    input: PseudonymizeRequest,
) -> ApiResult<Json<Value>> {
    let name = norm_proj(&name)?;
    if input.values.len() > 10_000 {
        return Err(ApiError::bad_request(
            "at most 10000 values can be mapped per request",
        ));
    }
    let mut inner = state.inner.write().await;
    let project = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))?;
    if input.column >= project.grid.column_model().len() {
        return Err(ApiError::bad_request(
            "pseudonym column is outside the grid",
        ));
    }
    let previous = project.clone();
    let result = (|| {
        let mapping = project
            .protection_mapping
            .get_or_insert_with(Default::default);
        let mut values = Vec::with_capacity(input.values.len());
        for value in &input.values {
            values.push(
                mapping
                    .pseudonymize(input.column, value)
                    .map_err(ApiError::bad_request)?
                    .0,
            );
        }
        Ok::<Vec<String>, ApiError>(values)
    })();
    let values = match result {
        Ok(values) => values,
        Err(error) => {
            *project = previous;
            return Err(error);
        }
    };
    if let Err(error) = state.save_project(&name, project).await {
        *project = previous;
        return Err(ApiError::internal(error));
    }
    Ok(Json(json!({ "values": values })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FetchRequest {
    url: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    timeout_ms: Option<u64>,
    max_response_bytes: Option<usize>,
}

async fn fetch_url(
    State(state): State<AppState>,
    Json(input): Json<FetchRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    fetch_url_impl(state, input).await
}

async fn fetch_url_impl(state: AppState, input: FetchRequest) -> ApiResult<Json<Value>> {
    let timeout_ms = input.timeout_ms.unwrap_or(30_000);
    if timeout_ms == 0 || timeout_ms > 120_000 {
        return Err(ApiError::bad_request("timeout_ms must be in 1..=120000"));
    }
    let max_response_bytes = input
        .max_response_bytes
        .unwrap_or(DEFAULT_MAX_RESPONSE_BYTES);
    if max_response_bytes == 0 || max_response_bytes > DEFAULT_MAX_RESPONSE_BYTES {
        return Err(ApiError::bad_request(format!(
            "max_response_bytes must be in 1..={DEFAULT_MAX_RESPONSE_BYTES}"
        )));
    }
    refiners_core::validate_session_headers(&input.headers)
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    let body = fetch_text(
        &state.egress,
        &input.url,
        &input.headers,
        Duration::from_millis(timeout_ms),
        max_response_bytes,
    )
    .await
    .map_err(|error| ApiError::bad_request(error.message))?;
    Ok(Json(json!({ "body": body })))
}

async fn ai_chat(
    State(state): State<AppState>,
    Json(input): Json<ChatRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    let result = ai_chat_impl(state, input).await?;
    Ok(Json(result))
}

async fn ai_chat_impl(state: AppState, input: ChatRequest) -> ApiResult<Value> {
    chat_completion(&state.ai, &state.egress, input)
        .await
        .map_err(ApiError::bad_request)
}

async fn register_recon(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(value): Json<Value>,
) -> ApiResult<StatusCode> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    vld_recon_svc_id(&id)?;
    let service = ReconService::from_json(&value).map_err(recon_error)?;
    state
        .inner
        .write()
        .await
        .recon
        .register(id, service)
        .map_err(recon_error)?;
    Ok(StatusCode::CREATED)
}

async fn recon_manifest(
    State(state): State<AppState>,
    Path(service): Path<String>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    vld_recon_svc_id(&service)?;
    let manifest = state
        .inner
        .read()
        .await
        .recon
        .manifest(&service)
        .map_err(recon_error)?;
    Ok(Json(manifest))
}

async fn reconcile(
    State(state): State<AppState>,
    Path(service): Path<String>,
    headers: HeaderMap,
    body: String,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    vld_recon_svc_id(&service)?;
    validate_recon_content_type(&headers)?;
    if body.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let batch = parse_payload(&body, "queries")?;
    let queries = batch
        .as_object()
        .ok_or_else(|| ApiError::bad_request("query batch must be a JSON object"))?;
    if queries.len() > MAX_RECON_QUERIES_PER_BATCH {
        return Err(ApiError::bad_request(format!(
            "query batch has {} entries; the cap is {MAX_RECON_QUERIES_PER_BATCH}",
            queries.len()
        )));
    }
    let response = state
        .inner
        .read()
        .await
        .recon
        .reconcile(&service, &batch)
        .map_err(recon_error)?;
    Ok(Json(response))
}

#[derive(Deserialize)]
struct SuggestQuery {
    prefix: String,
    limit: Option<usize>,
}

async fn recon_suggest(
    State(state): State<AppState>,
    Path(service): Path<String>,
    Query(query): Query<SuggestQuery>,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    vld_recon_svc_id(&service)?;
    let limit = query.limit.unwrap_or(10).clamp(1, MAX_RECON_SUGGESTIONS);
    let response = state
        .inner
        .read()
        .await
        .recon
        .suggest(&service, &query.prefix, limit)
        .map_err(recon_error)?;
    Ok(Json(response))
}

async fn recon_extend(
    State(state): State<AppState>,
    Path(service): Path<String>,
    headers: HeaderMap,
    body: String,
) -> ApiResult<Json<Value>> {
    let _permit = state.quotas.acquire(false).map_err(quota_error)?;
    vld_recon_svc_id(&service)?;
    validate_recon_content_type(&headers)?;
    if body.len() > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
        ));
    }
    let query = parse_payload(&body, "extend")?;
    if let Some(ids) = query.get("ids").and_then(Value::as_array) {
        if ids.len() > MAX_RECON_EXTENSION_IDS {
            return Err(ApiError::bad_request(format!(
                "extend query has {} ids; the cap is {MAX_RECON_EXTENSION_IDS}",
                ids.len()
            )));
        }
    }
    let response = state
        .inner
        .read()
        .await
        .recon
        .extend(&service, &query)
        .map_err(recon_error)?;
    Ok(Json(response))
}

fn vld_recon_svc_id(id: &str) -> ApiResult<()> {
    if id.is_empty() || id.len() > 256 {
        return Err(ApiError::bad_request(
            "service id must contain 1..=256 bytes",
        ));
    }
    if id
        .bytes()
        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'/' || b == b'\\')
    {
        return Err(ApiError::bad_request(
            "service id contains invalid characters",
        ));
    }
    Ok(())
}

fn validate_recon_content_type(headers: &HeaderMap) -> ApiResult<()> {
    let Some(raw) = headers.get(header::CONTENT_TYPE) else {
        return Ok(());
    };
    let text = raw
        .to_str()
        .map_err(|_| ApiError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "invalid Content-Type"))?;
    let media_type = text.split(';').next().unwrap_or("").trim();
    if media_type.eq_ignore_ascii_case("application/json")
        || media_type.eq_ignore_ascii_case("application/x-www-form-urlencoded")
    {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        format!("unsupported Content-Type {media_type:?}; expected application/json or application/x-www-form-urlencoded"),
    ))
}

fn norm_proj(name: &str) -> ApiResult<String> {
    validate_project_name(name).map_err(ApiError::bad_request)
}

fn quota_error(error: QuotaError) -> ApiError {
    ApiError::new(StatusCode::TOO_MANY_REQUESTS, error.to_string())
}

fn recon_error(error: ReconServerError) -> ApiError {
    match error {
        ReconServerError::DuplicateService(_) => ApiError::conflict(error),
        ReconServerError::UnknownService(_) => ApiError::not_found(error),
        ReconServerError::InvalidInput(_) | ReconServerError::LimitExceeded(_) => {
            ApiError::bad_request(error)
        }
    }
}

fn parse_payload(body: &str, form_field: &str) -> ApiResult<Value> {
    let trimmed = body.trim();
    if trimmed.starts_with('{') {
        return serde_json::from_str(trimmed).map_err(ApiError::bad_request);
    }
    let encoded = url::form_urlencoded::parse(body.as_bytes())
        .find(|(key, _)| key == form_field)
        .map(|(_, value)| value.into_owned())
        .ok_or_else(|| ApiError::bad_request(format!("missing form field {form_field:?}")))?;
    serde_json::from_str(&encoded).map_err(ApiError::bad_request)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Method, Request};
    use refiners_core::{CellValue, Operation};
    use refiners_export::archive_exporter::operation_to_json;
    use refiners_web::CellDto;
    use tower::ServiceExt;

    fn test_app() -> (Router, String) {
        let state = AppState::new("127.0.0.1:3333".parse().unwrap()).unwrap();
        let token = state.auth.token().to_string();
        (router(state), token)
    }

    fn dto() -> GridDto {
        GridDto {
            columns: vec!["name".to_string()],
            key_column_index: 0,
            mode: "rows".to_string(),
            rows: vec![vec![CellDto::String("Alice".to_string())]],
            recon: None,
            ext_data: None,
            flagged: None,
            starred: None,
        }
    }

    async fn call(
        app: Router,
        token: &str,
        method: Method,
        uri: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:3333")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from(body))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), MAX_REQUEST_BYTES)
            .await
            .unwrap();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
        };
        (status, value)
    }

    async fn json_call(
        app: Router,
        token: &str,
        method: Method,
        uri: &str,
        value: Value,
    ) -> (StatusCode, Value) {
        call(
            app,
            token,
            method,
            uri,
            "application/json",
            serde_json::to_vec(&value).unwrap(),
        )
        .await
    }

    #[tokio::test]
    async fn projects_operations_and_recon_round_trip() {
        let (app, token) = test_app();
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects",
            json!({"name": "people", "grid": dto()}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let grid = grid_from_dto(&dto()).unwrap();
        let operation = Operation::set_cell(&grid, 0, 0, CellValue::string("Bob")).unwrap();
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/operations",
            json!({"past": [operation_to_json(&operation)], "future": []}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, current) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(current["rows"][0][0]["string"], "Bob");

        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/undo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/redo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let service = json!({
            "name": "Example",
            "identifierSpace": "https://example.invalid/id/",
            "schemaSpace": "https://example.invalid/schema/",
            "entities": [{"id": "Q1", "name": "Alice"}]
        });
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::PUT,
            "/api/recon/services/example",
            service,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, manifest) = call(
            app.clone(),
            &token,
            Method::GET,
            "/recon/example",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(manifest["name"], "Example");
        let (status, response) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/recon/example",
            json!({"q0": {"query": "Alice"}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(response["q0"]["result"][0]["id"], "Q1");
    }

    // operations reject source state and roll back every branch
    #[tokio::test]
    async fn ops_rej_src_state_roll_back_every_branch() {
        let (app, token) = test_app();
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects",
            json!({"name": "people", "grid": dto()}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let target = grid_from_dto(&dto()).unwrap();
        let valid = Operation::set_cell(&target, 0, 0, CellValue::string("Bob")).unwrap();
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/operations",
            json!({"past": [operation_to_json(&valid)], "future": []}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/undo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let mut source_dto = dto();
        source_dto.rows[0][0] = CellDto::String("Source".to_string());
        let source = grid_from_dto(&source_dto).unwrap();
        let mismatched = Operation::set_cell(&source, 0, 0, CellValue::string("Charlie")).unwrap();
        let (status, error) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/operations",
            json!({
                "past": [operation_to_json(&valid), operation_to_json(&mismatched)],
                "future": []
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error["error"].as_str().unwrap().contains("base-state"));

        let (_, current) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(current["rows"][0][0]["string"], "Alice");
        let (_, history) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/history",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(history["past"].as_array().unwrap().len(), 0);
        assert_eq!(history["future"].as_array().unwrap().len(), 1);

        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/operations",
            json!({"past": [operation_to_json(&valid)], "future": []}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, current) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(current["rows"][0][0]["string"], "Bob");
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/undo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, current) = call(
            app,
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(current["rows"][0][0]["string"], "Alice");
    }

    #[cfg(feature = "duckdb-native")]
    // persistent projects survive restart with history and checkpoints
    #[tokio::test]
    async fn persistent_projs_survive_restart_hist() {
        struct TestDirectory(std::path::PathBuf);
        impl Drop for TestDirectory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn app_at(directory: &std::path::Path) -> (Router, String) {
            let state = AppState::with_persistent_services(
                "127.0.0.1:3333".parse().unwrap(),
                crate::transport::EgressPolicy::default(),
                crate::ai::AiConfig::default(),
                directory.to_path_buf(),
            )
            .unwrap();
            let token = state.auth.token().to_string();
            (router(state), token)
        }

        let mut random = [0u8; 12];
        getrandom::fill(&mut random).unwrap();
        let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let directory = TestDirectory(std::env::temp_dir().join(format!(
            "refiners-routes-{}-{suffix}",
            std::process::id()
        )));
        let (app, token) = app_at(&directory.0);
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects",
            json!({"name": "people", "grid": dto()}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let grid = grid_from_dto(&dto()).unwrap();
        let operation = Operation::set_cell(&grid, 0, 0, CellValue::string("Bob")).unwrap();
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/operations",
            json!({"past": [operation_to_json(&operation)], "future": []}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, checkpoint) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/checkpoints",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(checkpoint["checkpoint"], "saved");
        assert_eq!(checkpoint["persistent"], true);
        assert_eq!(checkpoint["engine_version"], "2.0.1");
        let (status, project_status) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/status",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(project_status["undo_operations"], 1);
        assert!(project_status["file_bytes"].as_u64().unwrap() > 0);
        let (status, queried) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/duckdb/query",
            json!({"sql": "SELECT name FROM refine_grid"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(queried["rows"][0][0]["string"], "Bob");
        drop(app);

        let (app, token) = app_at(&directory.0);
        let (_, restored) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(restored["rows"][0][0]["string"], "Bob");
        let (_, undone) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/undo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(undone["changed"], true);
        let (_, restored) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(restored["rows"][0][0]["string"], "Alice");
        let (_, redone) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/redo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(redone["changed"], true);
        let (_, projects) = call(
            app,
            &token,
            Method::GET,
            "/api/projects",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(projects.as_array().unwrap().len(), 1);
        assert_eq!(projects[0]["name"], "people");
    }

    #[tokio::test]
    async fn ai_is_off_by_default_on_http_routes() {
        let (app, token) = test_app();
        let (status, health) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/health",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(health["ai"]["enabled"], false);
        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/ai/chat",
            json!({"messages": [{"role": "user", "content": "hello"}]}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    // protection keeps mappings private and fetch is default deny
    #[tokio::test]
    async fn protection_keeps_mappings_private_fetch() {
        let (app, token) = test_app();
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects",
            json!({"name": "people", "grid": dto()}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, report) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/protect",
            json!({"actions": {"0": {"type": "pseudonymize"}}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(report["changed_cells"], 1);
        assert!(!report.to_string().contains("Alice"));
        let (_, protected) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        let pseudonym = protected["rows"][0][0]["string"]
            .as_str()
            .unwrap()
            .to_string();
        assert_ne!(pseudonym, "Alice");
        let (status, mapped) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/protection/pseudonymize",
            json!({"column": 0, "values": ["Alice"]}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(mapped["values"][0].as_str().unwrap(), pseudonym);
        let (status, repeated) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/protect",
            json!({"actions": {"0": {"type": "pseudonymize"}}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(repeated["changed_cells"], 0);

        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/undo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/redo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, redone) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(redone["rows"][0][0]["string"].as_str().unwrap(), pseudonym);
        let (status, sealed) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/protect",
            json!({
                "actions": {"0": {"type": "pseudonymize"}},
                "seal_history": true
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(sealed["history_cleared"], true);
        let (_, undone) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/undo",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(undone["changed"], false);

        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/fetch",
            json!({"url": "https://example.com/"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        for url in [
            "http://127.0.0.1:8080/",
            "http://localhost:8080/",
            "http://[::1]:8080/",
        ] {
            let (status, _) = json_call(
                app.clone(),
                &token,
                Method::POST,
                "/api/fetch",
                json!({"url": url}),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "expected deny for {url}");
        }

        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/fetch",
            json!({
                "url": "https://example.com/",
                "headers": [["Accept", "text/plain"], ["accept", "application/json"]]
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[cfg(feature = "duckdb-native")]
    // persistent duckdb query is isolated from metadata and external access
    #[tokio::test]
    async fn persistent_duckdb_query_isolated_meta() {
        struct TestDirectory(std::path::PathBuf);
        impl Drop for TestDirectory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let mut random = [0u8; 12];
        getrandom::fill(&mut random).unwrap();
        let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let directory = TestDirectory(std::env::temp_dir().join(format!(
            "refiners-query-iso-{}-{suffix}",
            std::process::id()
        )));
        let state = AppState::with_persistent_services(
            "127.0.0.1:3333".parse().unwrap(),
            crate::transport::EgressPolicy::default(),
            crate::ai::AiConfig::default(),
            directory.0.clone(),
        )
        .unwrap();
        let token = state.auth.token().to_string();
        let app = router(state);
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/import/csv",
            "text/csv",
            b"name,age\nAlice,30\nBob,25\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, result) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/duckdb/query",
            json!({"sql": "SELECT name FROM refine_grid ORDER BY name"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["rows"][0][0]["string"], "Alice");

        for sql in [
            "SELECT * FROM refiners_meta",
            "SELECT * FROM read_csv_auto('/etc/hostname')",
            "SELECT * FROM glob('/etc/*')",
            "SET enable_external_access = true",
            "DROP TABLE refine_grid",
        ] {
            let (status, _) = json_call(
                app.clone(),
                &token,
                Method::POST,
                "/api/projects/people/duckdb/query",
                json!({"sql": sql}),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "expected rejection for {sql}");
        }
    }

    #[cfg(feature = "duckdb-native")]
    #[tokio::test]
    async fn csv_and_duckdb_queries_are_read_only() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/import/csv",
            "text/csv",
            b"name,age\nAlice,30\nBob,25\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, result) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/duckdb/query",
            json!({"sql": "SELECT name FROM refine_grid ORDER BY name"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["rows"][0][0]["string"], "Alice");
        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/people/duckdb/query",
            json!({"sql": "DROP TABLE refine_grid"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    // profile endpoint returns column quality metrics
    #[tokio::test]
    async fn profile_ep_ret_col_quality_metrics() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/import/csv",
            "text/csv",
            b"name,age\nAlice,30\nBob,25\nAlice,\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, profile) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/profile",
            json!({"column": 0, "top_n": 5}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(profile["name"], "name");
        assert_eq!(profile["total_rows"], 3);
        assert_eq!(profile["distinct_count"], 2);
        assert_eq!(profile["top_values"][0]["value"], "Alice");
        assert_eq!(profile["top_values"][0]["count"], 2);

        let (status, age) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/people/profile",
            json!({"column": 1}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(age["inferred_type"], "number");
        assert_eq!(age["null_count"], 1);
        assert_eq!(age["numeric_stats"]["count"], 2);
    }

    // paged rows supports single and multi key sorting and caps
    #[tokio::test]
    async fn paged_rows_supp_single_multi_key_sorting() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/import/csv",
            "text/csv",
            b"group,score,name\nB,10,z\nA,20,m\nA,30,a\nB,5,b\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        // Single-key sort via GET query params
        let (status, page) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/rows?offset=0&limit=2&sort_column=1&sort_dir=desc",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(page["total_rows"], 4);
        assert_eq!(page["rows"].as_array().unwrap().len(), 2);
        assert_eq!(page["rows"][0]["cells"][2], "a");
        assert_eq!(page["rows"][1]["cells"][2], "m");

        // Multi-key sort via POST sorting array: group asc, score desc
        let (status, sorted) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/people/rows",
            json!({
                "offset": 0,
                "limit": 4,
                "sorting": [
                    {"column": 0, "direction": "asc"},
                    {"column": 1, "direction": "desc"}
                ]
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let names: Vec<&str> = sorted["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["cells"][2].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["a", "m", "z", "b"]);

        // Excessive sort key count rejected
        let too_many: Vec<Value> = (0..=MAX_SORT_KEYS)
            .map(|_| json!({"column": 0, "direction": "asc"}))
            .collect();
        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/people/rows",
            json!({"sorting": too_many}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    // recon endpoints enforce headers limits and read only summary
    #[tokio::test]
    async fn recon_endpoints_enforce_hdrs_limits_read() {
        let (app, token) = test_app();
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects",
            json!({"name": "people", "grid": dto()}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, summary) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/people/recon",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(summary["read_only"], true);
        assert_eq!(summary["columns"][0]["judgment"]["no_recon"], 1);

        // Invalid service id containing whitespace rejected
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::PUT,
            "/api/recon/services/bad%20id",
            json!({
                "name": "Bad",
                "identifierSpace": "https://example.invalid/id/",
                "schemaSpace": "https://example.invalid/schema/",
                "entities": []
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Register valid service
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::PUT,
            "/api/recon/services/svc",
            json!({
                "name": "Svc",
                "identifierSpace": "https://example.invalid/id/",
                "schemaSpace": "https://example.invalid/schema/",
                "entities": [{"id": "Q1", "name": "Alice"}]
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        // Unsupported Content-Type rejected
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/recon/svc",
            "text/html",
            b"{}".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);

        // Form-encoded payload still accepted
        let (status, form_resp) = call(
            app.clone(),
            &token,
            Method::POST,
            "/recon/svc",
            "application/x-www-form-urlencoded",
            b"queries=%7B%22q0%22%3A%7B%22query%22%3A%22Alice%22%7D%7D".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(form_resp["q0"]["result"][0]["id"], "Q1");

        // Oversized query batch rejected
        let mut batch = serde_json::Map::new();
        for i in 0..=MAX_RECON_QUERIES_PER_BATCH {
            batch.insert(format!("q{i}"), json!({"query": "Alice"}));
        }
        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/recon/svc",
            Value::Object(batch),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    // import pc axis and wikitext endpoints round trip and reject duplicates
    #[tokio::test]
    async fn imp_pc_axis_wikitext_endpoints_rt_rej() {
        let (app, token) = test_app();
        let px = concat!(
            "STUB=\"region\";\n",
            "HEADING=\"year\";\n",
            "VALUES(\"region\")=\"North\",\"South\";\n",
            "VALUES(\"year\")=\"2024\";\n",
            "DATA=10 20;\n",
        );
        let (status, created) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/pxproj/import/pc-axis",
            "text/plain",
            px.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(created["rows"], 2);
        assert_eq!(created["columns"], 2);

        // Duplicate project name rejected with 409 Conflict
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/pxproj/import/pc-axis",
            "text/plain",
            px.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);

        let wt = "{|\n! Name !! Role\n|-\n| Alice || Engineer\n|}\n";
        let (status, wt_created) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/wtproj/import/wikitext",
            "text/plain",
            wt.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(wt_created["rows"], 1);
        assert_eq!(wt_created["columns"], 2);

        let (status, grid) = call(
            app,
            &token,
            Method::GET,
            "/api/projects/wtproj/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(grid["rows"][0][0]["string"], "Alice");
    }

    #[cfg(feature = "duckdb-native")]
    // sparql endpoint queries triples and blocks service clauses
    #[tokio::test]
    async fn sparql_ep_queries_triples_blocks_svc() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/rdfproj/import/csv",
            "text/csv",
            b"subject,predicate,object\nhttp://ex.org/a,http://ex.org/name,O'Brien\nhttp://ex.org/b,http://ex.org/name,caf\xc3\xa9\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, result) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/rdfproj/sparql",
            json!({"query": "SELECT ?s ?o WHERE { ?s <http://ex.org/name> ?o FILTER(?o = \"O'Brien\") }"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["rows"].as_array().unwrap().len(), 1);
        assert_eq!(result["rows"][0][1]["string"], "O'Brien");

        let (status, utf8_res) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/rdfproj/sparql",
            json!({"query": "SELECT ?s ?o WHERE { ?s <http://ex.org/name> ?o FILTER(?o = \"café\") }"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(utf8_res["rows"].as_array().unwrap().len(), 1);
        assert_eq!(utf8_res["rows"][0][1]["string"], "café");

        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/rdfproj/sparql",
            json!({"query": "SELECT ?s WHERE { SERVICE <https://example.invalid/sparql> { ?s ?p ?o } }"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[cfg(feature = "duckdb-native")]
    // import duckdb endpoint imports read only and rejects paths
    #[tokio::test]
    async fn imp_duckdb_ep_imps_read_rej_paths() {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).unwrap();
        let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let temp_path = std::env::temp_dir().join(format!(
            "refiners-srv-test-db-{}-{suffix}.duckdb",
            std::process::id()
        ));
        {
            let mut db = refiners_core::DuckDbBridge::open(&temp_path).unwrap();
            let grid = grid_from_dto(&dto()).unwrap();
            db.load_grid(&grid, "people").unwrap();
        }
        let db_bytes = std::fs::read(&temp_path).unwrap();
        let _ = std::fs::remove_file(&temp_path);
        let mut wal = temp_path.as_os_str().to_os_string();
        wal.push(".wal");
        let _ = std::fs::remove_file(wal);

        let (app, token) = test_app();

        // Arbitrary host file path query param rejected
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/duckproj/import/duckdb?path=/etc/passwd",
            "application/octet-stream",
            db_bytes.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Unknown table rejected
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/duckproj/import/duckdb?table=missing",
            "application/octet-stream",
            db_bytes.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Sole table imported read-only
        let (status, created) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/duckproj/import/duckdb",
            "application/octet-stream",
            db_bytes,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(created["rows"], 1);
        assert_eq!(created["columns"], 1);

        let (status, grid) = call(
            app,
            &token,
            Method::GET,
            "/api/projects/duckproj/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(grid["rows"][0][0]["string"], "Alice");
    }

    // cross lookup endpoint returns plain json matches and validates inputs
    #[tokio::test]
    async fn cross_lookup_ep_ret_plain_json_match_vld() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/orders/import/csv",
            "text/csv",
            b"cust_id,item\n1,book\n2,pen\n9,mug\n,hat\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/customers/import/csv",
            "text/csv",
            b"id,tag\n1,vip\n1,repeat\n2,new\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, resp) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/orders/cross-lookup",
            json!({
                "source_column": 0,
                "target_project": "customers",
                "target_key_column": 0,
                "target_value_column": 1,
                "offset": 0,
                "limit": 10
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(resp["max_matches_per_key"], MAX_CROSS_LOOKUP_MATCHES);
        let results = resp["results"].as_array().unwrap();
        assert_eq!(results.len(), 4);
        assert_eq!(results[0]["key"], 1.0);
        assert_eq!(results[0]["matches"], json!(["vip", "repeat"]));
        assert_eq!(results[1]["matches"], json!(["new"]));
        assert_eq!(results[2]["matches"], json!([]));
        assert_eq!(results[3]["key"], Value::Null);
        assert_eq!(results[3]["matches"], json!([]));

        // Missing target project -> 404
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/orders/cross-lookup",
            json!({
                "source_column": 0,
                "target_project": "missing",
                "target_key_column": 0,
                "target_value_column": 1
            }),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // Out-of-bounds column -> 400
        let (status, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/orders/cross-lookup",
            json!({
                "source_column": 9,
                "target_project": "customers",
                "target_key_column": 0,
                "target_value_column": 1
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Unknown field rejected by deny_unknown_fields -> 422
        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/orders/cross-lookup",
            json!({
                "source_column": 0,
                "target_project": "customers",
                "target_key_column": 0,
                "target_value_column": 1,
                "extra": true
            }),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // xml tree endpoints outline children subtree and reject dtd
    #[tokio::test]
    async fn xml_tree_endpoints_outline_children() {
        let (app, token) = test_app();
        let xml = "<catalog><book id=\"1\"><title>Rust</title></book><book id=\"2\"><title>SQL</title></book></catalog>";

        let (status, outline) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/xml/outline",
            json!({"xml": xml, "options": {"max_depth": 2}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(outline["root"]["tag"], "catalog");

        let (status, expanded) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/xml/outline",
            json!({"xml": xml, "expanded_ids": [0, 1]}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(expanded["root"]["expanded"], true);

        let (status, page) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/xml/children",
            json!({"xml": xml, "node_id": 0, "offset": 0, "limit": 1}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(page["total_children"], 2);
        assert_eq!(page["children"].as_array().unwrap().len(), 1);
        assert_eq!(page["truncated"], true);

        let (status, subtree) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/xml/subtree",
            json!({"xml": xml, "node_id": 1, "max_chars": 200}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(subtree["node_id"], 1);
        assert!(subtree["text"].as_str().unwrap().contains("<title>Rust</title>"));

        // DTD rejected (DTD-disabled parser)
        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/xml/outline",
            json!({"xml": "<!DOCTYPE foo [<!ENTITY x \"y\">]><foo/>"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    // import bibtex ris and fasta endpoints round trip and reject duplicates
    #[tokio::test]
    async fn imp_bibtex_ris_fasta_endpoints_rt_rej() {
        let (app, token) = test_app();

        let bib = "@article{k1, title = {Hello}, year = 2025}\n";
        let (status, created) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/bibp/import/bibtex",
            "text/plain",
            bib.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(created["rows"], 1);
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/bibp/import/bibtex",
            "text/plain",
            bib.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);

        let ris = "TY  - JOUR\nAU  - Doe, Jane\nER  -\n";
        let (status, ris_created) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/risp/import/ris",
            "text/plain",
            ris.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(ris_created["rows"], 1);

        let fa = ">seq1 desc\nATGCGC\n";
        let (status, fa_created) = call(
            app,
            &token,
            Method::POST,
            "/api/projects/fap/import/fasta",
            "text/plain",
            fa.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(fa_created["rows"], 1);
        assert_eq!(fa_created["columns"], 5);
    }

    // scatterplot svg export endpoint returns svg
    #[tokio::test]
    async fn scatterplot_svg_expt_ep_ret_svg() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/pts/import/csv",
            "text/csv",
            b"x,y\n1,2\n3,4\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/projects/pts/export/scatterplot.svg")
            .header(header::HOST, "127.0.0.1:3333")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({"x_column": 0, "y_column": 1, "title": "Scatter"}))
                    .unwrap(),
            ))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let ct = response
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(ct.starts_with("image/svg+xml"), "unexpected content-type: {ct}");
        let body = axum::body::to_bytes(response.into_body(), MAX_REQUEST_BYTES)
            .await
            .unwrap();
        let svg = std::str::from_utf8(&body).unwrap();
        assert!(svg.contains("<svg"), "missing <svg tag");
        assert!(svg.contains("Scatter"));
        assert_eq!(svg.matches("<circle ").count(), 2);
    }

    // wave n importers validators and filename refiner routes
    #[tokio::test]
    async fn wave_n_importers_validators_filename() {
        let (app, token) = test_app();

        // CSL-JSON import + duplicate 409
        let csl = r#"[{"id":"c1","type":"article-journal","title":"Test","author":[{"family":"Doe","given":"Jane"}]}]"#;
        let (status, res) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/cslp/import/csl-json",
            "application/json",
            csl.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(res["rows"], 1);
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/cslp/import/csl-json",
            "application/json",
            csl.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);

        // EndNote XML import
        let en = "<xml><records><record><rec-number>1</rec-number><titles><title>Paper</title></titles></record></records></xml>";
        let (status, res) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/enp/import/endnote-xml",
            "application/xml",
            en.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(res["rows"], 1);

        // NBIB import
        let nbib = "PMID- 12345\nTI  - Hello\nAU  - Doe J\n";
        let (status, res) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/nbp/import/nbib",
            "text/plain",
            nbib.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(res["rows"], 1);

        // GEDCOM import + validate
        let ged = "0 @I1@ INDI\n1 FAMS @F99@\n";
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/gedp/import/gedcom",
            "text/plain",
            ged.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, gval) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/gedp/validate/gedcom",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(gval["dangling_refs"].as_array().unwrap().len(), 1);

        // vCard import
        let vcf = "BEGIN:VCARD\nVERSION:3.0\nFN:Ada\nEND:VCARD\n";
        let (status, res) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/vcfp/import/vcard",
            "text/vcard",
            vcf.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(res["rows"], 1);

        // Org-chart + effective-date validators
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/hrp/import/csv",
            "text/csv",
            b"id,mgr,start,end\nE1,E1,2024-01-01,2024-06-30\nE1,GHOST,2024-06-01,\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, oval) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/hrp/validate/org-chart",
            json!({"id_column": 0, "manager_column": 1}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(oval["self_managers"], json!(["E1"]));
        assert_eq!(oval["duplicate_ids"], json!(["E1"]));
        let (status, dval) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/hrp/validate/effective-dates",
            json!({"entity_column": 0, "start_column": 2, "end_column": 3}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(dval["overlaps"].as_array().unwrap().len(), 1);

        // Non-mutating filename refiner with POSIX shell script
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/filesp/import/csv",
            "text/csv",
            b"filename\nMy Report Final.PDF\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, plan) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/filesp/refine/filenames",
            json!({
                "column": 0,
                "case": "snake",
                "lowercase_extension": true,
                "include_shell_script": true
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(plan["changed_count"], 1);
        assert!(plan["shell_script"].as_str().unwrap().contains("mv -n -- "));
    }

    // Tests citation impact and distribution HTTP routes.
    #[tokio::test]
    async fn bib_impact_and_dist_routes() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/bibm/import/csv",
            "text/csv",
            b"cites,journal\n25,A\n10,A\n4,B\n2,C\n0,D\nna,E\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, imp) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/bibm/bibliometrics/impact",
            json!({"column": 0}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(imp["h_index"], 3);
        assert_eq!(imp["g_index"], 5);
        assert_eq!(imp["skipped"], 1);

        let (status, dist) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/bibm/bibliometrics/distributions",
            json!({"column": 1, "kind": "bradford"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(dist["result"]["total_articles"], 6);
    }

    // Tests coauthorship JSON, GraphML, and GEXF outputs.
    #[tokio::test]
    async fn bib_coauth_json_and_xml_routes() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/coa/import/csv",
            "text/csv",
            b"authors,doi\nAlice; Bob,10.1000/abc\nBob; Carol,10.1000/def\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, summary) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/coa/bibliometrics/coauthorship",
            json!({"author_column": 0, "doi_column": 1}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(summary["edges"].as_array().unwrap().len(), 2);

        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/projects/coa/bibliometrics/coauthorship")
            .header(header::HOST, "127.0.0.1:3333")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({"author_column": 0, "format": "graphml"})).unwrap(),
            ))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), MAX_REQUEST_BYTES)
            .await
            .unwrap();
        assert!(std::str::from_utf8(&bytes).unwrap().contains("<graphml"));

        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/projects/coa/bibliometrics/coauthorship")
            .header(header::HOST, "127.0.0.1:3333")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({"author_column": 0, "format": "gexf"})).unwrap(),
            ))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), MAX_REQUEST_BYTES)
            .await
            .unwrap();
        assert!(std::str::from_utf8(&bytes).unwrap().contains("<gexf"));
    }

    // Tests identifier validation and affiliation parsing route.
    #[tokio::test]
    async fn val_ids_route_all_kinds() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/idp/import/csv",
            "text/csv",
            b"doi,aff\nhttps://doi.org/10.1000/XYZ,\"Dept of CS, MIT, USA\"\nnot-a-doi,\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, dois) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/idp/validate/identifiers",
            json!({"column": 0, "kind": "doi"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(dois["valid_count"], 1);
        assert_eq!(dois["invalid_count"], 1);
        assert_eq!(dois["results"][0]["normalized"], "10.1000/xyz");

        let (status, aff) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/idp/validate/identifiers",
            json!({"column": 1, "kind": "affiliation"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(aff["valid_count"], 1);
        assert_eq!(aff["blank_count"], 1);
        assert_eq!(aff["results"][0]["normalized"]["country"], "USA");
    }

    // Tests geo/astro conversion and deny_unknown_fields 422 status.
    #[tokio::test]
    async fn conv_geo_route_and_deny_unknown() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/geop/import/csv",
            "text/csv",
            b"lat,lon,jd\n-122.4,37.8,2451545.0\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, swap) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/geop/convert/geo-astro",
            json!({"column": 0, "second_column": 1, "kind": "swapped_lat_lon"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(swap["results"][0]["value"], "likely_swapped");

        let (status, iso) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/geop/convert/geo-astro",
            json!({"column": 2, "kind": "jd_to_iso_utc"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(iso["results"][0]["value"], "2000-01-01T12:00:00Z");

        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/geop/convert/geo-astro",
            json!({"column": 2, "kind": "jd_to_mjd", "bogus": true}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests MODS XML import route and duplicate 409 check.
    #[tokio::test]
    async fn mods_import_route_round_trip() {
        let (app, token) = test_app();
        let xml = "<mods><titleInfo><title>MODS Test</title></titleInfo></mods>";
        let (status, res) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/modsp/import/mods-xml",
            "application/xml",
            xml.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(res["rows"], 1);
        let (status, _) = call(
            app,
            &token,
            Method::POST,
            "/api/projects/modsp/import/mods-xml",
            "application/xml",
            xml.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
    }

    // Tests citation-links normalization and self-cite counts.
    #[tokio::test]
    async fn cite_links_route_counts() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/clp/import/csv",
            "text/csv",
            b"citing,cited,ts\nhttps://doi.org/10.1000/a,10.1000/b,P1Y\n10.1000/a,doi:10.1000/A,\nbad,10.1000/b,\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, resp) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/clp/bibliometrics/citation-links",
            json!({"citing_col": 0, "cited_col": 1, "timespan_col": 2}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(resp["valid_count"], 2);
        assert_eq!(resp["self_citation_count"], 1);
        assert_eq!(resp["invalid_count"], 1);
    }

    // Tests citation-graph JSON, GraphML, GEXF, and 422 reject.
    #[tokio::test]
    async fn cite_graph_route_and_422() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/cgp/import/csv",
            "text/csv",
            b"citing,cited\nP1,R1\nP1,R2\nP2,R1\nP2,R2\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, j) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/cgp/bibliometrics/citation-graph",
            json!({"citing_col": 0, "cited_col": 1, "kind": "cocitation"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(j["edge_count"], 1);
        assert_eq!(j["edges"][0]["weight"], 2);

        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/projects/cgp/bibliometrics/citation-graph")
            .header(header::HOST, "127.0.0.1:3333")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({
                    "citing_col": 0,
                    "cited_col": 1,
                    "kind": "bib_coupling",
                    "format": "graphml"
                }))
                .unwrap(),
            ))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), MAX_REQUEST_BYTES)
            .await
            .unwrap();
        assert!(std::str::from_utf8(&bytes).unwrap().contains("<graphml"));

        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/cgp/bibliometrics/citation-graph",
            json!({"citing_col": 0, "cited_col": 1, "kind": "cocitation", "extra": 1}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests canonical-cites route with custom aliases and 422.
    #[tokio::test]
    async fn norm_cites_route_and_aliases() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/ccp/import/csv",
            "text/csv",
            b"k,cite\n1,John 3:16\n2,\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, resp) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/ccp/normalize/canonical-cites",
            json!({"column": 1}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(resp["matched_count"], 1);
        assert_eq!(resp["blank_count"], 1);
        assert_eq!(resp["results"][0]["osis"], "John.3.16");

        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/ccp/normalize/canonical-cites",
            json!({"column": 1, "bogus": true}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests EAC-CPF XML import route and duplicate 409 check.
    #[tokio::test]
    async fn eac_cpf_import_route_and_409() {
        let (app, token) = test_app();
        let xml = concat!(
            "<eac-cpf xmlns=\"urn:isbn:1-931666-33-4\">",
            "<control><recordId>E1</recordId></control>",
            "<cpfDescription><identity><entityType>person</entityType>",
            "<nameEntry><part>Ada</part></nameEntry></identity></cpfDescription></eac-cpf>",
        );
        let (status, res) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/eacp/import/eac-cpf",
            "application/xml",
            xml.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(res["rows"], 1);
        let (status, _) = call(
            app,
            &token,
            Method::POST,
            "/api/projects/eacp/import/eac-cpf",
            "application/xml",
            xml.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
    }

    // Tests CDX import route and duplicate 409 check.
    #[tokio::test]
    async fn cdx_import_route_and_409() {
        let (app, token) = test_app();
        let cdx = "org,example)/ 20240101000000 https://example.org/ text/html 200 ABC - - 1024\n";
        let (status, res) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/cdxp/import/cdx",
            "text/plain",
            cdx.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(res["rows"], 1);
        let (status, _) = call(
            app,
            &token,
            Method::POST,
            "/api/projects/cdxp/import/cdx",
            "text/plain",
            cdx.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
    }

    // Tests media-ids normalization counts and 422 reject.
    #[tokio::test]
    async fn media_ids_route_and_422() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/midp/import/csv",
            "text/csv",
            b"k,id\n1,https://openalex.org/w2741809807\n2,bad\n3,\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, resp) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/midp/normalize/media-ids",
            json!({"column": 1, "kind": "openalex"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(resp["valid_count"], 1);
        assert_eq!(resp["invalid_count"], 1);
        assert_eq!(resp["blank_count"], 1);
        assert_eq!(resp["results"][0]["normalized"], "W2741809807");

        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/midp/normalize/media-ids",
            json!({"column": 1, "kind": "openalex", "extra": 1}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests pivot aggregation, bounds, and 422 deny_unknown_fields.
    #[tokio::test]
    async fn pivot_route_and_422() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/pivp/import/csv",
            "text/csv",
            b"dept,q,rev\nEng,Q1,10\nEng,Q1,20\nSales,Q2,5\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, resp) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/pivp/pivot",
            json!({"row_col": 0, "pivot_col": 1, "val_col": 2, "agg": "sum"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(resp["row_labels"], json!(["Eng", "Sales"]));
        assert_eq!(resp["cells"][0][0], json!(30.0));

        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/pivp/pivot",
            json!({"row_col": 0, "pivot_col": 1, "agg": "count", "extra": 1}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests word-level diff route and 422 deny_unknown_fields.
    #[tokio::test]
    async fn diff_route_and_422() {
        let (app, token) = test_app();
        let (status, resp) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/anyp/diff",
            json!({"left": "red fox", "right": "blue fox"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(resp["op_count"], 3);
        assert_eq!(resp["ops"][0], json!({"op": "del", "text": "red"}));
        assert_eq!(resp["ops"][1], json!({"op": "ins", "text": "blue"}));

        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/anyp/diff",
            json!({"left": "a", "right": "b", "extra": true}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests transactional trim-all route and 422 reject.
    #[tokio::test]
    async fn trim_all_route_and_422() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/trmp/import/csv",
            "text/csv",
            b"a,b\n  hi ,clean\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, resp) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/trmp/trim-all",
            "application/json",
            b"{}".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(resp["changed_cells"], 1);

        let (status, resp2) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/trmp/trim-all",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(resp2["changed_cells"], 0);

        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/trmp/trim-all",
            json!({"extra": 1}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests offline spell-check and cluster representative ranking routes.
    #[tokio::test]
    async fn vocab_spell_route_and_422() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/vsp/import/csv",
            "text/csv",
            b"w\nhello\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, resp) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/vsp/vocab/spell",
            json!({
                "dict_text": "colour\t5\ncolor\t1\ncatalog\t1\n",
                "queries": ["colur"],
                "members": [{"text": "colur", "count": 2}, {"text": "colour", "count": 1}]
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(resp["suggestions"][0]["hits"][0]["word"], "colour");
        assert_eq!(resp["cluster_rep"], "colour");

        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/vsp/vocab/spell",
            json!({"dict_text": "hi", "extra": true}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests offline TSV vocab matching and 422 on unknown fields.
    #[tokio::test]
    async fn vocab_match_route_and_422() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/vmc/import/csv",
            "text/csv",
            b"t\nalpha\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, resp) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/vmc/vocab/match",
            json!({
                "vocab_text": "id1\tLibraries\tLibrary\n",
                "format": "tsv",
                "queries": ["library"]
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(resp["term_count"], 1);
        assert_eq!(resp["matches"][0]["hits"][0]["id"], "id1");

        let (status, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/vmc/vocab/match",
            json!({"vocab_text": "", "format": "tsv", "queries": [], "extra": 1}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests geo/tools extraction, haversine, and GeoJSON export route.
    #[tokio::test]
    async fn geo_tools_and_geojson_rt() {
        let (app, token) = test_app();
        let csv = b"lat,lon,note,lat2,lon2\n40.7,-74.0,https://example.org/a #ff00aa,34.0,-118.2\n";
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/geop/import/csv",
            "text/csv",
            csv.to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, host) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/geop/geo/tools",
            json!({"column": 2, "op": "extract_host"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(host["results"][0]["value"], "example.org");

        let (status, hav) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/geop/geo/tools",
            json!({"column": 0, "op": "haversine_km", "second_col": 1, "lat2_col": 3, "lon2_col": 4}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(hav["results"][0]["value"].as_f64().unwrap() > 3900.0);

        let (status, gj) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/geop/export/geojson",
            json!({"lat_col": 0, "lon_col": 1, "prop_cols": [2]}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(gj["type"], "FeatureCollection");
        assert_eq!(gj["features"][0]["geometry"]["coordinates"], json!([-74.0, 40.7]));
    }

    // Tests TEI headers & ARFF import routes and duplicate 409 check.
    #[tokio::test]
    async fn tei_and_arff_import_409() {
        let (app, token) = test_app();
        let tei = r#"<TEI><teiHeader><fileDesc><titleStmt><title>D</title></titleStmt></fileDesc></teiHeader></TEI>"#;
        let (st, r) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/teip/import/tei-headers",
            "application/xml",
            tei.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(r["rows"], 1);
        let (st, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/teip/import/tei-headers",
            "application/xml",
            tei.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let arff = "@relation d\n@attribute a string\n@data\nhello\n";
        let (st, r) = call(
            app,
            &token,
            Method::POST,
            "/api/projects/arffp/import/arff",
            "text/plain",
            arff.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(r["rows"], 1);
    }

    // Tests GeoJSON, VCF, and GFF3 import routes.
    #[tokio::test]
    async fn geojson_vcf_gff3_import() {
        let (app, token) = test_app();
        let gj = r#"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[1,2]},"properties":{"k":"v"}}]}"#;
        let (st, r) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/gjp/import/geojson",
            "application/geo+json",
            gj.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(r["rows"], 1);

        let vcf = "##fileformat=VCFv4.2\n#CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\nchr1\t100\t.\tA\tG\t30\tPASS\t.\n";
        let (st, r) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/vcfp/import/vcf",
            "text/plain",
            vcf.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(r["rows"], 1);

        let gff = "##gff-version 3\nchr1\tsrc\tgene\t1\t100\t.\t+\t.\tID=g1\n";
        let (st, r) = call(
            app,
            &token,
            Method::POST,
            "/api/projects/gffp/import/gff3",
            "text/plain",
            gff.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(r["rows"], 1);
    }

    // Tests CoNLL-U, access log, and HL7 v2 imports + 409 duplicate.
    #[tokio::test]
    async fn domain_logs_import_routes() {
        let (app, token) = test_app();
        let conllu = "# sent_id = s1\n1\tHi\thi\tINTJ\t_\t_\t0\troot\t_\t_\n";
        let (st, r) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/conp/import/conllu",
            "text/plain",
            conllu.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(r["rows"], 1);
        let (st, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/conp/import/conllu",
            "text/plain",
            conllu.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let log = "127.0.0.1 - - [10/Oct/2024:13:55:36 +0000] \"GET / HTTP/1.1\" 200 10\n";
        let (st, r) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/logp/import/access-log",
            "text/plain",
            log.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(r["rows"], 1);

        let hl7 = "MSH|^~\\&|A|B|C|D|20240101||ORU^R01|1|P|2.5\n";
        let (st, r) = call(
            app,
            &token,
            Method::POST,
            "/api/projects/hl7p/import/hl7-v2",
            "text/plain",
            hl7.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(r["rows"], 1);
    }

    // Tests LDIF, QIF, and JCAMP-DX import routes.
    #[tokio::test]
    async fn editions_ldif_import_routes() {
        let (app, token) = test_app();
        let ldif = "dn: uid=a,dc=x\ncn: Ada\n";
        let (st, r) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/ldifp/import/ldif",
            "text/plain",
            ldif.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(r["rows"], 1);

        let qif = "!Type:Bank\nD01/01/2024\nT-5.00\n^\n";
        let (st, r) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/qifp/import/qif",
            "text/plain",
            qif.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(r["rows"], 1);

        let jdx = "##TITLE=Water\n##END=\n";
        let (st, r) = call(
            app,
            &token,
            Method::POST,
            "/api/projects/jdxp/import/jcamp-dx",
            "text/plain",
            jdx.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(r["rows"], 1);
    }

    // Tests EDTF batch validator counts and 422 deny_unknown_fields.
    #[tokio::test]
    async fn edtf_validate_route_and_422() {
        let (app, token) = test_app();
        let (st, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/edtfp/import/csv",
            "text/csv",
            b"k,d\n1,c. 1420\n2,-0044~\n3,not-a-date\n4,\n".to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, resp) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/edtfp/validate/edtf",
            json!({"column": 1}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(resp["valid_count"], 2);
        assert_eq!(resp["invalid_count"], 1);
        assert_eq!(resp["blank_count"], 1);
        assert_eq!(resp["results"][0]["normalized"], "1420~");

        let (st, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/edtfp/validate/edtf",
            json!({"column": 1, "extra": true}),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests Google Ngrams import route and 409 duplicate rejection.
    #[tokio::test]
    async fn ngrams_import_route_and_409() {
        let (app, token) = test_app();
        let data = "climate_NOUN\t1990,10,5\t2000,25,12\n";
        let (st, r) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/ngp/import/google-ngrams",
            "text/tab-separated-values",
            data.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(r["rows"], 2);

        let (st, _) = call(
            app,
            &token,
            Method::POST,
            "/api/projects/ngp/import/google-ngrams",
            "text/tab-separated-values",
            data.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
    }

    // Tests unit parse, SI, convert modes, and 422 deny_unknown_fields.
    #[tokio::test]
    async fn convert_units_route_and_422() {
        let (app, token) = test_app();
        let (st, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/unitp/import/csv",
            "text/csv",
            b"k,m\n1,2 km\n2,bad\n3,\n".to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, p) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/unitp/convert/units",
            json!({"column": 1, "mode": "parse"}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(p["converted_count"], 1);
        assert_eq!(p["invalid_count"], 1);
        assert_eq!(p["blank_count"], 1);
        assert_eq!(p["results"][0]["category"], "length");

        let (st, si) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/unitp/convert/units",
            json!({"column": 1, "mode": "to_si"}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(si["results"][0]["value"], json!(2000.0));
        assert_eq!(si["results"][0]["unit"], "m");

        let (st, cv) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/unitp/convert/units",
            json!({"column": 1, "mode": "convert", "target_unit": "mi"}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(cv["results"][0]["value"].as_f64().unwrap() > 1.24);

        let (st, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/unitp/convert/units",
            json!({"column": 1, "mode": "to_si", "extra": 1}),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests scholar-ids batch validation and 422 deny_unknown_fields.
    #[tokio::test]
    async fn scholar_ids_route_and_422() {
        let (app, token) = test_app();
        let (st, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/sidp/import/csv",
            "text/csv",
            b"k,val\n1,https://arxiv.org/pdf/2301.12345V2.pdf\n2,bad\n3,\n".to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, resp) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/sidp/validate/scholar-ids",
            json!({"column": 1, "kind": "arxiv"}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(resp["valid_count"], 1);
        assert_eq!(resp["invalid_count"], 1);
        assert_eq!(resp["blank_count"], 1);
        assert_eq!(resp["results"][0]["normalized"], "2301.12345v2");

        let (st, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/sidp/validate/scholar-ids",
            json!({"column": 1, "kind": "oci", "extra": 1}),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests OpenAlex abstract reconstruction route and 422 reject.
    #[tokio::test]
    async fn oa_abstract_route_and_422() {
        let (app, token) = test_app();
        let csv = "k,val\n1,\"{\"\"Hi\"\":[0],\"\"there\"\":[1]}\"\n2,bad\n3,\n";
        let (st, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/oap/import/csv",
            "text/csv",
            csv.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, resp) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/oap/normalize/openalex-abstract",
            json!({"column": 1}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(resp["valid_count"], 1);
        assert_eq!(resp["invalid_count"], 1);
        assert_eq!(resp["blank_count"], 1);
        assert_eq!(resp["results"][0]["abstract"], "Hi there");

        let (st, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/oap/normalize/openalex-abstract",
            json!({"column": 1, "extra": true}),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests Wave X ngram_formats importers, GDELT filename metadata, and 409 duplicate import.
    #[tokio::test]
    async fn wave_x_ngram_import_routes_and_409() {
        let (app, token) = test_app();
        let syn = "runs\tdog/NOUN/nsubj/2 runs/VERB/ROOT/0\t15\t1990,5\t2000,10\n";
        let (st, resp) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/xsyn/import/syntactic-ngrams",
            "text/tab-separated-values",
            syn.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(resp["rows"], 2);

        let (st, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/xsyn/import/syntactic-ngrams",
            "text/tab-separated-values",
            syn.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let gdelt = "12.5\tbreaking news\n";
        let (st, resp) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/xgd/import/gdelt-ngrams?filename=CNN_20240115_120000.ngrams.txt",
            "text/tab-separated-values",
            gdelt.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(resp["rows"], 1);
        let (st, grid) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/xgd/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(grid["rows"][0][0]["string"], "CNN");
        assert_eq!(grid["rows"][0][5]["string"], "20240115_120000");

        let counts = "alpha_NOUN beta\t12\n";
        let (st, resp) = call(
            app,
            &token,
            Method::POST,
            "/api/projects/xcnt/import/ngram-counts",
            "text/tab-separated-values",
            counts.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(resp["rows"], 1);
    }

    // Tests Wave X bibliometrics_io routes and 422 deny_unknown_fields checks.
    #[tokio::test]
    async fn wave_x_bibliometrics_io_routes_and_422() {
        let (app, token) = test_app();
        let csv = concat!(
            "TI,DI,metric,count\n",
            "Paper A,https://doi.org/10.1000/BAD,Total_Item_Requests,10\n",
            "Paper A,10.1000/ok,Unique_Item_Requests,4\n",
        );
        let (st, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/xbib/import/csv",
            "text/csv",
            csv.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, ret) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/xbib/bibliometrics/retractions",
            json!({
                "doi_column": 1,
                "retracted_dois": {"doi:10.1000/bad": "retracted"}
            }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(ret["total_hits"], 1);
        assert_eq!(ret["hits"][0]["doi"], "10.1000/bad");

        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/xbib/bibliometrics/retractions",
            json!({"doi_column": 1, "retracted_dois": {}, "extra": 1}),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

        let (st, cnt) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/xbib/bibliometrics/counter-summary",
            json!({"title_column": 0, "metric_column": 2, "count_column": 3}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(cnt["total_titles"], 1);
        assert_eq!(cnt["summaries"][0]["total_requests"], 10);
        assert_eq!(cnt["summaries"][0]["unique_items"], 4);

        let (st, hdr) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/xbib/bibliometrics/normalize-headers",
            json!({"schema": "web_of_science"}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(hdr["normalized"][0], "title");
        assert_eq!(hdr["normalized"][1], "doi");

        let (st, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/xbib/bibliometrics/normalize-headers",
            json!({"schema": "scopus", "extra": true}),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests Wave X SVG chart routes (image/svg+xml) and 422 deny_unknown_fields.
    #[tokio::test]
    async fn wave_x_svg_chart_routes_and_422() {
        let (app, token) = test_app();
        let csv = "year,x,y\n2020,1,2\n2021,3,4\n";
        let (st, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/xsvg/import/csv",
            "text/csv",
            csv.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/projects/xsvg/charts/timeline")
            .header(header::HOST, "127.0.0.1:3333")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"column":0,"title":"Years"}"#))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("image/svg+xml"));
        let body = axum::body::to_bytes(resp.into_body(), MAX_REQUEST_BYTES)
            .await
            .unwrap();
        assert!(std::str::from_utf8(&body).unwrap().contains("<svg"));

        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/projects/xsvg/charts/scatterplot")
            .header(header::HOST, "127.0.0.1:3333")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"x_column":1,"y_column":2,"max_points":10}"#))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), MAX_REQUEST_BYTES)
            .await
            .unwrap();
        assert_eq!(std::str::from_utf8(&body).unwrap().matches("<circle").count(), 2);

        let (st, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/xsvg/charts/timeline",
            json!({"column": 0, "extra": 1}),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Tests stateless /api/permalinks encode/decode round-trip and 422 rejection.
    #[tokio::test]
    async fn wave_x_permalinks_route_and_422() {
        let (app, token) = test_app();
        let (st, enc) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/permalinks",
            json!({
                "mode": "encode",
                "state": {"project": "demo", "tab": "grid", "page": 2, "sort_desc": true}
            }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let hash = enc["hash"].as_str().unwrap().to_string();
        assert!(hash.starts_with('#'));

        let (st, dec) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/permalinks",
            json!({"mode": "decode", "hash": hash}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(dec["state"]["project"], "demo");
        assert_eq!(dec["state"]["page"], 2);
        assert_eq!(dec["state"]["sort_desc"], true);

        let (st, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/permalinks",
            json!({"mode": "decode", "hash": "#", "extra": 1}),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Verifies /replace dry_run, regex, whole_cell, undoable MassEdit, and 422.
    #[tokio::test]
    async fn replace_dry_regex_undo_422() {
        let (app, token) = test_app();
        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects",
            json!({
                "name": "rep_p",
                "grid": {
                    "columns": ["txt"],
                    "key_column_index": 0,
                    "mode": "rows",
                    "rows": [[{"string": "foo 12"}], [{"string": "foobar"}], [{"string": "FOO"}]]
                }
            }),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        // dry_run does not mutate grid.
        let (st, prv) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/rep_p/replace",
            json!({"column": 0, "find": "foo", "replace": "baz", "dry_run": true}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(prv["dry_run"], true);
        assert_eq!(prv["changed_cells"], 2);
        assert_eq!(prv["matches"][0]["after"], "baz 12");

        // Regex commit + undo via /undo.
        let (st, res) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/rep_p/replace",
            json!({"column": 0, "find": r"\d+", "replace": "[$0]", "regex": true}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(res["changed_cells"], 1);
        let (st, g) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/rep_p/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(g["rows"][0][0]["string"], "foo [12]");

        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/rep_p/undo",
            json!({}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, g) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/rep_p/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(g["rows"][0][0]["string"], "foo 12");

        // whole_cell case-insensitive literal match changes only row 2.
        let (st, wc) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/rep_p/replace",
            json!({
                "column": 0,
                "find": "foo",
                "replace": "$9",
                "case_sensitive": false,
                "whole_cell": true
            }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(wc["changed_cells"], 1);
        let (st, g) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/rep_p/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(g["rows"][1][0]["string"], "foobar");
        assert_eq!(g["rows"][2][0]["string"], "$9");

        // Unknown field returns 422.
        let (st, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/rep_p/replace",
            json!({"column": 0, "find": "a", "replace": "b", "extra": 1}),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Verifies /transform/cross preview, commit, undo, 404 target, and 422.
    #[tokio::test]
    async fn xform_cross_prv_commit_404() {
        let (app, token) = test_app();
        for payload in [
            json!({
                "name": "src_x",
                "grid": {
                    "columns": ["k"],
                    "key_column_index": 0,
                    "mode": "rows",
                    "rows": [[{"string": "a"}], [{"string": "b"}]]
                }
            }),
            json!({
                "name": "tgt_x",
                "grid": {
                    "columns": ["label", "id"],
                    "key_column_index": 0,
                    "mode": "rows",
                    "rows": [[{"string": "hit_a"}, {"string": "a"}]]
                }
            }),
        ] {
            let (st, _) = json_call(
                app.clone(),
                &token,
                Method::POST,
                "/api/projects",
                payload,
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
        }

        // Empty column arg uses target_key_column=1 set on the registry copy.
        let expr = r#"forEach(cross(value, "tgt_x", ""), r, r.cells["label"]).join(",")"#;
        let (st, prv) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/src_x/transform/cross",
            json!({
                "column": 0,
                "expression": expr,
                "target_project": "tgt_x",
                "target_key_column": 1,
                "dry_run": true
            }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(prv["dry_run"], true);
        assert_eq!(prv["changed_cells"], 2);
        assert_eq!(prv["rows"][0]["after"], "hit_a");
        assert_eq!(prv["rows"][1]["after"], "");

        let (st, res) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/src_x/transform/cross",
            json!({
                "column": 0,
                "expression": expr,
                "target_project": "tgt_x",
                "target_key_column": 1
            }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(res["changed_cells"], 2);
        let (st, g) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/src_x/grid",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(g["rows"][0][0]["string"], "hit_a");

        // Missing target project returns 404.
        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/src_x/transform/cross",
            json!({
                "column": 0,
                "expression": "value",
                "target_project": "nope_x",
                "target_key_column": 0
            }),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // Unknown field returns 422.
        let (st, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/src_x/transform/cross",
            json!({
                "column": 0,
                "expression": "value",
                "target_project": "tgt_x",
                "target_key_column": 1,
                "extra": 1
            }),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Verifies /snapshots offline error, validation, 404, and 422 rejection.
    #[cfg(feature = "differential-snapshots")]
    #[tokio::test]
    async fn diff_snaps_offline_err_and_422() {
        let (app, token) = test_app();
        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects",
            json!({"name": "snap_p", "grid": dto()}),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, body) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/snap_p/snapshots",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_IMPLEMENTED);
        let msg = body["error"].as_str().unwrap();
        assert!(msg.contains("not installed offline"), "got: {msg}");
        assert!(msg.contains("runtime INSTALL is disabled"), "got: {msg}");

        let (st, body) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/snap_p/snapshots",
            json!({"action": "create", "name": "v1", "message": "init"}),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_IMPLEMENTED);
        assert!(body["error"].as_str().unwrap().contains("not installed offline"));

        let (st, _) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/missing_p/snapshots",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/snap_p/snapshots",
            json!({"action": "restore", "snapshot_id": -1}),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let (st, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/snap_p/snapshots",
            json!({"action": "create", "name": "v1", "extra": 1}),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[cfg(feature = "duckdb-native")]
    pub(super) struct TmpDbDirGuard(pub(super) std::path::PathBuf);

    #[cfg(feature = "duckdb-native")]
    impl TmpDbDirGuard {
        pub(super) fn new(tag: &str) -> Self {
            let mut rnd = [0u8; 8];
            getrandom::fill(&mut rnd).unwrap();
            let sfx: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
            let dir = std::env::temp_dir().join(format!(
                "refiners-srv-dbdir-{tag}-{}-{sfx}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    #[cfg(feature = "duckdb-native")]
    impl Drop for TmpDbDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(feature = "duckdb-native")]
    pub(super) struct TmpDbGuard(std::path::PathBuf);

    #[cfg(feature = "duckdb-native")]
    impl TmpDbGuard {
        pub(super) fn new_in(dir: &std::path::Path, tag: &str) -> Self {
            let mut rnd = [0u8; 8];
            getrandom::fill(&mut rnd).unwrap();
            let sfx: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
            Self(dir.join(format!(
                "refiners-srv-db-{tag}-{}-{sfx}.duckdb",
                std::process::id()
            )))
        }
        pub(super) fn path_str(&self) -> String {
            self.0.to_string_lossy().into_owned()
        }
    }

    #[cfg(feature = "duckdb-native")]
    impl Drop for TmpDbGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
            let mut wal = self.0.as_os_str().to_os_string();
            wal.push(".wal");
            let _ = std::fs::remove_file(wal);
        }
    }

    #[cfg(feature = "duckdb-native")]
    fn test_app_with_db_dir(dir: std::path::PathBuf) -> (Router, String) {
        let state = AppState::new("127.0.0.1:3333".parse().unwrap())
            .unwrap()
            .with_db_dir(dir);
        let token = state.auth.token().to_string();
        (router(state), token)
    }

    // Covers backends, write, list, read, empty schema, keys, and convert.
    #[cfg(feature = "duckdb-native")]
    #[tokio::test]
    async fn db_hub_routes_roundtrip() {
        let db_dir = TmpDbDirGuard::new("rt");
        let (app, token) = test_app_with_db_dir(db_dir.0.clone());
        let src = TmpDbGuard::new_in(&db_dir.0, "src");
        let dst = TmpDbGuard::new_in(&db_dir.0, "dst");
        let fk_db = TmpDbGuard::new_in(&db_dir.0, "fk");

        // GET /api/db/backends
        let (st, body) = call(
            app.clone(),
            &token,
            Method::GET,
            "/api/db/backends",
            "application/json",
            Vec::new(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(body["loopback_only"], true);
        let backends = body["backends"].as_array().unwrap();
        assert_eq!(backends.len(), 4);
        assert_eq!(backends[0]["name"], "duckdb");
        assert_eq!(backends[0]["enabled"], true);

        // Create project and write to DuckDB
        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects",
            json!({
                "name": "p_people",
                "grid": {
                    "columns": ["id", "name"],
                    "key_column_index": 0,
                    "mode": "rows",
                    "rows": [
                        [{"number": 1}, {"string": "Ada"}],
                        [{"number": 2}, {"string": "Grace"}]
                    ]
                }
            }),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, wr) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/db/write",
            json!({"project": "p_people", "path": src.path_str(), "table": "people"}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(wr["rows_written"], 2);

        // List tables
        let (st, tbls) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/db/tables",
            json!({"path": src.path_str()}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(tbls["tables"], json!(["people"]));

        // Read into new project with limit cap, conflict on duplicate, overwrite OK
        let (st, rd) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/db/read",
            json!({"path": src.path_str(), "table": "people", "project": "p_loaded", "limit": 1}),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(rd["rows"], 1);
        assert_eq!(rd["columns"], 2);
        assert_eq!(rd["overwritten"], false);

        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/db/read",
            json!({"path": src.path_str(), "table": "people", "project": "p_loaded"}),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let (st, rd2) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/db/read",
            json!({"path": src.path_str(), "table": "people", "project": "p_loaded", "overwrite": true}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(rd2["rows"], 2);
        assert_eq!(rd2["overwritten"], true);

        // Convert DuckDB table to another DuckDB file/table
        let (st, cv) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/db/convert",
            json!({
                "path": src.path_str(),
                "table": "people",
                "dst_path": dst.path_str(),
                "dst_table": "people_copy",
                "limit": 1
            }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(cv["mode"], "table");
        assert_eq!(cv["rows_written"], 1);

        // PK/FK introspection + empty-table schema preservation + SQL export
        {
            let db = refiners_core::DuckDbBridge::open(&fk_db.0).unwrap();
            db.execute(
                "CREATE TABLE authors (id INTEGER PRIMARY KEY, name VARCHAR); \
                 CREATE TABLE books (id INTEGER PRIMARY KEY, author_id INTEGER, \
                 FOREIGN KEY (author_id) REFERENCES authors(id)); \
                 CREATE TABLE empty_tbl (k INTEGER, lbl VARCHAR); \
                 INSERT INTO authors VALUES (1, 'Ursula'); \
                 INSERT INTO books VALUES (10, 1);",
            )
            .unwrap();
        }
        let (st, emp) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/db/read",
            json!({"path": fk_db.path_str(), "table": "empty_tbl", "project": "p_empty"}),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(emp["rows"], 0);
        assert_eq!(emp["columns"], 2);

        let (st, keys) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/db/keys",
            json!({"path": fk_db.path_str(), "table": "books"}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(keys["primary_keys"], json!(["id"]));
        assert_eq!(keys["foreign_keys"][0]["ref_table"], "authors");

        let (st, sql_exp) = json_call(
            app,
            &token,
            Method::POST,
            "/api/db/convert",
            json!({"path": fk_db.path_str(), "table": "books", "target_dialect": "postgres"}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(sql_exp["mode"], "sql");
        assert_eq!(sql_exp["target_dialect"], "postgres");
        let sql_txt = sql_exp["sql"].as_str().unwrap();
        assert!(sql_txt.contains("CREATE TABLE \"books\""), "got: {sql_txt}");
        assert!(sql_txt.contains("FOREIGN KEY (\"author_id\")"), "got: {sql_txt}");
    }

    // Rejects missing auth, bad paths/idents, missing project, and unknown fields.
    #[tokio::test]
    async fn db_hub_rejects_bad_paths_and_auth() {
        #[cfg(feature = "duckdb-native")]
        let db_dir = TmpDbDirGuard::new("bad");
        #[cfg(feature = "duckdb-native")]
        let (app, token) = test_app_with_db_dir(db_dir.0.clone());
        #[cfg(not(feature = "duckdb-native"))]
        let (app, token) = test_app();

        // Missing auth -> 401
        let req = Request::builder()
            .method(Method::GET)
            .uri("/api/db/backends")
            .header(header::HOST, "127.0.0.1:3333")
            .body(Body::empty())
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // Missing auth on POST -> 401
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/db/tables")
            .header(header::HOST, "127.0.0.1:3333")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"path":"/tmp/x.duckdb"}"#))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        #[cfg(feature = "duckdb-native")]
        {
            let a_path = db_dir.0.join("a.duckdb").to_string_lossy().into_owned();
            let b_path = db_dir.0.join("b.duckdb").to_string_lossy().into_owned();

            // Non-duckdb path, traversal, URI scheme -> 400
            for bad in [
                "/etc/passwd",
                "/tmp/../evil.duckdb",
                "http://example.com/a.duckdb",
                "   ",
            ] {
                let (st, _) = json_call(
                    app.clone(),
                    &token,
                    Method::POST,
                    "/api/db/tables",
                    json!({"path": bad}),
                )
                .await;
                assert_eq!(st, StatusCode::BAD_REQUEST, "path={bad:?}");
            }

            // Invalid SQL identifier -> 400
            let (st, _) = json_call(
                app.clone(),
                &token,
                Method::POST,
                "/api/db/keys",
                json!({"path": a_path, "table": "bad;drop"}),
            )
            .await;
            assert_eq!(st, StatusCode::BAD_REQUEST);

            // Missing project on write -> 404
            let (st, _) = json_call(
                app.clone(),
                &token,
                Method::POST,
                "/api/db/write",
                json!({"project": "no_such_proj", "path": a_path, "table": "t"}),
            )
            .await;
            assert_eq!(st, StatusCode::NOT_FOUND);

            // Ambiguous / incomplete convert -> 400
            let (st, _) = json_call(
                app.clone(),
                &token,
                Method::POST,
                "/api/db/convert",
                json!({"path": a_path, "table": "t"}),
            )
            .await;
            assert_eq!(st, StatusCode::BAD_REQUEST);
            let (st, _) = json_call(
                app.clone(),
                &token,
                Method::POST,
                "/api/db/convert",
                json!({
                    "path": a_path,
                    "table": "t",
                    "dst_path": b_path,
                    "dst_table": "t2",
                    "target_dialect": "sqlite"
                }),
            )
            .await;
            assert_eq!(st, StatusCode::BAD_REQUEST);
        }

        // Unknown field -> 422
        let (st, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/db/tables",
            json!({"path": "/tmp/a.duckdb", "extra": 1}),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Confines /api/db/* to configured db_dir and rejects unset, outside, and symlink paths.
    #[cfg(feature = "duckdb-native")]
    #[tokio::test]
    async fn db_hub_dir_confinement() {
        // (a) Unset db_dir fails closed with 403
        let (app_unset, tok_unset) = test_app();
        for (uri, payload) in [
            ("/api/db/tables", json!({"path": "/tmp/a.duckdb"})),
            (
                "/api/db/read",
                json!({"path": "/tmp/a.duckdb", "table": "t", "project": "p"}),
            ),
            (
                "/api/db/write",
                json!({"project": "p", "path": "/tmp/a.duckdb", "table": "t"}),
            ),
            ("/api/db/keys", json!({"path": "/tmp/a.duckdb", "table": "t"})),
            (
                "/api/db/convert",
                json!({"path": "/tmp/a.duckdb", "table": "t", "target_dialect": "sqlite"}),
            ),
        ] {
            let (st, body) = json_call(app_unset.clone(), &tok_unset, Method::POST, uri, payload)
                .await;
            assert_eq!(st, StatusCode::FORBIDDEN, "uri={uri}");
            assert!(
                body["error"].as_str().unwrap_or("").contains("db_dir"),
                "uri={uri} body={body}"
            );
        }

        // (b) Path outside configured db_dir is rejected with 403
        let allowed = TmpDbDirGuard::new("allow");
        let outside = TmpDbDirGuard::new("out");
        let out_db = TmpDbGuard::new_in(&outside.0, "secret");
        {
            let db = refiners_core::DuckDbBridge::open(&out_db.0).unwrap();
            db.execute("CREATE TABLE secret (id INTEGER);").unwrap();
        }
        let (app, token) = test_app_with_db_dir(allowed.0.clone());
        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/db/tables",
            json!({"path": out_db.path_str()}),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // (c) Symlink inside db_dir pointing outside is rejected with 403
        #[cfg(unix)]
        {
            let link = allowed.0.join("escape.duckdb");
            std::os::unix::fs::symlink(&out_db.0, &link).unwrap();
            let (st, _) = json_call(
                app.clone(),
                &token,
                Method::POST,
                "/api/db/tables",
                json!({"path": link.to_string_lossy()}),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN);

            // Symlink directory inside db_dir pointing outside is rejected with 403
            let dir_link = allowed.0.join("sub_escape");
            std::os::unix::fs::symlink(&outside.0, &dir_link).unwrap();
            let via_dir = dir_link
                .join(out_db.0.file_name().unwrap())
                .to_string_lossy()
                .into_owned();
            let (st, _) = json_call(
                app,
                &token,
                Method::POST,
                "/api/db/tables",
                json!({"path": via_dir}),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN);
        }
    }

    // Covers schema validate (summary, PK, FK, DDL) and FK candidate inference.
    #[tokio::test]
    async fn db_schema_routes_validate_and_infer() {
        let (app, token) = test_app();
        for payload in [
            json!({
                "name": "authors",
                "grid": {
                    "columns": ["id", "name"],
                    "key_column_index": 0,
                    "mode": "rows",
                    "rows": [
                        [{"number": 1}, {"string": "Ada"}],
                        [{"number": 2}, {"string": "Grace"}]
                    ]
                }
            }),
            json!({
                "name": "books",
                "grid": {
                    "columns": ["id", "author_id", "title"],
                    "key_column_index": 0,
                    "mode": "rows",
                    "rows": [
                        [{"number": 10}, {"number": 1}, {"string": "Notes"}],
                        [{"number": 10}, {"number": 99}, {"string": "Orphan"}]
                    ]
                }
            }),
        ] {
            let (st, _) = json_call(
                app.clone(),
                &token,
                Method::POST,
                "/api/projects",
                payload,
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
        }

        // Validate books PK (dup id=10), FK (orphan author_id=99), and DDL
        let (st, val) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/db/schema/validate",
            json!({
                "project": "books",
                "pk_cols": ["id"],
                "fk": {
                    "child_cols": ["author_id"],
                    "parent_project": "authors",
                    "parent_cols": ["id"]
                },
                "dialect": "postgres",
                "include_ddl": true
            }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(val["summary"]["row_count"], 2);
        assert_eq!(val["summary"]["columns"][0]["col_type"], "integer");
        assert_eq!(val["pk_validation"]["is_valid"], false);
        assert_eq!(val["pk_validation"]["dup_groups"], 1);
        assert_eq!(val["fk_validation"]["is_valid"], false);
        assert_eq!(val["fk_validation"]["orphan_rows"], 1);
        assert_eq!(val["dialect"], "postgres");
        assert!(val["ddl"].as_str().unwrap().contains("CREATE TABLE \"books\""));

        // Missing parent project -> 404; missing column -> 400
        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/db/schema/validate",
            json!({
                "project": "books",
                "fk": {"child_cols": ["author_id"], "parent_project": "nope", "parent_cols": ["id"]}
            }),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/db/schema/validate",
            json!({"project": "books", "pk_cols": ["missing_col"]}),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Infer FK candidates across books and authors
        let (st, inf) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/db/schema/infer-fk",
            json!({"project_a": "books", "project_b": "authors", "min_overlap": 0.5}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let cands = inf["candidates"].as_array().unwrap();
        assert!(
            cands.iter().any(|c| c["child_table"] == "books"
                && c["child_col"] == "author_id"
                && c["parent_table"] == "authors"
                && c["parent_col"] == "id"),
            "got: {cands:?}"
        );

        // Same project and bad min_overlap -> 400
        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/db/schema/infer-fk",
            json!({"project_a": "books", "project_b": "books"}),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let (st, _) = json_call(
            app,
            &token,
            Method::POST,
            "/api/db/schema/infer-fk",
            json!({"project_a": "books", "project_b": "authors", "min_overlap": 1.5}),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }

    // Tests kNN PPM clustering route and unknown distance error message.
    #[tokio::test]
    async fn cluster_knn_ppm_route() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/ppmtest/import/csv",
            "text/csv",
            b"org\nuniversity of oxford\nuniversity of oxfrod\nbanana republic corp\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (st, resp) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/ppmtest/cluster",
            json!({
                "method": "knn",
                "column": 0,
                "distance": "ppm",
                "max_distance": 0.45,
                "block_size": 6
            }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let clusters = resp["clusters"].as_array().unwrap();
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0]["members"].as_array().unwrap().len(), 2);

        let (st, err) = json_call(
            app,
            &token,
            Method::POST,
            "/api/projects/ppmtest/cluster",
            json!({
                "method": "knn",
                "column": 0,
                "distance": "bogus",
                "max_distance": 0.5
            }),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert!(err["error"].as_str().unwrap().contains("ppm"));
    }

    // Verifies SetCell op edits a single cell, rejects out-of-bounds, and undoes/redoes cleanly.
    #[tokio::test]
    async fn set_cell_op_roundtrips_undo() {
        let (app, token) = test_app();
        let (status, _) = call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/celltest/import/csv",
            "text/csv",
            b"name,city\nAlice,NYC\nBob,LA\n".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/celltest/ops",
            json!({"op": "set_cell", "row": 1, "column": 1, "value": "Los Angeles"}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, rows) = json_call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/celltest/rows?offset=0&limit=10",
            json!({}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(rows["rows"][1]["cells"][1], "Los Angeles");

        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/celltest/ops",
            json!({"op": "set_cell", "row": 99, "column": 0, "value": "x"}),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let (st, _) = json_call(
            app.clone(),
            &token,
            Method::POST,
            "/api/projects/celltest/undo",
            json!({}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, rows) = json_call(
            app.clone(),
            &token,
            Method::GET,
            "/api/projects/celltest/rows?offset=0&limit=10",
            json!({}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(rows["rows"][1]["cells"][1], "LA");
    }

    // Verifies --ui-dir serves index unauthenticated, keeps /api auth, and blocks traversal.
    #[tokio::test]
    async fn ui_dir_serves_blocks_traversal() {
        let tmp = std::env::temp_dir().join(format!(
            "refiners-ui-dir-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("index.html"), "<!doctype html><title>UI</title>").unwrap();
        let canonical = std::fs::canonicalize(&tmp).unwrap();

        let addr: std::net::SocketAddr = "127.0.0.1:3333".parse().unwrap();
        let state = AppState::new(addr).unwrap().with_ui_dir(canonical);
        let app = router(state);

        let req = Request::builder()
            .uri("/")
            .header(header::HOST, "127.0.0.1:3333")
            .body(axum::body::Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
            "nosniff"
        );
        assert_eq!(res.headers().get(header::X_FRAME_OPTIONS).unwrap(), "DENY");

        let api_req = Request::builder()
            .uri("/api/projects")
            .header(header::HOST, "127.0.0.1:3333")
            .body(axum::body::Body::empty())
            .unwrap();
        let api_res = app.clone().oneshot(api_req).await.unwrap();
        assert_eq!(api_res.status(), StatusCode::UNAUTHORIZED);

        let trav_req = Request::builder()
            .uri("/../etc/passwd")
            .header(header::HOST, "127.0.0.1:3333")
            .body(axum::body::Body::empty())
            .unwrap();
        let trav_res = app.clone().oneshot(trav_req).await.unwrap();
        assert!(matches!(
            trav_res.status(),
            StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND
        ));

        let api_miss_req = Request::builder()
            .uri("/api/does-not-exist")
            .header(header::HOST, "127.0.0.1:3333")
            .body(axum::body::Body::empty())
            .unwrap();
        let api_miss_res = app.oneshot(api_miss_req).await.unwrap();
        assert_eq!(api_miss_res.status(), StatusCode::NOT_FOUND);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

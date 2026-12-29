use super::*;
use crate::ai::ChatRequest as AiChatRequest;
use refiners_core::{
    search_rows, transform_column_with_options, MatchScope, OnError, Operation, SearchMode,
    SearchParams, TransformOptions,
};
use serde::de::DeserializeOwned;

pub(super) async fn handle_mcp(
    State(state): State<AppState>,
    Json(request): Json<Value>,
) -> Response {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let valid = request
        .as_object()
        .is_some_and(|object| object.get("jsonrpc").and_then(Value::as_str) == Some("2.0"))
        && request.get("method").and_then(Value::as_str).is_some()
        && request
            .get("id")
            .map(|id| id.is_string() || id.is_number() || id.is_null())
            .unwrap_or(true);
    if !valid {
        return json_rpc_error(id, McpError::new(-32600, "invalid JSON-RPC 2.0 request"));
    }
    let notification = request.get("id").is_none();
    let method = request
        .get("method")
        .and_then(Value::as_str)
        .expect("validated method");
    if method == "notifications/initialized" {
        return StatusCode::ACCEPTED.into_response();
    }
    match dispatch(state, method, request.get("params")).await {
        Ok(result) => Json(json!({"jsonrpc": "2.0", "id": id, "result": result})).into_response(),
        Err(_) if notification => StatusCode::ACCEPTED.into_response(),
        Err(error) => json_rpc_error(id, error),
    }
}

async fn dispatch(
    state: AppState,
    method: &str,
    params: Option<&Value>,
) -> Result<Value, McpError> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "refiners", "version": env!("CARGO_PKG_VERSION")},
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tool_definitions()})),
        "tools/call" => {
            let params =
                params.ok_or_else(|| McpError::new(-32602, "missing tools/call params"))?;
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| McpError::new(-32602, "tools/call requires a tool name"))?;
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            call_tool(state, name, arguments).await
        }
        _ => Err(McpError::new(-32601, format!("method not found: {method}"))),
    }
}

async fn call_tool(state: AppState, name: &str, arguments: Value) -> Result<Value, McpError> {
    let protection = matches!(name, "protect_project" | "pseudonymize_values");
    let _permit = state
        .quotas
        .acquire(protection)
        .map_err(|error| McpError::new(-32001, error.to_string()))?;
    let result = call_tool_inner(state, name, arguments).await?;
    Ok(json!({
        "content": [{"type": "text", "text": result.to_string()}],
        "structuredContent": result,
        "isError": false,
    }))
}

async fn call_tool_inner(state: AppState, name: &str, arguments: Value) -> Result<Value, McpError> {
    match name {
        "list_projects" => {
            let Json(value) = list_projects(State(state)).await;
            Ok(value)
        }
        "get_project" => {
            let args: NameArgs = parse_args(arguments)?;
            let Json(grid) = get_grid(State(state), Path(args.name))
                .await
                .map_err(task_error)?;
            to_value(grid)
        }
        "get_rows" => {
            let args: GetRowsToolArgs = parse_args(arguments)?;
            let Json(value) = query_rows_impl(
                state,
                args.name,
                RowsRequest {
                    offset: args.offset,
                    limit: args.limit,
                    sort_column: args.sort_column,
                    sort_dir: args.sort_dir,
                    sorting: args.sorting,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "get_recon_summary" => {
            let args: NameArgs = parse_args(arguments)?;
            let Json(value) = get_project_recon_impl(state, args.name)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "cross_lookup" => {
            let args: CrossLookupToolArgs = parse_args(arguments)?;
            let Json(value) = cross_lookup_impl(
                state,
                args.name,
                CrossLookupRequest {
                    source_column: args.source_column,
                    target_project: args.target_project,
                    target_key_column: args.target_key_column,
                    target_value_column: args.target_value_column,
                    offset: args.offset,
                    limit: args.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "create_project" => {
            let args: CreateProject = parse_args(arguments)?;
            let (_, Json(value)) = create_project(State(state), Json(args))
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "import_csv" => {
            let args: ImportCsvArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_csv(
                State(state),
                Path(args.name),
                Bytes::from(args.csv.into_bytes()),
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "transform_column" => {
            let args: TransformArgs = parse_args(arguments)?;
            transform_project(state, args).await
        }
        "search" => {
            let args: SearchArgs = parse_args(arguments)?;
            search_project(state, args).await
        }
        "apply_operations" => {
            let args: OperationsArgs = parse_args(arguments)?;
            let body = serde_json::to_string(&args.history)
                .map_err(|error| McpError::new(-32602, error.to_string()))?;
            let Json(value) = apply_operations(State(state), Path(args.name), body)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "undo" => {
            let args: NameArgs = parse_args(arguments)?;
            let Json(value) = undo(State(state), Path(args.name))
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "redo" => {
            let args: NameArgs = parse_args(arguments)?;
            let Json(value) = redo(State(state), Path(args.name))
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "get_history" => {
            let args: NameArgs = parse_args(arguments)?;
            let Json(value) = get_history(State(state), Path(args.name))
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "revert_to" => {
            let args: RevertToolArgs = parse_args(arguments)?;
            let Json(value) = revert_history_impl(state, args.name, args.past_len)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "preview_transform" => {
            let args: PreviewToolArgs = parse_args(arguments)?;
            let Json(value) = preview_transform_impl(
                state,
                args.name,
                PreviewRequest {
                    column: args.column,
                    expression: args.expression,
                    on_error: args.on_error,
                    limit: args.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "profile_column" => {
            let args: ProfileToolArgs = parse_args(arguments)?;
            let Json(value) = profile_column_impl(
                state,
                args.name,
                ProfileRequest {
                    column: args.column,
                    top_n: args.top_n,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "compute_facet" => {
            let args: FacetToolArgs = parse_args(arguments)?;
            let Json(value) = compute_facet_impl(state, args.name, args.facet)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "compute_clusters" => {
            let args: ClusterToolArgs = parse_args(arguments)?;
            let Json(value) = compute_clusters_impl(state, args.name, args.request)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "merge_clusters" => {
            let args: MergeClustersToolArgs = parse_args(arguments)?;
            let Json(value) = merge_clusters_impl(
                state,
                args.name,
                MergeClustersRequest {
                    column: args.column,
                    clusters: args.clusters,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "import_orcid" => {
            let args: ImportOrcidArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_orcid_impl(
                state,
                args.name,
                args.format.as_deref().unwrap_or("xml"),
                args.kind.as_deref().unwrap_or("record"),
                args.section.as_deref().unwrap_or("works"),
                args.payload.as_bytes(),
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "import_pc_axis" => {
            let args: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_pc_axis_impl(state, args.name, &args.data)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "import_wikitext" => {
            let args: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_wikitext_impl(state, args.name, &args.data)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "import_bibtex" => {
            let args: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_bibtex_impl(state, args.name, &args.data)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "import_ris" => {
            let args: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_ris_impl(state, args.name, &args.data)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "import_fasta" => {
            let args: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_fasta_impl(state, args.name, &args.data)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "import_csl_json" => {
            let args: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_csl_json_impl(state, args.name, &args.data)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "import_endnote_xml" => {
            let args: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_endnote_xml_impl(state, args.name, &args.data)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "import_nbib" => {
            let args: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_nbib_impl(state, args.name, &args.data)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "import_gedcom" => {
            let args: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_gedcom_impl(state, args.name, &args.data)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "import_vcard" => {
            let args: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_vcard_impl(state, args.name, &args.data)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "validate_gedcom" => {
            let args: NameArgs = parse_args(arguments)?;
            let Json(value) = validate_gedcom_impl(state, args.name)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "validate_org_chart" => {
            let args: OrgChartToolArgs = parse_args(arguments)?;
            let Json(value) = validate_org_chart_impl(
                state,
                args.name,
                OrgChartRequest {
                    id_column: args.id_column,
                    manager_column: args.manager_column,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "detect_effective_date_overlaps" => {
            let args: EffectiveDatesToolArgs = parse_args(arguments)?;
            let Json(value) = validate_effective_dates_impl(
                state,
                args.name,
                EffectiveDatesRequest {
                    entity_column: args.entity_column,
                    start_column: args.start_column,
                    end_column: args.end_column,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "refine_filenames" => {
            let args: RefineFilenamesToolArgs = parse_args(arguments)?;
            let Json(value) = refine_filenames_impl(
                state,
                args.name,
                RefineFilenamesRequest {
                    column: args.column,
                    created_column: args.created_column,
                    modified_column: args.modified_column,
                    join_delimiter: args.join_delimiter,
                    case: args.case,
                    prefix: args.prefix,
                    suffix: args.suffix,
                    pattern: args.pattern,
                    pad_numbers_to: args.pad_numbers_to,
                    preserve_extension: args.preserve_extension,
                    lowercase_extension: args.lowercase_extension,
                    extension_action: args.extension_action,
                    date_position: args.date_position,
                    date_source: args.date_source,
                    date_format: args.date_format,
                    sanitize_cross_platform: args.sanitize_cross_platform,
                    max_length: args.max_length,
                    dedupe_collisions: args.dedupe_collisions,
                    case_insensitive_collisions: args.case_insensitive_collisions,
                    include_shell_script: args.include_shell_script,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "bibliometrics_impact" => {
            let args: BibImpactToolArgs = parse_args(arguments)?;
            let Json(value) = bib_impact_impl(state, args.name, BibImpactReq { column: args.column })
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "bibliometrics_distributions" => {
            let args: BibDistToolArgs = parse_args(arguments)?;
            let Json(value) = bib_dist_impl(
                state,
                args.name,
                BibDistReq {
                    column: args.column,
                    kind: args.kind,
                    top_n: args.top_n,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "bibliometrics_coauthorship" => {
            let args: BibCoauthToolArgs = parse_args(arguments)?;
            let Json(value) = bib_coauth_summary_impl(
                state,
                args.name,
                BibCoauthReq {
                    author_column: args.author_column,
                    doi_column: args.doi_column,
                    delimiter: args.delimiter,
                    max_authors_per_row: args.max_authors_per_row,
                    max_edges: args.max_edges,
                    format: args.format,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "validate_identifiers" => {
            let args: ValIdsToolArgs = parse_args(arguments)?;
            let Json(value) = val_ids_impl(
                state,
                args.name,
                ValIdsReq {
                    column: args.column,
                    kind: args.kind,
                    offset: args.offset,
                    limit: args.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "convert_geo_astro" => {
            let args: ConvGeoToolArgs = parse_args(arguments)?;
            let Json(value) = conv_geo_impl(
                state,
                args.name,
                ConvGeoReq {
                    column: args.column,
                    second_column: args.second_column,
                    kind: args.kind,
                    is_lat: args.is_lat,
                    precision: args.precision,
                    offset: args.offset,
                    limit: args.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "import_mods_xml" => {
            let args: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_mods_xml_impl(state, args.name, &args.data)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "normalize_citation_links" => {
            let args: CiteLinksToolArgs = parse_args(arguments)?;
            let Json(value) = bib_cite_links_impl(
                state,
                args.name,
                CiteLinksReq {
                    citing_col: args.citing_col,
                    cited_col: args.cited_col,
                    timespan_col: args.timespan_col,
                    offset: args.offset,
                    limit: args.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "bibliometrics_citation_graph" => {
            let args: CiteGraphToolArgs = parse_args(arguments)?;
            let Json(value) = bib_cite_graph_sum_impl(
                state,
                args.name,
                CiteGraphReq {
                    citing_col: args.citing_col,
                    cited_col: args.cited_col,
                    kind: args.kind,
                    max_degree: args.max_degree,
                    max_edges: args.max_edges,
                    format: args.format,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "normalize_canonical_cites" => {
            let args: NormCitesToolArgs = parse_args(arguments)?;
            let Json(value) = norm_cites_impl(
                state,
                args.name,
                NormCitesReq {
                    column: args.column,
                    custom_aliases: args.custom_aliases,
                    offset: args.offset,
                    limit: args.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "import_eac_cpf" => {
            let args: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_eac_cpf_impl(state, args.name, &args.data)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "import_cdx" => {
            let args: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(value)) = import_cdx_impl(state, args.name, &args.data)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "normalize_media_ids" => {
            let args: MediaIdsToolArgs = parse_args(arguments)?;
            let Json(value) = norm_media_ids_impl(
                state,
                args.name,
                MediaIdsReq {
                    column: args.column,
                    kind: args.kind,
                    offset: args.offset,
                    limit: args.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "compute_pivot" => {
            let args: PivotToolArgs = parse_args(arguments)?;
            let Json(value) = pivot_impl(
                state,
                args.name,
                PivotReq {
                    row_col: args.row_col,
                    pivot_col: args.pivot_col,
                    val_col: args.val_col,
                    agg: args.agg,
                    max_rows: args.max_rows,
                    max_cols: args.max_cols,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "diff_cell_text" => {
            let args: DiffReq = parse_args(arguments)?;
            let Json(value) = diff_impl(args).map_err(task_error)?;
            Ok(value)
        }
        "trim_all_cells" => {
            let args: ProjectNameArgs = parse_args(arguments)?;
            let Json(value) = trim_all_impl(state, args.name)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "vocab_spell" => {
            let args: SpellToolArgs = parse_args(arguments)?;
            let _ = norm_proj(&args.name).map_err(task_error)?;
            let Json(value) = vocab_spell_impl(SpellReq {
                dict_text: args.dict_text,
                max_edit: args.max_edit,
                limit: args.limit,
                queries: args.queries,
                members: args.members,
            })
            .map_err(task_error)?;
            Ok(value)
        }
        "vocab_match" => {
            let args: VocabMatchToolArgs = parse_args(arguments)?;
            let _ = norm_proj(&args.name).map_err(task_error)?;
            let Json(value) = vocab_match_impl(VocabMatchReq {
                vocab_text: args.vocab_text,
                format: args.format,
                min_score: args.min_score,
                limit: args.limit,
                queries: args.queries,
            })
            .map_err(task_error)?;
            Ok(value)
        }
        "geo_text_tools" => {
            let args: GeoToolArgs = parse_args(arguments)?;
            let Json(value) = geo_tools_impl(
                state,
                args.name,
                GeoToolReq {
                    column: args.column,
                    op: args.op,
                    second_col: args.second_col,
                    lat2_col: args.lat2_col,
                    lon2_col: args.lon2_col,
                    offset: args.offset,
                    limit: args.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "export_geojson" => {
            let args: GeoJsonToolArgs = parse_args(arguments)?;
            let (name, bytes) = export_geojson_bytes(
                state,
                args.name,
                GeoJsonReq {
                    lat_col: args.lat_col,
                    lon_col: args.lon_col,
                    prop_cols: args.prop_cols,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(json!({
                "name": name,
                "bytes": bytes.len(),
                "media_type": "application/geo+json; charset=utf-8",
                "http_export": format!("POST /api/projects/{name}/export/geojson"),
            }))
        }
        "import_tei_headers" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_tei_headers).await.map_err(task_error)?;
            Ok(v)
        }
        "import_tei_persons" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_tei_persons).await.map_err(task_error)?;
            Ok(v)
        }
        "import_tei_correspondence" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_tei_correspondence).await.map_err(task_error)?;
            Ok(v)
        }
        "import_tei_bibl" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_tei_bibl).await.map_err(task_error)?;
            Ok(v)
        }
        "import_tei_speeches" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_tei_speeches).await.map_err(task_error)?;
            Ok(v)
        }
        "import_arff" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_arff).await.map_err(task_error)?;
            Ok(v)
        }
        "import_geojson" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_geojson).await.map_err(task_error)?;
            Ok(v)
        }
        "import_vcf" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_vcf).await.map_err(task_error)?;
            Ok(v)
        }
        "import_gff3" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_gff3).await.map_err(task_error)?;
            Ok(v)
        }
        "import_conllu" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_conllu).await.map_err(task_error)?;
            Ok(v)
        }
        "import_access_log" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_access_log).await.map_err(task_error)?;
            Ok(v)
        }
        "import_hl7_v2" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_hl7_v2).await.map_err(task_error)?;
            Ok(v)
        }
        "import_ldif" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_ldif).await.map_err(task_error)?;
            Ok(v)
        }
        "import_qif" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_qif).await.map_err(task_error)?;
            Ok(v)
        }
        "import_jcamp_dx" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_jcamp_dx).await.map_err(task_error)?;
            Ok(v)
        }
        "validate_edtf" => {
            let a: EdtfValToolArgs = parse_args(arguments)?;
            let Json(v) = val_edtf_impl(
                state,
                a.name,
                EdtfValReq {
                    column: a.column,
                    offset: a.offset,
                    limit: a.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(v)
        }
        "import_google_ngrams" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) =
                import_text_impl(state, a.name, &a.data, import_google_ngrams)
                    .await
                    .map_err(task_error)?;
            Ok(v)
        }
        "convert_units" => {
            let a: ConvertUnitsToolArgs = parse_args(arguments)?;
            let Json(v) = conv_units_impl(
                state,
                a.name,
                ConvertUnitsReq {
                    column: a.column,
                    mode: a.mode,
                    target_unit: a.target_unit,
                    offset: a.offset,
                    limit: a.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(v)
        }
        "validate_scholar_ids" => {
            let a: ScholarIdsToolArgs = parse_args(arguments)?;
            let Json(v) = val_scholar_ids_impl(
                state,
                a.name,
                ScholarIdsReq {
                    column: a.column,
                    kind: a.kind,
                    offset: a.offset,
                    limit: a.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(v)
        }
        "reconstruct_openalex_abstracts" => {
            let a: OaAbstractToolArgs = parse_args(arguments)?;
            let Json(v) = oa_abstract_impl(
                state,
                a.name,
                OaAbstractReq {
                    column: a.column,
                    offset: a.offset,
                    limit: a.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(v)
        }
        "import_syntactic_ngrams" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_syntactic_ngrams)
                .await
                .map_err(task_error)?;
            Ok(v)
        }
        "import_gdelt_ngrams" => {
            let a: ImportGdeltToolArgs = parse_args(arguments)?;
            let (_, Json(v)) =
                import_gdelt_impl(state, a.name, &a.data, a.source, a.date, a.filename)
                    .await
                    .map_err(task_error)?;
            Ok(v)
        }
        "import_ngram_counts" => {
            let a: ImportTextArgs = parse_args(arguments)?;
            let (_, Json(v)) = import_text_impl(state, a.name, &a.data, import_ngram_counts)
                .await
                .map_err(task_error)?;
            Ok(v)
        }
        "flag_retracted_dois" => {
            let a: BibRetractionsToolArgs = parse_args(arguments)?;
            let Json(v) = bib_retractions_impl(
                state,
                a.name,
                BibRetractionsReq {
                    doi_column: a.doi_column,
                    retracted_dois: a.retracted_dois,
                    offset: a.offset,
                    limit: a.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(v)
        }
        "summarize_counter_grid" => {
            let a: BibCounterSummaryToolArgs = parse_args(arguments)?;
            let Json(v) = bib_counter_summary_impl(
                state,
                a.name,
                BibCounterSummaryReq {
                    title_column: a.title_column,
                    metric_column: a.metric_column,
                    count_column: a.count_column,
                    offset: a.offset,
                    limit: a.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(v)
        }
        "normalize_bib_headers" => {
            let a: BibNormalizeHeadersToolArgs = parse_args(arguments)?;
            let Json(v) = bib_normalize_headers_impl(
                state,
                a.name,
                BibNormalizeHeadersReq {
                    schema: a.schema,
                    headers: a.headers,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(v)
        }
        "render_timeline_chart" => {
            let a: TimelineChartToolArgs = parse_args(arguments)?;
            let col = a.column;
            let (svg, opts) = chart_timeline_svg_impl(
                state,
                a.name,
                TimelineChartReq {
                    column: col,
                    width: a.width,
                    height: a.height,
                    title: a.title,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(json!({
                "column": col,
                "width": opts.width,
                "height": opts.height,
                "max_bars": MAX_TIMELINE_BARS,
                "bytes": svg.len(),
                "svg": svg,
            }))
        }
        "render_scatterplot_chart" => {
            let a: ScatterChartToolArgs = parse_args(arguments)?;
            let x_col = a.x_column;
            let y_col = a.y_column;
            let (svg, opts) = chart_scatterplot_svg_impl(
                state,
                a.name,
                ScatterChartReq {
                    x_column: x_col,
                    y_column: y_col,
                    width: a.width,
                    height: a.height,
                    title: a.title,
                    max_points: a.max_points,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(json!({
                "x_column": x_col,
                "y_column": y_col,
                "width": opts.width,
                "height": opts.height,
                "max_points": opts.max_points,
                "bytes": svg.len(),
                "svg": svg,
            }))
        }
        "view_permalink" => {
            let a: PermalinkReq = parse_args(arguments)?;
            let Json(v) = permalinks_impl(a).map_err(task_error)?;
            Ok(v)
        }
        "inspect_xml_tree" => {
            let args: InspectXmlTreeToolArgs = parse_args(arguments)?;
            let Json(value) = xml_outline_impl(XmlOutlineRequest {
                xml: args.xml,
                expanded_ids: args.expanded_ids,
                options: args.options,
            })
            .map_err(task_error)?;
            Ok(value)
        }
        "import_parquet" => {
            #[cfg(feature = "parquet")]
            {
                Err(McpError::new(
                    -32000,
                    "upload raw Parquet bytes via POST /api/projects/{name}/import/parquet (no arbitrary server path reads over MCP)",
                ))
            }
            #[cfg(not(feature = "parquet"))]
            {
                let Json(value) = import_parquet().await.map_err(task_error)?;
                Ok(value)
            }
        }
        "import_duckdb" => {
            #[cfg(feature = "duckdb-native")]
            {
                Err(McpError::new(
                    -32000,
                    "upload raw .duckdb bytes via POST /api/projects/{name}/import/duckdb (optional ?table=<name>; no Base64 or arbitrary server path reads over MCP)",
                ))
            }
            #[cfg(not(feature = "duckdb-native"))]
            {
                let Json(value) = import_duckdb().await.map_err(task_error)?;
                Ok(value)
            }
        }
        "apply_op" => {
            let args: ApplyOpToolArgs = parse_args(arguments)?;
            let Json(value) = apply_op_impl(state, args.name, args.operation)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "export_project" => {
            let args: ExportToolArgs = parse_args(arguments)?;
            export_project_mcp(state, args.name, args.options).await
        }
        "protect_project" => {
            let args: ProtectionToolArgs = parse_args(arguments)?;
            let Json(value) = protect_project_impl(state, args.name, args.policy)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "pseudonymize_values" => {
            let args: PseudonymizeToolArgs = parse_args(arguments)?;
            let Json(value) = pseudonymize_values_impl(
                state,
                args.name,
                PseudonymizeRequest {
                    column: args.column,
                    values: args.values,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        #[cfg(feature = "duckdb-native")]
        "duckdb_query" => {
            let args: DuckDbToolArgs = parse_args(arguments)?;
            let Json(grid) = duckdb_query_impl(state, args.name, SqlQuery { sql: args.sql })
                .await
                .map_err(task_error)?;
            to_value(grid)
        }
        #[cfg(feature = "duckdb-native")]
        "sparql_query" => {
            let args: SparqlToolArgs = parse_args(arguments)?;
            let Json(grid) = sparql_query_impl(state, args.name, SparqlRequest { query: args.query })
                .await
                .map_err(task_error)?;
            to_value(grid)
        }
        #[cfg(not(feature = "duckdb-native"))]
        "sparql_query" => {
            let Json(grid) = sparql_query().await.map_err(task_error)?;
            to_value(grid)
        }
        "fetch_url" => {
            let args: FetchRequest = parse_args(arguments)?;
            let Json(value) = fetch_url_impl(state, args).await.map_err(task_error)?;
            Ok(value)
        }
        "find_replace" => {
            let args: ReplaceToolArgs = parse_args(arguments)?;
            let Json(value) = replace_impl(
                state,
                args.name,
                ReplaceReq {
                    column: args.column,
                    find: args.find,
                    replace: args.replace,
                    regex: args.regex,
                    case_sensitive: args.case_sensitive,
                    whole_cell: args.whole_cell,
                    dry_run: args.dry_run,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "transform_with_cross" => {
            let args: CrossXformToolArgs = parse_args(arguments)?;
            let on_error = args.on_error.map(|oe| match oe {
                OnErrorDto::FailFast => OnErrorParam::FailFast,
                OnErrorDto::KeepOriginal => OnErrorParam::KeepOriginal,
                OnErrorDto::StoreError => OnErrorParam::StoreError,
                OnErrorDto::StoreBlank => OnErrorParam::StoreBlank,
            });
            let Json(value) = xform_cross_impl(
                state,
                args.name,
                CrossXformReq {
                    column: args.column,
                    expression: args.expression,
                    target_project: args.target_project,
                    target_key_column: args.target_key_column,
                    on_error,
                    dry_run: args.dry_run,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        #[cfg(feature = "differential-snapshots")]
        "list_snapshots" => {
            let args: NameArgs = parse_args(arguments)?;
            let Json(value) = list_snaps_impl(state, args.name)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        #[cfg(feature = "differential-snapshots")]
        "manage_snapshot" => {
            let args: ManageSnapToolArgs = parse_args(arguments)?;
            let req = match args.action {
                SnapAction::Create => {
                    if args.snapshot_id.is_some() {
                        return Err(McpError::new(-32602, "snapshot_id is not valid for create"));
                    }
                    let snap_name = args.snapshot_name.ok_or_else(|| {
                        McpError::new(-32602, "action 'create' requires snapshot_name")
                    })?;
                    SnapshotReq::Create {
                        name: snap_name,
                        message: args.message,
                    }
                }
                SnapAction::Restore => {
                    if args.snapshot_name.is_some() || args.message.is_some() {
                        return Err(McpError::new(
                            -32602,
                            "snapshot_name and message are not valid for restore",
                        ));
                    }
                    let snapshot_id = args.snapshot_id.ok_or_else(|| {
                        McpError::new(-32602, "action 'restore' requires snapshot_id")
                    })?;
                    SnapshotReq::Restore { snapshot_id }
                }
            };
            let Json(value) = manage_snap_impl(state, args.name, req)
                .await
                .map_err(task_error)?;
            Ok(value)
        }
        "db_list_backends" => {
            let Json(value) = db_backends_impl();
            Ok(value)
        }
        "db_list_tables" => {
            let args: DbTablesReq = parse_args(arguments)?;
            let Json(value) = db_tables_impl(state, args).await.map_err(task_error)?;
            Ok(value)
        }
        "db_read_table" => {
            let args: DbReadReq = parse_args(arguments)?;
            let (_, Json(value)) = db_read_impl(state, args).await.map_err(task_error)?;
            Ok(value)
        }
        "db_write_table" => {
            let args: DbWriteReq = parse_args(arguments)?;
            let Json(value) = db_write_impl(state, args).await.map_err(task_error)?;
            Ok(value)
        }
        "db_introspect_keys" => {
            let args: DbKeysReq = parse_args(arguments)?;
            let Json(value) = db_keys_impl(state, args).await.map_err(task_error)?;
            Ok(value)
        }
        "db_export_table_sql" => {
            let args: DbExportSqlToolArgs = parse_args(arguments)?;
            let Json(value) = db_convert_impl(
                state,
                DbConvertReq {
                    path: args.path,
                    table: args.table,
                    dst_path: None,
                    dst_table: None,
                    target_dialect: Some(args.target_dialect),
                    limit: args.limit,
                },
            )
            .await
            .map_err(task_error)?;
            Ok(value)
        }
        "db_validate_schema" => {
            let args: DbSchemaValReq = parse_args(arguments)?;
            let Json(value) = db_schema_val_impl(state, args).await.map_err(task_error)?;
            Ok(value)
        }
        "db_infer_fk" => {
            let args: DbInferFkReq = parse_args(arguments)?;
            let Json(value) = db_infer_fk_impl(state, args).await.map_err(task_error)?;
            Ok(value)
        }
        "ai_chat" => {
            let args: AiChatRequest = parse_args(arguments)?;
            ai_chat_impl(state, args).await.map_err(task_error)
        }
        _ => Err(McpError::new(-32602, format!("unknown tool: {name}"))),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DbExportSqlToolArgs {
    path: String,
    table: String,
    target_dialect: String,
    #[serde(default = "dfl_db_limit")]
    limit: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplaceToolArgs {
    name: String,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CrossXformToolArgs {
    name: String,
    column: usize,
    expression: String,
    target_project: String,
    target_key_column: usize,
    on_error: Option<OnErrorDto>,
    #[serde(default)]
    dry_run: bool,
}

#[cfg(feature = "differential-snapshots")]
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum SnapAction {
    Create,
    Restore,
}

#[cfg(feature = "differential-snapshots")]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManageSnapToolArgs {
    name: String,
    action: SnapAction,
    snapshot_name: Option<String>,
    message: Option<String>,
    snapshot_id: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NameArgs {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportCsvArgs {
    name: String,
    csv: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportTextArgs {
    name: String,
    data: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InspectXmlTreeToolArgs {
    xml: String,
    expanded_ids: Option<Vec<u32>>,
    options: Option<XmlOptionsParam>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrgChartToolArgs {
    name: String,
    id_column: usize,
    manager_column: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EffectiveDatesToolArgs {
    name: String,
    entity_column: usize,
    start_column: usize,
    end_column: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefineFilenamesToolArgs {
    name: String,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BibImpactToolArgs {
    name: String,
    column: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BibDistToolArgs {
    name: String,
    column: usize,
    kind: BibDistKind,
    top_n: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BibCoauthToolArgs {
    name: String,
    author_column: usize,
    doi_column: Option<usize>,
    delimiter: Option<String>,
    max_authors_per_row: Option<usize>,
    max_edges: Option<usize>,
    format: Option<CoauthFmt>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ValIdsToolArgs {
    name: String,
    column: usize,
    kind: IdKind,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConvGeoToolArgs {
    name: String,
    column: usize,
    second_column: Option<usize>,
    kind: GeoKind,
    is_lat: Option<bool>,
    precision: Option<usize>,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CiteLinksToolArgs {
    name: String,
    citing_col: usize,
    cited_col: usize,
    timespan_col: Option<usize>,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CiteGraphToolArgs {
    name: String,
    citing_col: usize,
    cited_col: usize,
    kind: CiteGraphKind,
    max_degree: Option<usize>,
    max_edges: Option<usize>,
    format: Option<CoauthFmt>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NormCitesToolArgs {
    name: String,
    column: usize,
    custom_aliases: Option<std::collections::HashMap<String, String>>,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MediaIdsToolArgs {
    name: String,
    column: usize,
    kind: MediaIdKind,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PivotToolArgs {
    name: String,
    row_col: usize,
    pivot_col: usize,
    val_col: Option<usize>,
    agg: PivotAggParam,
    max_rows: Option<usize>,
    max_cols: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpellToolArgs {
    name: String,
    dict_text: String,
    max_edit: Option<usize>,
    limit: Option<usize>,
    queries: Option<Vec<String>>,
    members: Option<Vec<SpellMember>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VocabMatchToolArgs {
    name: String,
    vocab_text: String,
    format: VocabFmt,
    min_score: Option<f64>,
    limit: Option<usize>,
    queries: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GeoToolArgs {
    name: String,
    column: usize,
    op: GeoToolOp,
    second_col: Option<usize>,
    lat2_col: Option<usize>,
    lon2_col: Option<usize>,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GeoJsonToolArgs {
    name: String,
    lat_col: usize,
    lon_col: usize,
    prop_cols: Option<Vec<usize>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EdtfValToolArgs {
    name: String,
    column: usize,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConvertUnitsToolArgs {
    name: String,
    column: usize,
    mode: UnitConvMode,
    target_unit: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScholarIdsToolArgs {
    name: String,
    column: usize,
    kind: ScholarIdKind,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OaAbstractToolArgs {
    name: String,
    column: usize,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportGdeltToolArgs {
    name: String,
    data: String,
    source: Option<String>,
    date: Option<String>,
    filename: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BibRetractionsToolArgs {
    name: String,
    doi_column: usize,
    retracted_dois: HashMap<String, String>,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BibCounterSummaryToolArgs {
    name: String,
    title_column: usize,
    metric_column: usize,
    count_column: usize,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BibNormalizeHeadersToolArgs {
    name: String,
    schema: BibSchemaParam,
    headers: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TimelineChartToolArgs {
    name: String,
    column: usize,
    width: Option<usize>,
    height: Option<usize>,
    title: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScatterChartToolArgs {
    name: String,
    x_column: usize,
    y_column: usize,
    width: Option<usize>,
    height: Option<usize>,
    title: Option<String>,
    max_points: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectNameArgs {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetRowsToolArgs {
    name: String,
    offset: Option<usize>,
    limit: Option<usize>,
    sort_column: Option<usize>,
    sort_dir: Option<SortDirectionParam>,
    sorting: Option<Vec<SortKeyParam>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CrossLookupToolArgs {
    name: String,
    source_column: usize,
    target_project: String,
    target_key_column: usize,
    target_value_column: usize,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[cfg(feature = "duckdb-native")]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SparqlToolArgs {
    name: String,
    query: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum OnErrorDto {
    FailFast,
    KeepOriginal,
    StoreError,
    StoreBlank,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TransformArgs {
    name: String,
    column: usize,
    expression: String,
    on_error: Option<OnErrorDto>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    name: String,
    query: String,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OperationsArgs {
    name: String,
    history: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProtectionToolArgs {
    name: String,
    policy: ProtectionRequest,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PseudonymizeToolArgs {
    name: String,
    column: usize,
    values: Vec<String>,
}

#[cfg(feature = "duckdb-native")]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DuckDbToolArgs {
    name: String,
    sql: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevertToolArgs {
    name: String,
    past_len: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewToolArgs {
    name: String,
    column: usize,
    expression: String,
    on_error: Option<OnErrorParam>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileToolArgs {
    name: String,
    column: usize,
    top_n: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FacetToolArgs {
    name: String,
    facet: FacetRequest,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClusterToolArgs {
    name: String,
    request: ClusterRequest,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeClustersToolArgs {
    name: String,
    column: usize,
    clusters: Vec<ClusterMergeItemDto>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportOrcidArgs {
    name: String,
    /// Raw offline ORCID v3.0 XML or JSON document text (no live API calls).
    payload: String,
    format: Option<String>,
    kind: Option<String>,
    section: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyOpToolArgs {
    name: String,
    operation: OpRequest,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportToolArgs {
    name: String,
    options: ExportRequest,
}

async fn export_project_mcp(
    state: AppState,
    name: String,
    options: ExportRequest,
) -> Result<Value, McpError> {
    let name = norm_proj(&name).map_err(task_error)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))
        .map_err(task_error)?;
    let (content_type, ext, bytes) = export_bytes_for(project, &options).map_err(task_error)?;
    let byte_len = bytes.len();
    // Return text formats inline; for binary formats return metadata only
    // so MCP JSON stays compact (download raw bytes via POST /api/projects/{name}/export).
    if content_type.starts_with("text/")
        || content_type.starts_with("application/json")
        || content_type.starts_with("application/sql")
        || content_type.starts_with("application/n-triples")
        || content_type.starts_with("application/rdf+xml")
        || content_type.starts_with("application/ld+json")
    {
        let text = String::from_utf8(bytes)
            .map_err(|error| McpError::new(-32000, format!("UTF-8 export error: {error}")))?;
        Ok(json!({
            "content_type": content_type,
            "filename": format!("{name}.{ext}"),
            "bytes": byte_len,
            "text": text,
        }))
    } else {
        Ok(json!({
            "content_type": content_type,
            "filename": format!("{name}.{ext}"),
            "bytes": byte_len,
            "binary": true,
            "http_download": format!("/api/projects/{name}/export"),
        }))
    }
}

async fn transform_project(state: AppState, args: TransformArgs) -> Result<Value, McpError> {
    let name = norm_proj(&args.name).map_err(task_error)?;
    let on_error = match args.on_error.unwrap_or(OnErrorDto::FailFast) {
        OnErrorDto::FailFast => OnError::FailFast,
        OnErrorDto::KeepOriginal => OnError::KeepOriginal,
        OnErrorDto::StoreError => OnError::StoreError,
        OnErrorDto::StoreBlank => OnError::StoreBlank,
    };
    let mut inner = state.inner.write().await;
    let project = inner
        .projects
        .get_mut(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))
        .map_err(task_error)?;
    let values = transform_column_with_options(
        &project.grid,
        args.column,
        &args.expression,
        &TransformOptions { on_error },
    )
    .map_err(|error| McpError::new(-32000, error.to_string()))?;
    let mut changes = Vec::new();
    for (row, value) in values.into_iter().enumerate() {
        let original = project.grid.rows()[row]
            .get(args.column)
            .expect("validated column")
            .value();
        if original != &value {
            changes.push((row, value));
        }
    }
    let changed_cells = changes.len();
    if !changes.is_empty() {
        let previous = project.clone();
        let operation = Operation::mass_edit(&project.grid, args.column, changes)
            .map_err(|error| McpError::new(-32000, error.to_string()))?;
        project
            .history
            .execute(operation, &mut project.grid)
            .map_err(|error| McpError::new(-32000, error.to_string()))?;
        if let Err(error) = state.save_project(&name, project).await {
            *project = previous;
            return Err(McpError::new(-32000, error.to_string()));
        }
    }
    Ok(json!({
        "changed_cells": changed_cells,
        "history": history_to_json(&project.history),
    }))
}

async fn search_project(state: AppState, args: SearchArgs) -> Result<Value, McpError> {
    let name = norm_proj(&args.name).map_err(task_error)?;
    let inner = state.inner.read().await;
    let project = inner
        .projects
        .get(&name)
        .ok_or_else(|| ApiError::not_found(format!("project {name:?} does not exist")))
        .map_err(task_error)?;
    let result = search_rows(
        &project.grid,
        &SearchParams {
            query: args.query,
            columns: Vec::new(),
            mode: SearchMode::Contains,
            scope: MatchScope::Any,
            limit: Some(args.limit.unwrap_or(100).clamp(1, 1_000)),
        },
    )
    .map_err(|error| McpError::new(-32000, error.to_string()))?;
    Ok(json!({
        "row_indices": result.row_indices,
        "total_matches": result.total_matches,
        "truncated": result.truncated,
    }))
}

fn parse_args<T: DeserializeOwned>(value: Value) -> Result<T, McpError> {
    serde_json::from_value(value).map_err(|error| McpError::new(-32602, error.to_string()))
}

fn to_value<T: serde::Serialize>(value: T) -> Result<Value, McpError> {
    serde_json::to_value(value).map_err(|error| McpError::new(-32603, error.to_string()))
}

fn task_error(error: ApiError) -> McpError {
    McpError::new(-32000, error.message)
}

#[derive(Debug)]
struct McpError {
    code: i64,
    message: String,
}

impl McpError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

fn json_rpc_error(id: Value, error: McpError) -> Response {
    Json(json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": error.code, "message": error.message},
    }))
    .into_response()
}

fn tool_definitions() -> Value {
    let mut tools = json!([
        tool(
            "list_projects",
            "List native projects",
            object_schema(json!({}), &[])
        ),
        tool(
            "get_project",
            "Load a project grid",
            object_schema(json!({"name": {"type": "string"}}), &["name"])
        ),
        tool(
            "get_rows",
            "Read a paged slice of project rows with optional single-key or multi-key sorting",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000},
                    "sort_column": {"type": "integer", "minimum": 0},
                    "sort_dir": {"enum": ["asc", "ascending", "desc", "descending"]},
                    "sorting": {
                        "type": "array",
                        "maxItems": 16,
                        "items": {
                            "type": "object",
                            "properties": {
                                "column": {"type": "integer", "minimum": 0},
                                "direction": {"enum": ["asc", "ascending", "desc", "descending"]}
                            },
                            "required": ["column"]
                        }
                    }
                }),
                &["name"]
            )
        ),
        tool(
            "get_recon_summary",
            "Inspect read-only per-column reconciliation judgment and best-score summaries",
            object_schema(json!({"name": {"type": "string"}}), &["name"])
        ),
        tool(
            "cross_lookup",
            "Bounded read-only cross-project hash lookup returning plain JSON matches per source row",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "source_column": {"type": "integer", "minimum": 0},
                    "target_project": {"type": "string"},
                    "target_key_column": {"type": "integer", "minimum": 0},
                    "target_value_column": {"type": "integer", "minimum": 0},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000}
                }),
                &["name", "source_column", "target_project", "target_key_column", "target_value_column"]
            )
        ),
        tool(
            "create_project",
            "Create a project from a grid DTO",
            object_schema(
                json!({"name": {"type": "string"}, "grid": {"type": "object"}}),
                &["name", "grid"]
            )
        ),
        tool(
            "import_csv",
            "Create a project from CSV text",
            object_schema(
                json!({"name": {"type": "string"}, "csv": {"type": "string"}}),
                &["name", "csv"]
            )
        ),
        tool(
            "transform_column",
            "Apply an undoable GREL transform",
            object_schema(
                json!({"name": {"type": "string"}, "column": {"type": "integer", "minimum": 0}, "expression": {"type": "string"}, "on_error": {"enum": ["fail_fast", "keep_original", "store_error", "store_blank"]}}),
                &["name", "column", "expression"]
            )
        ),
        tool(
            "search",
            "Search all columns",
            object_schema(
                json!({"name": {"type": "string"}, "query": {"type": "string"}, "limit": {"type": "integer", "minimum": 1, "maximum": 1000}}),
                &["name", "query"]
            )
        ),
        tool(
            "apply_operations",
            "Apply an exported operation history",
            object_schema(
                json!({"name": {"type": "string"}, "history": {"type": "object"}}),
                &["name", "history"]
            )
        ),
        tool(
            "undo",
            "Undo the latest project operation",
            object_schema(json!({"name": {"type": "string"}}), &["name"])
        ),
        tool(
            "redo",
            "Redo the latest undone operation",
            object_schema(json!({"name": {"type": "string"}}), &["name"])
        ),
        tool(
            "get_history",
            "Inspect a project's undo/redo history",
            object_schema(json!({"name": {"type": "string"}}), &["name"])
        ),
        tool(
            "revert_to",
            "Transactionally undo/redo a project to a target past history length",
            object_schema(
                json!({"name": {"type": "string"}, "past_len": {"type": "integer", "minimum": 0}}),
                &["name", "past_len"]
            )
        ),
        tool(
            "preview_transform",
            "Preview a GREL transform on the first N rows without mutating the project",
            object_schema(
                json!({"name": {"type": "string"}, "column": {"type": "integer", "minimum": 0}, "expression": {"type": "string"}, "on_error": {"enum": ["fail_fast", "keep_original", "store_error", "store_blank"]}, "limit": {"type": "integer", "minimum": 1, "maximum": 100}}),
                &["name", "column", "expression"]
            )
        ),
        tool(
            "profile_column",
            "Compute read-only quality statistics for a single column (null/empty/whitespace/error counts, distinct values, top-N, inferred type, numeric stats)",
            object_schema(
                json!({"name": {"type": "string"}, "column": {"type": "integer", "minimum": 0}, "top_n": {"type": "integer", "minimum": 1, "maximum": 100}}),
                &["name", "column"]
            )
        ),
        tool(
            "compute_facet",
            "Compute any core facet engine over a project (text, numeric, boolean, judgment, best_score, blank, duplicates, word, text_length, cell_type, hidden_char, star, flag)",
            object_schema(
                json!({"name": {"type": "string"}, "facet": {"type": "object"}}),
                &["name", "facet"]
            )
        ),
        tool(
            "compute_clusters",
            "Compute value clusters (fingerprint, ngram_fingerprint, cologne, daitch_mokotoff, beider_morse, metaphone3, knn)",
            object_schema(
                json!({"name": {"type": "string"}, "request": {"type": "object"}}),
                &["name", "request"]
            )
        ),
        tool(
            "merge_clusters",
            "Merge selected clusters into a single undoable MassEdit operation",
            object_schema(
                json!({"name": {"type": "string"}, "column": {"type": "integer", "minimum": 0}, "clusters": {"type": "array"}}),
                &["name", "column", "clusters"]
            )
        ),
        tool(
            "import_orcid",
            "Import an offline ORCID v3.0 XML or JSON document (no live ORCID API calls)",
            object_schema(
                json!({"name": {"type": "string"}, "payload": {"type": "string"}, "format": {"enum": ["xml", "json"]}, "kind": {"type": "string"}, "section": {"type": "string"}}),
                &["name", "payload"]
            )
        ),
        tool(
            "import_pc_axis",
            "Create a project from PC-Axis (.px) cube text using bounded pure-Rust parsing",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "import_wikitext",
            "Create a project from the first MediaWiki Wikitext table ({| ... |})",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "import_bibtex",
            "Create a project from inline BibTeX entries using bounded pure-Rust parsing",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "import_ris",
            "Create a project from inline RIS bibliographic records using bounded pure-Rust parsing",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "import_fasta",
            "Create a project from inline FASTA sequences (id, description, length, gc_percent, sequence)",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "import_csl_json",
            "Create a project from inline CSL-JSON citation records",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "import_endnote_xml",
            "Create a project from inline EndNote XML (DTD-disabled)",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "import_nbib",
            "Create a project from inline PubMed/MEDLINE NBIB records",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "import_gedcom",
            "Create a project from inline GEDCOM 5.5.1/7.0 INDI and FAM records",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "import_vcard",
            "Create a project from inline vCard 3.0/4.0 contacts",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "validate_gedcom",
            "Validate GEDCOM dangling references, pedigree cycles, and impossible birth/death years",
            object_schema(json!({"name": {"type": "string"}}), &["name"])
        ),
        tool(
            "validate_org_chart",
            "Validate employee org chart for duplicate IDs, missing managers, self-managers, and reporting cycles",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "id_column": {"type": "integer", "minimum": 0},
                    "manager_column": {"type": "integer", "minimum": 0}
                }),
                &["name", "id_column", "manager_column"]
            )
        ),
        tool(
            "detect_effective_date_overlaps",
            "Detect overlapping or inverted effective-date intervals per entity",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "entity_column": {"type": "integer", "minimum": 0},
                    "start_column": {"type": "integer", "minimum": 0},
                    "end_column": {"type": "integer", "minimum": 0}
                }),
                &["name", "entity_column", "start_column", "end_column"]
            )
        ),
        tool(
            "refine_filenames",
            "Non-mutating batch filename standardization preview with optional POSIX mv -n -- shell script",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "column": {"type": "integer", "minimum": 0},
                    "created_column": {"type": "integer", "minimum": 0},
                    "modified_column": {"type": "integer", "minimum": 0},
                    "join_delimiter": {"type": "string"},
                    "case": {"enum": ["preserve", "lower", "upper", "title", "camel", "snake", "kebab"]},
                    "prefix": {"type": "string"},
                    "suffix": {"type": "string"},
                    "pattern": {"type": "string"},
                    "pad_numbers_to": {"type": "integer", "minimum": 0},
                    "preserve_extension": {"type": "boolean"},
                    "lowercase_extension": {"type": "boolean"},
                    "extension_action": {"type": ["string", "object"]},
                    "date_position": {"enum": ["none", "prefix", "suffix"]},
                    "date_source": {"enum": ["created", "modified"]},
                    "date_format": {"enum": ["iso_date", "compact_date", "year_month", "year", "iso_date_time_safe"]},
                    "sanitize_cross_platform": {"type": "boolean"},
                    "max_length": {"type": "integer", "minimum": 1},
                    "dedupe_collisions": {"type": "boolean"},
                    "case_insensitive_collisions": {"type": "boolean"},
                    "include_shell_script": {"type": "boolean"}
                }),
                &["name", "column"]
            )
        ),
        tool(
            "bibliometrics_impact",
            "Compute offline citation impact metrics (h/g/i10, citations_per_paper, uncited_ratio)",
            object_schema(
                json!({"name": {"type": "string"}, "column": {"type": "integer", "minimum": 0}}),
                &["name", "column"]
            )
        ),
        tool(
            "bibliometrics_distributions",
            "Compute Bradford zones, Lotka productivity, or bounded Zipf top-N terms",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "column": {"type": "integer", "minimum": 0},
                    "kind": {"enum": ["bradford", "lotka", "zipf"]},
                    "top_n": {"type": "integer", "minimum": 1, "maximum": 500}
                }),
                &["name", "column", "kind"]
            )
        ),
        tool(
            "bibliometrics_coauthorship",
            "Build bounded co-authorship graph summary (returns HTTP export pointer for graphml/gexf)",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "author_column": {"type": "integer", "minimum": 0},
                    "doi_column": {"type": "integer", "minimum": 0},
                    "delimiter": {"type": "string"},
                    "max_authors_per_row": {"type": "integer", "minimum": 1, "maximum": 100},
                    "max_edges": {"type": "integer", "minimum": 1, "maximum": 50000},
                    "format": {"enum": ["json", "graphml", "gexf"]}
                }),
                &["name", "author_column"]
            )
        ),
        tool(
            "validate_identifiers",
            "Batch validate/normalize offline identifiers (doi, isbn, isbn10_to_isbn13, issn, isni, ror, lei, email, e164_phone, affiliation)",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "column": {"type": "integer", "minimum": 0},
                    "kind": {"enum": ["doi", "isbn", "isbn10_to_isbn13", "issn", "isni", "ror", "lei", "email", "e164_phone", "affiliation"]},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000}
                }),
                &["name", "column", "kind"]
            )
        ),
        tool(
            "convert_geo_astro",
            "Batch convert DMS/decimal coordinates, swapped lat/lon checks, RA/Dec, and JD/MJD/ISO-UTC epochs",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "column": {"type": "integer", "minimum": 0},
                    "second_column": {"type": "integer", "minimum": 0},
                    "kind": {"enum": ["dms_to_decimal", "decimal_to_dms", "swapped_lat_lon", "ra_to_deg", "dec_to_deg", "jd_to_mjd", "mjd_to_jd", "jd_to_iso_utc", "iso_utc_to_jd"]},
                    "is_lat": {"type": "boolean"},
                    "precision": {"type": "integer", "minimum": 0, "maximum": 6},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000}
                }),
                &["name", "column", "kind"]
            )
        ),
        tool(
            "import_mods_xml",
            "Create a project from inline MODS XML records (DTD-disabled)",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "normalize_citation_links",
            "Batch normalize OpenCitations/Scholix-style (citing, cited, timespan) DOI links and flag self-citations",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "citing_col": {"type": "integer", "minimum": 0},
                    "cited_col": {"type": "integer", "minimum": 0},
                    "timespan_col": {"type": "integer", "minimum": 0},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000}
                }),
                &["name", "citing_col", "cited_col"]
            )
        ),
        tool(
            "bibliometrics_citation_graph",
            "Build bounded co-citation or bibliographic-coupling graph summary (returns HTTP export pointer for graphml/gexf)",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "citing_col": {"type": "integer", "minimum": 0},
                    "cited_col": {"type": "integer", "minimum": 0},
                    "kind": {"enum": ["cocitation", "bib_coupling"]},
                    "max_degree": {"type": "integer", "minimum": 1, "maximum": 50000},
                    "max_edges": {"type": "integer", "minimum": 1, "maximum": 50000},
                    "format": {"enum": ["json", "graphml", "gexf"]}
                }),
                &["name", "citing_col", "cited_col", "kind"]
            )
        ),
        tool(
            "normalize_canonical_cites",
            "Batch normalize biblical, Qumran, classical, and CTS URN citations with optional custom aliases",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "column": {"type": "integer", "minimum": 0},
                    "custom_aliases": {"type": "object"},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000}
                }),
                &["name", "column"]
            )
        ),
        tool(
            "import_eac_cpf",
            "Create a project from inline EAC-CPF archival authority XML (DTD-disabled)",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "import_cdx",
            "Create a project from inline Wayback/CDX/CDXJ capture lines",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "normalize_media_ids",
            "Batch validate and normalize OpenAlex, IMDb, MusicBrainz UUID, or Internet Archive IDs",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "column": {"type": "integer", "minimum": 0},
                    "kind": {"enum": ["openalex", "imdb", "musicbrainz", "ia"]},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000}
                }),
                &["name", "column", "kind"]
            )
        ),
        tool(
            "compute_pivot",
            "Compute a bounded cross-tab pivot table (count, sum, mean, min, max)",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "row_col": {"type": "integer", "minimum": 0},
                    "pivot_col": {"type": "integer", "minimum": 0},
                    "val_col": {"type": "integer", "minimum": 0},
                    "agg": {"enum": ["count", "sum", "mean", "min", "max"]},
                    "max_rows": {"type": "integer", "minimum": 1, "maximum": 200},
                    "max_cols": {"type": "integer", "minimum": 1, "maximum": 100}
                }),
                &["name", "row_col", "pivot_col", "agg"]
            )
        ),
        tool(
            "diff_cell_text",
            "Compute a bounded word-level diff between two text strings",
            object_schema(
                json!({
                    "left": {"type": "string"},
                    "right": {"type": "string"}
                }),
                &["left", "right"]
            )
        ),
        tool(
            "trim_all_cells",
            "Trim leading and trailing whitespace in place across all string cells and persist",
            object_schema(
                json!({"name": {"type": "string"}}),
                &["name"]
            )
        ),
        tool(
            "vocab_spell",
            "Offline spell suggestions and cluster representative ranking from a user-supplied dictionary",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "dict_text": {"type": "string"},
                    "max_edit": {"type": "integer", "minimum": 1, "maximum": 2},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 20},
                    "queries": {"type": "array", "items": {"type": "string"}},
                    "members": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "text": {"type": "string"},
                                "count": {"type": "integer", "minimum": 0}
                            },
                            "required": ["text", "count"]
                        }
                    }
                }),
                &["name", "dict_text"]
            )
        ),
        tool(
            "vocab_match",
            "Offline TSV or SKOS N-Triples vocabulary matching using exact and Dice bigram scoring",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "vocab_text": {"type": "string"},
                    "format": {"enum": ["tsv", "skos_ntriples"]},
                    "min_score": {"type": "number", "minimum": 0, "maximum": 1},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 20},
                    "queries": {"type": "array", "items": {"type": "string"}}
                }),
                &["name", "vocab_text", "format", "queries"]
            )
        ),
        tool(
            "geo_text_tools",
            "Batch geo, extractor, taxonomy, and clinical format syntax helpers over a project column",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "column": {"type": "integer", "minimum": 0},
                    "op": {"enum": [
                        "haversine_km", "wkt_centroid", "extract_host", "extract_hex_colors",
                        "extract_emails", "extract_urls", "extract_dois", "parse_binomial_name",
                        "is_valid_icd10", "is_valid_loinc", "is_valid_npi"
                    ]},
                    "second_col": {"type": "integer", "minimum": 0},
                    "lat2_col": {"type": "integer", "minimum": 0},
                    "lon2_col": {"type": "integer", "minimum": 0},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000}
                }),
                &["name", "column", "op"]
            )
        ),
        tool(
            "export_geojson",
            "Compute GeoJSON FeatureCollection metadata and return HTTP download pointer (no inline dump)",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "lat_col": {"type": "integer", "minimum": 0},
                    "lon_col": {"type": "integer", "minimum": 0},
                    "prop_cols": {"type": "array", "items": {"type": "integer", "minimum": 0}}
                }),
                &["name", "lat_col", "lon_col"]
            )
        ),
        tool("import_tei_headers", "Create a project from TEI XML header metadata", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool("import_tei_persons", "Create a project from TEI XML listPerson entries", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool("import_tei_correspondence", "Create a project from TEI XML correspDesc entries", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool("import_tei_bibl", "Create a project from TEI XML biblical/bibliographic entries", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool("import_tei_speeches", "Create a project from TEI XML speech elements", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool("import_arff", "Create a project from inline Weka ARFF data", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool("import_geojson", "Create a project from inline GeoJSON FeatureCollection", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool("import_vcf", "Create a project from inline genomics VCF text", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool("import_gff3", "Create a project from inline genomics GFF3 annotations", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool("import_conllu", "Create a project from inline Universal Dependencies CoNLL-U text", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool("import_access_log", "Create a project from inline Apache/Nginx Common or Combined log lines", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool("import_hl7_v2", "Create a project from inline HL7 v2 pipe-delimited messages (no PHI persistence)", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool("import_ldif", "Create a project from inline LDAP/LDIF entries (Base64 omitted)", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool("import_qif", "Create a project from inline Quicken Interchange Format transactions", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool("import_jcamp_dx", "Create a project from inline JCAMP-DX spectroscopy metadata headers", object_schema(json!({"name": {"type": "string"}, "data": {"type": "string"}}), &["name", "data"])),
        tool(
            "validate_edtf",
            "Batch validate and normalize EDTF Level 0/1 and historical/GEDCOM dates in a column",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "column": {"type": "integer", "minimum": 0},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000}
                }),
                &["name", "column"]
            )
        ),
        tool(
            "import_google_ngrams",
            "Create a project from inline Google Books Ngrams v3 wide or v1/v2 tall TSV lines",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "convert_units",
            "Batch parse, normalize to SI, or convert scalar measurements in a column",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "column": {"type": "integer", "minimum": 0},
                    "mode": {"enum": ["parse", "to_si", "convert"]},
                    "target_unit": {"type": "string"},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000}
                }),
                &["name", "column", "mode"]
            )
        ),
        tool(
            "validate_scholar_ids",
            "Batch validate or normalize OCI, OMID, PMID, or arXiv identifiers in a column",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "column": {"type": "integer", "minimum": 0},
                    "kind": {"enum": ["oci", "omid", "pmid", "arxiv"]},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000}
                }),
                &["name", "column", "kind"]
            )
        ),
        tool(
            "reconstruct_openalex_abstracts",
            "Batch reconstruct plain text from OpenAlex abstract_inverted_index JSON cells",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "column": {"type": "integer", "minimum": 0},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000}
                }),
                &["name", "column"]
            )
        ),
        tool(
            "inspect_xml_tree",
            "Lazily summarize or expand an inline XML document outline (DTD-disabled, bounded depth/nodes)",
            object_schema(
                json!({
                    "xml": {"type": "string"},
                    "expanded_ids": {"type": "array", "items": {"type": "integer", "minimum": 0}},
                    "options": {"type": "object"}
                }),
                &["xml"]
            )
        ),
        tool(
            "import_parquet",
            "Import a Parquet file (returns unavailable until refiners-core/parquet is enabled)",
            object_schema(json!({}), &[])
        ),
        tool(
            "import_duckdb",
            "Guidance for read-only local .duckdb import via HTTP upload (no Base64 or arbitrary server path reads over MCP)",
            object_schema(json!({}), &[])
        ),
        tool(
            "apply_op",
            "Apply a structured undoable operation (transpose_*, fill_down, blank_down, split_multi_valued_cells, join_multi_valued_cells, append_rows)",
            object_schema(
                json!({"name": {"type": "string"}, "operation": {"type": "object"}}),
                &["name", "operation"]
            )
        ),
        tool(
            "export_project",
            "Export a project in any supported format (csv, tsv, json, sql, html, md, qmd, template, xlsx, ods, archive, marc, rdf, facets; parquet pending feature flag)",
            object_schema(
                json!({"name": {"type": "string"}, "options": {"type": "object"}}),
                &["name", "options"]
            )
        ),
        tool(
            "protect_project",
            "Apply personal-data protection",
            object_schema(
                json!({"name": {"type": "string"}, "policy": {"type": "object"}}),
                &["name", "policy"]
            )
        ),
        tool(
            "pseudonymize_values",
            "Map values with the in-memory pseudonym policy",
            object_schema(
                json!({"name": {"type": "string"}, "column": {"type": "integer", "minimum": 0}, "values": {"type": "array", "items": {"type": "string"}}}),
                &["name", "column", "values"]
            )
        ),
        tool(
            "duckdb_query",
            "Run a read-only DuckDB 2.0.1 query",
            object_schema(
                json!({"name": {"type": "string"}, "sql": {"type": "string"}}),
                &["name", "sql"]
            )
        ),
        tool(
            "sparql_query",
            "Run a read-only SPARQL SELECT query translated to parameterized DuckDB SQL (no SERVICE federation)",
            object_schema(
                json!({"name": {"type": "string"}, "query": {"type": "string"}}),
                &["name", "query"]
            )
        ),
        tool(
            "fetch_url",
            "Fetch a URL through the default-deny egress policy",
            object_schema(
                json!({"url": {"type": "string"}, "headers": {"type": "array"}, "timeout_ms": {"type": "integer"}, "max_response_bytes": {"type": "integer"}}),
                &["url"]
            )
        ),
        tool(
            "ai_chat",
            "Chat with an explicitly enabled AI provider",
            object_schema(
                json!({"messages": {"type": "array"}, "provider": {"enum": ["local", "remote"]}, "model": {"type": "string"}}),
                &["messages"]
            )
        ),
    ]);
    tools.as_array_mut().expect("tool array").extend([
        tool(
            "import_syntactic_ngrams",
            "Create a project from inline Google Syntactic Ngrams TSV lines",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "import_gdelt_ngrams",
            "Create a project from inline GDELT broadcast/web ngram TSV lines (optional source/date/filename string metadata; no host file reads)",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "data": {"type": "string"},
                    "source": {"type": "string"},
                    "date": {"type": "string"},
                    "filename": {"type": "string"}
                }),
                &["name", "data"]
            )
        ),
        tool(
            "import_ngram_counts",
            "Create a project from inline 2-column static ngram frequency TSV lines (e.g. Web 1T)",
            object_schema(
                json!({"name": {"type": "string"}, "data": {"type": "string"}}),
                &["name", "data"]
            )
        ),
        tool(
            "flag_retracted_dois",
            "Flag rows whose normalized DOI matches an inline retracted_dois map",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "doi_column": {"type": "integer", "minimum": 0},
                    "retracted_dois": {"type": "object", "additionalProperties": {"type": "string"}},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000}
                }),
                &["name", "doi_column", "retracted_dois"]
            )
        ),
        tool(
            "summarize_counter_grid",
            "Aggregate a COUNTER-style long usage table into per-title total and unique request summaries",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "title_column": {"type": "integer", "minimum": 0},
                    "metric_column": {"type": "integer", "minimum": 0},
                    "count_column": {"type": "integer", "minimum": 0},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000}
                }),
                &["name", "title_column", "metric_column", "count_column"]
            )
        ),
        tool(
            "normalize_bib_headers",
            "Normalize bibliographic export column names (web_of_science, scopus, openalex_csv, dimensions) into canonical snake_case",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "schema": {"enum": ["web_of_science", "scopus", "openalex_csv", "open_alex_csv", "dimensions"]},
                    "headers": {"type": "array", "items": {"type": "string"}}
                }),
                &["name", "schema"]
            )
        ),
        tool(
            "render_timeline_chart",
            "Render a bounded inline SVG timeline histogram for a year/date column",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "column": {"type": "integer", "minimum": 0},
                    "width": {"type": "integer", "minimum": 160, "maximum": 4096},
                    "height": {"type": "integer", "minimum": 120, "maximum": 4096},
                    "title": {"type": "string"}
                }),
                &["name", "column"]
            )
        ),
        tool(
            "render_scatterplot_chart",
            "Render a bounded inline SVG scatterplot for two numeric columns",
            object_schema(
                json!({
                    "name": {"type": "string"},
                    "x_column": {"type": "integer", "minimum": 0},
                    "y_column": {"type": "integer", "minimum": 0},
                    "width": {"type": "integer", "minimum": 160, "maximum": 4096},
                    "height": {"type": "integer", "minimum": 120, "maximum": 4096},
                    "title": {"type": "string"},
                    "max_points": {"type": "integer", "minimum": 1, "maximum": 5000}
                }),
                &["name", "x_column", "y_column"]
            )
        ),
        tool(
            "view_permalink",
            "Encode or decode a bounded #k=v URL-hash view permalink state",
            object_schema(
                json!({
                    "mode": {"enum": ["encode", "decode"]},
                    "hash": {"type": "string"},
                    "state": {
                        "type": "object",
                        "properties": {
                            "project": {"type": "string"},
                            "tab": {"type": "string"},
                            "facet_col": {"type": "integer", "minimum": 0},
                            "sort_col": {"type": "integer", "minimum": 0},
                            "sort_desc": {"type": "boolean"},
                            "page": {"type": "integer", "minimum": 0},
                            "persona": {"type": "string"},
                            "mode": {"type": "string"}
                        },
                        "additionalProperties": false
                    }
                }),
                &["mode"]
            )
        ),
    ]);
    push_extra_tools(tools.as_array_mut().expect("tool array"));
    if !cfg!(feature = "duckdb-native") {
        tools.as_array_mut().expect("tool array").retain(|tool| {
            !matches!(
                tool["name"].as_str(),
                Some(
                    "duckdb_query"
                        | "sparql_query"
                        | "db_list_tables"
                        | "db_read_table"
                        | "db_write_table"
                        | "db_introspect_keys"
                        | "db_export_table_sql"
                )
            )
        });
    }
    tools
}

fn push_extra_tools(tools: &mut Vec<Value>) {
    tools.push(tool(
        "find_replace",
        "Find and replace text or regex in a project column (dry_run previews; otherwise undoable MassEdit)",
        object_schema(
            json!({
                "name": {"type": "string"},
                "column": {"type": "integer", "minimum": 0},
                "find": {"type": "string", "minLength": 1},
                "replace": {"type": "string"},
                "regex": {"type": "boolean"},
                "case_sensitive": {"type": "boolean"},
                "whole_cell": {"type": "boolean"},
                "dry_run": {"type": "boolean"}
            }),
            &["name", "column", "find", "replace"],
        ),
    ));
    tools.push(tool(
        "transform_with_cross",
        "Transform a column with a GREL expression using cross() against another project (dry_run previews; otherwise undoable MassEdit)",
        object_schema(
            json!({
                "name": {"type": "string"},
                "column": {"type": "integer", "minimum": 0},
                "expression": {"type": "string"},
                "target_project": {"type": "string"},
                "target_key_column": {"type": "integer", "minimum": 0},
                "on_error": {"enum": ["fail_fast", "keep_original", "store_error", "store_blank"]},
                "dry_run": {"type": "boolean"}
            }),
            &["name", "column", "expression", "target_project", "target_key_column"],
        ),
    ));
    push_db_tools(tools);
    #[cfg(feature = "differential-snapshots")]
    push_diff_snap_tools(tools);
}

fn push_db_tools(tools: &mut Vec<Value>) {
    tools.push(tool(
        "db_list_backends",
        "Report compile-time availability of database connector backends (DuckDB, SQLite, PostgreSQL, MySQL)",
        object_schema(json!({}), &[]),
    ));
    tools.push(tool(
        "db_list_tables",
        "List base tables in the main schema of a local DuckDB file (.duckdb/.db, read-only)",
        object_schema(
            json!({
                "path": {"type": "string", "minLength": 1}
            }),
            &["path"],
        ),
    ));
    tools.push(tool(
        "db_read_table",
        "Read a DuckDB table (bounded by MAX_DB_LIMIT, preserving empty-table schema) into a project",
        object_schema(
            json!({
                "path": {"type": "string", "minLength": 1},
                "table": {"type": "string", "minLength": 1},
                "project": {"type": "string", "minLength": 1},
                "limit": {"type": "integer", "minimum": 0, "maximum": db_hub::MAX_DB_LIMIT},
                "overwrite": {"type": "boolean"}
            }),
            &["path", "table", "project"],
        ),
    ));
    tools.push(tool(
        "db_write_table",
        "Write a loaded project's grid to a local DuckDB file table via Arrow appender",
        object_schema(
            json!({
                "project": {"type": "string", "minLength": 1},
                "path": {"type": "string", "minLength": 1},
                "table": {"type": "string", "minLength": 1}
            }),
            &["project", "path", "table"],
        ),
    ));
    tools.push(tool(
        "db_introspect_keys",
        "Introspect primary-key and foreign-key constraints for a DuckDB table (read-only)",
        object_schema(
            json!({
                "path": {"type": "string", "minLength": 1},
                "table": {"type": "string", "minLength": 1}
            }),
            &["path", "table"],
        ),
    ));
    tools.push(tool(
        "db_export_table_sql",
        "Export a DuckDB table as dialect-aware CREATE TABLE + batched INSERT SQL",
        object_schema(
            json!({
                "path": {"type": "string", "minLength": 1},
                "table": {"type": "string", "minLength": 1},
                "target_dialect": {"enum": ["duckdb", "sqlite", "postgres", "mysql", "mariadb"]},
                "limit": {"type": "integer", "minimum": 0, "maximum": db_hub::MAX_DB_LIMIT}
            }),
            &["path", "table", "target_dialect"],
        ),
    ));
    tools.push(tool(
        "db_validate_schema",
        "Summarize table schema, validate primary key and optional foreign key, and optionally render CREATE TABLE DDL",
        object_schema(
            json!({
                "project": {"type": "string", "minLength": 1},
                "table_name": {"type": "string"},
                "pk_cols": {"type": "array", "items": {"type": "string"}},
                "fk": {
                    "type": "object",
                    "properties": {
                        "child_cols": {"type": "array", "items": {"type": "string"}, "minItems": 1},
                        "parent_project": {"type": "string", "minLength": 1},
                        "parent_table_name": {"type": "string"},
                        "parent_cols": {"type": "array", "items": {"type": "string"}, "minItems": 1}
                    },
                    "required": ["child_cols", "parent_project", "parent_cols"],
                    "additionalProperties": false
                },
                "dialect": {"enum": ["duckdb", "sqlite", "postgres", "mysql", "mariadb"]},
                "include_ddl": {"type": "boolean"}
            }),
            &["project"],
        ),
    ));
    tools.push(tool(
        "db_infer_fk",
        "Infer single-column foreign-key candidates across two loaded projects",
        object_schema(
            json!({
                "project_a": {"type": "string", "minLength": 1},
                "project_b": {"type": "string", "minLength": 1},
                "min_overlap": {"type": "number", "minimum": 0.0, "maximum": 1.0},
                "max_candidates": {"type": "integer", "minimum": 0, "maximum": MAX_DB_FK_CANDS}
            }),
            &["project_a", "project_b"],
        ),
    ));
}

#[cfg(feature = "differential-snapshots")]
fn push_diff_snap_tools(tools: &mut Vec<Value>) {
    tools.push(tool(
        "list_snapshots",
        "List offline DuckDB differential extension snapshots for a project (never runs INSTALL)",
        object_schema(json!({"name": {"type": "string"}}), &["name"]),
    ));
    tools.push(tool(
        "manage_snapshot",
        "Create or restore an offline DuckDB differential extension snapshot for a project (never runs INSTALL)",
        object_schema(
            json!({
                "name": {"type": "string"},
                "action": {"enum": ["create", "restore"]},
                "snapshot_name": {"type": "string"},
                "message": {"type": "string"},
                "snapshot_id": {"type": "integer", "minimum": 0}
            }),
            &["name", "action"],
        ),
    ));
}

fn tool(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
    })
}

fn object_schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Method, Request};
    use tower::ServiceExt;

    fn test_app() -> (Router, String) {
        let state = AppState::new("127.0.0.1:3333".parse().unwrap()).unwrap();
        let token = state.auth.token().to_string();
        (router(state), token)
    }

    async fn call(app: Router, token: &str, value: Value) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header(header::HOST, "127.0.0.1:3333")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&value).unwrap()))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), MAX_REQUEST_BYTES)
            .await
            .unwrap();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, value)
    }

    async fn rpc(app: Router, token: &str, id: u64, method: &str, params: Value) -> Value {
        let (_, value) = call(
            app,
            token,
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )
        .await;
        value
    }

    #[tokio::test]
    async fn initialize_and_tool_discovery_work() {
        let (app, token) = test_app();
        let initialized = rpc(app.clone(), &token, 1, "initialize", json!({})).await;
        assert_eq!(initialized["result"]["serverInfo"]["name"], "refiners");
        let listed = rpc(app, &token, 2, "tools/list", json!({})).await;
        let tools = listed["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|tool| tool["name"] == "transform_column"));
        assert!(tools.iter().any(|tool| tool["name"] == "ai_chat"));
        if !cfg!(feature = "duckdb-native") {
            assert!(!tools.iter().any(|tool| tool["name"] == "duckdb_query"));
        }
    }

    #[tokio::test]
    async fn deterministic_tools_work_while_ai_is_off() {
        let (app, token) = test_app();
        let created = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "create_project",
                "arguments": {
                    "name": "people",
                    "grid": {
                        "columns": ["name"],
                        "key_column_index": 0,
                        "mode": "rows",
                        "rows": [[{"string": " Alice "}]]
                    }
                }
            }),
        )
        .await;
        assert_eq!(created["result"]["structuredContent"]["name"], "people");

        let transformed = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({
                "name": "transform_column",
                "arguments": {"name": "people", "column": 0, "expression": "value.trim()"}
            }),
        )
        .await;
        assert_eq!(
            transformed["result"]["structuredContent"]["changed_cells"],
            1
        );

        let project = rpc(
            app.clone(),
            &token,
            3,
            "tools/call",
            json!({"name": "get_project", "arguments": {"name": "people"}}),
        )
        .await;
        assert_eq!(
            project["result"]["structuredContent"]["rows"][0][0]["string"],
            "Alice"
        );
        let found = rpc(
            app.clone(),
            &token,
            4,
            "tools/call",
            json!({"name": "search", "arguments": {"name": "people", "query": "alice"}}),
        )
        .await;
        assert_eq!(found["result"]["structuredContent"]["total_matches"], 1);

        let ai = rpc(
            app.clone(),
            &token,
            5,
            "tools/call",
            json!({
                "name": "ai_chat",
                "arguments": {"messages": [{"role": "user", "content": "hello"}]}
            }),
        )
        .await;
        assert_eq!(ai["error"]["code"], -32000);
        assert!(ai["error"]["message"]
            .as_str()
            .unwrap()
            .contains("AI is off"));

        #[cfg(feature = "duckdb-native")]
        let duckdb = rpc(
            app,
            &token,
            6,
            "tools/call",
            json!({
                "name": "duckdb_query",
                "arguments": {"name": "people", "sql": "SELECT name FROM refine_grid"}
            }),
        )
        .await;
        #[cfg(feature = "duckdb-native")]
        assert_eq!(
            duckdb["result"]["structuredContent"]["rows"][0][0]["string"],
            "Alice"
        );
    }

    #[cfg(feature = "duckdb-native")]
    #[tokio::test]
    async fn transform_column_persists_across_restart() {
        struct TestDirectory(std::path::PathBuf);
        impl Drop for TestDirectory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn app_at(directory: &std::path::Path) -> (axum::Router, String) {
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
            "refiners-mcp-persist-{}-{suffix}",
            std::process::id()
        )));

        let (app, token) = app_at(&directory.0);
        let imported = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "import_csv",
                "arguments": {"name": "people", "csv": "name\n Alice \n"}
            }),
        )
        .await;
        assert_eq!(imported["result"]["structuredContent"]["rows"], 1);

        let transformed = rpc(
            app,
            &token,
            2,
            "tools/call",
            json!({
                "name": "transform_column",
                "arguments": {"name": "people", "column": 0, "expression": "value.trim()"}
            }),
        )
        .await;
        assert_eq!(
            transformed["result"]["structuredContent"]["changed_cells"],
            1
        );

        let (reloaded, reloaded_token) = app_at(&directory.0);
        let project = rpc(
            reloaded,
            &reloaded_token,
            3,
            "tools/call",
            json!({"name": "get_project", "arguments": {"name": "people"}}),
        )
        .await;
        assert_eq!(
            project["result"]["structuredContent"]["rows"][0][0]["string"],
            "Alice"
        );
    }

    // wave h mcp tools import rows and recon summary
    #[tokio::test]
    async fn wave_h_mcp_tools_imp_rows_recon_summary() {
        let (app, token) = test_app();

        let px = concat!(
            "STUB=\"region\";\n",
            "HEADING=\"year\";\n",
            "VALUES(\"region\")=\"North\",\"South\";\n",
            "VALUES(\"year\")=\"2024\";\n",
            "DATA=10 20;\n",
        );
        let imported_px = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({"name": "import_pc_axis", "arguments": {"name": "px", "data": px}}),
        )
        .await;
        assert_eq!(imported_px["result"]["structuredContent"]["rows"], 2);

        let wt = "{|\n! group !! score\n|-\n| B || 10\n|-\n| A || 30\n|-\n| A || 20\n|}\n";
        let imported_wt = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({"name": "import_wikitext", "arguments": {"name": "wt", "data": wt}}),
        )
        .await;
        assert_eq!(imported_wt["result"]["structuredContent"]["rows"], 3);

        let page = rpc(
            app.clone(),
            &token,
            3,
            "tools/call",
            json!({
                "name": "get_rows",
                "arguments": {
                    "name": "wt",
                    "offset": 0,
                    "limit": 2,
                    "sorting": [
                        {"column": 0, "direction": "asc"},
                        {"column": 1, "direction": "asc"}
                    ]
                }
            }),
        )
        .await;
        assert_eq!(page["result"]["structuredContent"]["total_rows"], 3);
        assert_eq!(
            page["result"]["structuredContent"]["rows"][0]["cells"][1],
            "20"
        );

        let recon = rpc(
            app.clone(),
            &token,
            4,
            "tools/call",
            json!({"name": "get_recon_summary", "arguments": {"name": "wt"}}),
        )
        .await;
        assert_eq!(recon["result"]["structuredContent"]["read_only"], true);
        assert_eq!(
            recon["result"]["structuredContent"]["columns"][0]["judgment"]["no_recon"],
            3
        );

        let looked_up = rpc(
            app.clone(),
            &token,
            5,
            "tools/call",
            json!({
                "name": "cross_lookup",
                "arguments": {
                    "name": "wt",
                    "source_column": 0,
                    "target_project": "wt",
                    "target_key_column": 0,
                    "target_value_column": 1,
                    "limit": 2
                }
            }),
        )
        .await;
        assert_eq!(
            looked_up["result"]["structuredContent"]["results"][0]["matches"],
            json!(["10"])
        );
        assert_eq!(
            looked_up["result"]["structuredContent"]["results"][1]["matches"],
            json!(["30", "20"])
        );

        #[cfg(feature = "duckdb-native")]
        {
            let _ = rpc(
                app.clone(),
                &token,
                5,
                "tools/call",
                json!({
                    "name": "import_csv",
                    "arguments": {
                        "name": "rdf",
                        "csv": "subject,predicate,object\nhttp://ex.org/a,http://ex.org/p,hi\n"
                    }
                }),
            )
            .await;
            let sparql = rpc(
                app,
                &token,
                6,
                "tools/call",
                json!({
                    "name": "sparql_query",
                    "arguments": {
                        "name": "rdf",
                        "query": "SELECT ?s ?o WHERE { ?s <http://ex.org/p> ?o }"
                    }
                }),
            )
            .await;
            assert_eq!(
                sparql["result"]["structuredContent"]["rows"][0][1]["string"],
                "hi"
            );
        }
    }

    // wave l mcp tools xml tree and domain importers
    #[tokio::test]
    async fn wave_l_mcp_tools_xml_tree_domain() {
        let (app, token) = test_app();

        let outline = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "inspect_xml_tree",
                "arguments": {
                    "xml": "<root><item>one</item><item>two</item></root>",
                    "expanded_ids": [0]
                }
            }),
        )
        .await;
        assert_eq!(
            outline["result"]["structuredContent"]["root"]["tag"],
            "root"
        );
        assert_eq!(
            outline["result"]["structuredContent"]["root"]["expanded"],
            true
        );

        let bib = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({
                "name": "import_bibtex",
                "arguments": {
                    "name": "bibmcp",
                    "data": "@article{k1, title = {Rust}, year = 2025}"
                }
            }),
        )
        .await;
        assert_eq!(bib["result"]["structuredContent"]["rows"], 1);

        let fa = rpc(
            app,
            &token,
            3,
            "tools/call",
            json!({
                "name": "import_fasta",
                "arguments": {
                    "name": "famcp",
                    "data": ">s1 test\nATGC\n"
                }
            }),
        )
        .await;
        assert_eq!(fa["result"]["structuredContent"]["columns"], 5);
    }

    // wave n mcp tools importers validators and filename refiner
    #[tokio::test]
    async fn wave_n_mcp_tools_importers_validators() {
        let (app, token) = test_app();

        let ged = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "import_gedcom",
                "arguments": {"name": "gmcp", "data": "0 @I1@ INDI\n1 FAMS @F9@\n"}
            }),
        )
        .await;
        assert_eq!(ged["result"]["structuredContent"]["rows"], 1);

        let gval = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({"name": "validate_gedcom", "arguments": {"name": "gmcp"}}),
        )
        .await;
        assert_eq!(
            gval["result"]["structuredContent"]["dangling_refs"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let _ = rpc(
            app.clone(),
            &token,
            3,
            "tools/call",
            json!({
                "name": "import_csv",
                "arguments": {"name": "files", "csv": "name\nMy Report.PDF\n"}
            }),
        )
        .await;
        let refined = rpc(
            app,
            &token,
            4,
            "tools/call",
            json!({
                "name": "refine_filenames",
                "arguments": {
                    "name": "files",
                    "column": 0,
                    "case": "snake",
                    "lowercase_extension": true,
                    "include_shell_script": true
                }
            }),
        )
        .await;
        assert_eq!(refined["result"]["structuredContent"]["changed_count"], 1);
        assert!(refined["result"]["structuredContent"]["shell_script"]
            .as_str()
            .unwrap()
            .contains("mv -n -- "));
    }

    // Exercises Wave O bibliometrics, identifier, and geo/astro MCP tools.
    #[tokio::test]
    async fn wave_o_mcp_bib_ids_and_geo() {
        let (app, token) = test_app();
        let _ = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "import_csv",
                "arguments": {
                    "name": "sci",
                    "csv": "cites,authors,doi,jd\n10,Ada; Alan,https://doi.org/10.1000/XYZ,2451545.0\n"
                }
            }),
        )
        .await;

        let imp = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({"name": "bibliometrics_impact", "arguments": {"name": "sci", "column": 0}}),
        )
        .await;
        assert_eq!(imp["result"]["structuredContent"]["h_index"], 1);

        let dist = rpc(
            app.clone(),
            &token,
            3,
            "tools/call",
            json!({"name": "bibliometrics_distributions", "arguments": {"name": "sci", "column": 1, "kind": "zipf", "top_n": 2}}),
        )
        .await;
        assert_eq!(dist["result"]["structuredContent"]["kind"], "zipf");

        let coa = rpc(
            app.clone(),
            &token,
            4,
            "tools/call",
            json!({"name": "bibliometrics_coauthorship", "arguments": {"name": "sci", "author_column": 1, "format": "graphml"}}),
        )
        .await;
        assert_eq!(
            coa["result"]["structuredContent"]["http_export"],
            "/api/projects/sci/bibliometrics/coauthorship"
        );

        let ids = rpc(
            app.clone(),
            &token,
            5,
            "tools/call",
            json!({"name": "validate_identifiers", "arguments": {"name": "sci", "column": 2, "kind": "doi"}}),
        )
        .await;
        assert_eq!(ids["result"]["structuredContent"]["valid_count"], 1);

        let geo = rpc(
            app,
            &token,
            6,
            "tools/call",
            json!({"name": "convert_geo_astro", "arguments": {"name": "sci", "column": 3, "kind": "jd_to_iso_utc"}}),
        )
        .await;
        assert_eq!(
            geo["result"]["structuredContent"]["results"][0]["value"],
            "2000-01-01T12:00:00Z"
        );
    }

    // Exercises Wave P MODS, citation links/graph, and canonical-cite MCP tools.
    #[tokio::test]
    async fn wave_p_mcp_mods_cites_and_graph() {
        let (app, token) = test_app();
        let mods = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "import_mods_xml",
                "arguments": {
                    "name": "mp",
                    "data": "<mods><titleInfo><title>T</title></titleInfo></mods>"
                }
            }),
        )
        .await;
        assert_eq!(mods["result"]["structuredContent"]["rows"], 1);

        let _ = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({
                "name": "import_csv",
                "arguments": {
                    "name": "cp",
                    "csv": "citing,cited,ref\n10.1000/a,10.1000/b,John 3:16\n10.1000/c,10.1000/b,\n"
                }
            }),
        )
        .await;

        let links = rpc(
            app.clone(),
            &token,
            3,
            "tools/call",
            json!({"name": "normalize_citation_links", "arguments": {"name": "cp", "citing_col": 0, "cited_col": 1}}),
        )
        .await;
        assert_eq!(links["result"]["structuredContent"]["valid_count"], 2);

        let graph = rpc(
            app.clone(),
            &token,
            4,
            "tools/call",
            json!({"name": "bibliometrics_citation_graph", "arguments": {"name": "cp", "citing_col": 0, "cited_col": 1, "kind": "bib_coupling", "format": "gexf"}}),
        )
        .await;
        assert_eq!(graph["result"]["structuredContent"]["edge_count"], 1);
        assert_eq!(
            graph["result"]["structuredContent"]["http_export"],
            "/api/projects/cp/bibliometrics/citation-graph"
        );

        let cites = rpc(
            app,
            &token,
            5,
            "tools/call",
            json!({"name": "normalize_canonical_cites", "arguments": {"name": "cp", "column": 2}}),
        )
        .await;
        assert_eq!(cites["result"]["structuredContent"]["matched_count"], 1);
        assert_eq!(
            cites["result"]["structuredContent"]["results"][0]["osis"],
            "John.3.16"
        );
    }

    // Exercises Wave Q EAC-CPF, CDX, and media-ID MCP tools.
    #[tokio::test]
    async fn wave_q_mcp_media_archive() {
        let (app, token) = test_app();
        let eac = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "import_eac_cpf",
                "arguments": {
                    "name": "ep",
                    "data": "<eac-cpf><control><recordId>E1</recordId></control><cpfDescription><identity><entityType>person</entityType><nameEntry><part>Ada</part></nameEntry></identity></cpfDescription></eac-cpf>"
                }
            }),
        )
        .await;
        assert_eq!(eac["result"]["structuredContent"]["rows"], 1);

        let cdx = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({
                "name": "import_cdx",
                "arguments": {
                    "name": "xp",
                    "data": "org,example)/ 20240101000000 https://example.org/ text/html 200 ABC - - 1024\n"
                }
            }),
        )
        .await;
        assert_eq!(cdx["result"]["structuredContent"]["rows"], 1);

        let _ = rpc(
            app.clone(),
            &token,
            3,
            "tools/call",
            json!({
                "name": "import_csv",
                "arguments": {
                    "name": "mp2",
                    "csv": "id\nhttps://www.imdb.com/title/tt0111161/\nbad\n"
                }
            }),
        )
        .await;

        let ids = rpc(
            app,
            &token,
            4,
            "tools/call",
            json!({
                "name": "normalize_media_ids",
                "arguments": {"name": "mp2", "column": 0, "kind": "imdb"}
            }),
        )
        .await;
        assert_eq!(ids["result"]["structuredContent"]["valid_count"], 1);
        assert_eq!(
            ids["result"]["structuredContent"]["results"][0]["normalized"],
            "tt0111161"
        );
    }

    // Exercises Wave R pivot, cell diff, and trim-all MCP tools.
    #[tokio::test]
    async fn wave_r_mcp_pivot_diff_trim() {
        let (app, token) = test_app();
        let _ = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "import_csv",
                "arguments": {
                    "name": "rp",
                    "csv": "dept,q,rev\n  Eng ,Q1,10\nEng,Q1,20\n"
                }
            }),
        )
        .await;

        let trimmed = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({"name": "trim_all_cells", "arguments": {"name": "rp"}}),
        )
        .await;
        assert_eq!(trimmed["result"]["structuredContent"]["changed_cells"], 1);

        let piv = rpc(
            app.clone(),
            &token,
            3,
            "tools/call",
            json!({"name": "compute_pivot", "arguments": {"name": "rp", "row_col": 0, "pivot_col": 1, "val_col": 2, "agg": "sum"}}),
        )
        .await;
        assert_eq!(piv["result"]["structuredContent"]["cells"][0][0], json!(30.0));

        let diff = rpc(
            app,
            &token,
            4,
            "tools/call",
            json!({"name": "diff_cell_text", "arguments": {"left": "a b", "right": "a c"}}),
        )
        .await;
        assert_eq!(diff["result"]["structuredContent"]["op_count"], 3);
    }

    // Covers vocab_spell, vocab_match, geo_text_tools, and export_geojson MCP tools.
    #[tokio::test]
    async fn wave_r_mcp_vocab_and_geo() {
        let (app, token) = test_app();
        let _ = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "import_csv",
                "arguments": {
                    "name": "vp",
                    "csv": "lat,lon,note\n40.7,-74.0,https://example.org/x\n"
                }
            }),
        )
        .await;

        let sp = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({
                "name": "vocab_spell",
                "arguments": {"name": "vp", "dict_text": "colour\ncolor\n", "queries": ["colur"]}
            }),
        )
        .await;
        assert_eq!(
            sp["result"]["structuredContent"]["suggestions"][0]["hits"][0]["word"],
            "color"
        );

        let vm = rpc(
            app.clone(),
            &token,
            3,
            "tools/call",
            json!({
                "name": "vocab_match",
                "arguments": {
                    "name": "vp",
                    "vocab_text": "k1\tArchives\tArchive\n",
                    "format": "tsv",
                    "queries": ["archive"]
                }
            }),
        )
        .await;
        assert_eq!(
            vm["result"]["structuredContent"]["matches"][0]["hits"][0]["id"],
            "k1"
        );

        let gt = rpc(
            app.clone(),
            &token,
            4,
            "tools/call",
            json!({
                "name": "geo_text_tools",
                "arguments": {"name": "vp", "column": 2, "op": "extract_host"}
            }),
        )
        .await;
        assert_eq!(
            gt["result"]["structuredContent"]["results"][0]["value"],
            "example.org"
        );

        let gj = rpc(
            app,
            &token,
            5,
            "tools/call",
            json!({
                "name": "export_geojson",
                "arguments": {"name": "vp", "lat_col": 0, "lon_col": 1}
            }),
        )
        .await;
        assert!(gj["result"]["structuredContent"]["bytes"].as_u64().unwrap() > 10);
        assert_eq!(
            gj["result"]["structuredContent"]["http_export"],
            "POST /api/projects/vp/export/geojson"
        );
    }

    // Exercises Wave U TEI, ARFF, CoNLL-U, LDIF, and EDTF MCP tools.
    #[tokio::test]
    async fn wave_u_mcp_wave_st() {
        let (app, token) = test_app();
        let tei = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "import_tei_headers",
                "arguments": {
                    "name": "ut",
                    "data": "<TEI><teiHeader><fileDesc><titleStmt><title>T</title></titleStmt></fileDesc></teiHeader></TEI>"
                }
            }),
        )
        .await;
        assert_eq!(tei["result"]["structuredContent"]["rows"], 1);

        let arff = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({
                "name": "import_arff",
                "arguments": {"name": "ua", "data": "@relation r\n@attribute a string\n@data\nhi\n"}
            }),
        )
        .await;
        assert_eq!(arff["result"]["structuredContent"]["rows"], 1);

        let con = rpc(
            app.clone(),
            &token,
            3,
            "tools/call",
            json!({
                "name": "import_conllu",
                "arguments": {"name": "uc", "data": "# sent_id = 1\n1\tHi\thi\tINTJ\t_\t_\t0\troot\t_\t_\n"}
            }),
        )
        .await;
        assert_eq!(con["result"]["structuredContent"]["rows"], 1);

        let ldif = rpc(
            app.clone(),
            &token,
            4,
            "tools/call",
            json!({
                "name": "import_ldif",
                "arguments": {"name": "ul", "data": "dn: uid=a,dc=x\ncn: Ada\n"}
            }),
        )
        .await;
        assert_eq!(ldif["result"]["structuredContent"]["rows"], 1);

        let _ = rpc(
            app.clone(),
            &token,
            5,
            "tools/call",
            json!({"name": "import_csv", "arguments": {"name": "ue", "csv": "d\nc. 1420\n-0044~\n"}}),
        )
        .await;
        let edtf = rpc(
            app,
            &token,
            6,
            "tools/call",
            json!({"name": "validate_edtf", "arguments": {"name": "ue", "column": 0}}),
        )
        .await;
        assert_eq!(edtf["result"]["structuredContent"]["valid_count"], 2);
    }

    // Exercises Wave V Google Ngrams import and unit conversion MCP tools.
    #[tokio::test]
    async fn wave_v_mcp_ngrams_and_units() {
        let (app, token) = test_app();
        let ng = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "import_google_ngrams",
                "arguments": {
                    "name": "vn",
                    "data": "data_NOUN\t2000,5,3\t2001,8,4\n"
                }
            }),
        )
        .await;
        assert_eq!(ng["result"]["structuredContent"]["rows"], 2);

        let _ = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({"name": "import_csv", "arguments": {"name": "vu", "csv": "w\n500 g\n"}}),
        )
        .await;
        let si = rpc(
            app,
            &token,
            3,
            "tools/call",
            json!({"name": "convert_units", "arguments": {"name": "vu", "column": 0, "mode": "to_si"}}),
        )
        .await;
        assert_eq!(si["result"]["structuredContent"]["converted_count"], 1);
        assert_eq!(si["result"]["structuredContent"]["results"][0]["value"], json!(0.5));
    }

    // Exercises Wave W scholar-ids and OpenAlex abstract MCP tools.
    #[tokio::test]
    async fn wave_w_mcp_scholar_ids() {
        let (app, token) = test_app();
        let _ = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "import_csv",
                "arguments": {
                    "name": "wp",
                    "csv": "pmid,abs\nPMID: 0012345,\"{\"\"Hello\"\":[0],\"\"world\"\":[1]}\"\n"
                }
            }),
        )
        .await;

        let ids = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({"name": "validate_scholar_ids", "arguments": {"name": "wp", "column": 0, "kind": "pmid"}}),
        )
        .await;
        assert_eq!(ids["result"]["structuredContent"]["valid_count"], 1);
        assert_eq!(
            ids["result"]["structuredContent"]["results"][0]["normalized"],
            "12345"
        );

        let abs = rpc(
            app,
            &token,
            3,
            "tools/call",
            json!({"name": "reconstruct_openalex_abstracts", "arguments": {"name": "wp", "column": 1}}),
        )
        .await;
        assert_eq!(abs["result"]["structuredContent"]["valid_count"], 1);
        assert_eq!(
            abs["result"]["structuredContent"]["results"][0]["abstract"],
            "Hello world"
        );
    }

    // Exercises all 9 Wave X MCP tools (ngrams, bibliometrics_io, svg_charts, view_permalink).
    #[tokio::test]
    async fn wave_x_mcp_tools() {
        let (app, token) = test_app();

        let syn = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "import_syntactic_ngrams",
                "arguments": {"name": "msyn", "data": "runs\tdog/NOUN/nsubj/2 runs/VERB/ROOT/0\t5\t2000,5\n"}
            }),
        )
        .await;
        assert_eq!(syn["result"]["structuredContent"]["rows"], 1);

        let gd = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({
                "name": "import_gdelt_ngrams",
                "arguments": {"name": "mgd", "data": "10.0\thello world\n", "filename": "BBC_20250101_000000.ngrams.txt"}
            }),
        )
        .await;
        assert_eq!(gd["result"]["structuredContent"]["rows"], 1);

        let cnt = rpc(
            app.clone(),
            &token,
            3,
            "tools/call",
            json!({
                "name": "import_ngram_counts",
                "arguments": {"name": "mcnt", "data": "dog_NOUN run\t9\n"}
            }),
        )
        .await;
        assert_eq!(cnt["result"]["structuredContent"]["rows"], 1);

        let _ = rpc(
            app.clone(),
            &token,
            4,
            "tools/call",
            json!({
                "name": "import_csv",
                "arguments": {
                    "name": "mbib",
                    "csv": "TI,DI,metric,count,year,x,y\nJ1,10.1000/bad,Total_Item_Requests,8,2021,1,2\nJ1,10.1000/ok,Unique_Item_Requests,3,2022,3,4\n"
                }
            }),
        )
        .await;

        let ret = rpc(
            app.clone(),
            &token,
            5,
            "tools/call",
            json!({
                "name": "flag_retracted_dois",
                "arguments": {"name": "mbib", "doi_column": 1, "retracted_dois": {"10.1000/BAD": "err"}}
            }),
        )
        .await;
        assert_eq!(ret["result"]["structuredContent"]["total_hits"], 1);

        let cs = rpc(
            app.clone(),
            &token,
            6,
            "tools/call",
            json!({
                "name": "summarize_counter_grid",
                "arguments": {"name": "mbib", "title_column": 0, "metric_column": 2, "count_column": 3}
            }),
        )
        .await;
        assert_eq!(cs["result"]["structuredContent"]["summaries"][0]["total_requests"], 8);

        let nh = rpc(
            app.clone(),
            &token,
            7,
            "tools/call",
            json!({
                "name": "normalize_bib_headers",
                "arguments": {"name": "mbib", "schema": "web_of_science"}
            }),
        )
        .await;
        assert_eq!(nh["result"]["structuredContent"]["normalized"][0], "title");

        let tl = rpc(
            app.clone(),
            &token,
            8,
            "tools/call",
            json!({"name": "render_timeline_chart", "arguments": {"name": "mbib", "column": 4}}),
        )
        .await;
        assert!(tl["result"]["structuredContent"]["svg"].as_str().unwrap().contains("<svg"));

        let sc = rpc(
            app.clone(),
            &token,
            9,
            "tools/call",
            json!({"name": "render_scatterplot_chart", "arguments": {"name": "mbib", "x_column": 5, "y_column": 6}}),
        )
        .await;
        assert_eq!(
            sc["result"]["structuredContent"]["svg"]
                .as_str()
                .unwrap()
                .matches("<circle")
                .count(),
            2
        );

        let enc = rpc(
            app.clone(),
            &token,
            10,
            "tools/call",
            json!({"name": "view_permalink", "arguments": {"mode": "encode", "state": {"project": "mbib", "page": 1}}}),
        )
        .await;
        let hash = enc["result"]["structuredContent"]["hash"].as_str().unwrap().to_string();
        let dec = rpc(
            app.clone(),
            &token,
            11,
            "tools/call",
            json!({"name": "view_permalink", "arguments": {"mode": "decode", "hash": hash}}),
        )
        .await;
        assert_eq!(dec["result"]["structuredContent"]["state"]["project"], "mbib");

        // Unknown fields must be rejected by deny_unknown_fields.
        let bad = rpc(
            app,
            &token,
            12,
            "tools/call",
            json!({"name": "view_permalink", "arguments": {"mode": "decode", "hash": "#", "extra": 1}}),
        )
        .await;
        assert!(bad.get("error").is_some());
    }

    // Verifies MCP find_replace, transform_with_cross, and deny_unknown_fields.
    #[tokio::test]
    async fn mcp_replace_and_cross_tools() {
        let (app, token) = test_app();
        for p in [
            json!({
                "name": "m_src",
                "grid": {
                    "columns": ["k"],
                    "key_column_index": 0,
                    "mode": "rows",
                    "rows": [[{"string": "a1"}], [{"string": "b2"}]]
                }
            }),
            json!({
                "name": "m_tgt",
                "grid": {
                    "columns": ["k", "lbl"],
                    "key_column_index": 0,
                    "mode": "rows",
                    "rows": [[{"string": "a1"}, {"string": "hit_a1"}]]
                }
            }),
        ] {
            let r = rpc(
                app.clone(),
                &token,
                1,
                "tools/call",
                json!({"name": "create_project", "arguments": p}),
            )
            .await;
            assert!(r.get("error").is_none(), "got: {r}");
        }

        // tools/list exposes the new tools (and gates snapshot tools cleanly).
        let listed = rpc(app.clone(), &token, 2, "tools/list", json!({})).await;
        let names: Vec<&str> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names.contains(&"find_replace"));
        assert!(names.contains(&"transform_with_cross"));
        assert_eq!(
            names.contains(&"list_snapshots"),
            cfg!(feature = "differential-snapshots")
        );
        assert_eq!(
            names.contains(&"manage_snapshot"),
            cfg!(feature = "differential-snapshots")
        );

        let prv = rpc(
            app.clone(),
            &token,
            3,
            "tools/call",
            json!({
                "name": "find_replace",
                "arguments": {"name": "m_src", "column": 0, "find": r"\d+", "replace": "9", "regex": true, "dry_run": true}
            }),
        )
        .await;
        assert_eq!(prv["result"]["structuredContent"]["changed_cells"], 2);

        let cx = rpc(
            app.clone(),
            &token,
            4,
            "tools/call",
            json!({
                "name": "transform_with_cross",
                "arguments": {
                    "name": "m_src",
                    "column": 0,
                    "expression": "forEach(cross(value, \"m_tgt\", \"k\"), r, r.cells[\"lbl\"]).join(\",\")",
                    "target_project": "m_tgt",
                    "target_key_column": 0
                }
            }),
        )
        .await;
        assert_eq!(cx["result"]["structuredContent"]["changed_cells"], 2);

        let bad = rpc(
            app,
            &token,
            5,
            "tools/call",
            json!({
                "name": "find_replace",
                "arguments": {"name": "m_src", "column": 0, "find": "a", "replace": "b", "extra": 1}
            }),
        )
        .await;
        assert!(bad.get("error").is_some());
    }

    // Verifies MCP snapshot tools fail gracefully offline without INSTALL.
    #[cfg(feature = "differential-snapshots")]
    #[tokio::test]
    async fn mcp_diff_snaps_offline_err() {
        let (app, token) = test_app();
        let r = rpc(
            app.clone(),
            &token,
            1,
            "tools/call",
            json!({
                "name": "create_project",
                "arguments": {
                    "name": "m_snap",
                    "grid": {"columns": ["c"], "key_column_index": 0, "mode": "rows", "rows": [[{"string": "x"}]]}
                }
            }),
        )
        .await;
        assert!(r.get("error").is_none());

        let ls = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({"name": "list_snapshots", "arguments": {"name": "m_snap"}}),
        )
        .await;
        let msg = ls["error"]["message"].as_str().unwrap();
        assert!(msg.contains("not installed offline"), "got: {msg}");

        let cr = rpc(
            app.clone(),
            &token,
            3,
            "tools/call",
            json!({"name": "manage_snapshot", "arguments": {"name": "m_snap", "action": "create", "snapshot_name": "v1"}}),
        )
        .await;
        assert!(cr["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not installed offline"));

        let bad = rpc(
            app,
            &token,
            4,
            "tools/call",
            json!({"name": "manage_snapshot", "arguments": {"name": "m_snap", "action": "restore", "snapshot_name": "v1", "snapshot_id": 0}}),
        )
        .await;
        assert_eq!(bad["error"]["code"], -32602);
    }

    // Exercises all 8 db_hub/db_schema MCP tools, feature gating, and error paths.
    #[tokio::test]
    async fn mcp_db_hub_and_schema_tools() {
        #[cfg(feature = "duckdb-native")]
        let db_dir = super::super::tests::TmpDbDirGuard::new("mcp");
        #[cfg(feature = "duckdb-native")]
        let (app, token) = {
            let state = AppState::new("127.0.0.1:3333".parse().unwrap())
                .unwrap()
                .with_db_dir(db_dir.0.clone());
            let token = state.auth.token().to_string();
            (router(state), token)
        };
        #[cfg(not(feature = "duckdb-native"))]
        let (app, token) = test_app();
        let listed = rpc(app.clone(), &token, 1, "tools/list", json!({})).await;
        let names: Vec<&str> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for always in ["db_list_backends", "db_validate_schema", "db_infer_fk"] {
            assert!(names.contains(&always), "missing {always}");
        }
        for duck in [
            "db_list_tables",
            "db_read_table",
            "db_write_table",
            "db_introspect_keys",
            "db_export_table_sql",
        ] {
            assert_eq!(names.contains(&duck), cfg!(feature = "duckdb-native"), "tool={duck}");
        }
        let expected_cnt = match (
            cfg!(feature = "duckdb-native"),
            cfg!(feature = "differential-snapshots"),
        ) {
            (true, true) => 105,
            (true, false) => 103,
            (false, true) => 98,
            (false, false) => 96,
        };
        assert_eq!(names.len(), expected_cnt, "tools={}", names.join(", "));

        // db_list_backends
        let be = rpc(
            app.clone(),
            &token,
            2,
            "tools/call",
            json!({"name": "db_list_backends", "arguments": {}}),
        )
        .await;
        assert_eq!(be["result"]["structuredContent"]["loopback_only"], true);
        assert_eq!(
            be["result"]["structuredContent"]["backends"]
                .as_array()
                .unwrap()
                .len(),
            4
        );

        // Create two projects for schema validation and FK inference
        for p in [
            json!({
                "name": "m_auth",
                "grid": {
                    "columns": ["id", "name"],
                    "key_column_index": 0,
                    "mode": "rows",
                    "rows": [[{"number": 1}, {"string": "Ada"}], [{"number": 2}, {"string": "Grace"}]]
                }
            }),
            json!({
                "name": "m_books",
                "grid": {
                    "columns": ["id", "author_id"],
                    "key_column_index": 0,
                    "mode": "rows",
                    "rows": [[{"number": 10}, {"number": 1}], [{"number": 11}, {"number": 2}]]
                }
            }),
        ] {
            let r = rpc(
                app.clone(),
                &token,
                3,
                "tools/call",
                json!({"name": "create_project", "arguments": p}),
            )
            .await;
            assert!(r.get("error").is_none(), "got: {r}");
        }

        let vs = rpc(
            app.clone(),
            &token,
            4,
            "tools/call",
            json!({
                "name": "db_validate_schema",
                "arguments": {
                    "project": "m_books",
                    "pk_cols": ["id"],
                    "fk": {"child_cols": ["author_id"], "parent_project": "m_auth", "parent_cols": ["id"]},
                    "dialect": "sqlite",
                    "include_ddl": true
                }
            }),
        )
        .await;
        assert_eq!(vs["result"]["structuredContent"]["pk_validation"]["is_valid"], true);
        assert_eq!(vs["result"]["structuredContent"]["fk_validation"]["is_valid"], true);
        assert!(vs["result"]["structuredContent"]["ddl"]
            .as_str()
            .unwrap()
            .contains("CREATE TABLE \"m_books\""));

        let inf = rpc(
            app.clone(),
            &token,
            5,
            "tools/call",
            json!({
                "name": "db_infer_fk",
                "arguments": {"project_a": "m_books", "project_b": "m_auth", "min_overlap": 1.0}
            }),
        )
        .await;
        assert!(inf["result"]["structuredContent"]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["child_table"] == "m_books" && c["child_col"] == "author_id"));

        #[cfg(feature = "duckdb-native")]
        {
            let tmp = super::super::tests::TmpDbGuard::new_in(&db_dir.0, "mcp");
            let wr = rpc(
                app.clone(),
                &token,
                6,
                "tools/call",
                json!({
                    "name": "db_write_table",
                    "arguments": {"project": "m_auth", "path": tmp.path_str(), "table": "authors"}
                }),
            )
            .await;
            assert_eq!(wr["result"]["structuredContent"]["rows_written"], 2);

            let ls = rpc(
                app.clone(),
                &token,
                7,
                "tools/call",
                json!({"name": "db_list_tables", "arguments": {"path": tmp.path_str()}}),
            )
            .await;
            assert_eq!(ls["result"]["structuredContent"]["tables"], json!(["authors"]));

            let rd = rpc(
                app.clone(),
                &token,
                8,
                "tools/call",
                json!({
                    "name": "db_read_table",
                    "arguments": {"path": tmp.path_str(), "table": "authors", "project": "m_auth_rd", "limit": 1}
                }),
            )
            .await;
            assert_eq!(rd["result"]["structuredContent"]["rows"], 1);

            let ks = rpc(
                app.clone(),
                &token,
                9,
                "tools/call",
                json!({"name": "db_introspect_keys", "arguments": {"path": tmp.path_str(), "table": "authors"}}),
            )
            .await;
            assert_eq!(ks["result"]["structuredContent"]["table"], "authors");

            let ex = rpc(
                app.clone(),
                &token,
                10,
                "tools/call",
                json!({
                    "name": "db_export_table_sql",
                    "arguments": {"path": tmp.path_str(), "table": "authors", "target_dialect": "mysql"}
                }),
            )
            .await;
            assert!(ex["result"]["structuredContent"]["sql"]
                .as_str()
                .unwrap()
                .contains("CREATE TABLE `authors`"));

            let bad_path = rpc(
                app.clone(),
                &token,
                11,
                "tools/call",
                json!({"name": "db_list_tables", "arguments": {"path": "/etc/passwd"}}),
            )
            .await;
            assert!(bad_path.get("error").is_some());

            // Unset db_dir fails closed with clear MCP error
            let (app_unset, tok_unset) = test_app();
            let unset = rpc(
                app_unset,
                &tok_unset,
                13,
                "tools/call",
                json!({"name": "db_list_tables", "arguments": {"path": tmp.path_str()}}),
            )
            .await;
            assert!(unset["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("db_dir not configured"));

            // Outside path rejected
            let outside = super::super::tests::TmpDbDirGuard::new("mcp-out");
            let out_db = super::super::tests::TmpDbGuard::new_in(&outside.0, "secret");
            let out_err = rpc(
                app.clone(),
                &token,
                14,
                "tools/call",
                json!({"name": "db_list_tables", "arguments": {"path": out_db.path_str()}}),
            )
            .await;
            assert!(out_err.get("error").is_some());

            // Symlink inside db_dir pointing outside rejected
            #[cfg(unix)]
            {
                let link = db_dir.0.join("sym.duckdb");
                std::os::unix::fs::symlink(out_db.path_str(), &link).unwrap();
                let sym_err = rpc(
                    app.clone(),
                    &token,
                    15,
                    "tools/call",
                    json!({"name": "db_list_tables", "arguments": {"path": link.to_string_lossy()}}),
                )
                .await;
                assert!(sym_err.get("error").is_some());
            }
        }

        // Unknown field rejected by deny_unknown_fields
        let bad = rpc(
            app,
            &token,
            12,
            "tools/call",
            json!({"name": "db_list_tables", "arguments": {"path": "/tmp/a.duckdb", "extra": 1}}),
        )
        .await;
        assert_eq!(bad["error"]["code"], -32602);
    }
}

//! Headless milestone demo scenario.
//!
//! [`run_demo`] exercises the full feature set end to end through the
//! same `state.rs` helpers the UI buttons call, so it doubles as an
//! integration test of the whole pipeline:
//!
//! 1. **import** — a messy CSV (inconsistent whitespace/case,
//!    near-duplicate names, an empty cell) via `state::import_text`.
//! 2. **cluster+merge** — fingerprint clustering on the raw values
//!    (the keyer normalizes whitespace/case itself), then merging every
//!    cluster to its representative value.
//! 3. **transform** — GREL `value.trim()` on the name column and
//!    `value.toUppercase()` on the dept column.
//! 4. **reconcile** — against `MockTransport`, a headless mock
//!    reconciliation service implementing `ReconTransport`, through the
//!    real client code paths (manifest fetch, query building, response
//!    parsing).
//! 5. **judge** — match every row that received candidates.
//! 6. **extend** — data extension for two properties through
//!    `refiners_core::recon_client::extend_column` + the undoable
//!    `DataExtendOperation`.
//! 7. **export** — every exporter format via `state::run_export`.
//!
//! The scenario is fully headless (no network, no wasm): the host test
//! at the bottom drives it with a noop-waker `block_on`. The header's
//! "Run demo" button calls the same [`run_demo`] and renders the step
//! log in a collapsible panel.
//!
//! Milestone walkthrough (what to show, in order):
//!
//! 1. Click "Run demo" — the step log appears; each line names the
//!    feature exercised (import, cluster+merge, transform, reconcile,
//!    judge, extend, export).
//! 2. Inspect the resulting grid: near-duplicate names merged, whitespace
//!    trimmed, departments uppercased, two extension columns (dob, pob)
//!    inserted after the name column.
//! 3. Press Ctrl+Z repeatedly — every demo step undoes as one operation
//!    (per-transform MassEdit recording), back to the raw import.
//! 4. Ctrl+Shift+Z replays them; the recon judgments, extension values
//!    and merged cells all return.
//! 5. Open the Export panel and preview any format — the demo grid
//!    exercises every exporter, including facet export and N-Triples RDF.
//! 6. Save to OPFS, reload the page, Load from OPFS — grid, history and
//!    facet labels all come back.

use std::cell::RefCell;

use refiners_core::recon_client::ReconTransport;
use refiners_core::{BoxFuture, Grid, History, OnError, ReconError};

use crate::state::{
    self, ExportOptions, ExporterKind, ExtPropertyInput, JudgmentAction,
};

/// One logged step of the demo run.
#[derive(Clone, Debug, PartialEq)]
pub struct DemoStep {
    /// Short step name (e.g. `"import"`).
    pub name: &'static str,
    /// Human-readable detail line.
    pub detail: String,
}

/// The result of a headless demo run.
pub struct DemoRun {
    /// The final grid after all steps.
    pub grid: Grid,
    /// The history with every demo operation recorded (undoable).
    pub history: History,
    /// The step log, in execution order.
    pub steps: Vec<DemoStep>,
    /// The POST bodies the mock service received (reconcile + extend).
    pub posted_bodies: Vec<String>,
}

/// The messy CSV the demo imports: leading/trailing whitespace,
/// inconsistent case, near-duplicate names, an empty salary cell.
pub const DEMO_CSV: &str = "name,dept,salary\n  Alice  ,Engineering,95000\nBob,Sales,58000\nalice,Engineering,92000\nCarol,HR,\n  Bob ,Sales,61000\n";

/// The mock service endpoint used throughout the demo.
const MOCK_ENDPOINT: &str = "https://mock.recon.example/api";

/// A mock reconciliation service for headless runs.
///
/// Implements [`ReconTransport`] with responses generated from the
/// request body, so the demo exercises the real client code paths
/// without network access. Entity directory: `alice` → Q42 (Alice
/// Anderson), `bob` → Q7 (Bob Brown); anything else (e.g. `carol`)
/// gets no candidates. Property data: P569 (date of birth, literal)
/// and P19 (place of birth, entity-valued → display name).
struct MockTransport {
    /// Recorded POST bodies, in arrival order.
    posted: RefCell<Vec<String>>,
}

impl MockTransport {
    fn new() -> Self {
        Self {
            posted: RefCell::new(Vec::new()),
        }
    }

    /// The canned manifest document.
    fn manifest_json() -> String {
        serde_json::json!({
            "name": "MockRecon",
            "identifierSpace": "http://mock.example/id/",
            "schemaSpace": "http://mock.example/schema/",
            "versions": ["v0.2"],
            "defaultTypes": [{"id": "Q5", "name": "human"}],
            "view": {"url": "https://mock.example/wiki/{{id}}"}
        })
        .to_string()
    }

    /// The mock's entity directory: normalized name → (id, display name).
    fn entity(normalized_name: &str) -> Option<(&'static str, &'static str)> {
        match normalized_name {
            "alice" => Some(("Q42", "Alice Anderson")),
            "bob" => Some(("Q7", "Bob Brown")),
            _ => None,
        }
    }

    /// Builds the reconcile response for a parsed queries batch:
    /// one `{"result": [...]}` entry per query key.
    fn reconcile_response(batch: &serde_json::Value) -> String {
        let mut response = serde_json::Map::new();
        if let Some(queries) = batch.as_object() {
            for (key, query) in queries {
                let text = query
                    .get("query")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let normalized = text.trim().to_lowercase();
                let result = match Self::entity(&normalized) {
                    Some((id, name)) => serde_json::json!([{
                        "id": id,
                        "name": name,
                        "score": 90.0,
                        "type": [{"id": "Q5", "name": "human"}]
                    }]),
                    None => serde_json::json!([]),
                };
                response.insert(key.clone(), serde_json::json!({ "result": result }));
            }
        }
        serde_json::Value::Object(response).to_string()
    }

    /// Canned property values: (entity id, property id) → response array.
    /// Entity-valued properties use `{"id", "name"}` (parsed to the
    /// display name); unknown pairs yield an empty array (→ Null cell).
    fn property_value(id: &str, pid: &str) -> serde_json::Value {
        match (id, pid) {
            ("Q42", "P569") => serde_json::json!([{"str": "1952-03-11"}]),
            ("Q42", "P19") => serde_json::json!([{"id": "Q100", "name": "Cambridge"}]),
            ("Q7", "P569") => serde_json::json!([{"str": "1970-06-30"}]),
            ("Q7", "P19") => serde_json::json!([{"id": "Q200", "name": "London"}]),
            _ => serde_json::json!([]),
        }
    }

    /// Builds the extend response for a parsed extend query:
    /// `{"rows": {id: {property: [value]}}}`.
    fn extend_response(query: &serde_json::Value) -> String {
        let mut rows = serde_json::Map::new();
        let empty = Vec::new();
        let ids = query
            .get("ids")
            .and_then(|v| v.as_array())
            .unwrap_or(&empty);
        let properties = query
            .get("properties")
            .and_then(|v| v.as_array())
            .unwrap_or(&empty);
        for id_value in ids {
            let Some(id) = id_value.as_str() else {
                continue;
            };
            let mut entity = serde_json::Map::new();
            for property in properties {
                let Some(pid) = property.get("id").and_then(|v| v.as_str()) else {
                    continue;
                };
                entity.insert(pid.to_string(), Self::property_value(id, pid));
            }
            rows.insert(id.to_string(), serde_json::Value::Object(entity));
        }
        serde_json::json!({ "rows": rows }).to_string()
    }
}

impl ReconTransport for MockTransport {
    fn get<'a>(&'a self, _url: &'a str) -> BoxFuture<'a, Result<String, ReconError>> {
        Box::pin(async move { Ok(Self::manifest_json()) })
    }

    fn post_form<'a>(
        &'a self,
        _url: &'a str,
        body: &'a str,
    ) -> BoxFuture<'a, Result<String, ReconError>> {
        self.posted.borrow_mut().push(body.to_string());
        let result: Result<String, ReconError> = (|| {
            if let Some(encoded) = body.strip_prefix("queries=") {
                let batch: serde_json::Value =
                    serde_json::from_str(&refiners_core::form_decode(encoded)).map_err(|e| {
                        ReconError::InvalidField(format!("mock reconcile body: {e}"))
                    })?;
                Ok(Self::reconcile_response(&batch))
            } else if let Some(encoded) = body.strip_prefix("extend=") {
                let query: serde_json::Value =
                    serde_json::from_str(&refiners_core::form_decode(encoded)).map_err(|e| {
                        ReconError::InvalidField(format!("mock extend body: {e}"))
                    })?;
                Ok(Self::extend_response(&query))
            } else {
                Err(ReconError::InvalidField(format!(
                    "mock: unknown POST body prefix in {body:?}"
                )))
            }
        })();
        Box::pin(async move { result })
    }
}

/// Runs the full milestone demo scenario headless against the mock
/// service, returning the final grid, the recorded history, the step
/// log, and the request bodies the mock received.
pub async fn run_demo() -> Result<DemoRun, String> {
    let transport = MockTransport::new();
    let mut steps: Vec<DemoStep> = Vec::new();
    let mut history = History::new();

    // 1. Import the messy CSV.
    let mut grid = state::import_text(DEMO_CSV, state::ImportFormatKind::Csv)?;
    steps.push(DemoStep {
        name: "import",
        detail: format!(
            "imported {} rows × {} columns from messy CSV",
            grid.len(),
            grid.column_model().len()
        ),
    });

    // 2. Cluster the raw values (fingerprint normalizes whitespace and
    //    case itself) and merge every cluster to its representative.
    let clusters = state::run_clustering(&grid, 0, state::ClusterMethod::ALL[0])?;
    let mut merged_cells = 0usize;
    for cluster in &clusters {
        merged_cells += state::merge_cluster_at(&mut grid, &mut history, 0, cluster)?;
    }
    steps.push(DemoStep {
        name: "cluster+merge",
        detail: format!(
            "fingerprint found {} cluster(s); merged {} cell(s) to representative values",
            clusters.len(),
            merged_cells
        ),
    });

    // 3. GREL transforms: trim the name column, uppercase the dept column.
    let trimmed = state::apply_transform(&mut grid, &mut history, 0, "value.trim()", OnError::FailFast)?;
    let uppercased =
        state::apply_transform(&mut grid, &mut history, 1, "value.toUppercase()", OnError::FailFast)?;
    steps.push(DemoStep {
        name: "transform",
        detail: format!(
            "GREL value.trim() changed {trimmed} name cell(s); value.toUppercase() changed {uppercased} dept cell(s)"
        ),
    });

    // 4. Reconcile column 0 against the mock service.
    let manifest =
        refiners_core::fetch_manifest(&transport, MOCK_ENDPOINT).await.map_err(|e| e.to_string())?;
    let options = state::build_query_options("", "3")?;
    let results = refiners_core::reconcile_column(&transport, &manifest, &grid, 0, &options)
        .await
        .map_err(|e| e.to_string())?;
    let with_candidates = results
        .iter()
        .filter(|(_, recon)| !recon.candidates.is_empty())
        .count();
    let applied = state::apply_recon_results(&mut grid, &mut history, 0, results)?;
    steps.push(DemoStep {
        name: "reconcile",
        detail: format!(
            "mock service '{}' returned candidates for {with_candidates} row(s); applied recon data to {applied} cell(s)",
            manifest.name
        ),
    });

    // 5. Judge: match every row that received candidates.
    let mut judged = 0usize;
    for row in 0..grid.len() {
        let has_candidates = grid
            .row(row)
            .ok()
            .and_then(|r| r.get(0))
            .and_then(|cell| cell.recon())
            .map(|recon| !recon.candidates.is_empty())
            .unwrap_or(false);
        if has_candidates {
            state::apply_judgment(&mut grid, &mut history, row, 0, JudgmentAction::Match)?;
            judged += 1;
        }
    }
    steps.push(DemoStep {
        name: "judge",
        detail: format!("matched {judged} cell(s) to their best candidate"),
    });

    // 6. Data extension: two properties for the matched cells.
    let inputs = vec![
        ExtPropertyInput {
            id: "P569".to_string(),
            name: "date of birth".to_string(),
            target_column_name: "dob".to_string(),
        },
        ExtPropertyInput {
            id: "P19".to_string(),
            name: "place of birth".to_string(),
            target_column_name: "pob".to_string(),
        },
    ];
    let properties = state::validate_extend_properties(&grid, &inputs)?;
    let matched = state::count_matched_cells(&grid, 0);
    let fetched = refiners_core::recon_client::extend_column(&transport, &manifest, &grid, 0, &properties)
        .await
        .map_err(|e| e.to_string())?;
    let op = state::build_data_extend_operation(&grid, 0, properties, fetched, &manifest.endpoint)?;
    history.execute(op, &mut grid).map_err(|e| e.to_string())?;
    steps.push(DemoStep {
        name: "extend",
        detail: format!(
            "fetched dob + pob for {matched} matched cell(s); added 2 columns after column 0"
        ),
    });

    // 7. Export in every available format (RDF defaults to N-Triples,
    // which core implements; Turtle remains a pending core follow-up).
    let opts = ExportOptions::default();
    let mut exported: Vec<String> = Vec::new();
    for kind in ExporterKind::ALL {
        // Aleph sequential requires a `001` control column holding 1-9
        // digits (the nine-column record number); the demo grid is not
        // MARC-shaped, so this format is skipped here by design. Its
        // round-trip is covered by refiners-export's own tests and by the
        // state.rs export tests on MARC-shaped grids.
        if kind == ExporterKind::MarcAlephseq {
            exported.push(format!("{}=skipped(no 001 column)", kind.label()));
            continue;
        }
        let output = state::run_export(kind, &grid, &history, &opts)?;
        exported.push(format!("{}={}B", kind.label(), output.len()));
    }
    steps.push(DemoStep {
        name: "export",
        detail: format!(
            "exported all {} available formats: {}",
            exported.len(),
            exported.join(", ")
        ),
    });

    let posted_bodies = transport.posted.borrow().clone();
    Ok(DemoRun {
        grid,
        history,
        steps,
        posted_bodies,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use refiners_core::CellValue;
    use std::task::{Context, Poll, Waker};

    /// Drives a future to completion; panics if it ever pends (the mock
    /// transport's futures are always immediately ready). Same noop-waker
    /// pattern as refiners-core's client tests.
    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        let mut cx = Context::from_waker(Waker::noop());
        let mut future = std::pin::pin!(future);
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("demo future pended; mock futures are always ready"),
        }
    }

    #[test]
    fn demo_runs_headless_end_to_end() {
        let run = block_on(run_demo()).expect("demo run failed");

        // The step log covers the whole pipeline in order.
        let names: Vec<&str> = run.steps.iter().map(|s| s.name).collect();
        assert_eq!(
            names,
            vec![
                "import",
                "cluster+merge",
                "transform",
                "reconcile",
                "judge",
                "extend",
                "export"
            ]
        );

        // The mock service received exactly the reconcile and extend POSTs.
        assert_eq!(run.posted_bodies.len(), 2, "unexpected: {:?}", run.posted_bodies);
        assert!(run.posted_bodies[0].starts_with("queries="));
        assert!(run.posted_bodies[1].starts_with("extend="));

        // The final grid: 5 rows; the two extension columns inserted
        // right after the name column.
        assert_eq!(run.grid.len(), 5);
        let names: Vec<&str> = run.grid.column_model().names().iter().map(|s| s.as_str()).collect();
        assert_eq!(names, vec!["name", "dob", "pob", "dept", "salary"]);

        // Alice's row carries the fetched date of birth; Carol (no
        // candidates) got Null extension values.
        assert_eq!(
            run.grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("1952-03-11")
        );
        assert_eq!(
            run.grid.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("Cambridge")
        );
        assert_eq!(
            run.grid.row(3).unwrap().get(1).unwrap().value(),
            &CellValue::Null
        );

        // Every name cell is clean after the trim transform.
        for row in run.grid.rows() {
            let name = row.get(0).unwrap().value().to_string();
            assert_eq!(name, name.trim(), "untrimmed name cell: {name:?}");
        }

        // Every demo operation is recorded and undoable.
        assert!(run.history.can_undo());
        assert!(run.steps.iter().all(|s| !s.detail.is_empty()));
    }

    // mock transport rejects unknown post bodies
    #[test]
    fn mock_transport_rej_unk_post_bodies() {
        let transport = MockTransport::new();
        let err = block_on(transport.post_form(MOCK_ENDPOINT, "bogus=1")).unwrap_err();
        assert!(
            format!("{err:?}").contains("unknown POST body"),
            "unexpected: {err:?}"
        );
    }
}

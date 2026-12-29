//! Reconciliation data model.
//!
//! Mirrors OpenRefine's `com.google.refine.model.Recon` and
//! `ReconCandidate` (BSD-3-Clause, Copyright 2010,2012. Google Inc. All rights reserved.,
//! <https://github.com/OpenRefine/OpenRefine/blob/master/modules/core/src/main/java/com/google/refine/model/Recon.java>),
//! restricted to the fields this slice stores on a cell: the judgment
//! state, the matched candidate, the candidate list, the
//! reconciliation service identifier, and the error message. The data
//! lives on [`crate::cell::Cell`] as `Option<Recon>`; [`crate::value::CellValue`]
//! is untouched.
//!
//! # JSON representation
//!
//! [`Recon::to_json`] / [`Recon::from_json`] use OpenRefine's own key
//! names so project data stays interchangeable with OpenRefine:
//!
//! - `"j"` — the judgment: `"none"`, `"matched"`, `"new"`, `"error"`.
//! - `"m"` — the matched candidate (OpenRefine's `match`), omitted
//!   when absent.
//! - `"c"` — the candidate list (always written, possibly empty, as
//!   OpenRefine's `getCandidates` does).
//! - `"e"` — the error message, omitted when absent.
//! - `"service"` — the reconciliation service identifier.
//!
//! Candidates serialize as `{"id", "name", "types", "score"}`.
//! [`Recon::from_json`] ignores unrecognized keys, so recon JSON
//! produced by OpenRefine itself — which carries additional fields
//! (`"id"`, `"f"`, `"identifierSpace"`, `"schemaSpace"`,
//! `"judgmentAction"`, `"judgmentBatchSize"`, `"judgmentHistoryEntry"`,
//! `"matchRank"`) — parses cleanly. Two OpenRefine quirks are reproduced on parse:
//! the plural `"errors"` is accepted for the Error judgment
//! (OpenRefine's deprecated `stringToJudgment`), and numeric candidate
//! ids are accepted alongside string ids (older OpenRefine archives stored
//! longs before `ReconCandidate.id` became a String).
//!
//! OpenRefine's invariant is enforced on parse: an error message and
//! a non-empty candidate list may not coexist (OpenRefine throws
//! "inconsistent state - error & candidates not allowed together").
//!
//! # Serde decision
//!
//! refiners-core depends on `serde_json` only (no `serde` derive): the
//! conversions are hand-written against `serde_json::Value` to keep
//! the dependency footprint to a single crate and to control the exact
//! key names above. serde itself arrives only transitively through
//! serde_json.
//!
//! # Next slices (not yet implemented)
//!
//! - **Recon facets beyond judgment/best-score** (facet.rs has
//!   [`crate::facet::judgment_facet`] and
//!   [`crate::facet::best_score_facet`]): e.g. per-candidate text
//!   facets, score-threshold choices.
//! - **"Use values as identifiers"**: needs the reconciliation API
//!   client ([`crate::recon_client`], logic implemented; HTTP
//!   transport wired in refiners-web) to resolve values against the
//!   service.
//! - **W3C Reconciliation API client** ([`crate::recon_client`]):
//!   manifest parsing, query construction and response parsing are
//!   implemented as pure logic plus a [`crate::recon_client::ReconTransport`]
//!   trait; the wasm `fetch` transport is wired in refiners-web. Still
//!   deferred there: suggest/preview clients, authentication, candidate
//!   `features`, acting on the service's `match` decisions, and data
//!   extension (design documented in the module docs).
//! - **Data extension** (batch 6+): fetch properties of reconciled
//!   entities into new columns.
//! - **`cell.recon.*` GREL access** (grel.rs, sub1): expose judgment,
//!   match, candidates, features to expressions as OpenRefine does.
//!
//! # Judgment operations (history.rs, implemented)
//!
//! - [`crate::history::Operation::SetRecon`] judges one cell;
//!   [`crate::history::Operation::MassSetRecon`] covers many cells of
//!   one column in a single undoable entry, with the bulk actions
//!   [`crate::history::Operation::match_to_best_candidate`],
//!   [`crate::history::Operation::discard_judgments`] and
//!   [`crate::history::Operation::copy_recon`] built on it.
//! - Value edits discard judgments, as OpenRefine's changes do:
//!   [`crate::history::Operation::SetCell`] and
//!   [`crate::history::Operation::MassEdit`] clear the affected cells'
//!   recon data on apply and capture the prior recon
//!   (`old_recon` / [`crate::history::CellChange::old_recon`]) so
//!   revert restores it exactly. [`crate::cell::Cell::set_value`]
//!   itself keeps preserving recon (class-level fidelity to
//!   OpenRefine's `Cell`).
//!
//! # Integration points
//!
//! - **lib.rs**: `pub mod recon_client;` plus re-exports of the client
//!   types (`ServiceManifest`, `ServiceType`, `PreviewMetadata`,
//!   `SuggestEndpoints`, `QueryOptions`, `ReconTransport`,
//!   `BoxFuture`, and the client functions) — see the [`crate::recon_client`]
//!   module docs for the transport wiring points. Also re-export the
//!   history types alongside the existing ones, e.g. add `ReconChange`
//!   to the `history` re-export (the `MassSetRecon` variant rides on
//!   the already-exported `Operation`).
//! - **refiners-web GridDto**: cell DTOs must carry the recon state
//!   (`Option<Recon>` via [`Recon::to_json`]/[`Recon::from_json`]) so
//!   the wasm UI can display and edit judgments.
//! - **refiners-export `json_exporter::cell_to_json`**: currently
//!   serializes a `&CellValue` only; emitting recon needs a
//!   cell-level function taking `&Cell` (OpenRefine writes cells as
//!   `{"v": value, "r": recon}` in several endpoints — pick the
//!   shape and apply it consistently).
//! - **refiners-export `archive_exporter::operation_to_json`**
//!   (exhaustive match): add an arm for `Operation::MassSetRecon`;
//!   the `Operation::SetCell` arm's pattern needs `..` (or the new
//!   `old_recon` binding) and its test construction needs the new
//!   field; `CellChange` constructions need `old_recon` (serialize it
//!   too if the archive should round-trip recon state).
//! - **refiners-app `state.rs`**: its `CellChange` construction needs
//!   the new `old_recon` field — or switch to the new
//!   [`crate::history::Operation::mass_edit`] constructor, which
//!   captures prior values and recon itself.
//! - **bench `history_bench.rs`**: its two `Operation::SetCell`
//!   constructions need the new `old_recon` field.

use std::fmt;

/// The judgment state of a reconciled cell, mirroring OpenRefine's
/// `Recon.Judgment`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReconJudgment {
    /// The cell has not been matched (OpenRefine's `None`).
    #[default]
    None,
    /// The cell was matched to an existing entity.
    Matched,
    /// A new entity was created for the cell.
    New,
    /// Reconciliation failed; see [`Recon::error`].
    Error,
}

impl ReconJudgment {
    /// The string OpenRefine uses in JSON: "none", "matched", "new",
    /// "error".
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Matched => "matched",
            Self::New => "new",
            Self::Error => "error",
        }
    }

    /// Parses a judgment string. Accepts the plural "errors"
    /// for [`ReconJudgment::Error`], mirroring OpenRefine's deprecated
    /// `stringToJudgment`; unknown strings yield `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "none" => Some(Self::None),
            "matched" => Some(Self::Matched),
            "new" => Some(Self::New),
            "error" | "errors" => Some(Self::Error),
            _ => None,
        }
    }
}

/// One reconciliation candidate, mirroring OpenRefine's
/// `ReconCandidate`.
#[derive(Clone, Debug, PartialEq)]
pub struct ReconCandidate {
    /// The candidate's identifier in the reconciliation service
    /// (e.g. a Wikidata QID).
    pub id: String,
    /// The candidate's display name.
    pub name: String,
    /// The candidate's type identifiers (e.g. `["Q5"]` for humans).
    pub types: Vec<String>,
    /// The service-computed reconciliation score.
    pub score: f64,
}

impl ReconCandidate {
    /// Serializes to OpenRefine's candidate JSON shape:
    /// `{"id", "name", "types", "score"}`. A non-finite score
    /// serializes as JSON null (serde_json cannot represent it).
    pub fn to_json(&self) -> serde_json::Value {
        let mut obj = serde_json::Map::new();
        obj.insert(
            "id".to_string(),
            serde_json::Value::String(self.id.clone()),
        );
        obj.insert(
            "name".to_string(),
            serde_json::Value::String(self.name.clone()),
        );
        obj.insert(
            "types".to_string(),
            serde_json::Value::Array(
                self.types
                    .iter()
                    .map(|t| serde_json::Value::String(t.clone()))
                    .collect(),
            ),
        );
        obj.insert(
            "score".to_string(),
            serde_json::Number::from_f64(self.score)
                .map(serde_json::Value::Number)
                .unwrap_or(serde_json::Value::Null),
        );
        serde_json::Value::Object(obj)
    }

    /// Parses a candidate from its JSON shape. Numeric ids are
    /// accepted (older OpenRefine archives stored long ids).
    pub fn from_json(value: &serde_json::Value) -> Result<Self, ReconError> {
        let obj = value.as_object().ok_or(ReconError::NotAnObject)?;
        let id = match obj.get("id") {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(serde_json::Value::Number(n)) => n.to_string(),
            _ => {
                return Err(ReconError::InvalidField(
                    "candidate id: missing or not a string".to_string(),
                ))
            }
        };
        let name = match obj.get("name") {
            Some(serde_json::Value::String(s)) => s.clone(),
            _ => {
                return Err(ReconError::InvalidField(
                    "candidate name: missing or not a string".to_string(),
                ))
            }
        };
        let types = match obj.get("types") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(serde_json::Value::Array(items)) => {
                let mut types = Vec::with_capacity(items.len());
                for item in items {
                    match item {
                        serde_json::Value::String(s) => types.push(s.clone()),
                        _ => {
                            return Err(ReconError::InvalidField(
                                "candidate types: not an array of strings".to_string(),
                            ))
                        }
                    }
                }
                types
            }
            Some(_) => {
                return Err(ReconError::InvalidField(
                    "candidate types: not an array".to_string(),
                ))
            }
        };
        let score = match obj.get("score") {
            Some(serde_json::Value::Number(n)) => n.as_f64().ok_or_else(|| {
                ReconError::InvalidField("candidate score: not a finite number".to_string())
            })?,
            _ => {
                return Err(ReconError::InvalidField(
                    "candidate score: missing or not a number".to_string(),
                ))
            }
        };
        Ok(Self {
            id,
            name,
            types,
            score,
        })
    }
}

/// The reconciliation state of a cell, mirroring OpenRefine's `Recon`
/// JSON shape (see the module docs for field details).
#[derive(Clone, Debug, PartialEq)]
pub struct Recon {
    /// The judgment state.
    pub judgment: ReconJudgment,
    /// The candidate the cell was matched to (OpenRefine's `match`,
    /// JSON key "m"); set for the Matched and New judgments.
    pub matched: Option<ReconCandidate>,
    /// The candidates returned by the reconciliation query (JSON key
    /// "c").
    pub candidates: Vec<ReconCandidate>,
    /// The reconciliation service identifier (its URL or name);
    /// "unknown" when unset, as in OpenRefine.
    pub service: String,
    /// The error message for the Error judgment (JSON key "e").
    pub error: Option<String>,
}

impl Default for Recon {
    fn default() -> Self {
        Self {
            judgment: ReconJudgment::None,
            matched: None,
            candidates: Vec::new(),
            service: "unknown".to_string(),
            error: None,
        }
    }
}

impl Recon {
    /// A fresh, unjudged recon state for `service`.
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
            ..Self::default()
        }
    }

    /// The first candidate, OpenRefine's "best" candidate (its
    /// `getBestCandidate`).
    pub fn best_candidate(&self) -> Option<&ReconCandidate> {
        self.candidates.first()
    }

    /// Serializes to OpenRefine's recon JSON shape (see the module
    /// docs for the key names).
    pub fn to_json(&self) -> serde_json::Value {
        let mut obj = serde_json::Map::new();
        obj.insert(
            "j".to_string(),
            serde_json::Value::String(self.judgment.as_str().to_string()),
        );
        if let Some(matched) = &self.matched {
            obj.insert("m".to_string(), matched.to_json());
        }
        obj.insert(
            "c".to_string(),
            serde_json::Value::Array(self.candidates.iter().map(|c| c.to_json()).collect()),
        );
        if let Some(error) = &self.error {
            obj.insert(
                "e".to_string(),
                serde_json::Value::String(error.clone()),
            );
        }
        obj.insert(
            "service".to_string(),
            serde_json::Value::String(self.service.clone()),
        );
        serde_json::Value::Object(obj)
    }

    /// Parses a recon state from its JSON shape. Unrecognized keys are
    /// ignored so OpenRefine-produced JSON (with its additional
    /// fields) parses cleanly. Enforces OpenRefine's invariant that an
    /// error message and a non-empty candidate list may not coexist.
    pub fn from_json(value: &serde_json::Value) -> Result<Self, ReconError> {
        let obj = value.as_object().ok_or(ReconError::NotAnObject)?;
        let judgment = match obj.get("j") {
            None | Some(serde_json::Value::Null) => ReconJudgment::None,
            Some(serde_json::Value::String(s)) => ReconJudgment::parse(s).ok_or_else(|| {
                ReconError::InvalidField(format!("j: unknown judgment {s:?}"))
            })?,
            Some(_) => {
                return Err(ReconError::InvalidField("j: not a string".to_string()))
            }
        };
        let matched = match obj.get("m") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => Some(ReconCandidate::from_json(v)?),
        };
        let candidates = match obj.get("c") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(serde_json::Value::Array(items)) => items
                .iter()
                .map(ReconCandidate::from_json)
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => {
                return Err(ReconError::InvalidField("c: not an array".to_string()))
            }
        };
        let error = match obj.get("e") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => Some(s.clone()),
            Some(_) => {
                return Err(ReconError::InvalidField("e: not a string".to_string()))
            }
        };
        let service = match obj.get("service") {
            None | Some(serde_json::Value::Null) => "unknown".to_string(),
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(_) => {
                return Err(ReconError::InvalidField(
                    "service: not a string".to_string(),
                ))
            }
        };
        if error.is_some() && !candidates.is_empty() {
            return Err(ReconError::ErrorWithCandidates);
        }
        Ok(Self {
            judgment,
            matched,
            candidates,
            service,
            error,
        })
    }
}

/// An error parsing reconciliation data from its JSON representation,
/// or surfaced by the reconciliation API client
/// ([`crate::recon_client`]).
///
/// A dedicated type (rather than a [`crate::error::RefineError`]
/// variant) because error.rs gains new variants only in a planned
/// cleanup; it implements [`std::error::Error`] so callers can convert
/// it freely.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReconError {
    /// The JSON value is not an object where an object was expected.
    NotAnObject,
    /// A field is missing or has an unexpected type or value; the
    /// message names the field.
    InvalidField(String),
    /// OpenRefine's invariant was violated: an error message and a
    /// non-empty candidate list may not coexist.
    ErrorWithCandidates,
    /// The HTTP transport failed (network error, non-success status,
    /// CORS rejection in a browser client, ...); the message is the
    /// transport's own description.
    Transport(String),
    /// A response body was not valid JSON.
    InvalidJson(String),
    /// A data-model error (e.g. a column index out of bounds)
    /// surfaced through the client API.
    Data(crate::error::RefineError),
}

impl From<crate::error::RefineError> for ReconError {
    fn from(error: crate::error::RefineError) -> Self {
        Self::Data(error)
    }
}

impl From<serde_json::Error> for ReconError {
    fn from(error: serde_json::Error) -> Self {
        Self::InvalidJson(error.to_string())
    }
}

impl ReconError {
    /// Builds a transport error for a non-success HTTP status, with a
    /// message naming the status and the URL (#3138) — a convenience
    /// for transport implementations (e.g. refiners-web's fetch) so
    /// unreachable-service failures carry a clear message.
    pub fn http_status(status: u16, url: &str) -> Self {
        Self::Transport(format!("HTTP {status} from {url}"))
    }
}

impl fmt::Display for ReconError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAnObject => write!(f, "recon JSON: expected an object"),
            Self::InvalidField(msg) => write!(f, "recon JSON: invalid field: {msg}"),
            Self::ErrorWithCandidates => write!(
                f,
                "recon JSON: inconsistent state - error & candidates not allowed together"
            ),
            Self::Transport(msg) => write!(f, "recon transport error: {msg}"),
            Self::InvalidJson(msg) => write!(f, "recon JSON: invalid response body: {msg}"),
            Self::Data(error) => write!(f, "recon client: {error}"),
        }
    }
}

impl std::error::Error for ReconError {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn candidate() -> ReconCandidate {
        ReconCandidate {
            id: "Q42".to_string(),
            name: "Douglas Adams".to_string(),
            types: vec!["Q5".to_string()],
            score: 87.5,
        }
    }

    #[test]
    fn judgment_strings_round_trip() {
        for (judgment, s) in [
            (ReconJudgment::None, "none"),
            (ReconJudgment::Matched, "matched"),
            (ReconJudgment::New, "new"),
            (ReconJudgment::Error, "error"),
        ] {
            assert_eq!(judgment.as_str(), s);
            assert_eq!(ReconJudgment::parse(s), Some(judgment));
        }
        // The plural spelling OpenRefine's stringToJudgment
        // accepted.
        assert_eq!(ReconJudgment::parse("errors"), Some(ReconJudgment::Error));
        assert_eq!(ReconJudgment::parse("bogus"), None);
        assert_eq!(ReconJudgment::default(), ReconJudgment::None);
    }

    #[test]
    fn candidate_json_round_trip() {
        let c = candidate();
        let v = c.to_json();
        assert_eq!(
            v,
            json!({
                "id": "Q42",
                "name": "Douglas Adams",
                "types": ["Q5"],
                "score": 87.5,
            })
        );
        assert_eq!(ReconCandidate::from_json(&v).unwrap(), c);
    }

    // candidate from json accepts legacy numeric id
    #[test]
    fn candidate_json_accepts_legacy_num_id() {
        let v = json!({"id": 42, "name": "Douglas Adams", "types": [], "score": 1.0});
        let c = ReconCandidate::from_json(&v).unwrap();
        assert_eq!(c.id, "42");
        assert!(c.types.is_empty());
    }

    #[test]
    fn candidate_from_json_rejects_bad_fields() {
        assert_eq!(
            ReconCandidate::from_json(&json!("nope")).unwrap_err(),
            ReconError::NotAnObject
        );
        assert!(matches!(
            ReconCandidate::from_json(&json!({"name": "x", "types": [], "score": 1.0}))
                .unwrap_err(),
            ReconError::InvalidField(_)
        ));
        assert!(matches!(
            ReconCandidate::from_json(&json!({"id": "Q1", "name": "x", "types": [1], "score": 1.0}))
                .unwrap_err(),
            ReconError::InvalidField(_)
        ));
        assert!(matches!(
            ReconCandidate::from_json(&json!({"id": "Q1", "name": "x", "types": []}))
                .unwrap_err(),
            ReconError::InvalidField(_)
        ));
    }

    #[test]
    fn recon_json_round_trip_full_state() {
        let recon = Recon {
            judgment: ReconJudgment::Matched,
            matched: Some(candidate()),
            candidates: vec![
                candidate(),
                ReconCandidate {
                    id: "Q43".to_string(),
                    name: "Douglas Adams (disambiguation)".to_string(),
                    types: vec!["Q4167836".to_string()],
                    score: 12.0,
                },
            ],
            service: "https://wikidata.reconci.link/en/api".to_string(),
            error: None,
        };
        let v = recon.to_json();
        // OpenRefine's key names.
        let obj = v.as_object().unwrap();
        assert_eq!(obj.get("j"), Some(&json!("matched")));
        assert!(obj.get("m").is_some());
        assert!(obj.get("c").is_some());
        assert!(obj.get("e").is_none());
        assert_eq!(
            obj.get("service"),
            Some(&json!("https://wikidata.reconci.link/en/api"))
        );
        assert_eq!(Recon::from_json(&v).unwrap(), recon);
    }

    #[test]
    fn recon_json_round_trip_error_state() {
        let recon = Recon {
            judgment: ReconJudgment::Error,
            error: Some("service unavailable".to_string()),
            service: "https://example.com/recon".to_string(),
            ..Recon::default()
        };
        let v = recon.to_json();
        let obj = v.as_object().unwrap();
        assert_eq!(obj.get("j"), Some(&json!("error")));
        assert_eq!(obj.get("e"), Some(&json!("service unavailable")));
        // No candidates are written alongside an error.
        assert_eq!(obj.get("c"), Some(&json!([])));
        assert_eq!(Recon::from_json(&v).unwrap(), recon);
    }

    #[test]
    fn recon_json_empty_and_absent() {
        // The default state round-trips.
        let default = Recon::default();
        assert_eq!(default.service, "unknown");
        assert_eq!(Recon::from_json(&default.to_json()).unwrap(), default);

        // An empty object parses to the default state (OpenRefine
        // defaults judgment to None and service to "unknown").
        assert_eq!(Recon::from_json(&json!({})).unwrap(), default);

        // Absent optional fields stay absent; "c" is always written.
        let v = Recon::new("https://example.com/recon").to_json();
        let obj = v.as_object().unwrap();
        assert_eq!(obj.get("j"), Some(&json!("none")));
        assert!(obj.get("m").is_none());
        assert_eq!(obj.get("c"), Some(&json!([])));
        assert!(obj.get("e").is_none());

        // A non-object is rejected.
        assert_eq!(
            Recon::from_json(&json!(null)).unwrap_err(),
            ReconError::NotAnObject
        );
        assert_eq!(
            Recon::from_json(&json!([1, 2])).unwrap_err(),
            ReconError::NotAnObject
        );
    }

    // recon from json enforces the error candidates invariant
    #[test]
    fn recon_json_enforces_err_candidates() {
        let v = json!({
            "j": "error",
            "e": "boom",
            "c": [{"id": "Q42", "name": "Douglas Adams", "types": ["Q5"], "score": 1.0}],
            "service": "x",
        });
        assert_eq!(
            Recon::from_json(&v).unwrap_err(),
            ReconError::ErrorWithCandidates
        );
    }

    // recon from json ignores openrefine extra keys
    #[test]
    fn recon_json_ignores_openrefine_extra_keys() {
        // OpenRefine writes additional fields (recon id, features,
        // identifier/schema spaces, judgment metadata); they must not
        // break parsing.
        let v = json!({
            "id": 123456789,
            "j": "matched",
            "m": {"id": "Q42", "name": "Douglas Adams", "types": ["Q5"], "score": 100.0},
            "c": [],
            "f": [1, 0, 0, 0],
            "service": "https://wikidata.reconci.link/en/api",
            "identifierSpace": "http://www.wikidata.org/entity/",
            "schemaSpace": "http://www.wikidata.org/prop/direct/",
            "judgmentAction": "manual",
            "judgmentBatchSize": 1,
            "judgmentHistoryEntry": 5,
            "matchRank": 0,
        });
        let recon = Recon::from_json(&v).unwrap();
        assert_eq!(recon.judgment, ReconJudgment::Matched);
        assert_eq!(recon.matched.as_ref().unwrap().id, "Q42");
        assert!(recon.candidates.is_empty());
        assert_eq!(recon.service, "https://wikidata.reconci.link/en/api");
    }

    #[test]
    fn recon_from_json_rejects_bad_fields() {
        assert!(matches!(
            Recon::from_json(&json!({"j": "bogus"})).unwrap_err(),
            ReconError::InvalidField(_)
        ));
        assert!(matches!(
            Recon::from_json(&json!({"j": 1})).unwrap_err(),
            ReconError::InvalidField(_)
        ));
        assert!(matches!(
            Recon::from_json(&json!({"c": {}})).unwrap_err(),
            ReconError::InvalidField(_)
        ));
        assert!(matches!(
            Recon::from_json(&json!({"service": 3})).unwrap_err(),
            ReconError::InvalidField(_)
        ));
    }

    #[test]
    fn best_candidate_is_the_first() {
        let mut recon = Recon::default();
        assert_eq!(recon.best_candidate(), None);
        recon.candidates.push(candidate());
        assert_eq!(recon.best_candidate().unwrap().id, "Q42");
    }

    #[test]
    fn recon_error_display_and_std_error() {
        let err = ReconError::ErrorWithCandidates;
        assert!(err.to_string().contains("inconsistent state"));
        let _: &dyn std::error::Error = &err;
        assert_eq!(
            ReconError::InvalidField("j".to_string()).to_string(),
            "recon JSON: invalid field: j"
        );
        assert_eq!(
            ReconError::NotAnObject.to_string(),
            "recon JSON: expected an object"
        );
    }
}

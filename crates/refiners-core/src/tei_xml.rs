//! Bounded, iterative TEI-XML importers.
//!
//! Every record walk uses an explicit stack and local tag names, so namespace
//! prefixes do not affect extraction and deeply nested input cannot recurse.
//! DTDs are disabled, input and grid budgets are enforced, and all parse,
//! empty-input, no-record, and budget failures use [`RefineError::CsvParse`].

use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::importer::{MAX_COLUMNS, MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use crate::row::Row;
use crate::value::CellValue;

const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
const BIBL_RECORD_TAGS: [&str; 2] = ["biblStruct", "bibl"];

const HEADER_COLS: [&str; 8] = [
    "title",
    "author",
    "editor",
    "publisher",
    "pub_date",
    "idno",
    "lang",
    "source_desc",
];
const PERSON_COLS: [&str; 8] = [
    "xml_id",
    "pers_name",
    "birth",
    "death",
    "occupation",
    "affiliation",
    "sex",
    "note",
];
const CORRESP_COLS: [&str; 8] = [
    "xml_id",
    "sent_who",
    "sent_when",
    "sent_place",
    "recv_who",
    "recv_when",
    "recv_place",
    "note",
];
const BIBL_COLS: [&str; 8] = [
    "xml_id", "title", "author", "date", "journal", "volume", "pages", "idno",
];
const SPEECH_COLS: [&str; 7] = ["seq", "act", "scene", "speaker", "who", "stage", "text"];

fn parse_xml<'a>(input: &'a str, format: &str) -> Result<roxmltree::Document<'a>, RefineError> {
    if input.len() > MAX_IMPORT_BYTES {
        return Err(RefineError::CsvParse(format!(
            "{format} error: input exceeds the byte limit of {MAX_IMPORT_BYTES} (got {})",
            input.len()
        )));
    }
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);
    if text.trim().is_empty() {
        return Err(RefineError::CsvParse(format!(
            "{format} error: empty input"
        )));
    }
    roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_TOTAL_CELLS as u32,
            entity_resolver: None,
        },
    )
    .map_err(|e| RefineError::CsvParse(format!("{format} error: {e}")))
}

fn check_budgets(format: &str, rows: usize, cols: usize) -> Result<(), RefineError> {
    if cols > MAX_COLUMNS {
        return Err(RefineError::CsvParse(format!(
            "{format} error: import exceeds the columns limit of {MAX_COLUMNS} (got {cols})"
        )));
    }
    if rows > MAX_IMPORT_ROWS {
        return Err(RefineError::CsvParse(format!(
            "{format} error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {rows})"
        )));
    }
    let row_count = u64::try_from(rows).map_err(|_| {
        RefineError::CsvParse(format!("{format} error: row count overflows u64"))
    })?;
    let col_count = u64::try_from(cols).map_err(|_| {
        RefineError::CsvParse(format!("{format} error: column count overflows u64"))
    })?;
    let cells = row_count.checked_mul(col_count).ok_or_else(|| {
        RefineError::CsvParse(format!("{format} error: cell count overflows u64"))
    })?;
    if cells > MAX_TOTAL_CELLS {
        return Err(RefineError::CsvParse(format!(
            "{format} error: import exceeds the total cells limit of {MAX_TOTAL_CELLS} (got {cells})"
        )));
    }
    Ok(())
}

/// Gather records in pre-order, optionally treating matched records as
/// non-overlapping so nested bibliographic records cannot duplicate rows.
fn collect_records<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    tags: &[&str],
    skip_nested: bool,
    format: &str,
) -> Result<Vec<roxmltree::Node<'a, 'input>>, RefineError> {
    let mut records = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if !node.is_element() {
            continue;
        }
        let name = node.tag_name().name();
        let matched = tags.contains(&name);
        if matched {
            records.push(node);
            if records.len() > MAX_IMPORT_ROWS {
                return Err(RefineError::CsvParse(format!(
                    "{format} error: import exceeds the rows limit of {MAX_IMPORT_ROWS} (got {})",
                    records.len()
                )));
            }
            if skip_nested {
                continue;
            }
        }
        let children: Vec<roxmltree::Node<'a, 'input>> = node
            .children()
            .filter(|child| child.is_element())
            .collect();
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
    if records.is_empty() {
        return Err(RefineError::CsvParse(format!(
            "{format} error: no matching records found"
        )));
    }
    Ok(records)
}

fn make_columns(cols: &[&str]) -> Result<ColumnModel, RefineError> {
    ColumnModel::new(cols.iter().map(|name| (*name).to_string()).collect())
}

fn opt_cell(txt: String) -> CellValue {
    let trimmed = txt.trim();
    if trimmed.is_empty() {
        CellValue::Null
    } else {
        CellValue::String(trimmed.to_string())
    }
}

/// Return an attribute by local name, including namespaced attributes.
fn attr<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<&'a str> {
    node.attributes()
        .find(|attribute| attribute.name() == name)
        .map(|attribute| attribute.value())
}

/// Prefer xml:id, while accepting the older unnamespaced id spelling.
fn xml_id<'a, 'input>(node: roxmltree::Node<'a, 'input>) -> Option<&'a str> {
    let mut plain_id = None;
    for attribute in node.attributes() {
        if attribute.name() != "id" {
            continue;
        }
        if attribute.namespace() == Some(XML_NAMESPACE) {
            return Some(attribute.value());
        }
        if attribute.namespace().is_none() && plain_id.is_none() {
            plain_id = Some(attribute.value());
        }
    }
    plain_id
}

fn attr_string<'a, 'input>(node: roxmltree::Node<'a, 'input>, name: &str) -> String {
    attr(node, name).unwrap_or("").trim().to_string()
}

fn id_string<'a, 'input>(node: roxmltree::Node<'a, 'input>) -> String {
    xml_id(node).unwrap_or("").trim().to_string()
}

fn inherited_attr<'a, 'input>(node: roxmltree::Node<'a, 'input>, name: &str) -> String {
    let mut current = Some(node);
    while let Some(current_node) = current {
        let value = attr_string(current_node, name);
        if !value.is_empty() {
            return value;
        }
        current = current_node.parent();
    }
    String::new()
}

/// Collect normalized descendant text without recursive traversal. Skipped
/// elements are omitted together with their subtrees; the root is never
/// skipped, which is useful for speech records.
fn text_without<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    skip_tags: &[&str],
) -> String {
    let mut out = String::new();
    let mut stack = vec![(root, true)];
    while let Some((node, is_root)) = stack.pop() {
        if !is_root
            && node.is_element()
            && skip_tags
                .iter()
                .any(|tag| node.tag_name().name() == *tag)
        {
            continue;
        }
        if node.is_text() {
            if let Some(txt) = node.text() {
                for word in txt.split_whitespace() {
                    if !out.is_empty() {
                        out.push(' ');
                    }
                    out.push_str(word);
                }
            }
            continue;
        }
        let children: Vec<roxmltree::Node<'a, 'input>> = node.children().collect();
        for child in children.into_iter().rev() {
            stack.push((child, false));
        }
    }
    out
}

fn elem_text<'a, 'input>(root: roxmltree::Node<'a, 'input>) -> String {
    text_without(root, &[])
}

/// Find descendant elements in document order, excluding the root itself.
/// A matched element is not descended into, preventing nested duplicate
/// fields; skip_tags prune complete subtrees before matching.
fn find_descendants<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    tags: &[&str],
    skip_tags: &[&str],
) -> Vec<roxmltree::Node<'a, 'input>> {
    let mut out = Vec::new();
    let mut stack: Vec<roxmltree::Node<'a, 'input>> = root
        .children()
        .filter(|child| child.is_element())
        .collect();
    stack.reverse();
    while let Some(node) = stack.pop() {
        let name = node.tag_name().name();
        if skip_tags.contains(&name) {
            continue;
        }
        if tags.contains(&name) {
            out.push(node);
            continue;
        }
        let children: Vec<roxmltree::Node<'a, 'input>> = node
            .children()
            .filter(|child| child.is_element())
            .collect();
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
    out
}

fn join_values(values: Vec<String>) -> String {
    values
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}

fn joined_text<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    tags: &[&str],
    skip_tags: &[&str],
) -> String {
    join_values(
        find_descendants(root, tags, skip_tags)
            .into_iter()
            .map(|node| elem_text(node))
            .collect(),
    )
}

/// Text first, then identifying attributes for empty TEI elements.
fn joined_display_text<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    tags: &[&str],
    attr_names: &[&str],
    skip_tags: &[&str],
) -> String {
    let mut values = Vec::new();
    for node in find_descendants(root, tags, skip_tags) {
        let mut value = elem_text(node);
        if value.is_empty() {
            for name in attr_names {
                value = attr_string(node, name);
                if !value.is_empty() {
                    break;
                }
            }
        }
        values.push(value);
    }
    join_values(values)
}

/// TEI's machine-readable date attributes take precedence over display text.
fn date_value<'a, 'input>(node: roxmltree::Node<'a, 'input>) -> String {
    for name in ["when", "from", "to", "notBefore", "notAfter"] {
        let value = attr_string(node, name);
        if !value.is_empty() {
            return value;
        }
    }
    elem_text(node)
}

fn joined_date_text<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    tags: &[&str],
    skip_tags: &[&str],
) -> String {
    join_values(
        find_descendants(root, tags, skip_tags)
            .into_iter()
            .map(|node| date_value(node))
            .collect(),
    )
}

fn joined_event_date_text<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    tags: &[&str],
) -> String {
    let mut values = Vec::new();
    for node in find_descendants(root, tags, &[]) {
        let mut value = date_value(node);
        if value.is_empty() {
            value = joined_date_text(node, &["date"], &[]);
        }
        values.push(value);
    }
    join_values(values)
}

fn scoped_text<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    scope_tags: &[&str],
    tags: &[&str],
    skip_tags: &[&str],
) -> String {
    let mut values = Vec::new();
    for scope in find_descendants(root, scope_tags, skip_tags) {
        values.extend(
            find_descendants(scope, tags, skip_tags)
                .into_iter()
                .map(|node| elem_text(node)),
        );
    }
    join_values(values)
}

fn scoped_date_text<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    scope_tags: &[&str],
    skip_tags: &[&str],
) -> String {
    let mut values = Vec::new();
    for scope in find_descendants(root, scope_tags, skip_tags) {
        values.extend(
            find_descendants(scope, &["date"], skip_tags)
                .into_iter()
                .map(|node| date_value(node)),
        );
    }
    join_values(values)
}

fn language_text<'a, 'input>(root: roxmltree::Node<'a, 'input>) -> String {
    let mut values = Vec::new();
    for node in find_descendants(root, &["language", "lang"], &[]) {
        let mut value = attr_string(node, "ident");
        if value.is_empty() {
            value = attr_string(node, "lang");
        }
        if value.is_empty() {
            value = elem_text(node);
        }
        values.push(value);
    }
    if values.iter().all(|value| value.is_empty()) {
        values.push(inherited_attr(root, "lang"));
    }
    join_values(values)
}

/// Import one row per `<teiHeader>` in document order.
pub fn import_tei_headers(input: &str) -> Result<Grid, RefineError> {
    let format = "TEI headers";
    let doc = parse_xml(input, format)?;
    let records = collect_records(doc.root_element(), &["teiHeader"], false, format)?;
    check_budgets(format, records.len(), HEADER_COLS.len())?;
    let column_model = make_columns(&HEADER_COLS)?;
    let mut rows = Vec::with_capacity(records.len());

    for record in records {
        let mut title = scoped_text(record, &["titleStmt"], &["title"], &[]);
        if title.is_empty() {
            title = joined_text(record, &["title"], &["sourceDesc"]);
        }
        let mut author = scoped_text(record, &["titleStmt"], &["author"], &[]);
        if author.is_empty() {
            author = joined_text(record, &["author"], &["sourceDesc"]);
        }
        let mut editor = scoped_text(record, &["titleStmt"], &["editor"], &[]);
        if editor.is_empty() {
            editor = joined_text(record, &["editor"], &["sourceDesc"]);
        }
        let mut publisher = scoped_text(record, &["publicationStmt"], &["publisher"], &[]);
        if publisher.is_empty() {
            publisher = joined_text(record, &["publisher"], &["sourceDesc"]);
        }
        let mut pub_date = scoped_date_text(record, &["publicationStmt"], &[]);
        if pub_date.is_empty() {
            pub_date = joined_date_text(record, &["date"], &["sourceDesc"]);
        }
        let mut idno = scoped_text(record, &["publicationStmt"], &["idno"], &[]);
        if idno.is_empty() {
            idno = joined_text(record, &["idno"], &["sourceDesc"]);
        }

        rows.push(Row::from_values(vec![
            opt_cell(title),
            opt_cell(author),
            opt_cell(editor),
            opt_cell(publisher),
            opt_cell(pub_date),
            opt_cell(idno),
            opt_cell(language_text(record)),
            opt_cell(joined_text(record, &["sourceDesc"], &[])),
        ]));
    }
    Grid::with_rows(column_model, rows)
}

/// Import one row per `<person>`, taking names and biographical fields from
/// its descendants (including `<persName>`).
pub fn import_tei_persons(input: &str) -> Result<Grid, RefineError> {
    let format = "TEI persons";
    let doc = parse_xml(input, format)?;
    let records = collect_records(doc.root_element(), &["person"], false, format)?;
    check_budgets(format, records.len(), PERSON_COLS.len())?;
    let column_model = make_columns(&PERSON_COLS)?;
    let mut rows = Vec::with_capacity(records.len());

    for record in records {
        rows.push(Row::from_values(vec![
            opt_cell(id_string(record)),
            opt_cell(joined_display_text(
                record,
                &["persName"],
                &["ref", "key"],
                &[],
            )),
            opt_cell(joined_event_date_text(record, &["birth"])),
            opt_cell(joined_event_date_text(record, &["death"])),
            opt_cell(joined_display_text(
                record,
                &["occupation"],
                &["ref", "key"],
                &[],
            )),
            opt_cell(joined_display_text(
                record,
                &["affiliation"],
                &["ref", "key"],
                &[],
            )),
            opt_cell(joined_display_text(record, &["sex"], &["value"], &[])),
            opt_cell(joined_text(record, &["note"], &[])),
        ]));
    }
    Grid::with_rows(column_model, rows)
}

fn classify_action(value: &str) -> u8 {
    if value.contains("sent") || value.contains("sender") || value.contains("outgoing") {
        1
    } else if value.contains("recv")
        || value.contains("receiv")
        || value.contains("recipient")
        || value.contains("incoming")
    {
        2
    } else {
        0
    }
}

fn action_kind<'a, 'input>(node: roxmltree::Node<'a, 'input>) -> u8 {
    let kind = classify_action(&attr_string(node, "type").to_ascii_lowercase());
    if kind != 0 {
        return kind;
    }
    for child in node.children().filter(|child| child.is_element()) {
        let role = classify_action(&attr_string(child, "role").to_ascii_lowercase());
        if role != 0 {
            return role;
        }
    }
    0
}

/// Import one row per `<correspDesc>`, grouping sent and received actions.
pub fn import_tei_correspondence(input: &str) -> Result<Grid, RefineError> {
    let format = "TEI correspondence";
    let doc = parse_xml(input, format)?;
    let records = collect_records(doc.root_element(), &["correspDesc"], false, format)?;
    check_budgets(format, records.len(), CORRESP_COLS.len())?;
    let column_model = make_columns(&CORRESP_COLS)?;
    let mut rows = Vec::with_capacity(records.len());

    for record in records {
        let mut sent_who = Vec::new();
        let mut sent_when = Vec::new();
        let mut sent_place = Vec::new();
        let mut recv_who = Vec::new();
        let mut recv_when = Vec::new();
        let mut recv_place = Vec::new();

        for action in find_descendants(record, &["correspAction"], &[]) {
            let mut who = joined_display_text(
                action,
                &["persName", "name"],
                &["ref", "who", "key"],
                &[],
            );
            if who.is_empty() {
                who = attr_string(action, "who");
            }
            let mut when = joined_date_text(action, &["date"], &[]);
            if when.is_empty() {
                when = attr_string(action, "when");
            }
            let mut place = joined_display_text(
                action,
                &["placeName", "place"],
                &["ref", "who", "key"],
                &[],
            );
            if place.is_empty() {
                place = attr_string(action, "place");
            }
            match action_kind(action) {
                1 => {
                    sent_who.push(who);
                    sent_when.push(when);
                    sent_place.push(place);
                }
                2 => {
                    recv_who.push(who);
                    recv_when.push(when);
                    recv_place.push(place);
                }
                _ => {}
            }
        }

        rows.push(Row::from_values(vec![
            opt_cell(id_string(record)),
            opt_cell(join_values(sent_who)),
            opt_cell(join_values(sent_when)),
            opt_cell(join_values(sent_place)),
            opt_cell(join_values(recv_who)),
            opt_cell(join_values(recv_when)),
            opt_cell(join_values(recv_place)),
            opt_cell(joined_text(record, &["note"], &[])),
        ]));
    }
    Grid::with_rows(column_model, rows)
}

fn in_bibl_scope<'a, 'input>(node: roxmltree::Node<'a, 'input>, scope: &str) -> bool {
    let mut current = node.parent();
    while let Some(ancestor) = current {
        let name = ancestor.tag_name().name();
        if name == scope {
            return true;
        }
        if name == "bibl" || name == "biblStruct" {
            return false;
        }
        current = ancestor.parent();
    }
    false
}

/// Return the main title and journal title without mixing analytic and
/// monographic titles or reading nested bibliographic records.
fn bibl_titles<'a, 'input>(root: roxmltree::Node<'a, 'input>) -> (String, String) {
    let mut analytic = Vec::new();
    let mut monogr = Vec::new();
    let mut plain = Vec::new();
    let mut journal_titles = Vec::new();
    for node in find_descendants(root, &["title"], &BIBL_RECORD_TAGS) {
        let value = elem_text(node);
        if value.is_empty() {
            continue;
        }
        if attr_string(node, "level").eq_ignore_ascii_case("j") {
            journal_titles.push(value);
        } else if in_bibl_scope(node, "analytic") {
            analytic.push(value);
        } else if in_bibl_scope(node, "monogr") {
            monogr.push(value);
        } else {
            plain.push(value);
        }
    }
    let has_analytic = !analytic.is_empty();
    let has_monogr = !monogr.is_empty();
    let has_plain = !plain.is_empty();
    let main = if has_analytic {
        analytic.join("; ")
    } else if has_plain {
        plain.join("; ")
    } else if has_monogr {
        monogr.join("; ")
    } else {
        journal_titles.join("; ")
    };
    let explicit_journal = joined_text(root, &["journal"], &BIBL_RECORD_TAGS);
    let journal = if !explicit_journal.is_empty() {
        explicit_journal
    } else if !journal_titles.is_empty() {
        journal_titles.join("; ")
    } else if (has_analytic || has_plain) && has_monogr {
        monogr.join("; ")
    } else {
        String::new()
    };
    (main, journal)
}

fn bibl_scope<'a, 'input>(root: roxmltree::Node<'a, 'input>, kind: &str) -> String {
    let mut values = Vec::new();
    for node in find_descendants(root, &["biblScope"], &BIBL_RECORD_TAGS) {
        let unit = attr_string(node, "unit").to_ascii_lowercase();
        let matched = match kind {
            "volume" => unit == "volume" || unit == "vol",
            "pages" => unit == "page" || unit == "pages" || unit == "pp",
            _ => false,
        };
        if matched {
            values.push(elem_text(node));
        }
    }
    if values.iter().any(|value| !value.is_empty()) {
        return join_values(values);
    }
    match kind {
        "volume" => joined_text(root, &["volume", "vol"], &BIBL_RECORD_TAGS),
        "pages" => joined_text(root, &["pages", "page"], &BIBL_RECORD_TAGS),
        _ => String::new(),
    }
}

/// Import outermost `<biblStruct>` and `<bibl>` records in document order.
pub fn import_tei_bibl(input: &str) -> Result<Grid, RefineError> {
    let format = "TEI bibl";
    let doc = parse_xml(input, format)?;
    let records = collect_records(doc.root_element(), &BIBL_RECORD_TAGS, true, format)?;
    check_budgets(format, records.len(), BIBL_COLS.len())?;
    let column_model = make_columns(&BIBL_COLS)?;
    let mut rows = Vec::with_capacity(records.len());

    for record in records {
        let (title, journal) = bibl_titles(record);
        let mut date = scoped_date_text(record, &["imprint"], &BIBL_RECORD_TAGS);
        if date.is_empty() {
            date = joined_date_text(record, &["date"], &BIBL_RECORD_TAGS);
        }
        rows.push(Row::from_values(vec![
            opt_cell(id_string(record)),
            opt_cell(title),
            opt_cell(joined_text(record, &["author"], &BIBL_RECORD_TAGS)),
            opt_cell(date),
            opt_cell(journal),
            opt_cell(bibl_scope(record, "volume")),
            opt_cell(bibl_scope(record, "pages")),
            opt_cell(joined_text(record, &["idno"], &BIBL_RECORD_TAGS)),
        ]));
    }
    Grid::with_rows(column_model, rows)
}

fn context_label<'a, 'input>(node: roxmltree::Node<'a, 'input>, kind: &str) -> String {
    let number = attr_string(node, "n");
    if !number.is_empty() {
        return number;
    }
    let direct = attr_string(node, kind);
    if !direct.is_empty() {
        return direct;
    }
    for child in node.children().filter(|child| child.is_element()) {
        if child.tag_name().name() == "head" {
            let value = elem_text(child);
            if !value.is_empty() {
                return value;
            }
        }
    }
    attr_string(node, "id")
}

fn speech_context<'a, 'input>(record: roxmltree::Node<'a, 'input>) -> (String, String) {
    let mut act = attr_string(record, "act");
    let mut scene = attr_string(record, "scene");
    if act.is_empty() {
        act = joined_text(record, &["act"], &["sp"]);
    }
    if scene.is_empty() {
        scene = joined_text(record, &["scene"], &["sp"]);
    }
    let mut current = Some(record);
    while let Some(node) = current {
        let tag = node.tag_name().name();
        let kind = attr_string(node, "type").to_ascii_lowercase();
        if act.is_empty() && (tag == "act" || kind == "act") {
            act = context_label(node, "act");
        }
        if scene.is_empty() && (tag == "scene" || kind == "scene") {
            scene = context_label(node, "scene");
        }
        current = node.parent();
    }
    (act, scene)
}

/// Import one row per `<sp>` with a 1-based numeric sequence and inherited
/// act/scene context. Speaker and stage subtrees are excluded from `text`.
pub fn import_tei_speeches(input: &str) -> Result<Grid, RefineError> {
    let format = "TEI speeches";
    let doc = parse_xml(input, format)?;
    let records = collect_records(doc.root_element(), &["sp"], false, format)?;
    check_budgets(format, records.len(), SPEECH_COLS.len())?;
    let column_model = make_columns(&SPEECH_COLS)?;
    let mut rows = Vec::with_capacity(records.len());

    for (index, record) in records.into_iter().enumerate() {
        let (act, scene) = speech_context(record);
        let mut who = attr_string(record, "who");
        if who.is_empty() {
            who = attr_string(record, "ref");
        }
        rows.push(Row::from_values(vec![
            CellValue::Number((index + 1) as f64),
            opt_cell(act),
            opt_cell(scene),
            opt_cell(joined_text(record, &["speaker"], &["sp"])),
            opt_cell(who),
            opt_cell(joined_text(record, &["stage"], &["sp"])),
            opt_cell(text_without(record, &["speaker", "stage", "sp"])),
        ]));
    }
    Grid::with_rows(column_model, rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers namespaced header and person extraction.
    #[test]
    fn headers_and_persons() {
        let xml = r##"<TEI xmlns="http://www.tei-c.org/ns/1.0">
            <teiHeader><fileDesc>
                <titleStmt><title>Demo</title><author>Ada</author><editor>Ed</editor></titleStmt>
                <publicationStmt><publisher>Press</publisher><date when="2024-01-02">2024</date><idno>id-1</idno></publicationStmt>
                <sourceDesc><p>Original</p></sourceDesc>
            </fileDesc><profileDesc><langUsage><language ident="en">English</language></langUsage></profileDesc></teiHeader>
            <listPerson><person xml:id="p1"><persName><forename>Ada</forename> <surname>Lovelace</surname></persName><birth when="1815-12-10"/><death>1852</death><occupation>Mathematician</occupation><sex value="F">female</sex></person></listPerson>
        </TEI>"##;
        let headers = import_tei_headers(xml).unwrap();
        assert_eq!(headers.len(), 1);
        assert_eq!(headers.column_model().names(), &HEADER_COLS);
        let header = headers.row(0).unwrap();
        assert_eq!(header.get(0).unwrap().value(), &CellValue::string("Demo"));
        assert_eq!(header.get(4).unwrap().value(), &CellValue::string("2024-01-02"));
        assert_eq!(header.get(6).unwrap().value(), &CellValue::string("en"));
        assert_eq!(header.get(7).unwrap().value(), &CellValue::string("Original"));

        let persons = import_tei_persons(xml).unwrap();
        assert_eq!(persons.len(), 1);
        assert_eq!(persons.column_model().names(), &PERSON_COLS);
        let person = persons.row(0).unwrap();
        assert_eq!(person.get(0).unwrap().value(), &CellValue::string("p1"));
        assert_eq!(person.get(1).unwrap().value(), &CellValue::string("Ada Lovelace"));
        assert_eq!(person.get(2).unwrap().value(), &CellValue::string("1815-12-10"));
        assert_eq!(person.get(3).unwrap().value(), &CellValue::string("1852"));
        assert_eq!(person.get(5).unwrap().value(), &CellValue::Null);
        assert_eq!(person.get(6).unwrap().value(), &CellValue::string("female"));
    }

    // Covers correspondence fields and nested bibl deduplication.
    #[test]
    fn correspondence_and_bibl() {
        let xml = r##"<TEI><correspDesc xml:id="c1">
            <correspAction type="sent"><persName>Alice</persName><date when="2024-01-01"/><placeName>London</placeName></correspAction>
            <correspAction type="received"><persName>Bob</persName><date>2024-01-02</date><placeName>Paris</placeName></correspAction>
            <note>Letter</note></correspDesc>
            <listBibl><biblStruct xml:id="b1"><analytic><title>Article</title><author>Alice</author></analytic><monogr><title>Journal</title><imprint><date when="2020">2020</date><biblScope unit="volume">4</biblScope><biblScope unit="pages">10-12</biblScope></imprint></monogr><idno>doi</idno><bibl><title>Nested</title></bibl></biblStruct></listBibl></TEI>"##;
        let correspondence = import_tei_correspondence(xml).unwrap();
        assert_eq!(correspondence.len(), 1);
        assert_eq!(correspondence.column_model().names(), &CORRESP_COLS);
        let letter = correspondence.row(0).unwrap();
        assert_eq!(letter.get(0).unwrap().value(), &CellValue::string("c1"));
        assert_eq!(letter.get(1).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(letter.get(2).unwrap().value(), &CellValue::string("2024-01-01"));
        assert_eq!(letter.get(3).unwrap().value(), &CellValue::string("London"));
        assert_eq!(letter.get(4).unwrap().value(), &CellValue::string("Bob"));
        assert_eq!(letter.get(5).unwrap().value(), &CellValue::string("2024-01-02"));
        assert_eq!(letter.get(6).unwrap().value(), &CellValue::string("Paris"));

        let bibl = import_tei_bibl(xml).unwrap();
        assert_eq!(bibl.len(), 1);
        assert_eq!(bibl.column_model().names(), &BIBL_COLS);
        let entry = bibl.row(0).unwrap();
        assert_eq!(entry.get(0).unwrap().value(), &CellValue::string("b1"));
        assert_eq!(entry.get(1).unwrap().value(), &CellValue::string("Article"));
        assert_eq!(entry.get(3).unwrap().value(), &CellValue::string("2020"));
        assert_eq!(entry.get(4).unwrap().value(), &CellValue::string("Journal"));
        assert_eq!(entry.get(5).unwrap().value(), &CellValue::string("4"));
        assert_eq!(entry.get(6).unwrap().value(), &CellValue::string("10-12"));
        assert_eq!(entry.get(7).unwrap().value(), &CellValue::string("doi"));
    }

    // Covers speech order, inherited context, and null cells.
    #[test]
    fn speeches_and_nulls() {
        let xml = r##"<TEI><div type="act" n="I"><div type="scene" n="2"><sp who="#ada"><speaker>Ada</speaker><stage>enters</stage><p>Hello <hi>world</hi></p></sp></div></div><sp><p>Second</p></sp></TEI>"##;
        let grid = import_tei_speeches(xml).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(grid.column_model().names(), &SPEECH_COLS);
        let first = grid.row(0).unwrap();
        assert_eq!(first.get(0).unwrap().value(), &CellValue::Number(1.0));
        assert_eq!(first.get(1).unwrap().value(), &CellValue::string("I"));
        assert_eq!(first.get(2).unwrap().value(), &CellValue::string("2"));
        assert_eq!(first.get(3).unwrap().value(), &CellValue::string("Ada"));
        assert_eq!(first.get(4).unwrap().value(), &CellValue::string("#ada"));
        assert_eq!(first.get(5).unwrap().value(), &CellValue::string("enters"));
        assert_eq!(first.get(6).unwrap().value(), &CellValue::string("Hello world"));
        let second = grid.row(1).unwrap();
        assert_eq!(second.get(0).unwrap().value(), &CellValue::Number(2.0));
        assert_eq!(second.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(second.get(2).unwrap().value(), &CellValue::Null);
        assert_eq!(second.get(3).unwrap().value(), &CellValue::Null);
        assert_eq!(second.get(6).unwrap().value(), &CellValue::string("Second"));
    }

    // Rejects empty, malformed, record-less, and DTD input.
    #[test]
    fn rejects_bad_xml() {
        type TeiImporter = fn(&str) -> Result<Grid, RefineError>;
        let importers: [TeiImporter; 5] = [
            import_tei_headers,
            import_tei_persons,
            import_tei_correspondence,
            import_tei_bibl,
            import_tei_speeches,
        ];
        for imp in importers {
            assert!(matches!(imp(""), Err(RefineError::CsvParse(_))));
            assert!(matches!(imp("<TEI>"), Err(RefineError::CsvParse(_))));
            assert!(matches!(imp("<TEI/>"), Err(RefineError::CsvParse(_))));
            assert!(matches!(
                imp("<!DOCTYPE TEI [<!ENTITY x \"x\">]><TEI/>"),
                Err(RefineError::CsvParse(_))
            ));
        }
    }
}

//! Pure-Rust, zero-recursion, bounded XML tree outline & subtree inspector.
//!
//! Built on `roxmltree` with DTDs disabled and node count capped by
//! [`MAX_TOTAL_CELLS`], so deeply nested or malformed XML (including TEI-XML,
//! EpiDoc, EAD, VOTable, and archival documents) can never overflow the stack
//! or expand entity bombs.
//!
//! All element identifiers (`id: u32`) are deterministic pre-order element
//! indices assigned during iterative traversal of the parsed document, starting
//! at `0` for the root element.

use std::collections::{BTreeMap, HashSet};

use serde_json::{json, Value};

use crate::error::RefineError;
use crate::importer::{MAX_IMPORT_BYTES, MAX_TOTAL_CELLS};

/// Default expansion depth for initial tree outlines.
pub const DEFAULT_MAX_OUTLINE_DEPTH: usize = 4;

/// Default maximum direct child element summaries emitted per parent node.
pub const DEFAULT_MAX_CHILDREN_PER_NODE: usize = 50;

/// Default global cap on emitted [`XmlNodeSummary`] nodes per outline call.
pub const DEFAULT_MAX_OUTLINE_NODES: usize = 10_000;

/// Default character cap for direct text previews and truncated subtrees.
pub const DEFAULT_MAX_SAMPLE_CHARS: usize = 120;

/// Maximum number of suggested record paths returned in [`XmlOutline::record_candidates`].
const MAX_RECORD_CANDIDATES: usize = 64;

/// Maximum number of sample node IDs retained inside each [`XmlSiblingGroup`].
const MAX_GROUP_SAMPLE_IDS: usize = 3;

/// Standard XML namespace URI rendered with the conventional `xml:` prefix.
const XML_NAMESPACE_URI: &str = "http://www.w3.org/XML/1998/namespace";

/// Options controlling outline depth, breadth, grouping, and filtering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlTreeOptions {
    /// Maximum depth expanded automatically (`0` = root element only).
    pub max_depth: usize,
    /// Maximum direct child summaries emitted per expanded parent node.
    pub max_children_per_node: usize,
    /// Global cap on total emitted [`XmlNodeSummary`] nodes.
    pub max_nodes: usize,
    /// Collapse repeated sibling tags under a parent to their first
    /// occurrence and summarize counts in [`XmlNodeSummary::repeated_groups`].
    pub group_repeated_siblings: bool,
    /// Optional case-insensitive tag-name filter; matching elements and all
    /// of their ancestors are kept visible.
    pub tag_filter: Option<String>,
    /// Maximum Unicode scalar values kept in [`XmlNodeSummary::text_preview`].
    pub sample_chars: usize,
}

impl Default for XmlTreeOptions {
    fn default() -> Self {
        Self {
            max_depth: DEFAULT_MAX_OUTLINE_DEPTH,
            max_children_per_node: DEFAULT_MAX_CHILDREN_PER_NODE,
            max_nodes: DEFAULT_MAX_OUTLINE_NODES,
            group_repeated_siblings: true,
            tag_filter: None,
            sample_chars: DEFAULT_MAX_SAMPLE_CHARS,
        }
    }
}

/// An XML element attribute formatted for tree display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlAttr {
    pub name: String,
    pub value: String,
}

impl XmlAttr {
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "value": self.value,
        })
    }
}

/// Aggregated summary of repeated sibling elements sharing a tag under one parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlSiblingGroup {
    pub tag: String,
    pub path: String,
    pub count: usize,
    pub first_node_id: u32,
    pub sample_ids: Vec<u32>,
}

impl XmlSiblingGroup {
    pub fn to_json(&self) -> Value {
        json!({
            "tag": self.tag,
            "path": self.path,
            "count": self.count,
            "first_node_id": self.first_node_id,
            "sample_ids": self.sample_ids,
        })
    }
}

/// Summary of a single XML element in a collapsible outline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlNodeSummary {
    pub id: u32,
    pub tag: String,
    pub path: String,
    pub depth: usize,
    pub line: usize,
    pub attrs: Vec<XmlAttr>,
    pub element_child_count: usize,
    pub text_child_count: usize,
    pub has_mixed_content: bool,
    pub text_preview: Option<String>,
    pub children: Vec<XmlNodeSummary>,
    pub repeated_groups: Vec<XmlSiblingGroup>,
    pub truncated_children: usize,
    pub expanded: bool,
}

impl XmlNodeSummary {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "tag": self.tag,
            "path": self.path,
            "depth": self.depth,
            "line": self.line,
            "attrs": self.attrs.iter().map(XmlAttr::to_json).collect::<Vec<_>>(),
            "element_child_count": self.element_child_count,
            "text_child_count": self.text_child_count,
            "has_mixed_content": self.has_mixed_content,
            "text_preview": self.text_preview,
            "children": self.children.iter().map(XmlNodeSummary::to_json).collect::<Vec<_>>(),
            "repeated_groups": self.repeated_groups.iter().map(XmlSiblingGroup::to_json).collect::<Vec<_>>(),
            "truncated_children": self.truncated_children,
            "expanded": self.expanded,
        })
    }
}

/// Document-wide path statistic used to suggest repeatable record paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlPathStat {
    pub path: String,
    pub tag: String,
    pub count: usize,
    pub max_depth: usize,
    pub has_mixed_content: bool,
}

impl XmlPathStat {
    pub fn to_json(&self) -> Value {
        json!({
            "path": self.path,
            "tag": self.tag,
            "count": self.count,
            "max_depth": self.max_depth,
            "has_mixed_content": self.has_mixed_content,
        })
    }
}

/// Bounded collapsible outline for an XML document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlOutline {
    pub root: XmlNodeSummary,
    pub total_elements: usize,
    pub max_depth: usize,
    pub emitted_nodes: usize,
    pub truncated: bool,
    pub record_candidates: Vec<XmlPathStat>,
}

impl XmlOutline {
    /// Serializes this outline to a JSON value suitable for HTTP/MCP responses.
    pub fn to_json(&self) -> Value {
        json!({
            "root": self.root.to_json(),
            "total_elements": self.total_elements,
            "max_depth": self.max_depth,
            "emitted_nodes": self.emitted_nodes,
            "truncated": self.truncated,
            "record_candidates": self.record_candidates.iter().map(XmlPathStat::to_json).collect::<Vec<_>>(),
        })
    }
}

/// Paginated direct child summaries for lazy sibling expansion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlChildrenPage {
    pub parent_id: u32,
    pub total_children: usize,
    pub offset: usize,
    pub limit: usize,
    pub children: Vec<XmlNodeSummary>,
    pub truncated: bool,
}

impl XmlChildrenPage {
    /// Serializes this page to a JSON value suitable for HTTP/MCP responses.
    pub fn to_json(&self) -> Value {
        json!({
            "parent_id": self.parent_id,
            "total_children": self.total_children,
            "offset": self.offset,
            "limit": self.limit,
            "children": self.children.iter().map(XmlNodeSummary::to_json).collect::<Vec<_>>(),
            "truncated": self.truncated,
        })
    }
}

/// Internal indexed element metadata built iteratively in pre-order.
struct IndexedElement<'a, 'input> {
    id: u32,
    parent: Option<usize>,
    depth: usize,
    node: roxmltree::Node<'a, 'input>,
    path: String,
    element_child_count: usize,
    text_child_count: usize,
    has_mixed_content: bool,
    child_indices: Vec<usize>,
}

struct PathAgg {
    tag: String,
    count: usize,
    max_depth: usize,
    has_mixed_content: bool,
}

/// Summarizes an XML document into a bounded, collapsible tree outline.
///
/// DTDs are rejected outright and total parsed nodes are capped by
/// [`MAX_TOTAL_CELLS`]. Deeply nested trees are traversed iteratively.
pub fn summarize_xml_tree(xml: &str, options: &XmlTreeOptions) -> Result<XmlOutline, RefineError> {
    expand_xml_tree(xml, &[], options)
}

/// Summarizes an XML document with an explicit set of pre-order element IDs
/// forced open regardless of `options.max_depth`.
pub fn expand_xml_tree(
    xml: &str,
    expanded_ids: &[u32],
    options: &XmlTreeOptions,
) -> Result<XmlOutline, RefineError> {
    let text = validate_and_strip_bom(xml)?;
    let doc = parse_xml_safe(text)?;
    let line_starts = compute_line_starts(text);
    let elements = index_elements(doc.root_element())?;

    let mut max_depth = 0usize;
    let mut path_stats: BTreeMap<String, PathAgg> = BTreeMap::new();
    for el in &elements {
        if el.depth > max_depth {
            max_depth = el.depth;
        }
        let tag = el.node.tag_name().name();
        let entry = path_stats.entry(el.path.clone()).or_insert_with(|| PathAgg {
            tag: tag.to_string(),
            count: 0,
            max_depth: el.depth,
            has_mixed_content: false,
        });
        entry.count += 1;
        if el.depth > entry.max_depth {
            entry.max_depth = el.depth;
        }
        if el.has_mixed_content {
            entry.has_mixed_content = true;
        }
    }

    let mut record_candidates: Vec<XmlPathStat> = path_stats
        .into_iter()
        .filter(|(_, agg)| agg.count >= 2)
        .map(|(path, agg)| XmlPathStat {
            path,
            tag: agg.tag,
            count: agg.count,
            max_depth: agg.max_depth,
            has_mixed_content: agg.has_mixed_content,
        })
        .collect();
    record_candidates.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.path.cmp(&b.path)));
    record_candidates.truncate(MAX_RECORD_CANDIDATES);

    let filter_lower = options
        .tag_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let keep = compute_filter_mask(&elements, filter_lower.as_deref());
    let expanded_set: HashSet<u32> = expanded_ids.iter().copied().collect();

    let node_budget = options.max_nodes.max(1);
    let mut emitted_nodes = 0usize;
    let mut truncated = false;
    let mut built: Vec<Option<XmlNodeSummary>> = vec![None; elements.len()];

    // Iterative top-down selection decides which nodes to emit within budget.
    let mut selected_order: Vec<usize> = Vec::new();
    let mut should_expand: Vec<bool> = vec![false; elements.len()];
    let mut truncated_children: Vec<usize> = vec![0; elements.len()];
    let mut repeated_groups: Vec<Vec<XmlSiblingGroup>> = vec![Vec::new(); elements.len()];

    if !elements.is_empty() {
        let mut queue: Vec<usize> = vec![0];
        let mut q_idx = 0usize;
        while q_idx < queue.len() {
            let idx = queue[q_idx];
            q_idx += 1;
            if emitted_nodes >= node_budget {
                truncated = true;
                break;
            }
            emitted_nodes += 1;
            selected_order.push(idx);

            let el = &elements[idx];
            let has_visible_children = el.child_indices.iter().any(|&c| keep[c]);
            let force_open = expanded_set.contains(&el.id);
            let filter_open = filter_lower.is_some() && has_visible_children;
            let open = has_visible_children && (force_open || filter_open || el.depth < options.max_depth);
            should_expand[idx] = open;

            if !open {
                continue;
            }

            let visible_children: Vec<usize> = el
                .child_indices
                .iter()
                .copied()
                .filter(|&c| keep[c])
                .collect();

            let (chosen, groups, omitted) = select_children(
                &elements,
                &visible_children,
                options.group_repeated_siblings,
                options.max_children_per_node,
            );
            repeated_groups[idx] = groups;

            let mut dropped_for_budget = 0usize;
            for child_idx in chosen {
                if emitted_nodes + (queue.len() - q_idx) >= node_budget {
                    dropped_for_budget += 1;
                    truncated = true;
                } else {
                    queue.push(child_idx);
                }
            }
            truncated_children[idx] = omitted + dropped_for_budget;
            if omitted > 0 {
                truncated = true;
            }
        }
    }

    // Build summaries bottom-up (reverse BFS selection order guarantees
    // every child summary is already built before its parent).
    for &idx in selected_order.iter().rev() {
        let el = &elements[idx];
        let mut children = Vec::new();
        for &child_idx in &el.child_indices {
            if let Some(child_summary) = built[child_idx].take() {
                children.push(child_summary);
            }
        }
        let summary = build_node_summary(
            el,
            &line_starts,
            options.sample_chars,
            children,
            std::mem::take(&mut repeated_groups[idx]),
            truncated_children[idx],
            should_expand[idx],
        );
        built[idx] = Some(summary);
    }

    let root = built
        .get_mut(0)
        .and_then(Option::take)
        .ok_or_else(|| RefineError::CsvParse("XML parse error: document has no root element".to_string()))?;

    Ok(XmlOutline {
        root,
        total_elements: elements.len(),
        max_depth,
        emitted_nodes,
        truncated,
        record_candidates,
    })
}

/// Lazily returns one page of direct child element summaries under `node_id`.
///
/// Children are returned collapsed (`expanded: false`) unless expanded via
/// [`expand_xml_tree`]. Passing `limit == 0` uses [`DEFAULT_MAX_CHILDREN_PER_NODE`].
pub fn xml_node_children(
    xml: &str,
    node_id: u32,
    offset: usize,
    limit: usize,
    options: &XmlTreeOptions,
) -> Result<XmlChildrenPage, RefineError> {
    let text = validate_and_strip_bom(xml)?;
    let doc = parse_xml_safe(text)?;
    let line_starts = compute_line_starts(text);
    let elements = index_elements(doc.root_element())?;

    let target_idx = node_id as usize;
    let parent = elements.get(target_idx).ok_or_else(|| {
        RefineError::CsvParse(format!(
            "XML node id {node_id} not found (document has {} elements)",
            elements.len()
        ))
    })?;

    let effective_limit = if limit == 0 {
        DEFAULT_MAX_CHILDREN_PER_NODE
    } else {
        limit.min(options.max_nodes.max(1))
    };
    let total_children = parent.child_indices.len();
    let start = offset.min(total_children);
    let end = start.saturating_add(effective_limit).min(total_children);

    let mut children = Vec::with_capacity(end.saturating_sub(start));
    for &child_idx in &parent.child_indices[start..end] {
        let el = &elements[child_idx];
        children.push(build_node_summary(
            el,
            &line_starts,
            options.sample_chars,
            Vec::new(),
            Vec::new(),
            0,
            false,
        ));
    }

    Ok(XmlChildrenPage {
        parent_id: node_id,
        total_children,
        offset: start,
        limit: effective_limit,
        children,
        truncated: end < total_children,
    })
}

/// Extracts the raw XML slice for the element identified by `node_id`,
/// truncated cleanly on a UTF-8 character boundary to `max_chars` Unicode
/// scalar values.
pub fn extract_xml_subtree_text(
    xml: &str,
    node_id: u32,
    max_chars: usize,
) -> Result<String, RefineError> {
    let text = validate_and_strip_bom(xml)?;
    let doc = parse_xml_safe(text)?;
    let target = find_element_by_preorder_id(doc.root_element(), node_id).ok_or_else(|| {
        RefineError::CsvParse(format!("XML node id {node_id} not found"))
    })?;
    let range = target.range();
    let slice = text.get(range.start..range.end).ok_or_else(|| {
        RefineError::CsvParse("XML parse error: node byte range out of bounds".to_string())
    })?;
    if max_chars == 0 {
        return Ok(String::new());
    }
    Ok(truncate_chars(slice, max_chars))
}

fn validate_and_strip_bom(xml: &str) -> Result<&str, RefineError> {
    let text = xml.strip_prefix('\u{FEFF}').unwrap_or(xml);
    if text.len() > MAX_IMPORT_BYTES {
        return Err(RefineError::CsvParse(format!(
            "XML input exceeds byte limit of {MAX_IMPORT_BYTES} (got {} bytes)",
            text.len()
        )));
    }
    Ok(text)
}

fn parse_xml_safe(text: &str) -> Result<roxmltree::Document<'_>, RefineError> {
    roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_TOTAL_CELLS as u32,
            entity_resolver: None,
        },
    )
    .map_err(|e| RefineError::CsvParse(format!("XML parse error: {e}")))
}

fn compute_line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (idx, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(idx + 1);
        }
    }
    starts
}

fn byte_offset_to_line(line_starts: &[usize], offset: usize) -> usize {
    line_starts.partition_point(|&start| start <= offset).max(1)
}

fn index_elements<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
) -> Result<Vec<IndexedElement<'a, 'input>>, RefineError> {
    let mut elements: Vec<IndexedElement<'a, 'input>> = Vec::new();
    let mut stack: Vec<(roxmltree::Node<'a, 'input>, Option<usize>, usize, String)> =
        vec![(root, None, 0, root.tag_name().name().to_string())];

    while let Some((node, parent, depth, path)) = stack.pop() {
        let id = u32::try_from(elements.len()).map_err(|_| {
            RefineError::CsvParse("XML element count exceeds u32 index limit".to_string())
        })?;
        let idx = elements.len();
        if let Some(p_idx) = parent {
            elements[p_idx].child_indices.push(idx);
        }

        let mut element_child_count = 0usize;
        let mut text_child_count = 0usize;
        let mut elem_children: Vec<roxmltree::Node<'a, 'input>> = Vec::new();
        for child in node.children() {
            if child.is_element() {
                element_child_count += 1;
                elem_children.push(child);
            } else if child.is_text() {
                if let Some(t) = child.text() {
                    if !t.trim().is_empty() {
                        text_child_count += 1;
                    }
                }
            }
        }
        let has_mixed_content = element_child_count > 0 && text_child_count > 0;

        elements.push(IndexedElement {
            id,
            parent,
            depth,
            node,
            path: path.clone(),
            element_child_count,
            text_child_count,
            has_mixed_content,
            child_indices: Vec::with_capacity(element_child_count),
        });

        for child in elem_children.into_iter().rev() {
            let child_path = format!("{path}/{}", child.tag_name().name());
            stack.push((child, Some(idx), depth + 1, child_path));
        }
    }

    Ok(elements)
}

fn find_element_by_preorder_id<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    target_id: u32,
) -> Option<roxmltree::Node<'a, 'input>> {
    let mut stack = vec![root];
    let mut current_id = 0u32;
    while let Some(node) = stack.pop() {
        if current_id == target_id {
            return Some(node);
        }
        current_id = current_id.checked_add(1)?;
        let elem_children: Vec<roxmltree::Node<'a, 'input>> =
            node.children().filter(|n| n.is_element()).collect();
        for child in elem_children.into_iter().rev() {
            stack.push(child);
        }
    }
    None
}

fn compute_filter_mask(elements: &[IndexedElement<'_, '_>], filter_lower: Option<&str>) -> Vec<bool> {
    let Some(needle) = filter_lower else {
        return vec![true; elements.len()];
    };
    let mut keep = vec![false; elements.len()];
    // Reverse pre-order guarantees every child is processed before its parent.
    for (idx, el) in elements.iter().enumerate().rev() {
        if el.node.tag_name().name().to_lowercase().contains(needle) {
            keep[idx] = true;
        }
        if keep[idx] {
            if let Some(parent_idx) = el.parent {
                keep[parent_idx] = true;
            }
        }
    }
    keep
}

fn select_children(
    elements: &[IndexedElement<'_, '_>],
    visible_children: &[usize],
    group_repeated: bool,
    max_children_per_node: usize,
) -> (Vec<usize>, Vec<XmlSiblingGroup>, usize) {
    let mut chosen: Vec<usize> = Vec::new();
    let mut groups: Vec<XmlSiblingGroup> = Vec::new();
    let mut tag_to_group: BTreeMap<&str, usize> = BTreeMap::new();
    let mut omitted = 0usize;

    let cap = max_children_per_node;
    if group_repeated {
        let mut seen_tags: HashSet<&str> = HashSet::new();
        for &child_idx in visible_children {
            let el = &elements[child_idx];
            let tag = el.node.tag_name().name();
            if let Some(&g_idx) = tag_to_group.get(tag) {
                let g = &mut groups[g_idx];
                g.count += 1;
                if g.sample_ids.len() < MAX_GROUP_SAMPLE_IDS {
                    g.sample_ids.push(el.id);
                }
            } else {
                let g_idx = groups.len();
                tag_to_group.insert(tag, g_idx);
                groups.push(XmlSiblingGroup {
                    tag: tag.to_string(),
                    path: el.path.clone(),
                    count: 1,
                    first_node_id: el.id,
                    sample_ids: vec![el.id],
                });
            }

            if seen_tags.insert(tag) {
                if chosen.len() < cap {
                    chosen.push(child_idx);
                } else {
                    omitted += 1;
                }
            } else {
                omitted += 1;
            }
        }
        groups.retain(|g| g.count >= 2);
    } else {
        for &child_idx in visible_children {
            if chosen.len() < cap {
                chosen.push(child_idx);
            } else {
                omitted += 1;
            }
        }
    }

    (chosen, groups, omitted)
}

fn build_node_summary(
    el: &IndexedElement<'_, '_>,
    line_starts: &[usize],
    sample_chars: usize,
    children: Vec<XmlNodeSummary>,
    repeated_groups: Vec<XmlSiblingGroup>,
    truncated_children: usize,
    expanded: bool,
) -> XmlNodeSummary {
    let attrs = el
        .node
        .attributes()
        .map(|attr| {
            let name = if attr.namespace() == Some(XML_NAMESPACE_URI) {
                format!("xml:{}", attr.name())
            } else {
                attr.name().to_string()
            };
            XmlAttr {
                name,
                value: attr.value().to_string(),
            }
        })
        .collect();

    let text_preview = if sample_chars == 0 {
        None
    } else {
        collect_direct_text_preview(&el.node, sample_chars)
    };

    XmlNodeSummary {
        id: el.id,
        tag: el.node.tag_name().name().to_string(),
        path: el.path.clone(),
        depth: el.depth,
        line: byte_offset_to_line(line_starts, el.node.range().start),
        attrs,
        element_child_count: el.element_child_count,
        text_child_count: el.text_child_count,
        has_mixed_content: el.has_mixed_content,
        text_preview,
        children,
        repeated_groups,
        truncated_children,
        expanded,
    }
}

fn collect_direct_text_preview(node: &roxmltree::Node<'_, '_>, max_chars: usize) -> Option<String> {
    let mut combined = String::new();
    for child in node.children() {
        if child.is_text() {
            if let Some(t) = child.text() {
                let trimmed = t.trim();
                if !trimmed.is_empty() {
                    if !combined.is_empty() {
                        combined.push(' ');
                    }
                    combined.push_str(trimmed);
                    if combined.chars().count() >= max_chars {
                        break;
                    }
                }
            }
        }
    }
    if combined.is_empty() {
        None
    } else {
        Some(truncate_chars(&combined, max_chars))
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut end_byte = text.len();
    for (count, (byte_idx, _)) in text.char_indices().enumerate() {
        if count == max_chars {
            end_byte = byte_idx;
            break;
        }
    }
    text[..end_byte].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    // summarizes mixed content and xml id prefix
    #[test]
    fn summarizes_mixed_content_xml_id_prefix() {
        let xml = r#"<TEI>
  <text>
    <body>
      <p>See <persName xml:id="p1">Ada Lovelace</persName> for details.</p>
    </body>
  </text>
</TEI>"#;
        let outline = summarize_xml_tree(xml, &XmlTreeOptions::default()).unwrap();
        assert_eq!(outline.root.tag, "TEI");
        assert_eq!(outline.total_elements, 5);
        assert_eq!(outline.max_depth, 4);
        assert!(!outline.truncated);

        let text_node = &outline.root.children[0];
        let body_node = &text_node.children[0];
        let p_node = &body_node.children[0];
        assert!(p_node.has_mixed_content);
        assert_eq!(p_node.element_child_count, 1);
        assert_eq!(p_node.text_child_count, 2);
        assert_eq!(p_node.line, 4);
        assert_eq!(p_node.text_preview.as_deref(), Some("See for details."));

        let pers = &p_node.children[0];
        assert_eq!(pers.tag, "persName");
        assert_eq!(pers.attrs[0].name, "xml:id");
        assert_eq!(pers.attrs[0].value, "p1");
    }

    // groups repeated siblings and reports record candidates
    #[test]
    fn groups_repeated_siblings_reports_rec() {
        let mut xml = String::from("<dictionary>");
        for i in 0..5 {
            xml.push_str(&format!("<entry id=\"e{i}\"><form>word{i}</form></entry>"));
        }
        xml.push_str("</dictionary>");

        let outline = summarize_xml_tree(&xml, &XmlTreeOptions::default()).unwrap();
        assert_eq!(outline.total_elements, 11);
        assert_eq!(outline.root.element_child_count, 5);
        assert_eq!(outline.root.children.len(), 1);
        assert_eq!(outline.root.truncated_children, 4);
        assert!(outline.truncated);
        assert_eq!(outline.root.repeated_groups.len(), 1);
        assert_eq!(outline.root.repeated_groups[0].tag, "entry");
        assert_eq!(outline.root.repeated_groups[0].count, 5);
        assert_eq!(outline.root.repeated_groups[0].sample_ids.len(), 3);

        assert!(!outline.record_candidates.is_empty());
        assert_eq!(outline.record_candidates[0].path, "dictionary/entry");
        assert_eq!(outline.record_candidates[0].count, 5);
    }

    #[test]
    fn tag_filter_preserves_ancestors() {
        let xml = r#"<root>
  <header><title>Doc</title></header>
  <body><div type="ch"><persName>Hypatia</persName></div></body>
</root>"#;
        let opts = XmlTreeOptions {
            tag_filter: Some("persname".to_string()),
            max_depth: 0,
            ..XmlTreeOptions::default()
        };
        let outline = summarize_xml_tree(xml, &opts).unwrap();
        assert_eq!(outline.root.children.len(), 1);
        assert_eq!(outline.root.children[0].tag, "body");
        assert_eq!(outline.root.children[0].children[0].tag, "div");
        assert_eq!(outline.root.children[0].children[0].children[0].tag, "persName");
    }

    // selective expansion and lazy child pagination
    #[test]
    fn selective_expansion_lazy_child() {
        let xml = r#"<root><a><x>1</x></a><b><y>2</y></b><c><z>3</z></c></root>"#;
        let collapsed = summarize_xml_tree(
            xml,
            &XmlTreeOptions {
                max_depth: 0,
                group_repeated_siblings: false,
                ..XmlTreeOptions::default()
            },
        )
        .unwrap();
        assert!(!collapsed.root.expanded);
        assert!(collapsed.root.children.is_empty());

        let expanded = expand_xml_tree(
            xml,
            &[0],
            &XmlTreeOptions {
                max_depth: 0,
                group_repeated_siblings: false,
                ..XmlTreeOptions::default()
            },
        )
        .unwrap();
        assert!(expanded.root.expanded);
        assert_eq!(expanded.root.children.len(), 3);

        let page = xml_node_children(xml, 0, 1, 1, &XmlTreeOptions::default()).unwrap();
        assert_eq!(page.total_children, 3);
        assert_eq!(page.offset, 1);
        assert_eq!(page.children.len(), 1);
        assert_eq!(page.children[0].tag, "b");
        assert!(page.truncated);
    }

    // deep nesting and max nodes truncation are iterative
    #[test]
    fn deep_nesting_max_nodes_truncation() {
        let depth = 250usize;
        let mut xml = String::new();
        for i in 0..depth {
            xml.push_str(&format!("<n{i}>"));
        }
        xml.push_str("leaf");
        for i in (0..depth).rev() {
            xml.push_str(&format!("</n{i}>"));
        }

        let outline = summarize_xml_tree(
            &xml,
            &XmlTreeOptions {
                max_depth: 300,
                max_nodes: 20,
                group_repeated_siblings: false,
                ..XmlTreeOptions::default()
            },
        )
        .unwrap();
        assert_eq!(outline.total_elements, depth);
        assert_eq!(outline.emitted_nodes, 20);
        assert!(outline.truncated);
    }

    #[test]
    fn extract_subtree_text_and_reject_dtd() {
        let xml = r#"<root><item xml:id="i1">café</item></root>"#;
        let sub = extract_xml_subtree_text(xml, 1, 100).unwrap();
        assert_eq!(sub, r#"<item xml:id="i1">café</item>"#);
        let short = extract_xml_subtree_text(xml, 1, 5).unwrap();
        assert_eq!(short, "<item");

        let dtd = r#"<!DOCTYPE root [<!ENTITY lol "x">]><root>&lol;</root>"#;
        assert!(summarize_xml_tree(dtd, &XmlTreeOptions::default()).is_err());
    }

    #[test]
    fn to_json_exposes_expected_keys() {
        let xml = "<root><a>1</a><a>2</a></root>";
        let outline = summarize_xml_tree(xml, &XmlTreeOptions::default()).unwrap();
        let val = outline.to_json();
        assert_eq!(val["total_elements"], 3);
        assert_eq!(val["root"]["tag"], "root");
        assert_eq!(val["record_candidates"][0]["path"], "root/a");
    }
}

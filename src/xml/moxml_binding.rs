//! Native XML binding over the pinned moxml-rs `document` faces.
//!
//! Generated, model-specific codecs (see `reader_emitter` / `writer_emitter`)
//! call only the static helpers below. Nothing here interprets a schema: the
//! generated code passes `const` rule tables and typed closures-by-code, never
//! schema-provided code. The helpers read one batch (`Document::element_rows`)
//! and write one batch (`ElementSpec` + `Document::build`).
//!
//! Faces used: `Document::parse_with` (policy), `element_rows`, `ElementSpec`,
//! `Document::build`, `to_xml`. The reference engine is pure Rust; the binding
//! is engine-agnostic because it only touches `moxml::document`.
pub use crate::contracts::XmlRawMode;
use crate::contracts::{ContentToken, ContractError, ContractResult, ErrorReason, TextSource};
pub use moxml;
use moxml::document::{
    Attribute, ContentRow, ContentSpec, Document, ElementRow, ElementSpec, NamespaceDecl, NodeId,
    NodeKind, ParserPolicy, QName, SerializeOptions,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// Same limit as the TS runtime: larger inputs never reach the parser.
pub const MAX_INPUT: usize = 16 * 1024 * 1024;
pub const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";

/// Structured, never-partial failure. `format` is always `xml`.
pub fn fail(
    reason: ErrorReason,
    id: &str,
    attribute: Option<&str>,
    rule: Option<&str>,
    location: &str,
    detail: impl ToString,
) -> Box<ContractError> {
    Box::new(ContractError {
        reason,
        model_id: Some(id.into()),
        attribute: attribute.map(Into::into),
        format: Some("xml".into()),
        rule: rule.map(Into::into),
        location: location.into(),
        klass: None,
        detail: Some(detail.to_string()),
    })
}

/// Where a scalar or discriminator failure is reported.
#[derive(Clone, Copy)]
pub struct Where<'a> {
    pub id: &'a str,
    pub attribute: &'a str,
    pub rule: &'a str,
    pub loc: &'a str,
}

impl Where<'_> {
    fn fail(&self, reason: ErrorReason, detail: impl ToString) -> Box<ContractError> {
        fail(
            reason,
            self.id,
            Some(self.attribute),
            Some(self.rule),
            self.loc,
            detail,
        )
    }
}

// ------------------------------------------------------------------ reading

/// The Ruby hash-element read shape after MappingHash text normalization:
/// plain text (`<a>1</a>`), nested element content (`<a><b>1</b></a>`), an
/// empty object (`<a/>` -> `{}`), or the complex shape this reader refuses
/// (attributes, repeated keys and a text-only hash root whose Ruby shape is a
/// bare String).
pub enum HashNode {
    Text(String),
    Nested(Vec<(String, HashNode)>),
    Complex,
}

/// Parsed XML declaration state (`<?xml version=? encoding=? standalone=?>`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlDeclarationState {
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standalone: Option<String>,
}

/// Parsed DOCTYPE state (`<!DOCTYPE name [PUBLIC id system | SYSTEM system]>`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlDoctypeState {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_id: Option<String>,
}

/// A document-level comment or processing instruction outside the root element.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum XmlResidue {
    Comment { text: String },
    ProcessingInstruction { target: String, data: String },
}

/// Parsed root `xsi:schemaLocation` attribute (Ruby `raw_schema_location`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlSchemaLocationState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub value: String,
}

/// Document state carried beside a generated model: the Ruby instance state
/// that is not a model attribute (`xml_declaration`, `doctype`, prolog/epilog
/// residue and `raw_schema_location`). It is a portable JSON contract and the
/// argument to the generated document-state codec functions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlDocumentState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration: Option<XmlDeclarationState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doctype: Option<XmlDoctypeState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prolog: Vec<XmlResidue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub epilog: Vec<XmlResidue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_location: Option<XmlSchemaLocationState>,
}

/// A parsed document as batch rows (document order, root = ordinal 0), plus
/// the moxml document for subtree serialization and document-level state.
pub struct Doc {
    rows: Vec<ElementRow>,
    document: Document,
}

/// Raw capture/serialization options: Ruby's `moxml_node.to_xml(declaration:
/// false, expand_empty: false, indent: 0)`.
fn raw_serialize_options() -> SerializeOptions {
    SerializeOptions {
        xml_declaration: false,
        preserve_declaration: false,
        indent: None,
        expand_empty: false,
        include_prolog: false,
        include_epilog: false,
        include_doctype: false,
        ..SerializeOptions::default()
    }
}

/// Ruby's map_element raw / raw content capture uses the source's own
/// `to_xml` with compact layout; the pinned engine serializes a subtree with a
/// fresh namespace scope (declarations inherited only from ancestors are
/// emitted on the captured root; see `xml.raw-ancestor-prefix`).
fn serialize_error(id: &str, ord: usize, error: moxml::document::Error) -> Box<ContractError> {
    fail(
        ErrorReason::InvalidDocument,
        id,
        None,
        None,
        &format!("/{}", ord),
        format!("raw capture failed: {error}"),
    )
}

/// Parses under the safe document policy: DOCTYPE is accepted (internal
/// subsets only; external subsets and external entities remain refused by the
/// engine and are never resolved), nesting is bounded.
pub fn parse(id: &str, input: &[u8]) -> ContractResult<Doc> {
    let policy = ParserPolicy {
        allow_doctype: true,
        ..ParserPolicy::default()
    };
    parse_with(id, input, &policy)
}

pub fn parse_with(id: &str, input: &[u8], policy: &ParserPolicy) -> ContractResult<Doc> {
    if input.len() > MAX_INPUT {
        return Err(fail(
            ErrorReason::InvalidDocument,
            id,
            None,
            None,
            "/input",
            format!("input exceeds {MAX_INPUT} bytes"),
        ));
    }
    let doc = Document::parse_with(input, policy).map_err(|e| {
        let detail = match e {
            moxml::document::Error::ExternalEntity => crate::capability::clause_detail(
                &crate::capability::XML_EXTERNAL_DOCTYPE_STATE,
                format!(
                    "DOCTYPE external subset or external entity is refused by the pinned moxml-rs engine (moxml/moxml-rs#124): {e}"
                ),
            ),
            other => other.to_string(),
        };
        fail(
            ErrorReason::InvalidDocument,
            id,
            None,
            None,
            "/input",
            detail,
        )
    })?;
    Ok(Doc {
        rows: doc.element_rows(),
        document: doc,
    })
}

fn ns_of(row: &ElementRow) -> &str {
    row.name.namespace.as_deref().unwrap_or("")
}

fn accepts(ns: &[&str], actual: &str) -> bool {
    ns.contains(&actual)
}

impl Doc {
    /// Resolve the pre-order element node for a row ordinal on demand. The
    /// common parse path does not pay for this walk; only raw capture and
    /// document-state readers request node handles.
    fn node_of(&self, id: &str, ord: usize) -> ContractResult<NodeId> {
        if ord < self.rows.len() {
            if ord == 0 {
                return Ok(self.document.root());
            }
            let mut stack = vec![self.document.root()];
            let mut index = 0usize;
            while let Some(node) = stack.pop() {
                if index == ord {
                    return Ok(node);
                }
                index += 1;
                let mut children = self
                    .document
                    .child_elements(node)
                    .map_err(|error| serialize_error(id, ord, error))?;
                children.reverse();
                stack.extend(children);
            }
        }
        Err(fail(
            ErrorReason::InvalidDocument,
            id,
            None,
            None,
            "/",
            format!("element ordinal {ord} out of range"),
        ))
    }

    /// The element's outer XML, compact and re-serialized (`raw: :element`).
    pub fn raw_outer(&self, id: &str, ord: usize) -> ContractResult<String> {
        let node = self.node_of(id, ord)?;
        self.document
            .to_xml_node_with(node, &raw_serialize_options())
            .map_err(|error| serialize_error(id, ord, error))
    }

    /// The element's inner XML, compact and re-serialized (`raw: :content`).
    pub fn raw_inner(&self, id: &str, ord: usize) -> ContractResult<String> {
        let node = self.node_of(id, ord)?;
        let children = self
            .document
            .child_ids(node)
            .map_err(|error| serialize_error(id, ord, error))?;
        self.document
            .to_xml_nodes_with(&children, &raw_serialize_options())
            .map_err(|error| serialize_error(id, ord, error))
    }

    /// Ruby `scoped_raw_inner_xml`: with element rules present the raw
    /// remainder is every unclaimed element child serialized whole and
    /// concatenated; without element rules it is the whole inner XML.
    pub fn raw_scoped_inner(
        &self,
        id: &str,
        ord: usize,
        claimed: &[&str],
    ) -> ContractResult<String> {
        if claimed.is_empty() {
            return self.raw_inner(id, ord);
        }
        let node = self.node_of(id, ord)?;
        let children = self
            .document
            .child_ids(node)
            .map_err(|error| serialize_error(id, ord, error))?;
        let mut out = String::new();
        for child in children {
            // Ruby's scoped capture keeps elements and comments in document
            // order, skipping element children claimed by element rules and
            // dropping text/CDATA/processing-instruction children.
            match self
                .document
                .node_kind(child)
                .map_err(|error| serialize_error(id, ord, error))?
            {
                NodeKind::Element => {
                    let name = self
                        .document
                        .name(child)
                        .map_err(|error| serialize_error(id, ord, error))?;
                    if claimed.contains(&name.local.as_str())
                        || claimed.contains(&name.qualified().as_str())
                    {
                        continue;
                    }
                }
                NodeKind::Comment => {}
                _ => continue,
            }
            out.push_str(
                &self
                    .document
                    .to_xml_node_with(child, &raw_serialize_options())
                    .map_err(|error| serialize_error(id, ord, error))?,
            );
        }
        Ok(out)
    }

    /// Document-level processing instructions before the root element: the
    /// Ruby `extract_document_processing_instructions` shape, target and
    /// stripped data in source order.
    pub fn document_pis(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for node in self.document.prolog() {
            if self.document.node_kind(*node).ok() != Some(NodeKind::ProcessingInstruction) {
                continue;
            }
            let Ok(target) = self.document.node_name(*node) else {
                continue;
            };
            if target.eq_ignore_ascii_case("xml") {
                continue;
            }
            let data = self.document.content(*node).unwrap_or_default();
            out.push((target, data.trim().to_string()));
        }
        out
    }

    /// Parsed document state: declaration, DOCTYPE (Ruby's extractor ignores a
    /// DOCTYPE with an internal subset), prolog/epilog residue in source
    /// order and the root `xsi:schemaLocation` attribute.
    pub fn document_state(&self) -> XmlDocumentState {
        let declaration = self.document.declaration().map(|decl| XmlDeclarationState {
            version: decl.version.clone(),
            encoding: decl.encoding.clone(),
            standalone: decl.standalone.clone(),
        });
        let doctype = self
            .document
            .doctype()
            .filter(|doctype| !doctype.raw.contains('['))
            .map(|doctype| XmlDoctypeState {
                name: doctype.name.clone(),
                public_id: doctype.external_id.clone(),
                system_id: doctype.system_id.clone(),
            });
        let residue = |nodes: &[NodeId]| -> Vec<XmlResidue> {
            let mut out = Vec::new();
            for node in nodes {
                match self.document.node_kind(*node) {
                    Ok(NodeKind::Comment) => out.push(XmlResidue::Comment {
                        text: self.document.content(*node).unwrap_or_default(),
                    }),
                    Ok(NodeKind::ProcessingInstruction) => {
                        let target = self.document.node_name(*node).unwrap_or_default();
                        if target.eq_ignore_ascii_case("xml") {
                            continue;
                        }
                        out.push(XmlResidue::ProcessingInstruction {
                            target,
                            data: self.document.content(*node).unwrap_or_default(),
                        });
                    }
                    _ => (),
                }
            }
            out
        };
        let schema_location = self.rows.first().and_then(|row| {
            row.attributes
                .iter()
                .find(|attribute| {
                    attribute.name.local == "schemaLocation"
                        && attribute.name.namespace.as_deref() == Some(XSI)
                })
                .map(|attribute| XmlSchemaLocationState {
                    prefix: attribute.name.prefix.clone(),
                    namespace: attribute.name.namespace.as_deref().map(str::to_string),
                    value: attribute.value.clone(),
                })
        });
        XmlDocumentState {
            declaration,
            doctype,
            prolog: residue(self.document.prolog()),
            epilog: residue(self.document.epilog()),
            schema_location,
        }
    }

    pub fn root_local(&self) -> &str {
        &self.rows[0].name.local
    }

    /// Checks the root element against the model's name and namespace.
    pub fn check_root(&self, id: &str, root: Option<&str>, ns: &[&str]) -> ContractResult<()> {
        let Some(root) = root else {
            return Err(fail(
                ErrorReason::UnsupportedMapping,
                id,
                None,
                None,
                "",
                "model has no root element mapping",
            ));
        };
        let row = &self.rows[0];
        if row.name.local != root || !accepts(ns, ns_of(row)) {
            let expected = match ns.first() {
                Some(uri) if !uri.is_empty() => format!(" in {uri}"),
                _ => String::new(),
            };
            let found = match ns_of(row) {
                "" => String::new(),
                uri => format!(" in {uri}"),
            };
            return Err(fail(
                ErrorReason::InvalidDocument,
                id,
                None,
                None,
                "/",
                format!(
                    "expected root element {root}{expected}, found {}{found}",
                    row.name.local
                ),
            ));
        }
        Ok(())
    }

    /// The values a scalar element holds, as the source reads them. `None` is nil.
    ///
    /// An ordinary rule keeps the text of an element that holds one run of ordinary text or only CDATA; mixing
    /// the two, or ordinary text split by a comment or processing instruction, reads as nil. A `cdata: true`
    /// rule keeps CDATA groups only (adjacent sections are one group; anything else ends it). One element
    /// holding several groups yields the first one alone, but `shared` (the rule met several elements) yields
    /// every group. Empty groups are dropped; an empty list is no value.
    pub fn leaf_texts(&self, ord: usize, cdata_rule: bool, shared: bool) -> Option<Vec<String>> {
        let kids = &self.rows[ord].content;
        if cdata_rule {
            let mut groups = cdata_groups(kids);
            if !shared {
                groups.truncate(1);
            }
            groups.retain(|g| !g.is_empty());
            return Some(groups);
        }
        let (mut plain, mut cdata) = (String::new(), String::new());
        let (mut has_plain, mut has_cdata) = (false, false);
        let (mut runs, mut in_run) = (0usize, false);
        for kid in kids {
            match kid {
                ContentRow::Text(t) => {
                    has_plain = true;
                    plain.push_str(t);
                    runs += usize::from(!in_run);
                    in_run = true;
                }
                ContentRow::CData(t) => {
                    has_cdata = true;
                    cdata.push_str(t);
                }
                ContentRow::Comment(_) | ContentRow::ProcessingInstruction { .. } => in_run = false,
                _ => {}
            }
        }
        if (has_plain && has_cdata) || runs > 1 || cdata_groups(kids).len() > 1 {
            None
        } else if has_cdata {
            Some(vec![cdata])
        } else {
            Some(vec![plain])
        }
    }

    /// Direct Text and CDATA content of an element, concatenated.
    pub fn text_of(&self, ord: usize) -> String {
        let mut out = String::new();
        for kid in &self.rows[ord].content {
            if let ContentRow::Text(t) | ContentRow::CData(t) = kid {
                out.push_str(t);
            }
        }
        out
    }

    /// Ruby's `map_element` onto a `hash` attribute after `Type::Hash.cast`
    /// MappingHash text normalization: each child element's local name is a
    /// key, its text a string value (`<a>1</a>` -> `"1"`, `<c>  </c>` ->
    /// `"  "`), an empty child is `{}` (Ruby's empty MappingHash normalizes to
    /// an empty object) and an element-only child recurses.  Mixed character
    /// data beside child elements is dropped like Ruby's `normalize_hash`
    /// (the `elements` wrapper wins over the `text` key).  Attributes, repeated
    /// keys and a text-only hash root (Ruby stores a bare String, which a typed
    /// NeutralHash cannot hold and Ruby cannot serialize back) are the complex
    /// shape this reader refuses by name.
    pub fn element_hash_node(&self, ord: usize) -> HashNode {
        let row = &self.rows[ord];
        if !row.attributes.is_empty() {
            return HashNode::Complex;
        }
        let has_elements = row
            .content
            .iter()
            .any(|k| matches!(k, ContentRow::Element(_)));
        if !has_elements {
            let has_text = row
                .content
                .iter()
                .any(|k| matches!(k, ContentRow::Text(_) | ContentRow::CData(_)));
            return if has_text {
                HashNode::Complex
            } else {
                HashNode::Nested(Vec::new())
            };
        }
        match self.hash_children(row) {
            Ok(entries) => HashNode::Nested(entries),
            Err(()) => HashNode::Complex,
        }
    }

    fn hash_children(&self, row: &ElementRow) -> Result<Vec<(String, HashNode)>, ()> {
        if !row.attributes.is_empty() {
            return Err(());
        }
        let mut entries: Vec<(String, HashNode)> = Vec::new();
        for kid in &row.content {
            let ContentRow::Element(child) = kid else {
                // Ruby's normalize_hash returns the `elements` map when one is
                // present, so mixed text beside child elements is dropped.
                continue;
            };
            let crow = &self.rows[*child];
            if !crow.attributes.is_empty() {
                return Err(());
            }
            let key = crow.name.local.clone();
            if entries.iter().any(|(existing, _)| existing == &key) {
                return Err(());
            }
            let child_has_elements = crow
                .content
                .iter()
                .any(|k| matches!(k, ContentRow::Element(_)));
            let node = if child_has_elements {
                HashNode::Nested(self.hash_children(crow)?)
            } else {
                let has_text = crow
                    .content
                    .iter()
                    .any(|k| matches!(k, ContentRow::Text(_) | ContentRow::CData(_)));
                if has_text {
                    HashNode::Text(self.text_of(*child))
                } else {
                    HashNode::Nested(Vec::new())
                }
            };
            entries.push((key, node));
        }
        Ok(entries)
    }

    /// First attribute whose local name and namespace are accepted.
    pub fn attribute(&self, ord: usize, names: &[&str], ns: &[&str]) -> Option<&str> {
        self.rows[ord]
            .attributes
            .iter()
            .find(|a| {
                names.contains(&a.name.local.as_str())
                    && accepts(ns, a.name.namespace.as_deref().unwrap_or(""))
            })
            .map(|a| a.value.as_str())
    }
}

/// Reader rule tables are `const` in generated code.
pub struct AttrRule {
    pub to: &'static str,
    pub names: &'static [&'static str],
    /// Accepted namespaces; "" is no namespace.
    pub ns: &'static [&'static str],
}

pub struct ElemRule {
    pub to: &'static str,
    pub names: &'static [&'static str],
    pub ns: &'static [&'static str],
    pub collection: bool,
    /// An empty element reads as nil (every scalar type but strings).
    pub nullable: bool,
    /// The child is a scalar leaf (not a model).
    pub scalar: bool,
    /// The rule is `cdata: true`.
    pub cdata: bool,
    /// Ruby `raw: :element`: the rule matches by local name regardless of the
    /// source element's namespace prefix.
    pub any_ns: bool,
    /// Ruby's lenient unprefixed match for an unqualified rule: an unprefixed
    /// source child is accepted even when a default namespace puts it in the
    /// owning model's namespace URI.
    pub unprefixed_ns: &'static [&'static str],
    /// `when_attribute` discriminator pairs: the rule claims only occurrences
    /// whose sibling attribute carries every expected value.
    pub when: &'static [(&'static str, &'static str)],
    /// `unmatched: :raise`: an occurrence of the shared name that no rule
    /// claims is an `UnknownDiscriminator` error.
    pub raise: bool,
}

/// Ruby `map_all to: :member`: read the raw remainder of the element's
/// children not claimed by element rules (or the whole inner XML when no
/// element rules exist).
pub struct RawRule {
    pub to: &'static str,
    pub claimed: &'static [&'static str],
}

pub struct ContentRule {
    pub to: &'static str,
    pub collection: bool,
    /// The rule is `cdata: true`: only CDATA sections are its value (ordinary text is not).
    pub cdata: bool,
}

pub struct ModelSpec {
    pub id: &'static str,
    pub ordered: bool,
    pub mixed: bool,
    /// The model declares the ordered-content member, so tokens are captured.
    pub tokens: bool,
    pub attrs: &'static [AttrRule],
    pub elems: &'static [ElemRule],
    pub content: Option<ContentRule>,
    /// The model collects unclaimed attributes (`any_attribute`).
    pub any: bool,
    /// The model declares an XML sequence: the scan records every child
    /// element's local name in document order for positional validation.
    pub sequence: bool,
    /// The model declares a `map_all` raw remainder mapping.
    pub raw: Option<RawRule>,
}

fn rule_matches(rule: &ElemRule, row: &ElementRow) -> bool {
    rule.names.contains(&row.name.local.as_str())
        && (rule.any_ns
            || accepts(rule.ns, ns_of(row))
            || (row.name.prefix.is_none() && accepts(rule.unprefixed_ns, ns_of(row))))
}

pub struct ElemHit {
    pub rule: usize,
    pub ord: usize,
    /// Index among accepted items of the same rule.
    pub index: usize,
    pub loc: String,
}

pub struct Scan {
    /// One entry per `ModelSpec::attrs`.
    pub attrs: Vec<Option<String>>,
    /// Accepted element children in document order.
    pub elems: Vec<ElemHit>,
    /// Accepted children per `ModelSpec::elems` rule.
    pub counts: Vec<usize>,
    pub content_list: Vec<String>,
    pub content_text: String,
    pub content_unset: bool,
    pub tokens: Vec<ContentToken>,
    /// Unclaimed attributes as `(local name, value)` in document order; empty
    /// unless the model has an `any_attribute` rule.
    pub any: Vec<(String, String)>,
    /// Child element local names in document order; empty unless the model
    /// declares a sequence (`ModelSpec::sequence`).
    pub order: Vec<String>,
    /// The raw remainder inner XML for a `map_all` rule.
    pub raw: Option<String>,
}

/// CDATA groups of an element in document order: adjacent sections are one group (one source node); any other
/// kind of child ends it.
fn cdata_groups(kids: &[ContentRow]) -> Vec<String> {
    let mut groups: Vec<String> = Vec::new();
    let mut open = false;
    for kid in kids {
        match kid {
            ContentRow::CData(t) => {
                match groups.last_mut().filter(|_| open) {
                    Some(g) => g.push_str(t),
                    None => groups.push(t.clone()),
                }
                open = true;
            }
            _ => open = false,
        }
    }
    groups
}

/// Ruby `map_all_attributes`: every attribute no explicit attribute rule claims
/// (by local name; `schemaLocation` is excluded), keyed by local name with the
/// prefix stripped. A repeated local name keeps its first position and takes the
/// later value. `xmlns` declarations are not attributes.
fn unclaimed(row: &ElementRow, spec: &ModelSpec) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for a in &row.attributes {
        let local = a.name.local.as_str();
        if local == "schemaLocation" || spec.attrs.iter().any(|r| r.names.contains(&local)) {
            continue;
        }
        match out.iter_mut().find(|e| e.0 == local) {
            Some(e) => e.1 = a.value.clone(),
            None => out.push((local.into(), a.value.clone())),
        }
    }
    out
}

/// The attribute rules claimed by an element, in input order. A rule claims the
/// first attribute it accepts (as `Doc::attribute` reads it).
fn attribute_order(doc: &Doc, ord: usize, spec: &ModelSpec) -> Vec<usize> {
    let mut order = Vec::new();
    for a in &doc.rows[ord].attributes {
        let ns = a.name.namespace.as_deref().unwrap_or("");
        let Some(rule) = spec
            .attrs
            .iter()
            .position(|r| r.names.contains(&a.name.local.as_str()) && accepts(r.ns, ns))
        else {
            continue;
        };
        if !order.contains(&rule) {
            order.push(rule);
        }
    }
    order
}

/// The value of a child's source attribute matched by Ruby's
/// `find_attribute_value` index key (`prefix:local` when prefixed, else local).
fn when_attribute_value<'a>(doc: &'a Doc, ord: usize, name: &str) -> Option<&'a str> {
    doc.rows[ord]
        .attributes
        .iter()
        .find(|attribute| match attribute.name.prefix.as_deref() {
            Some(prefix) if !prefix.is_empty() => {
                format!("{prefix}:{}", attribute.name.local) == name
            }
            _ => attribute.name.local == name,
        })
        .map(|attribute| attribute.value.as_str())
}

/// Whether an element occurrence satisfies every `when_attribute` pair.
fn when_attribute_matches(doc: &Doc, ord: usize, when: &[(&str, &str)]) -> bool {
    when.iter()
        .all(|(name, expected)| when_attribute_value(doc, ord, name) == Some(*expected))
}

/// The unclaimed-element diagnostic Ruby raises as `UnknownDiscriminatorError`.
fn when_unmatched_detail(doc: &Doc, ord: usize, label: &str, tested: &[&str]) -> String {
    let values: Vec<String> = tested
        .iter()
        .filter_map(|name| {
            let value = when_attribute_value(doc, ord, name)?;
            Some(format!(
                "{name}=\"{}\"",
                value.replace('\\', "\\\\").replace('"', "\\\"")
            ))
        })
        .collect();
    format!(
        "Element <{label}> ({}) is claimed by no rule: it matches no when_attribute discriminator and no plain rule shares the name. Cover the value, add a plain rule, or opt out with unmatched: :drop",
        values.join(", ")
    )
}

/// One pass over an element row: attributes, accepted children, text and the
/// ordered-content token list. Typing is left to generated code.
pub fn scan(doc: &Doc, ord: usize, spec: &ModelSpec, loc: &str) -> ContractResult<Scan> {
    let row = &doc.rows[ord];
    let attrs = spec
        .attrs
        .iter()
        .map(|r| doc.attribute(ord, r.names, r.ns).map(String::from))
        .collect();
    let text_nodes = row
        .content
        .iter()
        .filter(|k| matches!(k, ContentRow::Text(_)))
        .count();
    let positional = spec.mixed || spec.ordered || spec.tokens;
    // Scalar content, as the source reads it: an ordinary rule keeps ordinary text pieces and drops CDATA; a
    // `cdata: true` rule keeps CDATA sections only. Shapes the source returns as an Array for a scalar attribute
    // (a mapped child beside ordinary content, or mixed ordinary text and CDATA under a cdata rule) cannot be
    // represented by a typed scalar and are refused by name.
    let mut scalar_content: Option<String> = None;
    let mut content_unset = false;
    if let Some(rule) = spec.content.as_ref().filter(|c| !c.collection) {
        if !positional {
            let mapped = row.content.iter().any(|kid| match kid {
                ContentRow::Element(child) => {
                    let crow = &doc.rows[*child];
                    spec.elems.iter().any(|r| rule_matches(r, crow))
                }
                _ => false,
            });
            let pieces: Vec<&str> = row
                .content
                .iter()
                .filter_map(|kid| match kid {
                    ContentRow::Text(t) if !rule.cdata => Some(t.as_str()),
                    ContentRow::CData(t) if rule.cdata => Some(t.as_str()),
                    _ => None,
                })
                .collect();
            // Adjacent CDATA sections are one source node; processing instructions are not counted.
            let (mut nodes, mut after_cdata) = (0usize, false);
            for kid in &row.content {
                match kid {
                    ContentRow::ProcessingInstruction { .. } => {}
                    ContentRow::CData(_) => {
                        nodes += usize::from(!after_cdata);
                        after_cdata = true;
                    }
                    _ => {
                        nodes += 1;
                        after_cdata = false;
                    }
                }
            }
            let held_as_list = if rule.cdata { nodes > 1 } else { mapped };
            let layout_only = !rule.cdata
                && pieces
                    .iter()
                    .all(|p| p.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r')));
            if held_as_list && (pieces.is_empty() || layout_only) {
                // The source holds an empty or layout-only list and writes nothing for it: no value.
                content_unset = true;
            } else if held_as_list {
                return Err(fail(
                    ErrorReason::InvalidDocument,
                    spec.id,
                    None,
                    None,
                    loc,
                    "scalar content with these sibling nodes reads as an array in the source",
                ));
            }
            scalar_content = Some(pieces.concat());
        }
    }
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let mut counts = vec![0usize; spec.elems.len()];
    // Further accepted children of a scalar rule: the source holds all of them as a list.
    let mut repeats: Vec<Vec<(usize, String)>> = vec![Vec::new(); spec.elems.len()];
    let mut out = Scan {
        attrs,
        elems: Vec::new(),
        counts: Vec::new(),
        content_list: Vec::new(),
        content_text: scalar_content.unwrap_or_else(|| doc.text_of(ord)),
        content_unset,
        tokens: Vec::new(),
        any: if spec.any {
            unclaimed(row, spec)
        } else {
            Vec::new()
        },
        order: Vec::new(),
        raw: match &spec.raw {
            Some(rule) => Some(doc.raw_scoped_inner(spec.id, ord, rule.claimed)?),
            None => None,
        },
    };
    let mut texts: Vec<String> = Vec::new();
    let mut text_index = 0u64;
    for kid in &row.content {
        match kid {
            ContentRow::Element(child) => {
                let crow = &doc.rows[*child];
                if spec.sequence {
                    out.order.push(crow.name.local.clone());
                }
                let n = seen.entry(crow.name.local.as_str()).or_insert(0);
                let child_loc = format!("{loc}/{}[{n}]", crow.name.local);
                *n += 1;
                let candidates: Vec<usize> = spec
                    .elems
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| rule_matches(r, crow))
                    .map(|(index, _)| index)
                    .collect();
                if candidates.is_empty() {
                    continue;
                }
                let partitioned = candidates
                    .iter()
                    .any(|&rule| !spec.elems[rule].when.is_empty());
                let claimed: Vec<usize> = if !partitioned {
                    vec![candidates[0]]
                } else {
                    let matched: Vec<usize> = candidates
                        .iter()
                        .copied()
                        .filter(|&rule| {
                            let r = &spec.elems[rule];
                            !r.when.is_empty() && when_attribute_matches(doc, *child, r.when)
                        })
                        .collect();
                    let plain = candidates
                        .iter()
                        .copied()
                        .any(|rule| spec.elems[rule].when.is_empty());
                    let raise_rule = candidates
                        .iter()
                        .copied()
                        .find(|&rule| spec.elems[rule].raise);
                    if let Some(raise_rule) = raise_rule {
                        if !plain && matched.is_empty() {
                            let mut tested: Vec<&str> = Vec::new();
                            for &rule in &candidates {
                                for (name, _) in spec.elems[rule].when {
                                    if !tested.contains(name) {
                                        tested.push(name);
                                    }
                                }
                            }
                            let label = spec.elems[raise_rule].names.first().copied().unwrap_or("");
                            return Err(fail(
                                ErrorReason::UnknownDiscriminator,
                                spec.id,
                                None,
                                Some(label),
                                "/input",
                                when_unmatched_detail(doc, *child, label, &tested),
                            ));
                        }
                    }
                    if matched.is_empty() {
                        candidates
                            .iter()
                            .copied()
                            .filter(|&rule| spec.elems[rule].when.is_empty())
                            .collect()
                    } else {
                        matched
                    }
                };
                for rule in claimed {
                    let r = &spec.elems[rule];
                    let taken = counts[rule];
                    if !r.collection && taken > 0 {
                        // Only the same element name repeats into a list; an alias after the first name is ignored.
                        let same_name = out
                            .elems
                            .iter()
                            .find(|h| h.rule == rule)
                            .is_some_and(|h| doc.rows[h.ord].name.local == crow.name.local);
                        if r.scalar && same_name {
                            repeats[rule].push((*child, child_loc.clone()));
                        }
                        continue;
                    }
                    if r.collection && r.nullable && doc.text_of(*child).trim().is_empty() {
                        continue;
                    }
                    counts[rule] += 1;
                    out.elems.push(ElemHit {
                        rule,
                        ord: *child,
                        index: taken,
                        loc: child_loc.clone(),
                    });
                    if spec.tokens {
                        out.tokens.push(ContentToken::Element {
                            attribute: r.to.into(),
                            index: taken as u64,
                        });
                    }
                }
            }
            ContentRow::Text(t) => {
                if !spec.mixed && spec.ordered && t.trim().is_empty() {
                    continue;
                }
                if spec.content.is_some() && positional {
                    texts.push(t.clone());
                }
                if positional {
                    let index = text_index;
                    text_index += 1;
                    let mapped = spec
                        .content
                        .as_ref()
                        .is_some_and(|c| c.collection || (text_nodes == 1 && index == 0));
                    if spec.tokens {
                        let source = match (&spec.content, mapped) {
                            (Some(c), true) => TextSource::Member {
                                attribute: c.to.into(),
                                index,
                            },
                            _ => TextSource::Literal { literal: t.clone() },
                        };
                        out.tokens.push(ContentToken::Text { source });
                    }
                }
            }
            ContentRow::CData(t) => {
                if spec.tokens {
                    out.tokens.push(ContentToken::Cdata {
                        source: TextSource::Literal { literal: t.clone() },
                    });
                }
            }
            ContentRow::Comment(t) => {
                if spec.tokens {
                    out.tokens
                        .push(ContentToken::Comment { literal: t.clone() });
                }
            }
            ContentRow::ProcessingInstruction { target, data } => {
                if spec.tokens {
                    out.tokens.push(ContentToken::ProcessingInstruction {
                        target: target.clone(),
                        data: data.clone(),
                    });
                }
            }
            // Reference nodes only appear under EntityMode::Keep; the
            // default parse expands entities into text.
            ContentRow::EntityReference(_) => {}
        }
    }
    if spec.tokens {
        let order = attribute_order(doc, ord, spec);
        if order.windows(2).any(|w| w[0] > w[1]) {
            let tokens = order.iter().map(|&rule| ContentToken::Attribute {
                attribute: spec.attrs[rule].to.into(),
                index: 0,
            });
            out.tokens.splice(0..0, tokens);
        }
    }
    for (rule, more) in repeats.iter().enumerate().filter(|(_, m)| !m.is_empty()) {
        let r = &spec.elems[rule];
        let first = out.elems.iter().find(|h| h.rule == rule).map(|h| h.ord);
        // An ordinary rule lists every element (nil included); a `cdata: true` rule lists CDATA groups only.
        let listed = !r.cdata
            || first
                .into_iter()
                .chain(more.iter().map(|m| m.0))
                .any(|o| doc.leaf_texts(o, true, true).is_some_and(|g| !g.is_empty()));
        if listed {
            return Err(fail(
                ErrorReason::InvalidDocument,
                spec.id,
                Some(r.to),
                r.names.first().copied(),
                &more[0].1,
                "a repeated element for a scalar attribute reads as a list in the source",
            ));
        }
    }
    out.counts = counts;
    out.content_list = if positional {
        texts
    } else if spec
        .content
        .as_ref()
        .is_some_and(|c| c.collection && c.cdata)
    {
        // Source reading of a collection `cdata: true` content: the CDATA groups; none and at most one other
        // node (processing instructions are not nodes) is one empty item, more is no item.
        let groups = cdata_groups(&row.content);
        let nodes = row
            .content
            .iter()
            .filter(|k| !matches!(k, ContentRow::ProcessingInstruction { .. }))
            .count();
        if !groups.is_empty() {
            groups
        } else if nodes <= 1 {
            vec![String::new()]
        } else {
            Vec::new()
        }
    } else {
        row.content
            .iter()
            .filter_map(|k| match k {
                ContentRow::Text(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    };
    Ok(out)
}

/// The XML lexical family of a scalar. Decoding and encoding go through a
/// transient `serde_json::Value`, so typed models stay static and exact
/// numbers keep their lexical digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Str,
    Symbol,
    Temporal,
    Clock,
    Bool,
    Int,
    Decimal,
    Float,
}

/// Decodes XML text into the member type through Ruby's type casts: an empty
/// element is the empty string for `Str` (and `Float.cast("") == 0.0` for
/// `Float`), while `Int`, `Decimal`, `Symbol` and `Temporal` cast nil; Ruby
/// `Boolean.cast("")` returns the original empty String, which a typed Rust
/// bool cannot hold and is refused with the boolean host-value clause.
pub fn decode<T: DeserializeOwned>(
    _doc: &Doc,
    _ord: usize,
    kind: Kind,
    text: &str,
    at: &Where<'_>,
) -> ContractResult<Option<T>> {
    if matches!(kind, Kind::Temporal | Kind::Clock) {
        // Ruby Date/DateTime/Time casts rescue ArgumentError and return nil;
        // an invalid or empty element is therefore absent, not an error.
        return Ok(serde_json::from_value::<T>(Value::String(text.into())).ok());
    }
    let value = match kind {
        Kind::Str => Value::String(text.into()),
        Kind::Bool => {
            if text.is_empty() {
                return Ok(None);
            }
            match crate::values::facets::ruby_boolean_value(&Value::String(text.into())) {
                Ok(flag) => Value::Bool(flag),
                Err(detail) => return Err(at.fail(ErrorReason::InvalidDocument, detail)),
            }
        }
        Kind::Int => match crate::values::facets::ruby_integer_cast_result(text) {
            Ok(Some(canonical)) => Value::String(canonical),
            Ok(None) => return Ok(None),
            Err(detail) => return Err(at.fail(ErrorReason::InvalidDocument, detail)),
        },
        Kind::Decimal => {
            match crate::values::facets::ruby_decimal_value(&Value::String(text.into())) {
                Some(spelling) => Value::String(spelling),
                None => return Ok(None),
            }
        }
        Kind::Float => {
            match crate::values::facets::ruby_float_wire_value(&Value::String(text.into())) {
                Some(wire) => Value::String(wire),
                None => {
                    return Err(at.fail(
                        ErrorReason::InvalidDocument,
                        "refused clause type.float.non-finite: XML float text has no finite portable wire form",
                    ))
                }
            }
        }
        Kind::Symbol => match crate::values::facets::ruby_symbol_name(text) {
            Some(name) => Value::String(name),
            None => return Ok(None),
        },
        Kind::Temporal | Kind::Clock => unreachable!("temporal kinds returned above"),
    };
    serde_json::from_value(value)
        .map(Some)
        .map_err(|e| at.fail(ErrorReason::InvalidDocument, e))
}

/// Decodes an unmodified lexical value with a caller-trusted target binding.
pub fn decode_bound<T, E: ToString>(
    text: &str,
    at: &Where<'_>,
    parse: impl FnOnce(&str) -> Result<Option<T>, E>,
) -> ContractResult<Option<T>> {
    parse(text).map_err(|error| at.fail(ErrorReason::InvalidDocument, error))
}

/// A discriminator selector: the attribute on the child element, if present.
pub fn discriminator(doc: &Doc, ord: usize, names: &[&str], ns: &[&str]) -> Option<String> {
    doc.attribute(ord, names, ns).map(String::from)
}

// ------------------------------------------------------------ union rows

/// Whether an element is "structured" for Ruby union member selection: it has
/// child elements or attributes (a text-only element resolves scalars).
pub fn union_structured(doc: &Doc, ord: usize) -> bool {
    let row = &doc.rows[ord];
    !row.attributes.is_empty()
        || row
            .content
            .iter()
            .any(|kid| matches!(kid, ContentRow::Element(_)))
}

/// Ruby `Type::Union.input_keys` for XML: child element local names plus
/// attribute local names.
pub fn union_keys(doc: &Doc, ord: usize) -> Vec<String> {
    let row = &doc.rows[ord];
    let mut keys: Vec<String> = row
        .content
        .iter()
        .filter_map(|kid| match kid {
            ContentRow::Element(child) => Some(doc.rows[*child].name.local.clone()),
            _ => None,
        })
        .collect();
    keys.extend(
        row.attributes
            .iter()
            .map(|attribute| attribute.name.local.clone()),
    );
    keys
}

/// Ruby `conform_model` key coverage: every input key maps to one of the
/// member's XML field names.
pub fn union_covers(keys: &[String], names: &[&str]) -> bool {
    !keys.is_empty() && keys.iter().all(|key| names.contains(&key.as_str()))
}

/// Ruby `widest_model_member` key count for one model member.
pub fn union_count(keys: &[String], names: &[&str]) -> u64 {
    keys.iter()
        .filter(|key| names.contains(&key.as_str()))
        .count() as u64
}

/// Ruby `Type::Union::INTEGER_LEXICAL` (`\A\s*[+-]?\d+\s*\z`) followed by
/// `Type::Integer.cast`: an unspaced `0[0-7]+` spelling casts as octal, and
/// every other integer spelling casts in base 10.
pub fn union_scalar_integer(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let (negative, rest) = if let Some(rest) = trimmed.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = trimmed.strip_prefix('+') {
        (false, rest)
    } else {
        (false, trimmed)
    };
    if rest.is_empty() || !rest.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if text.len() > 1
        && text.starts_with('0')
        && text.bytes().all(|byte| (b'0'..=b'7').contains(&byte))
    {
        return num_bigint::BigInt::parse_bytes(text.as_bytes(), 8).map(|v| v.to_string());
    }
    let decimal = format!("{}{rest}", if negative { "-" } else { "" });
    num_bigint::BigInt::parse_bytes(decimal.as_bytes(), 10).map(|v| v.to_string())
}

/// Ruby `Type::Union::FLOAT_LEXICAL` (`Float(string).finite?`).
pub fn union_scalar_float(text: &str) -> Option<f64> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

/// Ruby `Type::Union::BOOLEAN_LEXICAL`.
pub fn union_scalar_bool(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "true" | "t" | "yes" | "y" | "1" => Some(true),
        "false" | "f" | "no" | "n" | "0" => Some(false),
        _ => None,
    }
}

// ------------------------------------------------------- sequence order

/// A member of an XML `sequence` compositor in declared order.
pub struct SeqMember {
    pub name: &'static str,
    /// Ruby attribute name behind the member, used by choice bound messages
    /// (`flat_attributes.map(&:name)`).
    pub attribute: &'static str,
    /// Index into [`SequenceSpec::choices`], or [`NO_CHOICE`] for an ordinary
    /// sequential member.
    pub choice: usize,
    pub collection: bool,
    pub min: u64,
    pub max: Option<u64>,
    pub required: bool,
}

/// A `choice` compositor nested in a sequence or a model-level choice group
/// that applies to sequence members.
pub struct SeqChoice {
    pub min: u64,
    pub max: Option<u64>,
    /// Model-level choice bounds are deferred to generated model validation
    /// (Ruby codecs defer validation; the reader only consumes the choice's
    /// leading member runs so later sequence members keep their positions).
    pub deferred: bool,
}

/// One XML `sequence` block: members in declared order and the choice bounds
/// their members reference.
pub struct SequenceSpec {
    pub members: &'static [SeqMember],
    pub choices: &'static [SeqChoice],
}

/// Marks an ordinary sequence member (not part of a nested choice).
pub const NO_CHOICE: usize = usize::MAX;

fn sequence_error(expected: &str, found: &str) -> String {
    format!("Element `{found}` does not match the expected sequence order element `{expected}`")
}

fn choice_names(spec: &SequenceSpec, choice: usize) -> String {
    let names: Vec<&str> = spec
        .members
        .iter()
        .filter(|member| member.choice == choice)
        .map(|member| member.attribute)
        .collect();
    format!("{names:?}")
}

fn choice_bound_error(
    spec: &SequenceSpec,
    choice: usize,
    count: u64,
    at: &Where<'_>,
) -> Box<ContractError> {
    let bounds = &spec.choices[choice];
    let names = choice_names(spec, choice);
    let detail = if count < bounds.min {
        format!(
            "Attributes `{names}` count is less than the lower bound `{}`",
            bounds.min
        )
    } else {
        let max = bounds.max.unwrap_or(u64::MAX);
        format!("Attributes `{names}` count exceeds the upper bound `{max}`")
    };
    at.fail(ErrorReason::InvalidDocument, detail)
}

fn element_count_error(member: &SeqMember, count: u64, at: &Where<'_>) -> Box<ContractError> {
    let appearance = match member.max {
        Some(max) if max == member.min => member.min.to_string(),
        Some(max) => format!("between '{}' and '{max}'", member.min),
        None => format!("between '{}' and 'Infinity'", member.min),
    };
    let times = if count == 0 {
        "never appeared".to_owned()
    } else {
        let only = match member.max {
            Some(max) if count < max => " only",
            _ => "",
        };
        format!("appeared{only} {count} time(s)")
    };
    at.fail(
        ErrorReason::InvalidDocument,
        format!(
            "`{}` expected to appear {appearance} time(s), but {times}.",
            member.name
        ),
    )
}

/// Ruby `Choice#validate_sequence_content!`: consume the leading run of this
/// choice's member elements and check the choice's appearance bounds.
fn check_choice(
    order: &[&str],
    spec: &SequenceSpec,
    choice: usize,
    at: &Where<'_>,
) -> ContractResult<usize> {
    let mut consumed = 0usize;
    let mut count = 0u64;
    while consumed < order.len() {
        let name = order[consumed];
        let Some(member) = spec
            .members
            .iter()
            .find(|member| member.choice == choice && member.name == name)
        else {
            break;
        };
        let mut run = 1usize;
        while consumed + run < order.len() && order[consumed + run] == name {
            run += 1;
        }
        count += if member.collection {
            let max = member.max.unwrap_or(u64::MAX);
            if run as u64 >= member.min && run as u64 <= max {
                1
            } else if max == 0 {
                run as u64
            } else {
                (run as u64).div_ceil(max)
            }
        } else {
            run as u64
        };
        consumed += run;
    }
    let bounds = &spec.choices[choice];
    if !bounds.deferred {
        let max = bounds.max.unwrap_or(u64::MAX);
        if count < bounds.min || count > max {
            return Err(choice_bound_error(spec, choice, count, at));
        }
    }
    Ok(consumed)
}

/// Ruby `Sequence#validate_content!` positional check over the parsed child
/// element names: every declared member appears in declaration order, optional
/// and empty-bounded collections may be omitted, collections consume their
/// consecutive run, and sequence-nested choices consume their leading members.
/// Like Ruby, an omitted zero-minimum collection inserts its name into the
/// working order list so later members keep their positions.
pub fn check_sequence(
    order: &[String],
    specs: &[SequenceSpec],
    at: &Where<'_>,
) -> ContractResult<()> {
    if order.is_empty() {
        return Ok(());
    }
    let mut order: Vec<&str> = order.iter().map(String::as_str).collect();
    for spec in specs {
        let names: Vec<&str> = spec.members.iter().map(|member| member.name).collect();
        let mut index = order
            .iter()
            .position(|name| names.contains(name))
            .unwrap_or(0);
        let mut seen_choices = vec![false; spec.choices.len()];
        for member in spec.members {
            if member.choice != NO_CHOICE {
                let choice = member.choice;
                if seen_choices[choice] || order.get(index).copied() != Some(member.name) {
                    continue;
                }
                seen_choices[choice] = true;
                index += check_choice(&order[index..], spec, choice, at)?;
                continue;
            }
            if member.collection {
                if member.min == 0
                    && order.get(index).copied() != Some(member.name)
                    && !order.contains(&member.name)
                {
                    order.insert(index, member.name);
                    index += 1;
                    continue;
                }
                let count = order[index..]
                    .iter()
                    .take_while(|name| **name == member.name)
                    .count() as u64;
                let within_max = member.max.is_none_or(|max| count <= max);
                if count < member.min || !within_max {
                    return Err(element_count_error(member, count, at));
                }
                if count > 0 {
                    index += count as usize;
                    continue;
                }
                let found = order.get(index).copied().unwrap_or("");
                return Err(at.fail(
                    ErrorReason::InvalidDocument,
                    sequence_error(member.name, found),
                ));
            }
            if order.get(index).copied() == Some(member.name) {
                index += 1;
                continue;
            }
            if !member.required && !order.contains(&member.name) {
                continue;
            }
            let found = order.get(index).copied().unwrap_or("");
            return Err(at.fail(
                ErrorReason::InvalidDocument,
                sequence_error(member.name, found),
            ));
        }
    }
    Ok(())
}

/// A collection element that the source reads as nil beside other items: a typed list cannot hold it, and
/// dropping it would shift every later index.
pub fn nil_item(at: &Where<'_>) -> Box<ContractError> {
    at.fail(
        ErrorReason::InvalidDocument,
        "an element the source reads as nil among several collection items cannot be held by a typed list",
    )
}

pub fn unknown_discriminator(at: &Where<'_>, tag: &str) -> Box<ContractError> {
    at.fail(
        ErrorReason::UnknownDiscriminator,
        format!("unknown discriminator value {tag:?}"),
    )
}

/// Moves a value between two static types through its serde form (a discriminator
/// case and its declared base share one wire shape; the token list is shared
/// between the contract and the model-local `ContentToken`).
pub fn retype<A: Serialize, B: DeserializeOwned>(a: &A, at: &Where<'_>) -> ContractResult<B> {
    serde_json::to_value(a)
        .and_then(serde_json::from_value)
        .map_err(|e| at.fail(ErrorReason::InvalidDocument, e))
}

/// The discriminator tag of a typed value, read from its serde form.
pub fn tag_of<A: Serialize>(a: &A, attribute: &str) -> Option<String> {
    serde_json::to_value(a)
        .ok()?
        .get(attribute)?
        .as_str()
        .map(String::from)
}

// ------------------------------------------------------------------ writing

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    Omit,
    /// Write `xsi:nil="true"`.
    AsNil,
    /// Write an empty element; nil XML attributes remain omitted.
    AsEmpty,
    /// Write an empty value, including a nil XML attribute.
    AsBlank,
}

pub struct NsOut {
    pub uri: &'static str,
    pub prefix: Option<&'static str>,
}

pub struct WAttr {
    pub to: &'static str,
    pub name: &'static str,
    pub ns: Option<NsOut>,
    pub nil: Policy,
    pub empty: Policy,
}

pub struct WElem {
    pub to: &'static str,
    pub name: &'static str,
    pub ns: Option<NsOut>,
    pub collection: bool,
    pub cdata: bool,
    pub raw: Option<XmlRawMode>,
    pub nil: Policy,
    pub empty: Policy,
    /// `when_attribute` discriminator pairs re-emitted on each element this
    /// rule writes unless the element already carries the attribute.
    pub when: &'static [(&'static str, &'static str)],
}

pub struct WContent {
    pub to: &'static str,
    pub collection: bool,
    pub cdata: bool,
}

pub struct WSpec {
    pub id: &'static str,
    /// The model carries ordered-content tokens.
    pub ordered: bool,
    /// A reason the writer refuses this mapping by name (`unsupported_mapping`).
    pub refusal: Option<&'static str>,
    /// The model's mapping namespace (for raw fragment in-scope prefixes).
    pub namespace: Option<NsOut>,
    pub attrs: &'static [WAttr],
    pub elems: &'static [WElem],
    pub content: Option<WContent>,
}

pub enum Item {
    Text(String),
    Child(ElementSpec),
    /// `raw: :element`: a complete XML fragment injected into the parent.
    RawElement(String),
    /// `raw: :content`: inner XML injected inside the rule's element wrapper.
    RawContent(String),
}

/// Typed values already encoded by generated code, parallel to the `WSpec`.
#[derive(Default)]
pub struct Values {
    /// Per attribute rule: encoded text, None for nil/absent.
    pub attrs: Vec<Option<String>>,
    /// Per element rule: items, None for nil/absent.
    pub elems: Vec<Option<Vec<Item>>>,
    pub content: Vec<String>,
    pub tokens: Option<Vec<ContentToken>>,
    /// `any_attribute` entries: one unprefixed, un-namespaced attribute each.
    pub any: Vec<(String, String)>,
    /// Declared rule position of each element rule (models with write hooks only; empty = rule order).
    pub elem_pos: Vec<usize>,
    /// Declared rule position of the content rule (models with write hooks only).
    pub content_pos: Option<usize>,
    /// Output of handwritten WRITE hooks by declared rule position: attributes and namespace declarations go
    /// into the start tag, content is placed in rule order among the ordinary output.
    pub hooks: Vec<(usize, ElementSpec)>,
    /// `map_all` raw remainder written as the element's tail content.
    pub raw_all: Option<String>,
}

fn named(name: &str, ns: Option<&NsOut>) -> QName {
    match ns {
        Some(ns) => QName {
            prefix: ns.prefix.map(String::from),
            local: name.into(),
            namespace: Some(ns.uri.into()),
        },
        None => QName::local(name),
    }
}

fn nil_mark(el: &mut ElementSpec) {
    el.attributes
        .push(Attribute::new(QName::ns(Some("xsi"), "nil", XSI), "true"));
}

fn text_node(text: &str, cdata: bool) -> ContentSpec {
    if cdata {
        ContentSpec::CData(text.into())
    } else {
        ContentSpec::Text(text.into())
    }
}

fn leaf(rule: &WElem, text: &str) -> ElementSpec {
    let mut el = ElementSpec::new(named(rule.name, rule.ns.as_ref()));
    if !text.is_empty() {
        el.content.push(text_node(text, rule.cdata));
    }
    el
}

/// Ruby `map_element` onto a `hash` attribute: one child element per hash
/// key whose text is the value's Ruby `to_s`. The caller supplies the pairs
/// in hash order; an empty hash yields an empty element (omitted by the
/// caller when the rule's empty policy is omit).
pub fn hash_element(rule: &WElem, pairs: &[(String, String)]) -> ElementSpec {
    let mut el = ElementSpec::new(named(rule.name, rule.ns.as_ref()));
    apply_when_attribute(&mut el, rule);
    for (key, text) in pairs {
        let mut child = ElementSpec::new(QName::local(key.as_str()));
        if !text.is_empty() {
            child.content.push(text_node(text, rule.cdata));
        }
        el.content.push(ContentSpec::Element(child));
    }
    el
}

/// Re-emit a rule's `when_attribute` pairs on an element unless the element's
/// own mapping already wrote the attribute (Ruby `apply_when_attribute`).
fn apply_when_attribute(element: &mut ElementSpec, rule: &WElem) {
    for (name, expected) in rule.when {
        if element
            .attributes
            .iter()
            .any(|attribute| match attribute.name.prefix.as_deref() {
                Some(prefix) if !prefix.is_empty() => {
                    format!("{prefix}:{}", attribute.name.local) == *name
                }
                _ => attribute.name.local == *name,
            })
        {
            continue;
        }
        element
            .attributes
            .push(Attribute::new(QName::local(name), expected));
    }
}

/// Failure modes of raw fragment parsing (Ruby `add_xml_fragment`).
pub enum RawFragmentError {
    /// A prefix the pinned moxml-rs engine will not accept without a binding.
    UnboundPrefix(String),
    /// Malformed markup: Ruby falls back to escaping it as text.
    Malformed(String),
}

fn escape_wrapper_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

fn push_context(out: &mut Vec<(Option<String>, String)>, prefix: Option<&str>, uri: &str) {
    let prefix = prefix.map(String::from);
    if let Some(entry) = out.iter_mut().find(|(existing, _)| *existing == prefix) {
        entry.1 = uri.to_string();
    } else {
        out.push((prefix, uri.to_string()));
    }
}

/// Namespace declarations in scope at an element, for parsing a raw fragment
/// inside it (Ruby `fragment_document` declares the target's in-scope prefixes
/// on the wrapper so fragments relying on ancestor declarations parse).
fn element_context(el: &ElementSpec, spec: &WSpec) -> Vec<(Option<String>, String)> {
    let mut out = Vec::new();
    if let Some(namespace) = &spec.namespace {
        push_context(&mut out, namespace.prefix, namespace.uri);
    }
    if let Some(uri) = el.name.namespace.as_deref() {
        push_context(&mut out, el.name.prefix.as_deref(), uri);
    }
    out
}

/// Parses raw markup through moxml into content specs (compact, never
/// escaping valid markup). The wrapper only supplies a root and namespace
/// declarations; its own tag is discarded.
pub fn parse_raw_fragment(
    markup: &str,
    context: &[(Option<String>, String)],
) -> Result<Vec<ContentSpec>, RawFragmentError> {
    let mut wrapper = String::from("<lml-fragment");
    for (prefix, uri) in context {
        match prefix.as_deref() {
            Some(prefix)
                if prefix.eq_ignore_ascii_case("xml") || prefix.eq_ignore_ascii_case("xmlns") =>
            {
                continue
            }
            Some(prefix) => {
                wrapper.push_str(&format!(" xmlns:{prefix}=\"{}\"", escape_wrapper_attr(uri)))
            }
            None => {
                if uri.is_empty() {
                    continue;
                }
                wrapper.push_str(&format!(" xmlns=\"{}\"", escape_wrapper_attr(uri)));
            }
        }
    }
    wrapper.push('>');
    wrapper.push_str(markup);
    wrapper.push_str("</lml-fragment>");
    let doc = match Document::parse(wrapper.as_bytes()) {
        Ok(doc) => doc,
        Err(moxml::document::Error::UnboundPrefix(prefix)) => {
            return Err(RawFragmentError::UnboundPrefix(prefix))
        }
        Err(error) => return Err(RawFragmentError::Malformed(error.to_string())),
    };
    let rows = doc.element_rows();
    let Some(root) = rows.first() else {
        return Ok(Vec::new());
    };
    Ok(fragment_content(&rows, &root.content))
}

fn raw_fragment_content(
    spec: &WSpec,
    rule: &WElem,
    markup: &str,
    context: &[(Option<String>, String)],
) -> ContractResult<Vec<ContentSpec>> {
    match parse_raw_fragment(markup, context) {
        Ok(content) => Ok(content),
        Err(RawFragmentError::UnboundPrefix(prefix)) => Err(fail(
            ErrorReason::NotSerializable,
            spec.id,
            Some(rule.to),
            None,
            "/output",
            crate::capability::clause_detail(
                &crate::capability::XML_RAW_UNBOUND_PREFIX,
                format!(
                    "raw fragment uses namespace prefix {prefix:?} that is not declared in the fragment or an enclosing model namespace"
                ),
            ),
        )),
        Err(RawFragmentError::Malformed(_)) => Ok(vec![ContentSpec::Text(markup.to_string())]),
    }
}

fn append_raw_all(
    spec: &WSpec,
    el: &mut ElementSpec,
    raw_all: Option<String>,
) -> ContractResult<()> {
    let Some(markup) = raw_all else {
        return Ok(());
    };
    if markup.is_empty() {
        return Ok(());
    }
    let context = element_context(el, spec);
    let content = match parse_raw_fragment(&markup, &context) {
        Ok(content) => content,
        Err(RawFragmentError::UnboundPrefix(prefix)) => {
            return Err(fail(
                ErrorReason::NotSerializable,
                spec.id,
                None,
                None,
                "/output",
                crate::capability::clause_detail(
                    &crate::capability::XML_RAW_UNBOUND_PREFIX,
                    format!(
                        "raw mapping content uses namespace prefix {prefix:?} that is not declared in the fragment or an enclosing model namespace"
                    ),
                ),
            ))
        }
        Err(RawFragmentError::Malformed(_)) => vec![ContentSpec::Text(markup)],
    };
    el.content.extend(content);
    Ok(())
}

fn write_elem(spec: &WSpec, el: &mut ElementSpec, rule: &WElem, item: Item) -> ContractResult<()> {
    match item {
        Item::Child(mut child) => {
            apply_when_attribute(&mut child, rule);
            el.content.push(ContentSpec::Element(child));
        }
        Item::Text(text) => {
            if text.is_empty() && rule.empty == Policy::Omit {
                return Ok(());
            }
            let mut leaf = leaf(rule, &text);
            if text.is_empty() && rule.empty == Policy::AsNil {
                nil_mark(&mut leaf);
            }
            apply_when_attribute(&mut leaf, rule);
            el.content.push(ContentSpec::Element(leaf));
        }
        Item::RawElement(markup) => {
            if markup.is_empty() && rule.empty == Policy::Omit {
                return Ok(());
            }
            let context = element_context(el, spec);
            el.content
                .extend(raw_fragment_content(spec, rule, &markup, &context)?);
        }
        Item::RawContent(markup) => {
            if markup.is_empty() && rule.empty == Policy::Omit {
                return Ok(());
            }
            let mut wrapper = ElementSpec::new(named(rule.name, rule.ns.as_ref()));
            apply_when_attribute(&mut wrapper, rule);
            let mut context = element_context(el, spec);
            if let Some(namespace) = &rule.ns {
                push_context(&mut context, namespace.prefix, namespace.uri);
            }
            wrapper
                .content
                .extend(raw_fragment_content(spec, rule, &markup, &context)?);
            el.content.push(ContentSpec::Element(wrapper));
        }
    }
    Ok(())
}

fn write_nil(el: &mut ElementSpec, rule: &WElem, policy: Policy) {
    if policy == Policy::Omit {
        return;
    }
    let mut leaf = leaf(rule, "");
    if policy == Policy::AsNil {
        nil_mark(&mut leaf);
    }
    apply_when_attribute(&mut leaf, rule);
    el.content.push(ContentSpec::Element(leaf));
}

/// Attribute rule indexes in write order: those named by `attribute` tokens, in
/// token order, then the rest in declaration order.
fn attribute_write_order(spec: &WSpec, tokens: &[ContentToken]) -> ContractResult<Vec<usize>> {
    let mut order = Vec::new();
    for (position, token) in tokens.iter().enumerate() {
        let ContentToken::Attribute { attribute, index } = token else {
            continue;
        };
        match spec.attrs.iter().position(|r| r.to == attribute) {
            Some(rule) if *index == 0 && !order.contains(&rule) => order.push(rule),
            _ => {
                return Err(fail(
                    ErrorReason::InvalidOrderedContent,
                    spec.id,
                    Some(attribute),
                    None,
                    &format!("/__lml_content/{position}"),
                    "attribute token names an unmapped, repeated or indexed member",
                ))
            }
        }
    }
    let rest: Vec<usize> = (0..spec.attrs.len())
        .filter(|i| !order.contains(i))
        .collect();
    order.extend(rest);
    Ok(order)
}

/// Builds one element from encoded values: attributes first, then either the
/// ordered-content tokens (never regrouped) or the element rules in mapping
/// order. A mapped value that the token list omits is an error, never dropped.
pub fn assemble(
    spec: &WSpec,
    name: &str,
    ns: Option<&NsOut>,
    mut values: Values,
) -> ContractResult<ElementSpec> {
    let raw_all = values.raw_all.take();
    let refuse = |reason, detail: &str| fail(reason, spec.id, None, None, "", detail);
    if let Some(reason) = spec.refusal {
        return Err(refuse(
            ErrorReason::UnsupportedMapping,
            &format!("unsupported XML writer mapping: {reason}"),
        ));
    }
    let mut el = ElementSpec::new(named(name, ns));
    let order = match (spec.ordered, &values.tokens) {
        (true, Some(tokens)) => attribute_write_order(spec, tokens)?,
        _ => (0..spec.attrs.len()).collect(),
    };
    for i in order {
        let (rule, Some(raw)) = (&spec.attrs[i], values.attrs.get(i)) else {
            continue;
        };
        let qn = named(rule.name, rule.ns.as_ref());
        match raw {
            None => {
                if rule.nil == Policy::AsBlank {
                    el.attributes.push(Attribute::new(qn, ""));
                }
            }
            Some(text) => {
                if text.is_empty() && rule.empty == Policy::Omit {
                    continue;
                }
                el.attributes.push(Attribute::new(qn, text));
            }
        }
    }
    for (name, value) in &values.any {
        el.attributes
            .push(Attribute::new(QName::local(name.as_str()), value.as_str()));
    }
    for (_, hook) in &values.hooks {
        el.attributes.extend(hook.attributes.iter().cloned());
        el.namespaces.extend(hook.namespaces.iter().cloned());
    }
    if spec.ordered && values.tokens.is_some() && !values.hooks.is_empty() {
        return Err(refuse(
            ErrorReason::ImperativeElementOrder,
            "a callback cannot drive an ordered or mixed mapping",
        ));
    }
    let content_cdata = spec.content.as_ref().is_some_and(|c| c.cdata);
    if let (true, Some(tokens)) = (spec.ordered, &values.tokens) {
        let mut elems: Vec<Option<Vec<Option<Item>>>> = values
            .elems
            .into_iter()
            .map(|list| list.map(|l| l.into_iter().map(Some).collect()))
            .collect();
        let mut used_content = vec![false; values.content.len()];
        for (position, token) in tokens.iter().enumerate() {
            let bad = |detail: &str| {
                fail(
                    ErrorReason::InvalidOrderedContent,
                    spec.id,
                    None,
                    None,
                    &format!("/__lml_content/{position}"),
                    detail,
                )
            };
            match token {
                ContentToken::Attribute { .. } => {}
                ContentToken::Comment { literal } => {
                    el.content.push(ContentSpec::Comment(literal.clone()))
                }
                ContentToken::ProcessingInstruction { target, data } => {
                    el.content.push(ContentSpec::ProcessingInstruction {
                        target: target.clone(),
                        data: data.clone(),
                    })
                }
                ContentToken::Text {
                    source: TextSource::Literal { literal },
                } => el.content.push(ContentSpec::Text(literal.clone())),
                ContentToken::Cdata {
                    source: TextSource::Literal { literal },
                } => el.content.push(ContentSpec::CData(literal.clone())),
                ContentToken::Text {
                    source: TextSource::Member { index, .. },
                }
                | ContentToken::Cdata {
                    source: TextSource::Member { index, .. },
                } => {
                    let slot = usize::try_from(*index)
                        .ok()
                        .and_then(|i| used_content.get_mut(i).map(|u| (i, u)))
                        .filter(|(_, used)| !**used)
                        .ok_or_else(|| bad("text token references no remaining content"))?;
                    *slot.1 = true;
                    let cdata = content_cdata || matches!(token, ContentToken::Cdata { .. });
                    el.content.push(text_node(&values.content[slot.0], cdata));
                }
                ContentToken::Element { attribute, index } => {
                    let rule = spec
                        .elems
                        .iter()
                        .position(|r| r.to == attribute)
                        .ok_or_else(|| bad("element token names an unmapped member"))?;
                    let item = usize::try_from(*index)
                        .ok()
                        .and_then(|i| elems[rule].as_mut()?.get_mut(i)?.take())
                        .ok_or_else(|| bad("element token references no remaining value"))?;
                    write_elem(spec, &mut el, &spec.elems[rule], item)?;
                }
            }
        }
        let dropped = elems.iter().flatten().flatten().any(Option::is_some)
            || used_content.iter().any(|u| !u);
        if dropped {
            return Err(fail(
                ErrorReason::InvalidOrderedContent,
                spec.id,
                None,
                None,
                &format!("/__lml_content/{}", tokens.len()),
                "a mapped value is not referenced by the token list",
            ));
        }
        append_raw_all(spec, &mut el, raw_all)?;
        return Ok(el);
    }
    // Rule order: element rules, the content rule and handwritten hook output are merged by declared
    // position (without write hooks the positions are the legacy ones: elements, then content).
    let mut parts: Vec<(usize, Vec<ContentSpec>)> = Vec::new();
    for (index, (rule, list)) in spec.elems.iter().zip(values.elems).enumerate() {
        let mut group = ElementSpec::new(QName::local("lml-group"));
        match list {
            None => write_nil(&mut group, rule, rule.nil),
            Some(items) if rule.collection && items.is_empty() => {
                write_nil(&mut group, rule, rule.empty)
            }
            Some(items) => {
                for item in items {
                    write_elem(spec, &mut group, rule, item)?;
                }
            }
        }
        parts.push((
            values.elem_pos.get(index).copied().unwrap_or(index),
            std::mem::take(&mut group.content),
        ));
    }
    // An empty content value writes nothing (source: `<r/>`), also for a cdata rule (no empty section).
    let texts: Vec<ContentSpec> = values
        .content
        .iter()
        .filter(|text| !text.is_empty())
        .map(|text| text_node(text, content_cdata))
        .collect();
    parts.push((values.content_pos.unwrap_or(usize::MAX / 2), texts));
    parts.extend(
        values
            .hooks
            .into_iter()
            .map(|(pos, mut hook)| (pos, std::mem::take(&mut hook.content))),
    );
    parts.sort_by_key(|(pos, _)| *pos);
    for (_, content) in parts {
        el.content.extend(content);
    }
    append_raw_all(spec, &mut el, raw_all)?;
    Ok(el)
}

/// Encodes one typed member with a caller-trusted target binding.
pub fn encode_bound<T, E: ToString>(
    value: &T,
    id: &str,
    member: &str,
    format: impl FnOnce(&T) -> Result<String, E>,
) -> ContractResult<String> {
    format(value).map_err(|error| {
        fail(
            ErrorReason::NotSerializable,
            id,
            Some(member),
            None,
            "/output",
            error.to_string(),
        )
    })
}

/// Encodes one typed member to XML text.
pub fn encode<T: Serialize>(x: &T, kind: Kind, id: &str, member: &str) -> ContractResult<String> {
    let bad = |detail: &str| {
        fail(
            ErrorReason::NotSerializable,
            id,
            Some(member),
            None,
            "/output",
            detail,
        )
    };
    let value = serde_json::to_value(x).map_err(|e| bad(&e.to_string()))?;
    match (kind, value) {
        (Kind::Temporal, Value::String(s)) => Ok(s
            .strip_suffix("+00:00")
            .map_or_else(|| s.clone(), |prefix| format!("{prefix}Z"))),
        (Kind::Clock | Kind::Str, Value::String(s)) => Ok(s),
        (Kind::Symbol, Value::String(s)) => Ok(format!(":{s}:")),
        (Kind::Decimal, Value::String(s)) => crate::values::facets::ruby_bigdecimal_to_s(&s)
            .ok_or_else(|| bad("invalid decimal value")),
        (Kind::Float, Value::String(s)) => {
            let parsed: f64 = s
                .parse()
                .ok()
                .filter(|value: &f64| value.is_finite())
                .ok_or_else(|| bad("invalid float value"))?;
            Ok(crate::values::facets::ruby_float_to_s(parsed))
        }
        (Kind::Int, Value::String(s)) => {
            Ok(crate::values::facets::canonical_integer_text(&s).unwrap_or(s))
        }
        (_, Value::String(s)) => Ok(s),
        (_, Value::Bool(b)) => Ok(b.to_string()),
        (_, Value::Number(n)) => Ok(n.to_string()),
        _ => Err(bad("value has no XML text form")),
    }
}

/// Ruby `to_xml(declaration: ...)` selector. `Preserve` keeps a parsed
/// declaration; a freshly built model has none, so it emits none.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum XmlDeclarationOption {
    #[default]
    Preserve,
    True,
    False,
    Version(String),
}

impl Serialize for XmlDeclarationOption {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::True => serializer.serialize_bool(true),
            Self::False => serializer.serialize_bool(false),
            Self::Preserve => serializer.serialize_str("preserve"),
            Self::Version(version) => serializer.serialize_str(version),
        }
    }
}

impl<'de> serde::Deserialize<'de> for XmlDeclarationOption {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Bool(bool),
            Text(String),
        }
        Ok(match Wire::deserialize(deserializer)? {
            Wire::Bool(true) => Self::True,
            Wire::Bool(false) => Self::False,
            Wire::Text(text) if text == "preserve" => Self::Preserve,
            Wire::Text(version) => Self::Version(version),
        })
    }
}

/// Ruby `to_xml(standalone: ...)` value.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum XmlStandaloneOption {
    #[default]
    Preserve,
    Yes,
    No,
    Text(String),
}

impl Serialize for XmlStandaloneOption {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Yes => serializer.serialize_bool(true),
            Self::No => serializer.serialize_bool(false),
            Self::Preserve => serializer.serialize_str("preserve"),
            Self::Text(text) => serializer.serialize_str(text),
        }
    }
}

impl<'de> serde::Deserialize<'de> for XmlStandaloneOption {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Bool(bool),
            Text(String),
        }
        Ok(match Wire::deserialize(deserializer)? {
            Wire::Bool(true) => Self::Yes,
            Wire::Bool(false) => Self::No,
            Wire::Text(text) if text == "preserve" => Self::Preserve,
            Wire::Text(text) => Self::Text(text),
        })
    }
}

/// Ruby `to_xml(doctype: { name:, public_id:, system_id: })`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct XmlDoctypeOptions {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_id: Option<String>,
}

/// Ruby `to_xml(prefix: ...)` selector. Only `true` (the portable wire's
/// explicit prefix mode) is accepted; the default-namespace and custom-prefix
/// override heuristics refuse with clause `xml.prefix-override`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XmlPrefixOption {
    True,
    False,
    Default,
    Text(String),
}

impl Serialize for XmlPrefixOption {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::True => serializer.serialize_bool(true),
            Self::False => serializer.serialize_bool(false),
            Self::Default => serializer.serialize_str("default"),
            Self::Text(text) => serializer.serialize_str(text),
        }
    }
}

impl<'de> Deserialize<'de> for XmlPrefixOption {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Bool(bool),
            Text(String),
        }
        Ok(match Wire::deserialize(deserializer)? {
            Wire::Bool(true) => Self::True,
            Wire::Bool(false) => Self::False,
            Wire::Text(text) if text == "default" => Self::Default,
            Wire::Text(text) => Self::Text(text),
        })
    }
}

/// Ruby XML document serialization options (`to_xml` keyword arguments).
/// `document` carries parsed document state (declaration, DOCTYPE, prolog and
/// epilog residue, root schemaLocation) so a parsed model can round-trip the
/// state it was read from unless an option overrides it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct XmlSerializeOptions {
    pub declaration: Option<XmlDeclarationOption>,
    pub encoding: Option<String>,
    pub standalone: Option<XmlStandaloneOption>,
    pub doctype: Option<XmlDoctypeOptions>,
    pub omit_doctype: bool,
    /// `None` keeps the Ruby default of two spaces; `Some(0)` writes compact
    /// content with no inserted newlines.
    pub indent: Option<usize>,
    /// Default `"\n"`; `"\r\n"` applies CRLF across the whole document.
    pub line_ending: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document: Option<XmlDocumentState>,
    /// Ruby `prefix:` option; only `true` is ported (refusal clause
    /// `xml.prefix-override` for other values).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefix: Option<XmlPrefixOption>,
    /// Ruby `use_prefix:` alias; `Some(false)` refuses with
    /// `xml.prefix-override`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_prefix: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedDeclaration {
    version: String,
    encoding: Option<String>,
    standalone: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedDoctype {
    name: String,
    public_id: Option<String>,
    system_id: Option<String>,
}

impl XmlSerializeOptions {
    /// Attaches parsed document state to these options.
    pub fn with_document(mut self, document: XmlDocumentState) -> Self {
        self.document = Some(document);
        self
    }

    fn indent_level(&self) -> Option<usize> {
        match self.indent {
            Some(0) => None,
            Some(level) => Some(level),
            None => Some(2),
        }
    }

    fn line_ending_text(&self) -> &str {
        self.line_ending.as_deref().unwrap_or("\n")
    }

    /// Ruby's declaration selection, including parsed state:
    ///
    /// - `declaration: true` forces version `1.0` while keeping a parsed
    ///   encoding/standalone; a parsed version is kept by `:preserve`/default
    ///   and by a String version option.
    /// - `declaration: false` omits the declaration unless `encoding:` forces
    ///   one (`version 1.0`, the given encoding, no standalone).
    /// - a parsed declaration is preserved by default; a fresh model emits
    ///   none unless requested.
    fn resolve_declaration(
        &self,
        parsed: Option<&XmlDeclarationState>,
    ) -> Option<ResolvedDeclaration> {
        let parsed_path = match &self.declaration {
            Some(XmlDeclarationOption::False) => false,
            Some(XmlDeclarationOption::True | XmlDeclarationOption::Version(_)) => true,
            Some(XmlDeclarationOption::Preserve) | None => parsed.is_some(),
        };
        let forced = !parsed_path && self.encoding.is_some();
        if !parsed_path && !forced {
            return None;
        }
        if forced {
            return Some(ResolvedDeclaration {
                version: "1.0".to_owned(),
                encoding: self.encoding.clone(),
                standalone: None,
            });
        }
        let version = match &self.declaration {
            Some(XmlDeclarationOption::Version(version)) => version.clone(),
            Some(XmlDeclarationOption::True) => "1.0".to_owned(),
            _ => parsed
                .map(|declaration| declaration.version.clone())
                .unwrap_or_else(|| "1.0".to_owned()),
        };
        let encoding = match &self.encoding {
            Some(encoding) => Some(encoding.clone()),
            None => match parsed {
                Some(declaration) => declaration.encoding.clone(),
                None => Some("UTF-8".to_owned()),
            },
        };
        let standalone = match &self.standalone {
            Some(XmlStandaloneOption::Yes) => Some("yes".to_owned()),
            Some(XmlStandaloneOption::No) => Some("no".to_owned()),
            Some(XmlStandaloneOption::Text(text)) => Some(text.clone()),
            Some(XmlStandaloneOption::Preserve) | None => {
                parsed.and_then(|declaration| declaration.standalone.clone())
            }
        };
        Some(ResolvedDeclaration {
            version,
            encoding,
            standalone,
        })
    }

    /// Ruby's DOCTYPE selection: `omit_doctype` wins; a parsed DOCTYPE is
    /// preserved (Ruby's instance state overrides the `doctype:` option);
    /// otherwise the explicit option is emitted.
    fn resolve_doctype(&self, parsed: Option<&XmlDoctypeState>) -> Option<ResolvedDoctype> {
        if self.omit_doctype {
            return None;
        }
        if let Some(doctype) = parsed {
            return Some(ResolvedDoctype {
                name: doctype.name.clone(),
                public_id: doctype.public_id.clone(),
                system_id: doctype.system_id.clone(),
            });
        }
        self.doctype.as_ref().map(|doctype| ResolvedDoctype {
            name: doctype.name.clone(),
            public_id: doctype.public_id.clone(),
            system_id: doctype.system_id.clone(),
        })
    }
}

/// Ruby `XmlProcessingInstruction.parse_pseudo_attributes`: split on
/// `=['"]([^'"]*)['"]` and pair the chunks as `key.strip => value`; a repeated
/// key keeps its first position and takes the later value.
pub fn parse_pseudo_attributes(content: &str) -> Vec<(String, String)> {
    fn find_delimiter(input: &str) -> Option<(usize, usize, String)> {
        let bytes = input.as_bytes();
        let mut index = 0usize;
        while index + 1 < bytes.len() {
            if bytes[index] == b'=' && matches!(bytes[index + 1], b'\'' | b'"') {
                let mut end = index + 2;
                while end < bytes.len() && !matches!(bytes[end], b'\'' | b'"') {
                    end += 1;
                }
                if end < bytes.len() {
                    return Some((index, end, input[index + 2..end].to_string()));
                }
                return None;
            }
            index += 1;
        }
        None
    }
    let mut chunks: Vec<String> = Vec::new();
    let mut rest = content;
    while let Some((start, end, value)) = find_delimiter(rest) {
        chunks.push(rest[..start].to_string());
        chunks.push(value);
        rest = &rest[end + 1..];
    }
    if !rest.is_empty() {
        chunks.push(rest.to_string());
    }
    let mut out: Vec<(String, String)> = Vec::new();
    for pair in chunks.chunks(2) {
        let [key, value] = pair else {
            continue;
        };
        let key = key.trim();
        match out.iter_mut().find(|(existing, _)| existing == key) {
            Some(entry) => entry.1 = value.clone(),
            None => out.push((key.to_string(), value.clone())),
        }
    }
    out
}

/// Adds the root `xsi:schemaLocation` attribute and its `xmlns:xsi`
/// declaration. `state` (a parsed `raw_schema_location`) wins over the
/// namespace-class `metadata` value (`"<uri> <schema_location>"`). An element
/// that already carries a schemaLocation attribute is left alone.
pub fn apply_root_schema_location(
    el: &mut ElementSpec,
    state: Option<&XmlSchemaLocationState>,
    metadata: Option<&str>,
) {
    if el
        .attributes
        .iter()
        .any(|attribute| attribute.name.local == "schemaLocation")
    {
        return;
    }
    let from_state = state.is_some();
    let (prefix, namespace, value) = match state {
        Some(state) => (
            state.prefix.clone().or_else(|| Some("xsi".to_owned())),
            state.namespace.clone().or_else(|| Some(XSI.to_owned())),
            state.value.as_str(),
        ),
        None => match metadata {
            Some(value) => (Some("xsi".to_owned()), Some(XSI.to_owned()), value),
            None => return,
        },
    };
    if let Some(uri) = el.name.namespace.as_deref() {
        let root_prefix = el.name.prefix.clone();
        if !el
            .namespaces
            .iter()
            .any(|declaration| declaration.prefix == root_prefix)
        {
            el.namespaces.insert(
                0,
                NamespaceDecl {
                    prefix: root_prefix,
                    uri: uri.to_owned(),
                },
            );
        }
    }
    if let (Some(prefix), Some(uri)) = (&prefix, &namespace) {
        if !el
            .namespaces
            .iter()
            .any(|declaration| declaration.prefix.as_deref() == Some(prefix.as_str()))
        {
            el.namespaces.push(NamespaceDecl {
                prefix: Some(prefix.clone()),
                uri: uri.clone(),
            });
        }
    }
    let qname = match (&prefix, &namespace) {
        (Some(prefix), Some(uri)) => QName::ns(Some(prefix.as_str()), "schemaLocation", uri),
        (None, Some(uri)) => QName::ns(None, "schemaLocation", uri),
        _ => QName::local("schemaLocation"),
    };
    // Ruby emits a parsed raw schemaLocation before the mapped attributes and
    // a namespace-class metadata schemaLocation after them.
    if from_state {
        el.attributes.insert(0, Attribute::new(qname, value));
    } else {
        el.attributes.push(Attribute::new(qname, value));
    }
}

fn push_residue_prolog(
    document: &mut Document,
    entry: &XmlResidue,
) -> Result<(), moxml::document::Error> {
    match entry {
        XmlResidue::Comment { text } => {
            document.add_prolog_comment(text)?;
        }
        XmlResidue::ProcessingInstruction { target, data } => {
            document.add_prolog_pi(target, data)?;
        }
    }
    Ok(())
}

fn push_residue_epilog(
    document: &mut Document,
    entry: &XmlResidue,
) -> Result<(), moxml::document::Error> {
    match entry {
        XmlResidue::Comment { text } => {
            document.add_epilog_comment(text)?;
        }
        XmlResidue::ProcessingInstruction { target, data } => {
            document.add_epilog_pi(target, data)?;
        }
    }
    Ok(())
}

/// Serializes a built element as a document, pretty-printing element-only
/// content with two spaces like Ruby's default XML writer and keeping mixed
/// content compact.
pub fn to_xml(id: &str, root: ElementSpec) -> ContractResult<String> {
    to_xml_with_options(id, root, &XmlSerializeOptions::default())
}

/// Serializes a built element with Ruby's XML document options (declaration,
/// encoding, standalone, doctype, indentation and line endings).
pub fn to_xml_with_options(
    id: &str,
    root: ElementSpec,
    options: &XmlSerializeOptions,
) -> ContractResult<String> {
    to_xml_document_with_options(id, root, &[], options)
}

/// Serializes a built element with document options, parsed document state and
/// generated processing-instruction expansions (`pis`: target/data pairs
/// placed before the root after any parsed prolog residue).
pub fn to_xml_document_with_options(
    id: &str,
    root: ElementSpec,
    pis: &[(String, String)],
    options: &XmlSerializeOptions,
) -> ContractResult<String> {
    let bad = |e: moxml::document::Error| {
        fail(
            ErrorReason::NotSerializable,
            id,
            None,
            None,
            "/output",
            e.to_string(),
        )
    };
    let prefix_refused = options
        .prefix
        .as_ref()
        .is_some_and(|prefix| !matches!(prefix, XmlPrefixOption::True))
        || options.use_prefix == Some(false);
    if prefix_refused {
        return Err(fail(
            ErrorReason::UnsupportedMapping,
            id,
            None,
            None,
            "/output",
            crate::capability::clause_detail(
                &crate::capability::XML_PREFIX_OVERRIDE,
                "Ruby prefix/use_prefix default-namespace and custom-prefix override heuristics are not ported",
            ),
        ));
    }
    let state = options.document.as_ref();
    let declaration = options.resolve_declaration(state.and_then(|s| s.declaration.as_ref()));
    let doctype = options.resolve_doctype(state.and_then(|s| s.doctype.as_ref()));
    let mut document = Document::build(root).map_err(bad)?;
    if let Some(declaration) = &declaration {
        document
            .create_declaration(
                &declaration.version,
                declaration.encoding.as_deref(),
                declaration.standalone.as_deref(),
            )
            .map_err(bad)?;
    }
    if let Some(doctype) = &doctype {
        document
            .create_doctype(
                &doctype.name,
                doctype.public_id.as_deref(),
                doctype.system_id.as_deref(),
            )
            .map_err(bad)?;
    }
    if let Some(state) = state {
        for entry in &state.prolog {
            push_residue_prolog(&mut document, entry).map_err(bad)?;
        }
    }
    for (target, data) in pis {
        document.add_prolog_pi(target, data).map_err(bad)?;
    }
    if let Some(state) = state {
        // Ruby's builder inserts each after-root node immediately after the
        // root (`add_next_sibling`), so multiple epilog nodes emit reversed.
        for entry in state.epilog.iter().rev() {
            push_residue_epilog(&mut document, entry).map_err(bad)?;
        }
    }
    let serialized = document
        .to_xml_with(&SerializeOptions {
            xml_declaration: declaration.is_some(),
            preserve_declaration: false,
            expand_empty: false,
            indent: options.indent_level(),
            include_doctype: doctype.is_some(),
            include_prolog: true,
            include_epilog: true,
            ..SerializeOptions::default()
        })
        .map_err(bad)?;
    let mut output = serialized;
    let document_nodes = declaration.is_some()
        || doctype.is_some()
        || !pis.is_empty()
        || state.is_some_and(|state| !state.prolog.is_empty() || !state.epilog.is_empty());
    // Ruby applies `line_ending` only on the document path (declaration,
    // doctype or document-level residue/PIs); a plain element-only render
    // keeps LF.
    if document_nodes {
        output.push('\n');
        let line_ending = options.line_ending_text();
        if line_ending != "\n" {
            output = output.replace('\n', line_ending);
        }
    }
    Ok(output)
}

pub fn check_projection(projection: &super::contract::Projection, id: &str) -> ContractResult<()> {
    if projection.model_id == id {
        Ok(())
    } else {
        Err(fail(
            ErrorReason::UnsupportedMapping,
            id,
            None,
            None,
            "",
            format!("projection is for {}", projection.model_id),
        ))
    }
}

/// Probes the exact faces this binding needs; used by tests and consumers to
/// fail loudly when the pinned dependency lacks one.
pub fn probe() -> Result<(), String> {
    let doc = Document::parse(b"<a xmlns=\"urn:a\" x=\"1\">t<![CDATA[c]]><b/></a>")
        .map_err(|e| e.to_string())?;
    let rows = doc.element_rows();
    let ok = rows.len() == 2
        && rows[0].name.namespace.as_deref() == Some("urn:a")
        && rows[0].attributes.len() == 1
        && matches!(rows[0].content[1], ContentRow::CData(_));
    if !ok {
        return Err("element_rows does not expose names, attributes and CDATA".into());
    }
    if Document::parse(b"<!DOCTYPE a><a/>").is_ok() {
        return Err("default policy must reject DOCTYPE".into());
    }
    let built = Document::build(ElementSpec::new(QName::local("r")).cdata("x"))
        .and_then(|d| d.to_xml())
        .map_err(|e| e.to_string())?;
    if built != "<r><![CDATA[x]]></r>" {
        return Err(format!("unexpected serialization {built}"));
    }
    Ok(())
}

// ------------------------------------------------------- handwritten write hooks

/// The element a handwritten WRITE hook appends to (Ruby passes `parent` and `document_builder`; both are
/// this one typed handle). The hook writes the rule's whole output; the generated writer never also writes
/// the ordinary value.
pub struct XmlParent<'a> {
    el: &'a mut ElementSpec,
}

impl<'a> XmlParent<'a> {
    pub fn new(el: &'a mut ElementSpec) -> Self {
        Self { el }
    }
    pub fn element(&mut self) -> &mut ElementSpec {
        self.el
    }
    /// Adds an attribute to the start tag (attributes always belong to the start tag, wherever the rule sits).
    pub fn add_attribute(&mut self, name: QName, value: &str) {
        self.el.attributes.push(Attribute::new(name, value));
    }
    pub fn add_text(&mut self, text: &str) {
        self.el.content.push(ContentSpec::Text(text.into()));
    }
    pub fn add_element(&mut self, child: ElementSpec) {
        self.el.content.push(ContentSpec::Element(child));
    }
    /// Inserts raw markup (Ruby `add_xml_fragment`): parsed, never escaped, text and `&amp;` kept as
    /// written, elements keep the namespace the fragment gives them (none for plain markup).
    pub fn add_xml_fragment(&mut self, markup: &str) -> ContractResult<()> {
        let bad = |detail: String| {
            fail(
                ErrorReason::NotSerializable,
                "",
                None,
                None,
                "/output",
                format!("raw markup fragment: {detail}"),
            )
        };
        let wrapped = format!("<lml-fragment>{markup}</lml-fragment>");
        let doc = Document::parse(wrapped.as_bytes()).map_err(|e| bad(e.to_string()))?;
        let rows = doc.element_rows();
        let root = rows.first().ok_or_else(|| bad("empty".into()))?;
        let content = fragment_content(&rows, &root.content);
        self.el.content.extend(content);
        Ok(())
    }
}

fn fragment_content(rows: &[ElementRow], content: &[ContentRow]) -> Vec<ContentSpec> {
    content
        .iter()
        .map(|c| match c {
            ContentRow::Text(t) => ContentSpec::Text(t.clone()),
            ContentRow::CData(t) => ContentSpec::CData(t.clone()),
            ContentRow::Comment(t) => ContentSpec::Comment(t.clone()),
            ContentRow::ProcessingInstruction { target, data } => {
                ContentSpec::ProcessingInstruction {
                    target: target.clone(),
                    data: data.clone(),
                }
            }
            // Reference nodes only appear under EntityMode::Keep; the
            // default parse expands entities into text.
            ContentRow::EntityReference(name) => ContentSpec::Text(format!("&{name};")),
            ContentRow::Element(ordinal) => {
                let row = &rows[*ordinal];
                ContentSpec::Element(ElementSpec {
                    name: row.name.clone(),
                    namespaces: row.namespaces.clone(),
                    attributes: row.attributes.clone(),
                    content: fragment_content(rows, &row.content),
                })
            }
        })
        .collect()
}

/// True when `value` serializes to the declared default literal (JSON text). Used only together with the
/// model's `__lml_applied` record: a default the caller provided is never suppressed.
pub fn is_default<T: Serialize>(value: &T, literal: &str) -> bool {
    match (
        serde_json::to_value(value),
        serde_json::from_str::<Value>(literal),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

// ------------------------------------------------------- handwritten read hooks

/// One attribute of a parsed element as the facade reports it.
#[derive(Clone, Copy, Debug)]
pub struct XmlAttr<'d> {
    pub prefix: Option<&'d str>,
    pub namespace: Option<&'d str>,
    pub local: &'d str,
    pub value: &'d str,
}

/// Borrowed structural view of one parsed element, handed to the READ hook of an element rule: name,
/// namespace, attributes, direct text, children (recursively) and the namespace declarations on the element.
/// It borrows the parsed document, so a handler can inspect it but not keep it past the call.
#[derive(Clone, Copy)]
pub struct XmlElement<'d> {
    doc: &'d Doc,
    ord: usize,
}

impl<'d> XmlElement<'d> {
    pub fn new(doc: &'d Doc, ord: usize) -> Self {
        Self { doc, ord }
    }
    fn row(&self) -> &'d ElementRow {
        &self.doc.rows[self.ord]
    }
    pub fn local_name(&self) -> &'d str {
        self.row().name.local.as_str()
    }
    pub fn prefix(&self) -> Option<&'d str> {
        self.row().name.prefix.as_deref()
    }
    /// The element's namespace URI; None is no namespace.
    pub fn namespace(&self) -> Option<&'d str> {
        self.row().name.namespace.as_deref()
    }
    pub fn attributes(&self) -> Vec<XmlAttr<'d>> {
        self.row()
            .attributes
            .iter()
            .map(|a| XmlAttr {
                prefix: a.name.prefix.as_deref(),
                namespace: a.name.namespace.as_deref(),
                local: a.name.local.as_str(),
                value: a.value.as_str(),
            })
            .collect()
    }
    /// The attribute with this local name in this namespace (None = no namespace).
    pub fn attribute(&self, local: &str, namespace: Option<&str>) -> Option<&'d str> {
        self.attributes()
            .into_iter()
            .find(|a| a.local == local && a.namespace == namespace)
            .map(|a| a.value)
    }
    /// Direct text and CDATA content, concatenated.
    pub fn text(&self) -> String {
        self.doc.text_of(self.ord)
    }
    pub fn children(&self) -> Vec<XmlElement<'d>> {
        self.row()
            .content
            .iter()
            .filter_map(|c| match c {
                ContentRow::Element(o) => Some(XmlElement::new(self.doc, *o)),
                _ => None,
            })
            .collect()
    }
    /// The first child with this local name in this namespace (None = no namespace).
    pub fn child(&self, local: &str, namespace: Option<&str>) -> Option<XmlElement<'d>> {
        self.children()
            .into_iter()
            .find(|c| c.local_name() == local && c.namespace() == namespace)
    }
    /// `xmlns[:prefix]` declarations made on this element.
    pub fn namespace_declarations(&self) -> Vec<(Option<&'d str>, &'d str)> {
        self.row()
            .namespaces
            .iter()
            .map(|d| (d.prefix.as_deref(), d.uri.as_str()))
            .collect()
    }
}

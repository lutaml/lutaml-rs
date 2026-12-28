//! A small, dependency-free, namespace-aware XML element tree.
//!
//! This is the document model used by the LML runtime's XML codecs. It is
//! intentionally narrower than a full XML processor: it parses elements,
//! attributes, text, CDATA, comments, processing instructions and namespace
//! declarations, validates matching end tags, and resolves element and
//! attribute namespaces. It performs no DTD, entity declaration or validation
//! processing.

use std::fmt;

/// An XML attribute with its resolved namespace, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlAttribute {
    /// The qualified name as written.
    pub name: String,
    pub prefix: Option<String>,
    pub local_name: String,
    pub namespace: Option<String>,
    pub value: String,
}

/// One ordered piece of direct element content: a character run or an index
/// into the element's `children`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeContent {
    Text(String),
    Cdata(String),
    /// Index into [`XmlElement::children`].
    Element(usize),
}

/// An XML element node carrying its direct text content and child elements.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlElement {
    /// The qualified name as written.
    pub name: String,
    pub prefix: Option<String>,
    pub local_name: String,
    pub namespace: Option<String>,
    pub attributes: Vec<XmlAttribute>,
    pub children: Vec<XmlElement>,
    /// The concatenated direct character data (text and CDATA), in order.
    pub text: String,
    /// The direct content in document order (text runs and child references).
    pub content: Vec<TreeContent>,
}

// Iterative drop: a deeply nested element tree must not consume one call
// stack frame per level when it is released.
impl Drop for XmlElement {
    fn drop(&mut self) {
        if self.children.is_empty() {
            return;
        }
        let mut worklist: Vec<XmlElement> = std::mem::take(&mut self.children);
        while let Some(mut child) = worklist.pop() {
            if !child.children.is_empty() {
                worklist.append(&mut child.children);
            }
        }
    }
}

impl XmlElement {
    /// The value of an attribute matched by local name.
    pub fn attribute(&self, local_name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attribute| attribute.local_name == local_name)
            .map(|attribute| attribute.value.as_str())
    }

    /// The first child element with the given local name.
    pub fn child(&self, local_name: &str) -> Option<&XmlElement> {
        self.children
            .iter()
            .find(|child| child.local_name == local_name)
    }

    /// All child elements with the given local name, in document order.
    pub fn children_named(&self, local_name: &str) -> Vec<&XmlElement> {
        self.children
            .iter()
            .filter(|child| child.local_name == local_name)
            .collect()
    }
}

/// A parse failure with a byte offset into the input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlTreeError {
    pub message: String,
    pub offset: usize,
}

impl fmt::Display for XmlTreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at byte {}", self.message, self.offset)
    }
}

impl std::error::Error for XmlTreeError {}

/// Parse an XML document into its root element through the moxml-rs document
/// face. The moxml parser validates well-formedness, namespace resolution and
/// the safe parser policy; this module only converts the arena into the flat
/// `XmlElement` tree. Conversion and teardown use explicit stacks so deeply
/// nested documents stay heap-bounded.
pub fn parse(input: &str) -> Result<XmlElement, XmlTreeError> {
    let policy = moxml::document::ParserPolicy {
        max_depth: usize::MAX,
        ..moxml::document::ParserPolicy::default()
    };
    let document =
        moxml::document::Document::parse_with(input.as_bytes(), &policy).map_err(tree_error)?;
    convert_tree(&document, document.root()).map_err(tree_error)
}

fn tree_error(error: moxml::document::Error) -> XmlTreeError {
    let offset = match &error {
        moxml::document::Error::Malformed { at, .. } => *at,
        _ => 0,
    };
    XmlTreeError {
        message: error.to_string(),
        offset,
    }
}

struct ConvertFrame {
    element: XmlElement,
    children: Vec<moxml::document::Child>,
    next: usize,
}

fn convert_element(
    document: &moxml::document::Document,
    id: moxml::document::NodeId,
) -> Result<ConvertFrame, moxml::document::Error> {
    let name = document.name(id)?;
    let mut element = XmlElement {
        name: name.qualified(),
        prefix: name.prefix.clone(),
        local_name: name.local.clone(),
        namespace: name.namespace.as_deref().map(str::to_owned),
        attributes: Vec::new(),
        children: Vec::new(),
        text: String::new(),
        content: Vec::new(),
    };
    for attribute in document.attributes(id)? {
        element.attributes.push(XmlAttribute {
            name: attribute.name.qualified(),
            prefix: attribute.name.prefix.clone(),
            local_name: attribute.name.local.clone(),
            namespace: attribute.name.namespace.as_deref().map(str::to_owned),
            value: attribute.value.clone(),
        });
    }
    Ok(ConvertFrame {
        element,
        children: document.children(id)?,
        next: 0,
    })
}

fn convert_tree(
    document: &moxml::document::Document,
    root: moxml::document::NodeId,
) -> Result<XmlElement, moxml::document::Error> {
    let mut stack = vec![convert_element(document, root)?];
    loop {
        let top = stack.last_mut().expect("frame stack is non-empty");
        if let Some(child) = top.children.get(top.next).cloned() {
            top.next += 1;
            match child {
                moxml::document::Child::Element(id) => {
                    stack.push(convert_element(document, id)?);
                }
                moxml::document::Child::Text(text) => {
                    if !text.is_empty() {
                        top.element.text.push_str(&text);
                        top.element.content.push(TreeContent::Text(text));
                    }
                }
                moxml::document::Child::CData(text) => {
                    top.element.text.push_str(&text);
                    top.element.content.push(TreeContent::Cdata(text));
                }
                // EntityMode::Keep emits reference nodes; the default
                // parse expands them to text. Keep the written form.
                moxml::document::Child::EntityReference(name) => {
                    let text = format!("&{name};");
                    top.element.text.push_str(&text);
                    top.element.content.push(TreeContent::Text(text));
                }
                moxml::document::Child::Comment(_)
                | moxml::document::Child::ProcessingInstruction { .. } => {}
            }
            continue;
        }
        let finished = stack.pop().expect("frame stack is non-empty").element;
        if let Some(parent) = stack.last_mut() {
            let index = parent.element.children.len();
            parent.element.children.push(finished);
            parent.element.content.push(TreeContent::Element(index));
        } else {
            return Ok(finished);
        }
    }
}

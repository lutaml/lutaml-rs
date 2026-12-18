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

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// Parse an XML document into its root element.
pub fn parse(input: &str) -> Result<XmlElement, XmlTreeError> {
    let mut parser = Parser { src: input, pos: 0 };
    let mut namespaces = Namespaces::default();
    namespaces.bind("xml", XML_NS);
    parser.skip_misc()?;
    if !parser.rest().starts_with('<') {
        return Err(parser.error("expected a root element"));
    }
    let (root_element, root_namespaces, self_closing) = parser.parse_start_tag(&namespaces)?;

    struct OpenFrame {
        qualified: String,
        element: XmlElement,
        namespaces: Namespaces,
    }

    let mut root: Option<XmlElement> = None;
    let mut stack: Vec<OpenFrame> = Vec::new();
    if self_closing {
        root = Some(root_element);
    } else {
        stack.push(OpenFrame {
            qualified: root_element.name.clone(),
            element: root_element,
            namespaces: root_namespaces,
        });
    }

    while !stack.is_empty() {
        if parser.rest().is_empty() {
            let top = stack.last().expect("non-empty frame stack");
            return Err(parser.error(format!("unclosed element {}", top.qualified)));
        }
        if parser.rest().starts_with("</") {
            parser.pos += 2;
            let close = parser.parse_name()?;
            parser.skip_whitespace();
            if parser.bump() != Some('>') {
                return Err(parser.error("expected '>' in closing tag"));
            }
            let qualified = stack
                .last()
                .map(|frame| frame.qualified.clone())
                .unwrap_or_default();
            if close != qualified {
                return Err(parser.error(format!("mismatched closing tag {close} for {qualified}")));
            }
            let frame = stack.pop().expect("non-empty frame stack");
            let OpenFrame { element, .. } = frame;
            if let Some(parent) = stack.last_mut() {
                let index = parent.element.children.len();
                parent.element.children.push(element);
                parent.element.content.push(TreeContent::Element(index));
            } else {
                root = Some(element);
                break;
            }
            continue;
        }
        if parser.rest().starts_with("<!--") {
            let end = parser
                .rest()
                .find("-->")
                .ok_or_else(|| parser.error("unterminated XML comment"))?;
            parser.pos += end + 3;
            continue;
        }
        if parser.rest().starts_with("<![CDATA[") {
            let end = parser
                .rest()
                .find("]]>")
                .ok_or_else(|| parser.error("unterminated CDATA section"))?;
            let raw = parser.rest()[9..end].to_owned();
            parser.pos += end + 3;
            let top = stack.last_mut().expect("non-empty frame stack");
            top.element.text.push_str(&raw);
            top.element.content.push(TreeContent::Cdata(raw));
            continue;
        }
        if parser.rest().starts_with("<?") {
            let end = parser
                .rest()
                .find("?>")
                .ok_or_else(|| parser.error("unterminated processing instruction"))?;
            parser.pos += end + 2;
            continue;
        }
        if parser.rest().starts_with('<') {
            let child_namespaces = stack
                .last()
                .expect("non-empty frame stack")
                .namespaces
                .clone();
            let (child, namespaces, child_self_closing) =
                parser.parse_start_tag(&child_namespaces)?;
            if child_self_closing {
                let top = stack.last_mut().expect("non-empty frame stack");
                let index = top.element.children.len();
                top.element.children.push(child);
                top.element.content.push(TreeContent::Element(index));
            } else {
                stack.push(OpenFrame {
                    qualified: child.name.clone(),
                    element: child,
                    namespaces,
                });
            }
            continue;
        }
        let start = parser.pos;
        while let Some(ch) = parser.rest().chars().next() {
            if ch == '<' {
                break;
            }
            parser.pos += ch.len_utf8();
        }
        let raw = &parser.src[start..parser.pos];
        let decoded = decode_entities(raw, parser.pos)?;
        let top = stack.last_mut().expect("non-empty frame stack");
        if !decoded.is_empty() {
            top.element.text.push_str(&decoded);
            top.element.content.push(TreeContent::Text(decoded));
        }
    }

    let root = root.ok_or_else(|| parser.error("expected a root element"))?;
    parser.skip_misc()?;
    if !parser.rest().is_empty() {
        return Err(parser.error("trailing content after the root element"));
    }
    Ok(root)
}

#[derive(Clone, Default)]
struct Namespaces {
    default: Option<String>,
    prefixes: Vec<(String, String)>,
}

impl Namespaces {
    fn bind(&mut self, prefix: &str, uri: &str) {
        if let Some(slot) = self
            .prefixes
            .iter_mut()
            .find(|(candidate, _)| candidate == prefix)
        {
            slot.1 = uri.to_owned();
        } else {
            self.prefixes.push((prefix.to_owned(), uri.to_owned()));
        }
    }

    fn lookup(&self, prefix: &str) -> Option<&str> {
        self.prefixes
            .iter()
            .find(|(candidate, _)| candidate == prefix)
            .map(|(_, uri)| uri.as_str())
    }
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn error(&self, message: impl Into<String>) -> XmlTreeError {
        XmlTreeError {
            message: message.into(),
            offset: self.pos,
        }
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.rest().chars().next()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_whitespace(&mut self) {
        while self.rest().chars().next().is_some_and(char::is_whitespace) {
            self.bump();
        }
    }

    fn skip_misc(&mut self) -> Result<(), XmlTreeError> {
        loop {
            self.skip_whitespace();
            if self.rest().starts_with("<?") {
                let end = self
                    .rest()
                    .find("?>")
                    .ok_or_else(|| self.error("unterminated processing instruction"))?;
                self.pos += end + 2;
            } else if self.rest().starts_with("<!--") {
                let end = self
                    .rest()
                    .find("-->")
                    .ok_or_else(|| self.error("unterminated XML comment"))?;
                self.pos += end + 3;
            } else if self.rest().starts_with("<!DOCTYPE") {
                self.skip_doctype()?;
            } else {
                return Ok(());
            }
        }
    }

    fn skip_doctype(&mut self) -> Result<(), XmlTreeError> {
        self.pos += "<!DOCTYPE".len();
        let mut depth = 0usize;
        while let Some(ch) = self.bump() {
            match ch {
                '[' => depth += 1,
                ']' => depth = depth.saturating_sub(1),
                '>' if depth == 0 => return Ok(()),
                _ => {}
            }
        }
        Err(self.error("unterminated DOCTYPE declaration"))
    }

    fn parse_name(&mut self) -> Result<String, XmlTreeError> {
        self.skip_whitespace();
        let start = self.pos;
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_whitespace() || matches!(ch, '>' | '/' | '=' | '<' | '"' | '\'') {
                break;
            }
            self.pos += ch.len_utf8();
        }
        if self.pos == start {
            return Err(self.error("expected a name"));
        }
        Ok(self.src[start..self.pos].to_owned())
    }

    fn parse_attribute_value(&mut self) -> Result<String, XmlTreeError> {
        self.skip_whitespace();
        let quote = self
            .bump()
            .ok_or_else(|| self.error("missing attribute value"))?;
        if quote != '"' && quote != '\'' {
            return Err(self.error("attribute value must be quoted"));
        }
        let start = self.pos;
        while let Some(ch) = self.rest().chars().next() {
            if ch == quote {
                break;
            }
            self.pos += ch.len_utf8();
        }
        let raw = &self.src[start..self.pos];
        if self.bump() != Some(quote) {
            return Err(self.error("unterminated attribute value"));
        }
        decode_entities(raw, self.pos)
    }

    fn parse_start_tag(
        &mut self,
        parent: &Namespaces,
    ) -> Result<(XmlElement, Namespaces, bool), XmlTreeError> {
        if self.bump() != Some('<') {
            return Err(self.error("expected '<'"));
        }
        let qualified = self.parse_name()?;
        let mut namespaces = parent.clone();
        let mut raw_attributes: Vec<(String, String)> = Vec::new();
        let self_closing;
        loop {
            self.skip_whitespace();
            if self.rest().starts_with("/>") {
                self.pos += 2;
                self_closing = true;
                break;
            }
            if self.rest().starts_with('>') {
                self.pos += 1;
                self_closing = false;
                break;
            }
            if self.rest().is_empty() {
                return Err(self.error(format!("unclosed start tag {qualified}")));
            }
            let name = self.parse_name()?;
            self.skip_whitespace();
            if self.bump() != Some('=') {
                return Err(self.error(format!("expected '=' after attribute {name}")));
            }
            let value = self.parse_attribute_value()?;
            if name == "xmlns" {
                if value.is_empty() {
                    namespaces.default = None;
                } else {
                    namespaces.default = Some(value);
                }
            } else if let Some(prefix) = name.strip_prefix("xmlns:") {
                namespaces.bind(prefix, &value);
            } else {
                raw_attributes.push((name, value));
            }
        }
        let (prefix, local_name) = split_qname(&qualified);
        let namespace = match &prefix {
            Some(prefix) => {
                let uri = namespaces
                    .lookup(prefix)
                    .ok_or_else(|| self.error(format!("unbound namespace prefix {prefix}")))?;
                Some(uri.to_owned())
            }
            None => namespaces.default.clone(),
        };
        let mut attributes = Vec::with_capacity(raw_attributes.len());
        for (name, value) in raw_attributes {
            let (attr_prefix, attr_local) = split_qname(&name);
            let attr_namespace = match &attr_prefix {
                Some(prefix) => namespaces.lookup(prefix).map(str::to_owned),
                // Unprefixed attributes are in no namespace.
                None => None,
            };
            attributes.push(XmlAttribute {
                name,
                prefix: attr_prefix,
                local_name: attr_local,
                namespace: attr_namespace,
                value,
            });
        }
        let element = XmlElement {
            name: qualified,
            prefix,
            local_name,
            namespace,
            attributes,
            children: Vec::new(),
            text: String::new(),
            content: Vec::new(),
        };
        Ok((element, namespaces, self_closing))
    }
}

fn split_qname(name: &str) -> (Option<String>, String) {
    match name.split_once(':') {
        Some((prefix, local)) => (Some(prefix.to_owned()), local.to_owned()),
        None => (None, name.to_owned()),
    }
}

fn decode_entities(text: &str, offset: usize) -> Result<String, XmlTreeError> {
    if !text.contains('&') {
        return Ok(text.to_owned());
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let tail = &rest[index..];
        let Some(end) = tail.find(';') else {
            return Err(XmlTreeError {
                message: "unterminated entity reference".into(),
                offset,
            });
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            other if other.starts_with("#x") || other.starts_with("#X") => {
                u32::from_str_radix(&other[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            other if other.starts_with('#') => {
                other[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &tail[end + 1..];
            }
            None => {
                return Err(XmlTreeError {
                    message: format!("unknown entity reference &{entity};"),
                    offset,
                })
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

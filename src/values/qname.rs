//! Ruby-compatible `QName` value object for the `qname` builtin type.
//!
//! `Lutaml::Model::Type::QName` keeps the wire text (`to_s`) and parses the
//! `prefix:local_name` split as an object accessor; namespace resolution is
//! not part of the Ruby type and `namespace_uri` is only populated by
//! `from_parts` or direct assignment. The wire (`cast`/`serialize`) stays the
//! plain text string handled by the generated scalar codec.

use std::fmt;

/// The parsed `prefix:local_name` view of a QName wire string, mirroring
/// Ruby's `Lutaml::Model::Type::QName`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QName {
    value: Option<String>,
    prefix: Option<String>,
    local_name: Option<String>,
    namespace_uri: Option<String>,
}

impl QName {
    /// Ruby `QName.cast` / `QName.serialize`: strings pass through unchanged
    /// and `nil` stays `nil`.
    pub fn cast(value: Option<&str>) -> Option<String> {
        value.map(str::to_owned)
    }

    /// Ruby `QName.new(nil)`: no wire text and no parsed parts.
    pub fn from_optional_text(text: Option<&str>) -> Self {
        match text {
            Some(text) => Self::parse(text),
            None => Self::default(),
        }
    }

    /// Ruby `QName.new(String)`: keep the authored text and split at the first
    /// colon (`String#split(":", 2)`), so `"a:b:c"` yields prefix `"a"` and
    /// local name `"b:c"`, `"p:"` yields prefix `"p"` and local name `""`,
    /// and the empty string yields no prefix or local name.
    pub fn parse(text: &str) -> Self {
        let (prefix, local_name) = if text.is_empty() {
            (None, None)
        } else {
            match text.split_once(':') {
                Some((prefix, local)) => (Some(prefix.to_owned()), Some(local.to_owned())),
                None => (None, Some(text.to_owned())),
            }
        };
        Self {
            value: Some(text.to_owned()),
            prefix,
            local_name,
            namespace_uri: None,
        }
    }

    /// Ruby `QName.from_parts(local_name:, prefix: nil, namespace_uri: nil)`:
    /// join `"prefix:local_name"` when a prefix is given and attach the
    /// namespace URI after parsing the wire text.
    pub fn from_parts(local_name: &str, prefix: Option<&str>, namespace_uri: Option<&str>) -> Self {
        let text = match prefix {
            Some(prefix) => format!("{prefix}:{local_name}"),
            None => local_name.to_owned(),
        };
        let mut qname = Self::parse(&text);
        qname.namespace_uri = namespace_uri.map(str::to_owned);
        qname
    }

    /// The authored wire text (`QName#to_s`); `None` mirrors `QName.new(nil)`.
    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }

    /// `QName#prefix`; `None` when the wire text has no colon (or is empty).
    pub fn prefix(&self) -> Option<&str> {
        self.prefix.as_deref()
    }

    /// `QName#local_name`.
    pub fn local_name(&self) -> Option<&str> {
        self.local_name.as_deref()
    }

    /// `QName#namespace_uri`; only populated by `from_parts` or assignment.
    pub fn namespace_uri(&self) -> Option<&str> {
        self.namespace_uri.as_deref()
    }

    /// Ruby `QName#namespace_uri=`.
    pub fn set_namespace_uri(&mut self, namespace_uri: Option<&str>) {
        self.namespace_uri = namespace_uri.map(str::to_owned);
    }
}

impl fmt::Display for QName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.value.as_deref().unwrap_or(""))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_splits_at_the_first_colon_like_ruby() {
        let qname = QName::parse("xs:string");
        assert_eq!(qname.to_string(), "xs:string");
        assert_eq!(qname.value(), Some("xs:string"));
        assert_eq!(qname.prefix(), Some("xs"));
        assert_eq!(qname.local_name(), Some("string"));
        assert_eq!(qname.namespace_uri(), None);

        let unprefixed = QName::parse("element");
        assert_eq!(unprefixed.prefix(), None);
        assert_eq!(unprefixed.local_name(), Some("element"));

        let multi = QName::parse("a:b:c");
        assert_eq!(multi.prefix(), Some("a"));
        assert_eq!(multi.local_name(), Some("b:c"));

        let empty = QName::parse("");
        assert_eq!(empty.value(), Some(""));
        assert_eq!(empty.prefix(), None);
        assert_eq!(empty.local_name(), None);
        assert_eq!(empty.to_string(), "");

        let colon = QName::parse(":");
        assert_eq!(colon.prefix(), Some(""));
        assert_eq!(colon.local_name(), Some(""));

        let trailing = QName::parse("p:");
        assert_eq!(trailing.prefix(), Some("p"));
        assert_eq!(trailing.local_name(), Some(""));
    }

    #[test]
    fn from_parts_and_namespace_assignment_match_ruby() {
        let qname = QName::from_parts("string", Some("xs"), None);
        assert_eq!(qname.prefix(), Some("xs"));
        assert_eq!(qname.local_name(), Some("string"));
        assert_eq!(qname.namespace_uri(), None);
        assert_eq!(qname.to_string(), "xs:string");

        let local = QName::from_parts("element", None, None);
        assert_eq!(local.prefix(), None);
        assert_eq!(local.local_name(), Some("element"));
        assert_eq!(local.to_string(), "element");

        let mut namespaced = QName::from_parts("element", Some("ex"), Some("https://example.com"));
        assert_eq!(namespaced.namespace_uri(), Some("https://example.com"));
        namespaced.set_namespace_uri(None);
        assert_eq!(namespaced.namespace_uri(), None);

        let empty = QName::from_parts("", None, None);
        assert_eq!(empty.prefix(), None);
        assert_eq!(empty.local_name(), None);
        assert_eq!(empty.to_string(), "");
    }

    #[test]
    fn clone_and_optional_text_preserve_ruby_copy_semantics() {
        let original = QName::from_parts("element", Some("ex"), Some("urn:x"));
        let copy = original.clone();
        assert_eq!(copy.prefix(), original.prefix());
        assert_eq!(copy.local_name(), original.local_name());
        assert_eq!(copy.namespace_uri(), original.namespace_uri());
        assert_eq!(copy.to_string(), original.to_string());

        let absent = QName::from_optional_text(None);
        assert_eq!(absent.value(), None);
        assert_eq!(absent.prefix(), None);
        assert_eq!(absent.local_name(), None);
        assert_eq!(absent.to_string(), "");
        assert_eq!(QName::cast(None), None);
        assert_eq!(QName::cast(Some("p:local")), Some("p:local".into()));
    }
}

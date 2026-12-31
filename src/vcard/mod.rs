//! vCard 3.0/4.0 models over the shared vObject content-line codec.

use crate::vobject::{self, text_value, Component, Entry, Property as LineProperty};
use std::fmt;

/// A vCard codec failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardError {
    /// No top-level component with the requested root was found.
    MissingComponent(String),
    /// A required parameter had an invalid scalar value.
    InvalidValue(String),
    /// The vObject tokenizer/serializer failed.
    VObject(vobject::VObjectError),
}

impl fmt::Display for CardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingComponent(name) => write!(f, "No BEGIN:{name} component found"),
            Self::InvalidValue(detail) => f.write_str(detail),
            Self::VObject(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for CardError {}

impl From<vobject::VObjectError> for CardError {
    fn from(error: vobject::VObjectError) -> Self {
        Self::VObject(error)
    }
}

const MAPPED_PROPERTY_PARAMS: &[&str] = &[
    "ENCODING",
    "TYPE",
    "PREF",
    "VALUE",
    "LABEL",
    "LANGUAGE",
    "ALTID",
    "PID",
    "MEDIATYPE",
    "CALSCALE",
];

fn first_param(params: &[(String, Vec<String>)], name: &str) -> Option<String> {
    params
        .iter()
        .find(|(key, _)| key == name)
        .and_then(|(_, values)| values.first().cloned())
}

fn all_param_values(params: &[(String, Vec<String>)], name: &str) -> Vec<String> {
    params
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, values)| values.clone())
        .unwrap_or_default()
}

/// Splits comma-list parameter values the way Ruby's `split(",", -1)` does.
fn split_comma_list(values: &[String]) -> Vec<String> {
    values
        .iter()
        .flat_map(|value| value.split(',').map(str::to_owned))
        .collect()
}

fn unmapped_params(
    original: &[(String, Vec<String>)],
    mapped: &[&str],
) -> Vec<(String, Vec<String>)> {
    original
        .iter()
        .filter(|(name, _)| !mapped.contains(&name.as_str()))
        .cloned()
        .collect()
}

fn parse_integer(text: &str, name: &str) -> Result<i64, CardError> {
    text.parse::<i64>()
        .map_err(|_| CardError::InvalidValue(format!("invalid integer for {name}: {text}")))
}

/// One vCard content line: its raw value, group, mapped parameters and
/// original parsed parameters kept for round-tripping extension parameters.
#[derive(Clone, Debug, Default)]
pub struct Property {
    pub value: String,
    pub group: Option<String>,
    pub types: Vec<String>,
    pub pref: Option<i64>,
    pub value_type: Option<String>,
    pub label: Option<String>,
    pub language: Option<String>,
    pub altid: Option<String>,
    pub pid: Vec<String>,
    pub transfer_encoding: Option<String>,
    pub media_type: Option<String>,
    pub calendar_scale: Option<String>,
    original_params: Vec<(String, Vec<String>)>,
}

impl PartialEq for Property {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
            && self.group == other.group
            && self.types == other.types
            && self.pref == other.pref
            && self.value_type == other.value_type
            && self.label == other.label
            && self.language == other.language
            && self.altid == other.altid
            && self.pid == other.pid
            && self.transfer_encoding == other.transfer_encoding
            && self.media_type == other.media_type
            && self.calendar_scale == other.calendar_scale
    }
}
impl Eq for Property {}

impl Property {
    fn from_entry(entry: &LineProperty, raw_value: bool) -> Result<Self, CardError> {
        let params = &entry.params;
        let pref = match first_param(params, "PREF") {
            Some(text) => Some(parse_integer(&text, "PREF")?),
            None => None,
        };
        Ok(Self {
            value: if raw_value {
                entry.value.clone()
            } else {
                text_value::unescape(&entry.value)
            },
            group: entry.group.clone(),
            types: split_comma_list(&all_param_values(params, "TYPE")),
            pref,
            value_type: first_param(params, "VALUE"),
            label: first_param(params, "LABEL"),
            language: first_param(params, "LANGUAGE"),
            altid: first_param(params, "ALTID"),
            pid: all_param_values(params, "PID"),
            transfer_encoding: first_param(params, "ENCODING"),
            media_type: first_param(params, "MEDIATYPE"),
            calendar_scale: first_param(params, "CALSCALE"),
            original_params: params.clone(),
        })
    }

    fn to_entry(&self, name: &str, raw_value: bool) -> Result<LineProperty, CardError> {
        let mut params: Vec<(String, Vec<String>)> = Vec::new();
        let mut push = |key: &str, values: Vec<String>| {
            if !values.is_empty() {
                params.push((key.to_owned(), values));
            }
        };
        if let Some(value) = &self.transfer_encoding {
            push("ENCODING", vec![value.clone()]);
        }
        if !self.types.is_empty() {
            let preserved = self
                .original_params
                .iter()
                .find(|(key, _)| key == "TYPE")
                .map(|(_, values)| values.clone())
                .filter(|values| split_comma_list(values) == self.types);
            push("TYPE", preserved.unwrap_or_else(|| self.types.clone()));
        }
        if let Some(pref) = self.pref {
            push("PREF", vec![pref.to_string()]);
        }
        for (key, value) in [
            ("VALUE", &self.value_type),
            ("LABEL", &self.label),
            ("LANGUAGE", &self.language),
            ("ALTID", &self.altid),
        ] {
            if let Some(value) = value {
                push(key, vec![value.clone()]);
            }
        }
        if !self.pid.is_empty() {
            push("PID", self.pid.clone());
        }
        if let Some(value) = &self.media_type {
            push("MEDIATYPE", vec![value.clone()]);
        }
        if let Some(value) = &self.calendar_scale {
            push("CALSCALE", vec![value.clone()]);
        }
        params.extend(unmapped_params(
            &self.original_params,
            MAPPED_PROPERTY_PARAMS,
        ));
        Ok(LineProperty {
            name: name.to_owned(),
            group: self.group.clone(),
            params,
            value: if raw_value {
                self.value.clone()
            } else {
                text_value::escape(&self.value)
            },
        })
    }
}

fn read_field(raw: Option<&String>) -> Vec<String> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    if raw.is_empty() {
        return Vec::new();
    }
    text_value::split_unescaped(raw, ',')
        .into_iter()
        .map(|item| text_value::unescape(&item))
        .collect()
}

fn write_field(values: &[String]) -> String {
    values
        .iter()
        .map(|value| text_value::escape(value))
        .collect::<Vec<_>>()
        .join(",")
}

fn structured_fields(raw: &str) -> Vec<String> {
    text_value::split_unescaped(raw, ';')
        .into_iter()
        .map(|field| text_value::unescape(&field))
        .collect()
}

fn write_structured_fields(values: &[String]) -> String {
    values
        .iter()
        .map(|value| text_value::escape(value))
        .collect::<Vec<_>>()
        .join(";")
}

fn field_text(count: usize, fields: &[Vec<String>]) -> String {
    let count = count.max(fields.len());
    (0..count)
        .map(|index| {
            fields
                .get(index)
                .map(|values| write_field(values))
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(";")
}

const NAME_MAPPED_PARAMS: &[&str] = &["SORT-AS", "ALTID", "LANGUAGE"];

/// The vCard `N` structured name model (`map_field_set count: 5`).
#[derive(Clone, Debug, Default)]
pub struct Name {
    pub family: Vec<String>,
    pub given: Vec<String>,
    pub additional: Vec<String>,
    pub prefix: Vec<String>,
    pub suffix: Vec<String>,
    pub group: Option<String>,
    pub sort_as: Option<String>,
    pub altid: Option<String>,
    pub language: Option<String>,
    original_params: Vec<(String, Vec<String>)>,
}

impl PartialEq for Name {
    fn eq(&self, other: &Self) -> bool {
        self.family == other.family
            && self.given == other.given
            && self.additional == other.additional
            && self.prefix == other.prefix
            && self.suffix == other.suffix
            && self.group == other.group
            && self.sort_as == other.sort_as
            && self.altid == other.altid
            && self.language == other.language
    }
}
impl Eq for Name {}

impl Name {
    fn from_entry(entry: &LineProperty) -> Self {
        let fields = text_value::split_unescaped(&entry.value, ';');
        let field = |index: usize| read_field(fields.get(index));
        Self {
            family: field(0),
            given: field(1),
            additional: field(2),
            prefix: field(3),
            suffix: field(4),
            group: entry.group.clone(),
            sort_as: first_param(&entry.params, "SORT-AS"),
            altid: first_param(&entry.params, "ALTID"),
            language: first_param(&entry.params, "LANGUAGE"),
            original_params: entry.params.clone(),
        }
    }

    fn to_entry(&self) -> LineProperty {
        let fields = [
            &self.family,
            &self.given,
            &self.additional,
            &self.prefix,
            &self.suffix,
        ]
        .map(|values| values.clone());
        let mut params: Vec<(String, Vec<String>)> = Vec::new();
        for (key, value) in [
            ("SORT-AS", &self.sort_as),
            ("ALTID", &self.altid),
            ("LANGUAGE", &self.language),
        ] {
            if let Some(value) = value {
                params.push((key.to_owned(), vec![value.clone()]));
            }
        }
        params.extend(unmapped_params(&self.original_params, NAME_MAPPED_PARAMS));
        LineProperty {
            name: "N".to_owned(),
            group: self.group.clone(),
            params,
            value: field_text(5, &fields),
        }
    }
}

const ORGANIZATION_MAPPED_PARAMS: &[&str] = &[
    "TYPE", "PREF", "VALUE", "LABEL", "ALTID", "LANGUAGE", "SORT-AS",
];

/// The vCard `ORG` structured model.
#[derive(Clone, Debug, Default)]
pub struct Organization {
    pub components: Vec<String>,
    pub group: Option<String>,
    pub types: Vec<String>,
    pub pref: Option<i64>,
    pub value_type: Option<String>,
    pub label: Option<String>,
    pub altid: Option<String>,
    pub language: Option<String>,
    pub sort_as: Option<String>,
    original_params: Vec<(String, Vec<String>)>,
}

impl PartialEq for Organization {
    fn eq(&self, other: &Self) -> bool {
        self.components == other.components
            && self.group == other.group
            && self.types == other.types
            && self.pref == other.pref
            && self.value_type == other.value_type
            && self.label == other.label
            && self.altid == other.altid
            && self.language == other.language
            && self.sort_as == other.sort_as
    }
}
impl Eq for Organization {}

impl Organization {
    /// Builds an organization with the given structured components.
    pub fn from_components(components: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            components: components.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }

    fn from_entry(entry: &LineProperty) -> Result<Self, CardError> {
        let pref = match first_param(&entry.params, "PREF") {
            Some(text) => Some(parse_integer(&text, "PREF")?),
            None => None,
        };
        Ok(Self {
            components: structured_fields(&entry.value),
            group: entry.group.clone(),
            types: split_comma_list(&all_param_values(&entry.params, "TYPE")),
            pref,
            value_type: first_param(&entry.params, "VALUE"),
            label: first_param(&entry.params, "LABEL"),
            altid: first_param(&entry.params, "ALTID"),
            language: first_param(&entry.params, "LANGUAGE"),
            sort_as: first_param(&entry.params, "SORT-AS"),
            original_params: entry.params.clone(),
        })
    }

    fn to_entry(&self) -> Result<LineProperty, CardError> {
        let mut params: Vec<(String, Vec<String>)> = Vec::new();
        if !self.types.is_empty() {
            let preserved = self
                .original_params
                .iter()
                .find(|(key, _)| key == "TYPE")
                .map(|(_, values)| values.clone())
                .filter(|values| split_comma_list(values) == self.types);
            params.push((
                "TYPE".to_owned(),
                preserved.unwrap_or_else(|| self.types.clone()),
            ));
        }
        if let Some(pref) = self.pref {
            params.push(("PREF".to_owned(), vec![pref.to_string()]));
        }
        for (key, value) in [
            ("VALUE", &self.value_type),
            ("LABEL", &self.label),
            ("ALTID", &self.altid),
            ("LANGUAGE", &self.language),
            ("SORT-AS", &self.sort_as),
        ] {
            if let Some(value) = value {
                params.push((key.to_owned(), vec![value.clone()]));
            }
        }
        params.extend(unmapped_params(
            &self.original_params,
            ORGANIZATION_MAPPED_PARAMS,
        ));
        Ok(LineProperty {
            name: "ORG".to_owned(),
            group: self.group.clone(),
            params,
            value: write_structured_fields(&self.components),
        })
    }
}

const ADDRESS_MAPPED_PARAMS: &[&str] = &[
    "TYPE", "PREF", "VALUE", "LABEL", "ALTID", "LANGUAGE", "GEO", "TZ",
];

/// The vCard `ADR` structured address model (`map_field_set count: 7`).
#[derive(Clone, Debug, Default)]
pub struct Address {
    pub post_office_box: Vec<String>,
    pub extended: Vec<String>,
    pub street: Vec<String>,
    pub locality: Vec<String>,
    pub region: Vec<String>,
    pub postal_code: Vec<String>,
    pub country: Vec<String>,
    pub group: Option<String>,
    pub types: Vec<String>,
    pub pref: Option<i64>,
    pub value_type: Option<String>,
    pub label: Option<String>,
    pub altid: Option<String>,
    pub language: Option<String>,
    pub geo: Option<String>,
    pub tz: Option<String>,
    original_params: Vec<(String, Vec<String>)>,
}

impl PartialEq for Address {
    fn eq(&self, other: &Self) -> bool {
        self.post_office_box == other.post_office_box
            && self.extended == other.extended
            && self.street == other.street
            && self.locality == other.locality
            && self.region == other.region
            && self.postal_code == other.postal_code
            && self.country == other.country
            && self.group == other.group
            && self.types == other.types
            && self.pref == other.pref
            && self.value_type == other.value_type
            && self.label == other.label
            && self.altid == other.altid
            && self.language == other.language
            && self.geo == other.geo
            && self.tz == other.tz
    }
}
impl Eq for Address {}

impl Address {
    fn from_entry(entry: &LineProperty) -> Result<Self, CardError> {
        let fields = text_value::split_unescaped(&entry.value, ';');
        let field = |index: usize| read_field(fields.get(index));
        let pref = match first_param(&entry.params, "PREF") {
            Some(text) => Some(parse_integer(&text, "PREF")?),
            None => None,
        };
        Ok(Self {
            post_office_box: field(0),
            extended: field(1),
            street: field(2),
            locality: field(3),
            region: field(4),
            postal_code: field(5),
            country: field(6),
            group: entry.group.clone(),
            types: split_comma_list(&all_param_values(&entry.params, "TYPE")),
            pref,
            value_type: first_param(&entry.params, "VALUE"),
            label: first_param(&entry.params, "LABEL"),
            altid: first_param(&entry.params, "ALTID"),
            language: first_param(&entry.params, "LANGUAGE"),
            geo: first_param(&entry.params, "GEO"),
            tz: first_param(&entry.params, "TZ"),
            original_params: entry.params.clone(),
        })
    }

    fn to_entry(&self) -> Result<LineProperty, CardError> {
        let mut params: Vec<(String, Vec<String>)> = Vec::new();
        if !self.types.is_empty() {
            let preserved = self
                .original_params
                .iter()
                .find(|(key, _)| key == "TYPE")
                .map(|(_, values)| values.clone())
                .filter(|values| split_comma_list(values) == self.types);
            params.push((
                "TYPE".to_owned(),
                preserved.unwrap_or_else(|| self.types.clone()),
            ));
        }
        if let Some(pref) = self.pref {
            params.push(("PREF".to_owned(), vec![pref.to_string()]));
        }
        for (key, value) in [
            ("VALUE", &self.value_type),
            ("LABEL", &self.label),
            ("ALTID", &self.altid),
            ("LANGUAGE", &self.language),
            ("GEO", &self.geo),
            ("TZ", &self.tz),
        ] {
            if let Some(value) = value {
                params.push((key.to_owned(), vec![value.clone()]));
            }
        }
        params.extend(unmapped_params(
            &self.original_params,
            ADDRESS_MAPPED_PARAMS,
        ));
        let fields = [
            &self.post_office_box,
            &self.extended,
            &self.street,
            &self.locality,
            &self.region,
            &self.postal_code,
            &self.country,
        ]
        .map(|values| values.clone());
        Ok(LineProperty {
            name: "ADR".to_owned(),
            group: self.group.clone(),
            params,
            value: field_text(7, &fields),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ScalarMeta {
    original: String,
    group: Option<String>,
    params: Vec<(String, Vec<String>)>,
}

/// A vCard component model. Field order and mappings follow Ruby's
/// `Lutaml::Vcard::Card`.
#[derive(Clone, Debug, Default)]
pub struct Card {
    pub version: Option<String>,
    pub fn_: Vec<Property>,
    pub n: Vec<Name>,
    pub bday: Vec<Property>,
    pub anniversary: Vec<Property>,
    pub gender: Option<String>,
    pub lang: Vec<Property>,
    pub org: Vec<Organization>,
    pub adr: Vec<Address>,
    pub tel: Vec<Property>,
    pub email: Vec<Property>,
    pub geo: Vec<Property>,
    pub key: Vec<Property>,
    pub tz: Vec<Property>,
    pub url: Vec<Property>,
    pub note: Vec<Property>,
    pub photo: Vec<Property>,
    pub x_ablabel: Vec<Property>,
    pub x_label: Vec<Property>,
    scalar_meta: Vec<(String, ScalarMeta)>,
}

impl PartialEq for Card {
    fn eq(&self, other: &Self) -> bool {
        self.version == other.version
            && self.fn_ == other.fn_
            && self.n == other.n
            && self.bday == other.bday
            && self.anniversary == other.anniversary
            && self.gender == other.gender
            && self.lang == other.lang
            && self.org == other.org
            && self.adr == other.adr
            && self.tel == other.tel
            && self.email == other.email
            && self.geo == other.geo
            && self.key == other.key
            && self.tz == other.tz
            && self.url == other.url
            && self.note == other.note
            && self.photo == other.photo
            && self.x_ablabel == other.x_ablabel
            && self.x_label == other.x_label
    }
}
impl Eq for Card {}

fn matching_entries<'a>(entries: &'a [Entry], name: &str) -> Vec<&'a LineProperty> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Property(property) if property.name == name => Some(property),
            _ => None,
        })
        .collect()
}

fn read_scalar_meta(card: &mut Card, rule: &str, value: &str, entity: &LineProperty) {
    if entity.group.is_some() || !entity.params.is_empty() {
        card.scalar_meta.push((
            rule.to_owned(),
            ScalarMeta {
                original: value.to_owned(),
                group: entity.group.clone(),
                params: entity.params.clone(),
            },
        ));
    }
}

type ScalarRestore = (Option<String>, Vec<(String, Vec<String>)>);

fn restore_scalar_meta(card: &Card, rule: &str, value: &str) -> Option<ScalarRestore> {
    card.scalar_meta
        .iter()
        .find(|(name, meta)| name == rule && meta.original == value)
        .map(|(_, meta)| (meta.group.clone(), meta.params.clone()))
}

impl Card {
    /// An empty card.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the VERSION property.
    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = Some(version.into());
        self
    }

    /// Sets the ORG properties.
    pub fn with_organizations(mut self, organizations: Vec<Organization>) -> Self {
        self.org = organizations;
        self
    }

    /// Parses the first top-level `BEGIN:VCARD` component.
    pub fn from_vobject(input: &str) -> Result<Self, CardError> {
        let mut cards = parse_cards(input)?;
        if cards.is_empty() {
            return Err(CardError::MissingComponent("VCARD".to_owned()));
        }
        Ok(cards.remove(0))
    }

    /// Serializes this card as a single `BEGIN:VCARD` document.
    pub fn to_vobject(&self) -> Result<String, CardError> {
        serialize_cards(std::slice::from_ref(self))
    }

    fn from_component(component: &Component) -> Result<Self, CardError> {
        let entries = &component.entries;
        let mut card = Card::default();
        let version_entries = matching_entries(entries, "VERSION");
        if let Some(entry) = version_entries.first() {
            let value = text_value::unescape(&entry.value);
            read_scalar_meta(&mut card, "version", &value, entry);
            card.version = Some(value);
        }
        card.fn_ = matching_entries(entries, "FN")
            .into_iter()
            .map(|entry| Property::from_entry(entry, false))
            .collect::<Result<_, _>>()?;
        card.n = matching_entries(entries, "N")
            .into_iter()
            .map(Name::from_entry)
            .collect();
        card.bday = matching_entries(entries, "BDAY")
            .into_iter()
            .map(|entry| Property::from_entry(entry, false))
            .collect::<Result<_, _>>()?;
        card.anniversary = matching_entries(entries, "ANNIVERSARY")
            .into_iter()
            .map(|entry| Property::from_entry(entry, false))
            .collect::<Result<_, _>>()?;
        let gender_entries = matching_entries(entries, "GENDER");
        if let Some(entry) = gender_entries.first() {
            read_scalar_meta(&mut card, "gender", &entry.value, entry);
            card.gender = Some(entry.value.clone());
        }
        card.lang = matching_entries(entries, "LANG")
            .into_iter()
            .map(|entry| Property::from_entry(entry, false))
            .collect::<Result<_, _>>()?;
        card.org = matching_entries(entries, "ORG")
            .into_iter()
            .map(Organization::from_entry)
            .collect::<Result<_, _>>()?;
        card.adr = matching_entries(entries, "ADR")
            .into_iter()
            .map(Address::from_entry)
            .collect::<Result<_, _>>()?;
        card.tel = matching_entries(entries, "TEL")
            .into_iter()
            .map(|entry| Property::from_entry(entry, true))
            .collect::<Result<_, _>>()?;
        card.email = matching_entries(entries, "EMAIL")
            .into_iter()
            .map(|entry| Property::from_entry(entry, false))
            .collect::<Result<_, _>>()?;
        card.geo = matching_entries(entries, "GEO")
            .into_iter()
            .map(|entry| Property::from_entry(entry, true))
            .collect::<Result<_, _>>()?;
        card.key = matching_entries(entries, "KEY")
            .into_iter()
            .map(|entry| Property::from_entry(entry, true))
            .collect::<Result<_, _>>()?;
        card.tz = matching_entries(entries, "TZ")
            .into_iter()
            .map(|entry| Property::from_entry(entry, false))
            .collect::<Result<_, _>>()?;
        card.url = matching_entries(entries, "URL")
            .into_iter()
            .map(|entry| Property::from_entry(entry, true))
            .collect::<Result<_, _>>()?;
        card.note = matching_entries(entries, "NOTE")
            .into_iter()
            .map(|entry| Property::from_entry(entry, false))
            .collect::<Result<_, _>>()?;
        card.photo = matching_entries(entries, "PHOTO")
            .into_iter()
            .map(|entry| Property::from_entry(entry, true))
            .collect::<Result<_, _>>()?;
        card.x_ablabel = matching_entries(entries, "X-ABLABEL")
            .into_iter()
            .map(|entry| Property::from_entry(entry, false))
            .collect::<Result<_, _>>()?;
        card.x_label = matching_entries(entries, "X-LABEL")
            .into_iter()
            .map(|entry| Property::from_entry(entry, false))
            .collect::<Result<_, _>>()?;
        Ok(card)
    }

    fn to_component(&self) -> Result<Component, CardError> {
        let mut entries: Vec<Entry> = Vec::new();
        let mut push = |property: LineProperty| entries.push(Entry::Property(property));
        if let Some(version) = &self.version {
            let mut property = LineProperty {
                name: "VERSION".to_owned(),
                group: None,
                params: Vec::new(),
                value: text_value::escape(version),
            };
            if let Some((group, params)) = restore_scalar_meta(self, "version", version) {
                property.group = group;
                property.params = params;
            }
            push(property);
        }
        for property in &self.fn_ {
            push(property.to_entry("FN", false)?);
        }
        for name in &self.n {
            push(name.to_entry());
        }
        for property in &self.bday {
            push(property.to_entry("BDAY", false)?);
        }
        for property in &self.anniversary {
            push(property.to_entry("ANNIVERSARY", false)?);
        }
        if let Some(gender) = &self.gender {
            let mut property = LineProperty {
                name: "GENDER".to_owned(),
                group: None,
                params: Vec::new(),
                value: gender.clone(),
            };
            if let Some((group, params)) = restore_scalar_meta(self, "gender", gender) {
                property.group = group;
                property.params = params;
            }
            push(property);
        }
        for property in &self.lang {
            push(property.to_entry("LANG", false)?);
        }
        for organization in &self.org {
            push(organization.to_entry()?);
        }
        for address in &self.adr {
            push(address.to_entry()?);
        }
        for property in &self.tel {
            push(property.to_entry("TEL", true)?);
        }
        for property in &self.email {
            push(property.to_entry("EMAIL", false)?);
        }
        for property in &self.geo {
            push(property.to_entry("GEO", true)?);
        }
        for property in &self.key {
            push(property.to_entry("KEY", true)?);
        }
        for property in &self.tz {
            push(property.to_entry("TZ", false)?);
        }
        for property in &self.url {
            push(property.to_entry("URL", true)?);
        }
        for property in &self.note {
            push(property.to_entry("NOTE", false)?);
        }
        for property in &self.photo {
            push(property.to_entry("PHOTO", true)?);
        }
        for property in &self.x_ablabel {
            push(property.to_entry("X-ABLABEL", false)?);
        }
        for property in &self.x_label {
            push(property.to_entry("X-LABEL", false)?);
        }
        Ok(Component {
            name: "VCARD".to_owned(),
            entries,
        })
    }
}

/// Parses every top-level `BEGIN:VCARD` component in document order.
pub fn parse_cards(input: &str) -> Result<Vec<Card>, CardError> {
    let components = vobject::parse(input)?;
    components
        .iter()
        .filter(|component| component.name == "VCARD")
        .map(Card::from_component)
        .collect()
}

/// Serializes cards as consecutive `BEGIN:VCARD` components.
pub fn serialize_cards(cards: &[Card]) -> Result<String, CardError> {
    let components = cards
        .iter()
        .map(Card::to_component)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(vobject::serialize(&components)?)
}

//! Rust Store parity tests ported from the Ruby `Lutaml::Store` specs:
//! protocol digests/journal/conditional operations, integrity checksums and
//! repair, storage keys, manifests, model registration, predicates, queries,
//! the in-memory adapter, the LRU cache and BasicStore.

use lutaml_rs::store::adapter::{MemoryAdapter, MemoryConfig};
use lutaml_rs::store::basic_store::BasicStore;
use lutaml_rs::store::cache::Cache;
use lutaml_rs::store::integrity;
use lutaml_rs::store::manifest::{Manifest, ManifestEntry, ManifestFormat};
use lutaml_rs::store::predicate::Predicate;
use lutaml_rs::store::protocol::{Journal, ProtocolStore, StoreAdapter};
use lutaml_rs::store::query::{Order, Query};
use lutaml_rs::store::registry::{ModelRegistration, ModelRegistry, StorageKey};
use lutaml_rs::store::{capability, refusal, refusal_clause, StoreError, REFUSED_SURFACES};
use lutaml_rs::value::{ObjectMap, Value};
use std::path::PathBuf;

fn temp_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!(
        "lutaml-rs-store-{}-{}-{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    path
}

fn owned(expected: &[&str]) -> Vec<String> {
    expected.iter().map(|value| value.to_string()).collect()
}

fn record(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = ObjectMap::new();
    for (key, value) in pairs {
        map.insert(key, value);
    }
    Value::Object(map)
}

#[test]
fn storage_keys_split_at_the_first_single_colon() {
    let key = StorageKey::parse("MyClass:abc123");
    assert_eq!(key.class_name, "MyClass");
    assert_eq!(key.key_value, "abc123");
    assert_eq!(key.to_string(), "MyClass:abc123");

    let key = StorageKey::parse("MyModule::MyClass:abc123");
    assert_eq!(key.class_name, "MyModule::MyClass");
    assert_eq!(key.key_value, "abc123");

    let key = StorageKey::parse("MyModule::MyClass:http://example.com");
    assert_eq!(key.class_name, "MyModule::MyClass");
    assert_eq!(key.key_value, "http://example.com");
    assert_eq!(key.to_string(), "MyModule::MyClass:http://example.com");

    let key = StorageKey::parse("MyModule::MyClass");
    assert_eq!(key.class_name, "");
    assert_eq!(key.key_value, "MyModule::MyClass");
}

#[test]
fn protocol_digest_is_order_independent_sha256_over_canonical_bytes() {
    let digest = lutaml_rs::store::protocol::digest(&Value::string("a"));
    assert_eq!(
        digest,
        "sha256:ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb"
    );
    let first = record(vec![
        ("a", Value::number("1")),
        (
            "b",
            Value::Array(vec![Value::number("2"), Value::number("3")]),
        ),
    ]);
    let second = record(vec![
        (
            "b",
            Value::Array(vec![Value::number("2"), Value::number("3")]),
        ),
        ("a", Value::number("1")),
    ]);
    assert_eq!(
        lutaml_rs::store::protocol::digest(&first),
        lutaml_rs::store::protocol::digest(&second)
    );
    assert_ne!(
        lutaml_rs::store::protocol::digest(&Value::string("a")),
        lutaml_rs::store::protocol::digest(&Value::string("b"))
    );
    // nil canonicalizes to the empty byte string, and objects hash by their
    // key-sorted JSON.
    assert_eq!(
        lutaml_rs::store::protocol::canonical_bytes(&Value::Null),
        Vec::<u8>::new()
    );
    let object = record(vec![("b", Value::number("1")), ("a", Value::number("2"))]);
    assert_eq!(
        String::from_utf8(lutaml_rs::store::protocol::canonical_bytes(&object)).unwrap(),
        "{\"a\":2,\"b\":1}"
    );
}

#[test]
fn journal_numbers_records_and_persists_ndjson_across_opens() {
    let mut journal = Journal::new();
    let first = journal
        .append(
            "put",
            Some("RFC 8446".into()),
            Some("sha256:aa".into()),
            None,
        )
        .unwrap();
    let second = journal
        .append("delete", Some("RFC 8446".into()), None, None)
        .unwrap();
    assert_eq!((first.seq, second.seq), (1, 2));
    assert_eq!(first.generation, Some(1));
    let wire = first.to_value();
    let keys: Vec<&str> = wire.as_object().unwrap().keys().collect();
    assert_eq!(keys, vec!["seq", "key", "digest", "op", "generation"]);
    // Tombstone keeps key and null digest/generation fields.
    let tombstone = second.to_value();
    assert_eq!(tombstone.get("key"), Some(&Value::string("RFC 8446")));
    assert_eq!(tombstone.get("digest"), Some(&Value::Null));
    assert_eq!(tombstone.get("op"), Some(&Value::string("delete")));

    let path = temp_path("journal.ndjson");
    let mut file_journal = Journal::with_path(&path);
    file_journal
        .append("put", Some("k".into()), Some("sha256:aa".into()), None)
        .unwrap();
    file_journal
        .append("put", Some("k2".into()), Some("sha256:bb".into()), None)
        .unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().count(), 2);
    let reopened = Journal::with_path(&path);
    assert_eq!(reopened.last_seq().unwrap(), 2);
    let keys: Vec<String> = reopened
        .entries(0)
        .unwrap()
        .into_iter()
        .filter_map(|entry| entry.key)
        .collect();
    assert_eq!(keys, owned(&["k", "k2"]));
    assert_eq!(
        reopened
            .entries(1)
            .unwrap()
            .into_iter()
            .map(|entry| entry.seq)
            .collect::<Vec<_>>(),
        vec![2]
    );
    let mut reopened = Journal::with_path(&path);
    assert_eq!(
        reopened
            .append("put", Some("k3".into()), Some("sha256:cc".into()), None)
            .unwrap()
            .seq,
        3
    );

    let mut journal = Journal::new();
    journal
        .append("put", Some("k".into()), Some("sha256:aa".into()), None)
        .unwrap();
    journal.bump_generation(None).unwrap();
    assert_eq!(journal.generation().unwrap(), 2);
    let entries = journal.entries(0).unwrap();
    assert!(entries.last().unwrap().is_generation_marker());
    assert_eq!(
        journal
            .append("put", Some("k".into()), Some("sha256:bb".into()), None)
            .unwrap()
            .generation,
        Some(2)
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn protocol_store_stamps_conditional_ops_tombstones_and_generations() {
    let journal = Journal::new();
    let mut store = ProtocolStore::new(MemoryAdapter::new(), journal).unwrap();
    let first = store.put("k", Value::string("a")).unwrap();
    assert_eq!(
        first.digest.as_deref(),
        Some(lutaml_rs::store::protocol::digest(&Value::string("a")).as_str())
    );
    assert_eq!(first.revision, 1);
    let second = store.put("k", Value::string("b")).unwrap();
    assert_eq!(second.revision, 2);
    assert_eq!(store.revision("k"), Some(&second));
    assert_eq!(
        store.digest("k"),
        Some(lutaml_rs::store::protocol::digest(&Value::string("b")))
    );
    assert_eq!(store.get("k"), Some(Value::string("b")));

    let rev = store.put("k", Value::string("a")).unwrap();
    let digest = rev.digest.clone().unwrap();
    assert_eq!(store.get_if_changed("k", &digest), None);
    assert_eq!(
        store.get_if_changed("k", "sha256:other"),
        Some(Value::string("a"))
    );
    let next = store
        .put_if_unchanged("k", Value::string("b"), Some(&digest))
        .unwrap();
    assert_eq!(next.revision, rev.revision + 1);
    let error = store
        .put_if_unchanged("k", Value::string("c"), Some(&digest))
        .unwrap_err();
    assert!(matches!(error, StoreError::Conflict(_)));
    assert!(error.to_string().contains("digest conflict"));

    store
        .put_if_unchanged("new", Value::string("x"), None)
        .unwrap();
    assert!(matches!(
        store.put_if_unchanged("new", Value::string("y"), None),
        Err(StoreError::Conflict(_))
    ));

    let tombstone = store.delete("k").unwrap();
    assert_eq!(tombstone.digest, None);
    assert_eq!(tombstone.revision, rev.revision + 2);
    let entry = store.journal_entries(0).unwrap().pop().unwrap();
    assert!(entry.is_delete());
    assert_eq!(entry.key.as_deref(), Some("k"));
    assert_eq!(entry.digest, None);
    assert_eq!(store.get("k"), None);

    let marker = store.bump_generation().unwrap();
    assert_eq!(store.generation(), 2);
    assert!(marker.is_generation_marker());
    store.put("k", Value::string("b")).unwrap();
    assert_eq!(
        store.journal_entries(0).unwrap().last().unwrap().generation,
        Some(2)
    );
}

#[test]
fn protocol_store_replays_a_file_journal_and_continues_revisions() {
    let path = temp_path("replay.ndjson");
    {
        let mut store =
            ProtocolStore::new(MemoryAdapter::new(), Journal::with_path(&path)).unwrap();
        store.put("k", Value::string("a")).unwrap();
        store.put("k2", Value::string("b")).unwrap();
        store.bump_generation().unwrap();
    }
    let mut reopened = ProtocolStore::new(MemoryAdapter::new(), Journal::with_path(&path)).unwrap();
    assert_eq!(reopened.generation(), 2);
    assert_eq!(reopened.revision("k").unwrap().revision, 1);
    assert_eq!(
        reopened.digest("k"),
        Some(lutaml_rs::store::protocol::digest(&Value::string("a")))
    );
    assert_eq!(reopened.put("k", Value::string("c")).unwrap().revision, 2);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn integrity_checksums_metadata_verification_and_repair_match_ruby() {
    let data = b"Hello, World!";
    assert_eq!(
        integrity::calculate_checksum(data, "sha256").unwrap(),
        "dffd6021bb2bd5b0af676290809ec3a53191dd81c7f70a4b28688a362182986f"
    );
    assert_eq!(
        integrity::calculate_checksum(data, "md5").unwrap(),
        "65a8e27d8879283831b664bd8b7f0ad4"
    );
    assert_eq!(
        integrity::calculate_checksum(data, "sha1").unwrap(),
        "0a0a9f2a6772942557ab5355d76af442f8f65e01"
    );
    assert!(matches!(
        integrity::calculate_checksum(data, "unsupported"),
        Err(StoreError::UnsupportedAlgorithm(_))
    ));
    let correct = integrity::calculate_checksum(data, "sha256").unwrap();
    assert!(integrity::verify_checksum(data, &correct, "sha256").unwrap());
    let error = integrity::verify_checksum(data, "incorrect", "sha256").unwrap_err();
    assert!(matches!(error, StoreError::ChecksumMismatch(_)));
    assert!(error.to_string().contains("Checksum mismatch"));

    let metadata = integrity::create_integrity_metadata(data, "sha256").unwrap();
    assert_eq!(metadata.checksum, correct);
    assert_eq!(metadata.algorithm, "sha256");
    assert_eq!(metadata.size, data.len());
    assert_eq!(metadata.version, "1.0");
    assert!(metadata.created_at.ends_with('Z'));
    let value = metadata.to_value();
    assert!(integrity::verify_integrity_metadata(data, &value).unwrap());
    let mut bad_size = metadata.to_value();
    bad_size
        .as_object_mut()
        .unwrap()
        .insert("size", Value::number("999"));
    let error = integrity::verify_integrity_metadata(data, &bad_size).unwrap_err();
    assert!(matches!(error, StoreError::Corruption(_)));
    assert!(error.to_string().contains("Size mismatch"));
    let mut bad_checksum = metadata.to_value();
    bad_checksum
        .as_object_mut()
        .unwrap()
        .insert("checksum", Value::string("invalid"));
    assert!(matches!(
        integrity::verify_integrity_metadata(data, &bad_checksum),
        Err(StoreError::ChecksumMismatch(_))
    ));
    assert!(integrity::verify_integrity_metadata(
        data,
        &Value::object(std::iter::empty::<(&str, Value)>())
    )
    .unwrap());

    assert_eq!(
        integrity::repair_data("Hello, Wor\0ld!", Some("Hello, World!")),
        "Hello, World!"
    );
    assert_eq!(
        integrity::repair_data("Hello, Wor\0ld!", None),
        "Hello, World!"
    );
    assert_eq!(
        integrity::repair_data("{\"key\": \"value\"", None),
        "{\"key\": \"value\"}"
    );
    assert_eq!(
        integrity::repair_data("[\"item1\", \"item2\"", None),
        "[\"item1\", \"item2\"]"
    );
    assert!(integrity::valid_data("Hello, World!"));
    assert!(!integrity::valid_data(""));
    assert!(!integrity::valid_data("a\0b"));
}

#[test]
fn manifest_entries_digests_and_encoding_round_trip() {
    let body = b"body";
    let mut entry = ManifestEntry::new("key", "dir/key.yaml");
    entry.digest = Some(ManifestEntry::digest_for(body));
    assert!(entry.matches(body));
    assert!(!entry.matches(b"other"));
    let no_digest = ManifestEntry::new("k2", "k2");
    assert!(no_digest.matches(b"anything"));

    let mut entry_shard = ManifestEntry::new("k3", "k3");
    entry_shard.shard = Some(2);
    let manifest = Manifest::build(
        vec![entry.clone(), entry_shard],
        Some("2024-01-01T00:00:00Z".into()),
        4,
    );
    assert_eq!(manifest.version, 1);
    assert_eq!(manifest.count, 2);
    assert_eq!(manifest.keys(), vec!["key", "k3"]);
    assert!(manifest.key("key"));
    assert!(!manifest.key("missing"));
    assert_eq!(manifest.entry_for("key"), Some(&entry));
    assert!(manifest.shard_of_declared());

    let json = manifest.to_json().unwrap();
    let parsed = Manifest::parse(&json, ManifestFormat::Json).unwrap();
    assert_eq!(parsed, manifest);
    let yaml = manifest.to_yaml().unwrap();
    let parsed_yaml = Manifest::parse(&yaml, ManifestFormat::Yaml).unwrap();
    assert_eq!(parsed_yaml.keys(), manifest.keys());
    assert_eq!(parsed_yaml.entries[1].shard, Some(2));
}

#[test]
fn model_registry_extracts_keys_polymorphism_and_storage_keys() {
    let registration = ModelRegistration::new("Item", "id");
    let item = record(vec![
        ("id", Value::string("abc")),
        ("name", Value::string("Alpha")),
    ]);
    assert_eq!(registration.extract_key(&item).unwrap(), "abc");
    assert_eq!(
        registration.generate_storage_key(&item).unwrap(),
        StorageKey::new("Item", "abc")
    );
    assert!(!registration.polymorphic());
    assert!(registration.matches_model("Item"));
    assert!(!registration.matches_model("Other"));
    assert!(matches!(
        registration.extract_key(&record(vec![("name", Value::string("x"))])),
        Err(StoreError::InvalidKey(_))
    ));

    let polymorphic = ModelRegistration::new("Base", "id").with_polymorphic_class_key("kind");
    let child = record(vec![
        ("id", Value::number("5")),
        ("kind", Value::string("Child")),
    ]);
    assert!(polymorphic.polymorphic());
    assert_eq!(polymorphic.extract_polymorphic_class(&child), "Child");
    assert_eq!(
        polymorphic
            .generate_storage_key(&child)
            .unwrap()
            .to_string(),
        "Child:5"
    );
    assert_eq!(
        polymorphic
            .generate_storage_key_from_value("9", Some("Other"))
            .to_string(),
        "Other:9"
    );

    let mut registry = ModelRegistry::new(vec![registration]);
    assert!(registry.registered("Item"));
    assert_eq!(registry.count(), 1);
    assert_eq!(registry.registration_for("Item").unwrap().key_field, "id");
    let error = registry.registration_for("Missing").unwrap_err();
    assert!(matches!(error, StoreError::ModelNotRegistered(_)));
    assert_eq!(registry.registered_models(), vec!["Item"]);
    registry.clear();
    assert!(registry.is_empty());
}

fn query_adapter() -> MemoryAdapter {
    let mut adapter = MemoryAdapter::new();
    let items = [
        ("1", "Alpha", "published", "2020", "85.0"),
        ("2", "Beta", "draft", "2021", "92.5"),
        ("3", "Gamma", "published", "2023", "78.0"),
        ("4", "Delta", "archived", "2019", "95.0"),
        ("5", "Epsilon", "published", "2024", "88.0"),
    ];
    for (id, name, status, year, score) in items {
        adapter.set(
            &format!("Item:{id}"),
            record(vec![
                ("id", Value::string(id)),
                ("name", Value::string(name)),
                ("status", Value::string(status)),
                ("year", Value::number(year)),
                ("score", Value::number(score)),
            ]),
        );
    }
    adapter.set(
        "Other:1",
        record(vec![
            ("id", Value::string("1")),
            ("name", Value::string("Nope")),
        ]),
    );
    adapter
}

fn names(records: Vec<Value>) -> Vec<String> {
    records
        .into_iter()
        .map(|record| {
            record
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        })
        .collect()
}

#[test]
fn predicates_match_ruby_semantics() {
    let data = record(vec![
        ("status", Value::string("published")),
        ("year", Value::number("2023")),
        ("score", Value::number("95")),
        ("name", Value::string("ISO 9001")),
    ]);
    assert!(Predicate::equal("status", Value::string("published")).matches(&data));
    assert!(!Predicate::not("status", Value::string("published")).matches(&data));
    assert!(Predicate::gt("year", Value::number("2020")).matches(&data));
    assert!(!Predicate::gt("year", Value::number("2023")).matches(&data));
    assert!(Predicate::gte("year", Value::number("2023")).matches(&data));
    assert!(Predicate::lt("year", Value::number("2025")).matches(&data));
    assert!(Predicate::lte("year", Value::number("2023")).matches(&data));
    assert!(
        Predicate::between("year", Value::number("2020"), Value::number("2024")).matches(&data)
    );
    assert!(
        !Predicate::between("year", Value::number("2024"), Value::number("2025")).matches(&data)
    );
    assert!(Predicate::in_values(
        "status",
        vec![Value::string("draft"), Value::string("published")]
    )
    .matches(&data));
    assert!(Predicate::matches_pattern("name", "ISO")
        .unwrap()
        .matches(&data));
    assert!(!Predicate::matches_pattern("name", "IEC")
        .unwrap()
        .matches(&data));
    assert!(Predicate::nil("missing").matches(&data));
    assert!(!Predicate::not_nil("missing").matches(&data));
    assert!(Predicate::not_nil("status").matches(&data));
    // Negation round trips.
    let equal = Predicate::equal("status", Value::string("published"));
    assert_eq!(
        equal.negate(),
        Predicate::not("status", Value::string("published"))
    );
    assert_eq!(equal.negate().negate(), equal);
    let between = Predicate::between("year", Value::number("2020"), Value::number("2024"));
    assert!(between
        .negate()
        .matches(&record(vec![("year", Value::number("2025"))])));
    // Nil handling.
    let with_nil = record(vec![("year", Value::Null)]);
    assert!(!Predicate::gt("year", Value::number("2020")).matches(&with_nil));
    assert!(!Predicate::in_values("year", vec![Value::number("1")]).matches(&with_nil));
    assert!(Predicate::nil("year").matches(&with_nil));
    // build_from_hash: arrays become membership, scalars equality.
    let conditions = ObjectMap::from_pairs([
        (
            "status",
            Value::Array(vec![Value::string("draft"), Value::string("published")]),
        ),
        ("year", Value::number("2023")),
    ]);
    let built = Predicate::build_from_hash(&conditions);
    assert_eq!(built.len(), 2);
    assert!(matches!(built[0], Predicate::In { .. }));
    assert!(matches!(built[1], Predicate::Equal { .. }));
}

#[test]
fn query_filters_sorts_paginates_and_aggregates() {
    let adapter = query_adapter();
    let query = Query::new("Item");
    assert_eq!(query.count(&adapter), 5);
    assert_eq!(
        names(
            query
                .where_eq("status", Value::string("published"))
                .to_a(&adapter)
        ),
        vec!["Alpha", "Gamma", "Epsilon"]
    );
    assert_eq!(
        names(
            query
                .where_between("year", Value::number("2020"), Value::number("2023"))
                .to_a(&adapter)
        ),
        vec!["Alpha", "Beta", "Gamma"]
    );
    assert_eq!(
        names(
            query
                .where_in(
                    "status",
                    vec![Value::string("draft"), Value::string("archived")]
                )
                .to_a(&adapter)
        ),
        vec!["Beta", "Delta"]
    );
    assert_eq!(
        names(
            query
                .where_eq("status", Value::string("published"))
                .where_between("year", Value::number("2023"), Value::number("2024"))
                .to_a(&adapter)
        ),
        vec!["Gamma", "Epsilon"]
    );
    assert_eq!(
        names(
            query
                .where_predicate(Predicate::gt("year", Value::number("2021")))
                .to_a(&adapter)
        ),
        vec!["Gamma", "Epsilon"]
    );
    assert!(query
        .where_eq("status", Value::string("nonexistent"))
        .to_a(&adapter)
        .is_empty());

    assert_eq!(
        names(
            query
                .where_eq("status", Value::string("published"))
                .not_conditions(&ObjectMap::from_pairs([(
                    "year",
                    Value::Array(vec![Value::number("2023"), Value::number("2024")]),
                )]))
                .to_a(&adapter)
        ),
        vec!["Alpha"]
    );
    assert_eq!(
        names(
            query
                .not_eq("status", Value::string("published"))
                .to_a(&adapter)
        ),
        vec!["Beta", "Delta"]
    );

    assert_eq!(
        names(query.order(Order::asc("name")).to_a(&adapter)),
        vec!["Alpha", "Beta", "Delta", "Epsilon", "Gamma"]
    );
    assert_eq!(
        names(query.order(Order::desc("name")).to_a(&adapter)),
        vec!["Gamma", "Epsilon", "Delta", "Beta", "Alpha"]
    );
    assert_eq!(
        names(query.order(Order::asc("name")).limit(3).to_a(&adapter)),
        vec!["Alpha", "Beta", "Delta"]
    );
    assert_eq!(
        names(query.order(Order::asc("name")).offset(2).to_a(&adapter)),
        vec!["Delta", "Epsilon", "Gamma"]
    );
    assert_eq!(
        names(
            query
                .order(Order::asc("name"))
                .limit(2)
                .offset(1)
                .to_a(&adapter)
        ),
        vec!["Beta", "Delta"]
    );
    assert_eq!(
        names(
            query
                .order(Order::asc("name"))
                .reverse_order()
                .to_a(&adapter)
        ),
        vec!["Gamma", "Epsilon", "Delta", "Beta", "Alpha"]
    );
    assert_eq!(
        query
            .order(Order::asc("name"))
            .first(&adapter)
            .unwrap()
            .get("name"),
        Some(&Value::string("Alpha"))
    );
    assert_eq!(
        query
            .order(Order::asc("name"))
            .last(&adapter)
            .unwrap()
            .get("name"),
        Some(&Value::string("Gamma"))
    );
    assert!(query
        .where_eq("status", Value::string("none"))
        .first(&adapter)
        .is_none());
    assert_eq!(
        query
            .where_eq("status", Value::string("published"))
            .count(&adapter),
        3
    );
    assert!(query.exists(&adapter));
    assert!(!query
        .where_eq("status", Value::string("none"))
        .exists(&adapter));
    assert!(!query.one(&adapter));
    assert!(query.many(&adapter));
    assert_eq!(
        names(query.order(Order::asc("year")).limit(1).to_a(&adapter)),
        vec!["Delta"]
    );
    assert_eq!(
        query.pluck(&adapter, "name"),
        vec![
            Value::string("Alpha"),
            Value::string("Beta"),
            Value::string("Gamma"),
            Value::string("Delta"),
            Value::string("Epsilon"),
        ]
    );
    assert!((query.average(&adapter, "score") - 87.7).abs() < 1e-9);
    assert_eq!(query.sum(&adapter, "score"), 438.5);
    assert_eq!(
        query
            .minimum(&adapter, "score")
            .as_ref()
            .and_then(|record| record.get("score")),
        Some(&Value::number("78.0"))
    );
    assert_eq!(
        query
            .minimum(&adapter, "score")
            .as_ref()
            .and_then(|record| record.get("name")),
        Some(&Value::string("Gamma"))
    );
    assert_eq!(
        query
            .maximum(&adapter, "score")
            .as_ref()
            .and_then(|record| record.get("score")),
        Some(&Value::number("95.0"))
    );
    assert_eq!(
        query
            .maximum(&adapter, "score")
            .as_ref()
            .and_then(|record| record.get("name")),
        Some(&Value::string("Delta"))
    );
    assert_eq!(
        query.distinct(&adapter, Some("status")),
        vec![
            Value::string("published"),
            Value::string("draft"),
            Value::string("archived"),
        ]
    );
}

#[test]
fn memory_adapter_bounds_entries_and_supports_bulk_operations() {
    let mut adapter = MemoryAdapter::with_config(MemoryConfig {
        max_entries: Some(3),
        ..Default::default()
    });
    for key in ["a", "b", "c", "d"] {
        adapter.set(key, Value::string(key));
    }
    assert_eq!(adapter.keys(), owned(&["b", "c", "d"]));
    adapter.set("b", Value::string("b2"));
    assert_eq!(adapter.keys(), owned(&["b", "c", "d"]));
    assert_eq!(adapter.get("b"), Some(Value::string("b2")));
    assert_eq!(adapter.size(), 3);
    assert!(adapter.delete("c"));
    assert!(!adapter.delete("missing"));
    assert!(!adapter.exists("c"));
    assert!(adapter.exists("b"));
    let bulk = adapter.bulk_get(&["b", "missing"]);
    assert_eq!(bulk.get("b"), Some(&Value::string("b2")));
    assert_eq!(bulk.get("missing"), Some(&Value::Null));
    let mut bounded = MemoryAdapter::with_config(MemoryConfig {
        max_entries: Some(2),
        ..Default::default()
    });
    bounded.bulk_set(
        vec![
            ("a".into(), Value::number("1")),
            ("b".into(), Value::number("2")),
            ("c".into(), Value::number("3")),
        ],
        None,
    );
    assert_eq!(bounded.keys(), owned(&["b", "c"]));
    assert_eq!(bounded.clear(), 2);
    assert_eq!(bounded.size(), 0);

    let mut adapter = MemoryAdapter::new();
    for index in 0..50 {
        adapter.set(&format!("k{index}"), Value::number(index.to_string()));
    }
    assert_eq!(adapter.size(), 50);
    adapter.set("x", Value::number("1"));
    assert_eq!(
        adapter.update("x", |old| match old {
            Some(Value::Number(text)) => {
                Value::number((text.parse::<i64>().unwrap() + 1).to_string())
            }
            _ => Value::number("0"),
        }),
        Value::number("2")
    );
    assert_eq!(adapter.get("x"), Some(Value::number("2")));
}

#[test]
fn cache_is_lru_and_expires_entries() {
    let mut cache = Cache::new(2, None);
    cache.set("a", Value::number("1"));
    cache.set("b", Value::number("2"));
    assert_eq!(cache.get("a"), Some(Value::number("1")));
    cache.set("c", Value::number("3"));
    // `b` was least recently used and is evicted.
    assert_eq!(cache.get("b"), None);
    assert_eq!(cache.get("a"), Some(Value::number("1")));
    assert_eq!(cache.get("c"), Some(Value::number("3")));
    assert_eq!(cache.size(), 2);
    assert!(cache.exists("a"));
    assert!(cache.delete("a"));
    assert!(!cache.delete("a"));
    assert!(!cache.exists("a"));
    cache.clear();
    assert_eq!(cache.size(), 0);

    let mut ttl_cache = Cache::new(10, Some(0.0));
    ttl_cache.set("expired", Value::string("v"));
    assert_eq!(ttl_cache.get("expired"), None);
    assert!(!ttl_cache.exists("expired"));
    assert_eq!(ttl_cache.cleanup_expired(), 1);
}

#[test]
fn basic_store_reads_through_cache_and_executes_queries() {
    let mut store = BasicStore::new();
    store.set("k", Value::string("a"));
    assert_eq!(store.get("k"), Some(Value::string("a")));
    // Read-through cache fills on miss.
    let cache_hit = store.get("k").unwrap();
    assert_eq!(cache_hit, Value::string("a"));
    assert!(store
        .events()
        .iter()
        .any(|event| event.source.as_deref() == Some("cache")));
    assert!(store.exists("k"));
    assert_eq!(store.size(), 1);
    assert_eq!(store.keys(), owned(&["k"]));
    assert_eq!(
        store.update("k", |_old| Value::string("b")),
        Value::string("b")
    );
    assert_eq!(store.get("k"), Some(Value::string("b")));
    assert!(store.delete("k"));
    assert!(!store.exists("k"));
    store.set("a", Value::number("1"));
    store.set("b", Value::number("2"));
    let bulk = store.bulk_get(&["a", "b", "c"]);
    assert_eq!(bulk.get("a"), Some(&Value::number("1")));
    assert_eq!(bulk.get("c"), Some(&Value::Null));
    store.bulk_set(vec![("c".into(), Value::number("3"))]);
    assert_eq!(store.size(), 3);
    let deleted = store.bulk_delete(&["a", "c"]);
    assert_eq!(deleted.get("a"), Some(&Value::Bool(true)));
    assert_eq!(deleted.get("c"), Some(&Value::Bool(true)));
    assert_eq!(store.size(), 1);
    assert_eq!(store.clear(), 1);
    assert_eq!(store.size(), 0);

    // Model records stored under StorageKey entries are queryable.
    let mut store = BasicStore::new();
    for (id, name, status) in [("1", "Alpha", "published"), ("2", "Beta", "draft")] {
        store.set(
            &format!("Item:{id}"),
            record(vec![
                ("id", Value::string(id)),
                ("name", Value::string(name)),
                ("status", Value::string(status)),
            ]),
        );
    }
    let results = store.execute_query(
        &store
            .query("Item")
            .where_eq("status", Value::string("published")),
    );
    assert_eq!(names(results), vec!["Alpha"]);
    assert_eq!(store.query("Item").count(&store), 2);
}

#[test]
fn store_capabilities_and_refusals_are_classified() {
    assert!(capability("store.protocol.journal"));
    assert!(capability("store.query"));
    assert!(capability("store.adapter.memory"));
    assert!(!capability("store.adapter.sqlite"));
    assert!(refusal("store.adapter.filesystem").is_some());
    assert!(refusal("store.database_store").is_some());
    assert!(refusal("store.nope").is_none());
    // Every named host boundary is a registered capability refusal clause
    // and a library matrix entry, not a silent refusal.
    for (surface, _) in REFUSED_SURFACES {
        let clause = refusal_clause(surface)
            .unwrap_or_else(|| panic!("missing capability clause for {surface}"));
        assert_eq!(clause.id, *surface);
        let entry = lutaml_rs::capability::lookup(surface)
            .unwrap_or_else(|| panic!("missing library capability entry for {surface}"));
        assert_eq!(
            entry.status,
            lutaml_rs::capability::CapabilityStatus::RubyHostOnly,
            "{surface}"
        );
        assert_eq!(entry.clause.unwrap().id, *surface);
        assert!(!entry.scope.is_empty());
    }
    for supported in [
        "store.protocol",
        "store.integrity",
        "store.manifest",
        "store.registry",
        "store.predicate-query",
        "store.memory-adapter",
    ] {
        let entry = lutaml_rs::capability::lookup(supported).unwrap();
        assert_eq!(
            entry.status,
            lutaml_rs::capability::CapabilityStatus::Supported,
            "{supported}"
        );
    }
}

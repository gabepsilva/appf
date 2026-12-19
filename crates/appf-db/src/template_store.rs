use std::collections::BTreeMap;

use appf_core::sha256::sha256;
use appf_core::{Error, Result};
use serde_json::Value;
use yrs::{Any, Doc, Map, MapPrelim, MapRef, Out, ReadTxn, Transact, TransactionMut};

const PROJECTION: &str = "row_templates";
const PROJECTION_HASH: &str = "row_templates_projection_sha256";
const RECORD_PREFIX: &str = "row_template_v2:";
const DEFAULT_TEMPLATE: &str = "default_row_template";

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Registry {
    projection: String,
    projection_hash: Option<String>,
    entries: BTreeMap<String, Option<Value>>,
    default: String,
}

pub fn id_of(record: &Value) -> &str {
    record
        .get("template_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn is_record(value: &Value) -> bool {
    value.is_object() && value.get("template_id").is_some_and(Value::is_string)
}

fn hash_of(projection: &str) -> String {
    sha256(projection.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn metas_of<T: ReadTxn>(root: &MapRef, txn: &T) -> Option<MapRef> {
    let Some(Out::YMap(database)) = root.get(txn, "database") else {
        return None;
    };
    match database.get(txn, "metas") {
        Some(Out::YMap(metas)) => Some(metas),
        _ => None,
    }
}

impl Registry {
    pub fn read(doc: &Doc) -> Registry {
        let root = doc.get_or_insert_map("data");
        let txn = doc.transact();
        let mut registry = Registry::default();
        let Some(metas) = metas_of(&root, &txn) else {
            return registry;
        };
        for (key, value) in metas.iter(&txn) {
            let Out::Any(Any::String(text)) = value else {
                continue;
            };
            match key {
                PROJECTION => registry.projection = text.to_string(),
                PROJECTION_HASH => registry.projection_hash = Some(text.to_string()),
                DEFAULT_TEMPLATE => registry.default = text.to_string(),
                _ => {
                    if let Some(id) = key.strip_prefix(RECORD_PREFIX) {
                        registry.keep_entry(id, &text);
                    }
                }
            }
        }
        registry
    }

    fn keep_entry(&mut self, id: &str, text: &str) {
        match serde_json::from_str::<Value>(text) {
            Ok(Value::Null) => {
                self.entries.insert(id.to_string(), None);
            }
            Ok(record) if is_record(&record) && id_of(&record) == id => {
                self.entries.insert(id.to_string(), Some(record));
            }
            _ => {}
        }
    }

    fn listed(&self) -> Vec<Value> {
        match serde_json::from_str::<Value>(&self.projection) {
            Ok(Value::Array(items)) => items.into_iter().filter(is_record).collect(),
            _ => Vec::new(),
        }
    }

    fn written_by_an_older_app(&self) -> bool {
        self.projection_hash
            .as_ref()
            .is_some_and(|hash| *hash != hash_of(&self.projection))
    }

    pub fn records(&self) -> Vec<Value> {
        let listed = self.listed();
        if self.written_by_an_older_app() {
            return listed;
        }
        let mut entries = self.entries.clone();
        let mut merged = Vec::new();
        for record in listed {
            match entries.remove(id_of(&record)) {
                Some(None) => {}
                Some(Some(changed)) => merged.push(changed),
                None => merged.push(record),
            }
        }
        merged.extend(entries.into_values().flatten());
        merged
    }

    fn before_writing(&self) -> BTreeMap<String, Option<Value>> {
        let mut previous: BTreeMap<String, Option<Value>> = self
            .records()
            .into_iter()
            .map(|record| (id_of(&record).to_string(), Some(record)))
            .collect();
        if self.written_by_an_older_app() {
            previous.extend(self.entries.clone());
        }
        previous
    }

    pub fn default_id(&self) -> &str {
        &self.default
    }
}

fn metas_to_write(root: &MapRef, txn: &mut TransactionMut) -> Result<MapRef> {
    let Some(Out::YMap(database)) = root.get(txn, "database") else {
        return Err(Error::Other(
            "The collab holds no database, so appf cannot write its row templates.".into(),
        ));
    };
    Ok(match database.get(txn, "metas") {
        Some(Out::YMap(metas)) => metas,
        _ => database.insert(txn, "metas", MapPrelim::default()),
    })
}

pub fn write_default(doc: &Doc, default: &str) -> Result<()> {
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    metas_to_write(&root, &mut txn)?.insert(&mut txn, DEFAULT_TEMPLATE, default);
    Ok(())
}

pub fn write_records(doc: &Doc, records: &[Value], default: Option<&str>) -> Result<()> {
    let registry = Registry::read(doc);
    let mut previous = registry.before_writing();
    let projection = serde_json::to_string(records)
        .map_err(|e| Error::Other(format!("The row templates cannot be written: {e}")))?;
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let metas = metas_to_write(&root, &mut txn)?;
    for record in records {
        let id = id_of(record);
        if previous.remove(id).flatten().as_ref() != Some(record) {
            metas.insert(&mut txn, format!("{RECORD_PREFIX}{id}"), record.to_string());
        }
    }
    for (id, record) in previous {
        if record.is_some() {
            metas.insert(&mut txn, format!("{RECORD_PREFIX}{id}"), "null");
        }
    }
    if projection != registry.projection || registry.written_by_an_older_app() {
        metas.insert(&mut txn, PROJECTION_HASH, hash_of(&projection));
        metas.insert(&mut txn, PROJECTION, projection);
    }
    if let Some(default) = default {
        if registry.default != default {
            metas.insert(&mut txn, DEFAULT_TEMPLATE, default);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use yrs::updates::decoder::Decode;
    use yrs::{StateVector, Update};

    fn record(id: &str, name: &str) -> Value {
        json!({"template_id": id, "name": name, "doc_view_id": format!("doc-{id}")})
    }

    fn database(metas: &[(&str, &str)]) -> Doc {
        let doc = Doc::new();
        let root = doc.get_or_insert_map("data");
        let mut txn = doc.transact_mut();
        let database = root.insert(&mut txn, "database", MapPrelim::default());
        let map = database.insert(&mut txn, "metas", MapPrelim::default());
        for (key, value) in metas {
            map.insert(&mut txn, *key, *value);
        }
        drop(txn);
        doc
    }

    fn meta(doc: &Doc, key: &str) -> Option<String> {
        let root = doc.get_or_insert_map("data");
        let txn = doc.transact();
        match metas_of(&root, &txn)?.get(&txn, key) {
            Some(Out::Any(Any::String(text))) => Some(text.to_string()),
            _ => None,
        }
    }

    fn names(records: &[Value]) -> Vec<&str> {
        records
            .iter()
            .map(|record| record["name"].as_str().unwrap_or_default())
            .collect()
    }

    fn with_hash(projection: &str) -> Vec<(&str, String)> {
        vec![
            (PROJECTION, projection.to_string()),
            (PROJECTION_HASH, hash_of(projection)),
        ]
    }

    #[test]
    fn the_fingerprint_is_the_sha256_of_the_list_in_lowercase_hex() {
        assert_eq!(
            hash_of("[]"),
            "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945"
        );
    }

    #[test]
    fn a_database_without_templates_or_with_a_broken_list_has_none() {
        assert!(Registry::read(&Doc::new()).records().is_empty());
        let broken = database(&[(PROJECTION, "not json")]);
        assert!(Registry::read(&broken).records().is_empty());
    }

    #[test]
    fn the_list_gives_the_order_and_a_record_of_its_own_goes_over_the_listed_one() {
        let listed = json!([record("a", "A"), record("b", "B"), record("d", "D")]).to_string();
        let changed = record("b", "B changed").to_string();
        let added = record("c", "C").to_string();
        let mut metas: Vec<(&str, String)> = with_hash(&listed);
        metas.push(("row_template_v2:b", changed));
        metas.push(("row_template_v2:d", "null".to_string()));
        metas.push(("row_template_v2:c", added));
        metas.push(("row_template_v2:x", "{broken".to_string()));
        metas.push(("row_template_v2:y", record("z", "Other id").to_string()));
        let metas: Vec<(&str, &str)> = metas.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let registry = Registry::read(&database(&metas));
        assert_eq!(names(&registry.records()), ["A", "B changed", "C"]);
    }

    #[test]
    fn a_list_an_older_app_wrote_after_the_records_wins_over_them() {
        let listed = json!([record("a", "A")]).to_string();
        let doc = database(&[
            (PROJECTION, &listed),
            (PROJECTION_HASH, &hash_of("[]")),
            ("row_template_v2:b", &record("b", "B").to_string()),
        ]);
        assert_eq!(names(&Registry::read(&doc).records()), ["A"]);
    }

    #[test]
    fn writing_stores_a_record_per_changed_template_the_list_and_its_fingerprint() {
        let listed = json!([record("a", "A"), record("b", "B")]).to_string();
        let metas = with_hash(&listed);
        let metas: Vec<(&str, &str)> = metas.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let doc = database(&metas);
        let wanted = vec![record("a", "A"), record("c", "C")];
        write_records(&doc, &wanted, None).unwrap();
        assert_eq!(meta(&doc, "row_template_v2:a"), None);
        assert_eq!(meta(&doc, "row_template_v2:b").as_deref(), Some("null"));
        let stored: Value =
            serde_json::from_str(&meta(&doc, "row_template_v2:c").unwrap()).unwrap();
        assert_eq!(stored, record("c", "C"));
        let projection = meta(&doc, PROJECTION).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&projection).unwrap(),
            json!(wanted)
        );
        assert_eq!(meta(&doc, PROJECTION_HASH), Some(hash_of(&projection)));
        assert_eq!(Registry::read(&doc).records(), wanted);
        assert_eq!(meta(&doc, DEFAULT_TEMPLATE), None);
    }

    #[test]
    fn writing_the_same_templates_again_changes_nothing() {
        let doc = database(&[]);
        let wanted = vec![record("a", "A")];
        write_records(&doc, &wanted, Some("a")).unwrap();
        let before = doc.transact().state_vector();
        write_records(&doc, &wanted, None).unwrap();
        let update = doc.transact().encode_state_as_update_v1(&before);
        assert!(Update::decode_v1(&update).unwrap().is_empty());
        assert_ne!(before, StateVector::default());
    }

    #[test]
    fn a_deleted_template_that_is_made_again_is_read_again() {
        let doc = database(&[]);
        write_records(&doc, &[record("a", "A")], None).unwrap();
        write_records(&doc, &[], None).unwrap();
        assert!(Registry::read(&doc).records().is_empty());
        write_records(&doc, &[record("a", "A again")], None).unwrap();
        assert_eq!(names(&Registry::read(&doc).records()), ["A again"]);
    }

    #[test]
    fn writing_after_an_older_app_takes_its_list_and_brings_the_records_in_line() {
        let listed = json!([record("a", "A")]).to_string();
        let doc = database(&[
            (PROJECTION, &listed),
            (PROJECTION_HASH, &hash_of("[]")),
            ("row_template_v2:b", &record("b", "B").to_string()),
        ]);
        let mut wanted = Registry::read(&doc).records();
        wanted.push(record("c", "C"));
        write_records(&doc, &wanted, None).unwrap();
        assert_eq!(meta(&doc, "row_template_v2:b").as_deref(), Some("null"));
        assert_eq!(names(&Registry::read(&doc).records()), ["A", "C"]);
        assert_eq!(
            meta(&doc, PROJECTION_HASH),
            Some(hash_of(&meta(&doc, PROJECTION).unwrap()))
        );
    }

    #[test]
    fn the_default_template_is_set_and_cleared_with_the_templates() {
        let doc = database(&[]);
        write_records(&doc, &[record("a", "A")], Some("a")).unwrap();
        assert_eq!(Registry::read(&doc).default_id(), "a");
        write_records(&doc, &[record("a", "A")], Some("")).unwrap();
        assert_eq!(meta(&doc, DEFAULT_TEMPLATE).as_deref(), Some(""));
    }

    #[test]
    fn setting_the_default_template_writes_its_key_and_no_other_as_the_web_app_does() {
        let listed = "[ {\"template_id\": \"a\", \"name\": \"A\"} ]";
        let kept = [
            (PROJECTION, listed.to_string()),
            (PROJECTION_HASH, hash_of("[]")),
            ("row_template_v2:b", record("b", "B").to_string()),
        ];
        let metas: Vec<(&str, &str)> = kept.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let doc = database(&metas);
        write_default(&doc, "a").unwrap();
        assert_eq!(Registry::read(&doc).default_id(), "a");
        for (key, value) in &kept {
            assert_eq!(meta(&doc, key).as_ref(), Some(value), "{key}");
        }
        write_default(&doc, "").unwrap();
        assert_eq!(meta(&doc, DEFAULT_TEMPLATE).as_deref(), Some(""));
        assert!(write_default(&Doc::new(), "a").is_err());
    }

    #[test]
    fn a_database_without_metas_gets_them_and_a_collab_without_a_database_is_refused() {
        let doc = Doc::new();
        let root = doc.get_or_insert_map("data");
        root.insert(&mut doc.transact_mut(), "database", MapPrelim::default());
        write_records(&doc, &[record("a", "A")], None).unwrap();
        assert_eq!(names(&Registry::read(&doc).records()), ["A"]);
        assert!(write_records(&Doc::new(), &[], None).is_err());
    }
}

use std::collections::HashMap;

use appf_core::output::str_field;
use serde_json::{Map, Value};

use crate::cmds::items;

#[derive(Debug, Default)]
pub struct CellKeys {
    key_of_field: HashMap<String, String>,
    shared: Vec<Vec<(String, String)>>,
}

fn suffixed(name: &str, id: &str) -> String {
    format!("{name}-{id}")
}

impl CellKeys {
    pub fn of_fields(raw_fields: &Value) -> CellKeys {
        let mut by_name: Vec<(String, Vec<&Value>)> = Vec::new();
        for field in items(raw_fields) {
            let name = str_field(field, "name", "?").to_string();
            match by_name.iter_mut().find(|(known, _)| *known == name) {
                Some((_, fields)) => fields.push(field),
                None => by_name.push((name, vec![field])),
            }
        }
        let mut keys = CellKeys::default();
        for (name, mut fields) in by_name {
            if fields.len() < 2 {
                continue;
            }
            fields.sort_by_key(|field| {
                !field
                    .get("is_primary")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            });
            let mut group = Vec::new();
            for (place, field) in fields.iter().enumerate() {
                let id = str_field(field, "id", "").to_string();
                let key = if place == 0 {
                    name.clone()
                } else {
                    suffixed(&name, &id)
                };
                keys.key_of_field.insert(id.clone(), key);
                group.push((id, name.clone()));
            }
            keys.shared.push(group);
        }
        keys
    }

    pub fn of(&self, field_id: &str, name: &str) -> String {
        self.key_of_field
            .get(field_id)
            .cloned()
            .unwrap_or_else(|| name.to_string())
    }

    pub fn settle(&self, row: &mut Value) {
        for part in ["cells", "cell_errors"] {
            if let Some(cells) = row.get_mut(part).and_then(Value::as_object_mut) {
                for group in &self.shared {
                    self.settle_group(cells, group);
                }
            }
        }
    }

    fn settle_group(&self, cells: &mut Map<String, Value>, group: &[(String, String)]) {
        let name = &group[0].1;
        let without_own_key: Vec<&str> = group
            .iter()
            .filter(|(id, name)| !cells.contains_key(&suffixed(name, id)))
            .map(|(id, _)| id.as_str())
            .collect();
        let owner_of_plain = match without_own_key.as_slice() {
            [only] if cells.contains_key(name) => Some(only.to_string()),
            _ => None,
        };
        let mut values: Vec<(String, Value)> = Vec::new();
        for (id, name) in group {
            if let Some(value) = cells.remove(&suffixed(name, id)) {
                values.push((id.clone(), value));
            }
        }
        match owner_of_plain {
            Some(owner) => {
                if let Some(value) = cells.remove(name) {
                    values.push((owner, value));
                }
            }
            None if !values.is_empty() => {
                if let Some(value) = cells.remove(name) {
                    cells.insert(format!("{name} (field unknown)"), value);
                }
            }
            None => {}
        }
        for (id, value) in values {
            cells.insert(self.of(&id, name), value);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn two_descriptions_and_a_status() -> Value {
        json!([
            {"id": "second", "name": "Description"},
            {"id": "first1", "name": "Description", "is_primary": true},
            {"id": "status", "name": "Status"}
        ])
    }

    fn settled(cells: Value) -> Value {
        let mut row = json!({"id": "row-1", "cells": cells});
        CellKeys::of_fields(&two_descriptions_and_a_status()).settle(&mut row);
        row["cells"].clone()
    }

    #[test]
    fn the_primary_field_of_a_shared_name_keeps_the_plain_name_and_the_other_gets_its_id() {
        let keys = CellKeys::of_fields(&two_descriptions_and_a_status());
        assert_eq!(keys.of("first1", "Description"), "Description");
        assert_eq!(keys.of("second", "Description"), "Description-second");
        assert_eq!(keys.of("status", "Status"), "Status");
    }

    #[test]
    fn a_row_keyed_with_the_primary_field_plain_stays_as_it_is() {
        assert_eq!(
            settled(
                json!({"Description": "Poster", "Description-second": "Labs", "Status": "Done"})
            ),
            json!({"Description": "Poster", "Description-second": "Labs", "Status": "Done"})
        );
    }

    #[test]
    fn a_row_keyed_with_the_other_field_plain_gets_the_same_keys_as_every_other_row() {
        assert_eq!(
            settled(
                json!({"Description": "Labs", "Description-first1": "Poster", "Status": "Done"})
            ),
            json!({"Description": "Poster", "Description-second": "Labs", "Status": "Done"})
        );
    }

    #[test]
    fn a_plain_key_that_cannot_be_given_to_one_field_is_kept_under_a_name_that_says_so() {
        assert_eq!(
            settled(
                json!({"Description": "?", "Description-first1": "Poster", "Description-second": "Labs"})
            ),
            json!({"Description": "Poster", "Description-second": "Labs", "Description (field unknown)": "?"})
        );
    }

    #[test]
    fn a_row_without_the_cells_of_a_shared_name_is_left_alone() {
        assert_eq!(
            settled(json!({"Status": "Done"})),
            json!({"Status": "Done"})
        );
    }
}

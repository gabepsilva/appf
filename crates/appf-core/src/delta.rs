use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeltaOp {
    pub insert: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attributes: Option<serde_json::Map<String, serde_json::Value>>,
}

impl DeltaOp {
    pub fn plain(insert: impl Into<String>) -> Self {
        Self {
            insert: insert.into(),
            attributes: None,
        }
    }

    pub fn with_attributes(
        insert: impl Into<String>,
        attributes: serde_json::Map<String, serde_json::Value>,
    ) -> Self {
        Self {
            insert: insert.into(),
            attributes: Some(attributes),
        }
    }

    pub fn into_value(self) -> serde_json::Value {
        let mut op = serde_json::Map::new();
        op.insert("insert".to_string(), self.insert.into());
        if let Some(attributes) = self.attributes {
            op.insert("attributes".to_string(), attributes.into());
        }
        op.into()
    }
}

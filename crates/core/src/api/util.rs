use serde::{Deserialize, Deserializer};

/// Distinguishes "field omitted" (`None`, default) from "field present"
/// (`Some(value)`, where `value` may itself be `null`) for PATCH bodies
/// that need to clear a nullable column.
pub fn deserialize_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

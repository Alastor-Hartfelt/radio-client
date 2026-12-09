//! Bounded metadata retained from a configuration exchange. These names and
//! positions are not an installed Minecraft registry: dynamic data values,
//! resource-pack defaults, and validation against gameplay schemas are absent.

use crate::configuration::RegistryData;
use std::collections::{HashMap, HashSet};

// Local retention budgets across one configuration exchange, independent of
// per-packet wire limits. We retain names only, never copy NBT payloads.
const MAX_REGISTRIES: usize = 256;
const MAX_ENTRIES: usize = 131_072;
const MAX_FEATURES: usize = 1_024;
const MAX_NAME_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub struct EntryMetadata {
    pub id: String,
    pub data_present: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RegistryMetadata {
    // Vec order is the entry's wire order and must never be sorted by name.
    pub entries: Vec<EntryMetadata>,
}

#[derive(Debug, Default)]
pub struct RegistryCatalog {
    registries: HashMap<String, RegistryMetadata>,
    features: Option<Vec<String>>,
    entries: usize,
    name_bytes: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CatalogError {
    DuplicateRegistry,
    DuplicateEntry,
    DuplicateFeature,
    FeaturesAlreadyRecorded,
    InvalidIdentifier,
    RegistryLimit,
    EntryLimit,
    FeatureLimit,
    NameBudget,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Identifier<'a> {
    namespace: &'a str,
    path: &'a str,
}

impl<'a> Identifier<'a> {
    fn parse(raw: &'a str) -> Result<Self, CatalogError> {
        let (namespace, path) = raw.split_once(':').unwrap_or(("", raw));
        let namespace = if namespace.is_empty() { "minecraft" } else { namespace };
        let valid = |b: u8| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        };
        if path.is_empty()
            || !namespace.bytes().all(valid)
            || !path.bytes().all(|b| valid(b) || b == b'/')
        {
            return Err(CatalogError::InvalidIdentifier);
        }
        Ok(Self { namespace, path })
    }

    fn name_bytes(self) -> usize {
        self.namespace.len() + 1 + self.path.len()
    }

    fn to_owned_name(self) -> String {
        let mut name = String::with_capacity(self.name_bytes());
        name.push_str(self.namespace);
        name.push(':');
        name.push_str(self.path);
        name
    }
}

fn charge(current: usize, added: usize) -> Result<usize, CatalogError> {
    current
        .checked_add(added)
        .filter(|&total| total <= MAX_NAME_BYTES)
        .ok_or(CatalogError::NameBudget)
}

impl RegistryCatalog {
    /// Store metadata in wire order after validating the entire update.
    pub fn record_registry(&mut self, packet: RegistryData<'_>) -> Result<(), CatalogError> {
        let name = Identifier::parse(packet.registry)?;
        let mut new_name_bytes = charge(self.name_bytes, name.name_bytes())?;
        let canonical_name = name.to_owned_name();
        if self.registries.contains_key(&canonical_name) {
            return Err(CatalogError::DuplicateRegistry);
        }
        if self.registries.len() >= MAX_REGISTRIES {
            return Err(CatalogError::RegistryLimit);
        }
        let total_entries = self.entries
            .checked_add(packet.entries.len())
            .filter(|&total| total <= MAX_ENTRIES)
            .ok_or(CatalogError::EntryLimit)?;
        let mut ids = HashSet::with_capacity(packet.entries.len());
        let mut entries = Vec::with_capacity(packet.entries.len());
        for entry in packet.entries {
            let name = Identifier::parse(entry.id)?;
            if !ids.insert(name) {
                return Err(CatalogError::DuplicateEntry);
            }
            new_name_bytes = charge(new_name_bytes, name.name_bytes())?;
            entries.push(EntryMetadata {
                id: name.to_owned_name(),
                data_present: entry.data.is_some(),
            });
        }
        self.registries.insert(canonical_name, RegistryMetadata { entries });
        self.entries = total_entries;
        self.name_bytes = new_name_bytes;
        Ok(())
    }

    /// Store one feature packet per configuration exchange; empty is distinct
    /// from no feature packet. Feature order is preserved for diagnostics.
    pub fn record_features(&mut self, features: Vec<&str>) -> Result<(), CatalogError> {
        if self.features.is_some() {
            return Err(CatalogError::FeaturesAlreadyRecorded);
        }
        if features.len() > MAX_FEATURES {
            return Err(CatalogError::FeatureLimit);
        }
        let mut new_name_bytes = self.name_bytes;
        let mut ids = HashSet::with_capacity(features.len());
        let mut names = Vec::with_capacity(features.len());
        for raw in features {
            let id = Identifier::parse(raw)?;
            if !ids.insert(id) {
                return Err(CatalogError::DuplicateFeature);
            }
            new_name_bytes = charge(new_name_bytes, id.name_bytes())?;
            names.push(id.to_owned_name());
        }
        self.features = Some(names);
        self.name_bytes = new_name_bytes;
        Ok(())
    }

    /// Accept fully qualified names or paths in the default minecraft namespace.
    pub fn registry(&self, name: &str) -> Option<&RegistryMetadata> {
        let id = Identifier::parse(name).ok()?;
        if id.name_bytes() > MAX_NAME_BYTES {
            return None;
        }
        self.registries.get(&id.to_owned_name())
    }

    pub fn features(&self) -> Option<&[String]> {
        self.features.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::RegistryEntry;
    use crate::network_nbt;

    #[test]
    fn wire_order_and_presence_survive_after_the_wire_is_dropped() {
        let mut catalog = RegistryCatalog::default();
        let raw = vec![10, 0];
        catalog.record_registry(RegistryData {
            registry: ":dimension_type",
            entries: vec![
                RegistryEntry { id: "z", data: None },
                RegistryEntry { id: "other:a", data: Some(network_nbt::decode_prefix(&raw).unwrap().0) },
            ],
        }).unwrap();
        drop(raw);
        let entries = &catalog.registry("minecraft:dimension_type").unwrap().entries;
        assert_eq!(entries[0], EntryMetadata { id: "minecraft:z".into(), data_present: false });
        assert_eq!(entries[1], EntryMetadata { id: "other:a".into(), data_present: true });
    }

    #[test]
    fn normalized_duplicates_do_not_mutate_existing_catalog() {
        let mut catalog = RegistryCatalog::default();
        let entries = vec![
            RegistryEntry { id: "a", data: None },
            RegistryEntry { id: "minecraft:a", data: None },
        ];
        assert_eq!(catalog.record_registry(RegistryData { registry: "r", entries }), Err(CatalogError::DuplicateEntry));
        assert!(catalog.registry("r").is_none());
        assert_eq!(catalog.entries, 0);
        assert_eq!(catalog.name_bytes, 0);
        catalog.record_registry(RegistryData { registry: "r", entries: vec![] }).unwrap();
        assert_eq!(catalog.record_registry(RegistryData { registry: ":r", entries: vec![] }), Err(CatalogError::DuplicateRegistry));
    }

    #[test]
    fn flags_preserve_order_distinguish_absence_and_reject_duplicates() {
        let mut catalog = RegistryCatalog::default();
        assert_eq!(catalog.features(), None);
        assert_eq!(catalog.record_features(vec!["vanilla", "minecraft:vanilla"]), Err(CatalogError::DuplicateFeature));
        assert_eq!(catalog.features(), None);
        catalog.record_features(vec!["vanilla", "other:b"]).unwrap();
        assert_eq!(catalog.features().unwrap(), ["minecraft:vanilla", "other:b"]);
        assert_eq!(catalog.record_features(vec![]), Err(CatalogError::FeaturesAlreadyRecorded));
        let mut empty = RegistryCatalog::default();
        empty.record_features(vec![]).unwrap();
        assert_eq!(empty.features(), Some([].as_slice()));
    }

    #[test]
    fn cumulative_budgets_reject_without_partial_state() {
        let mut catalog = RegistryCatalog { entries: MAX_ENTRIES, ..RegistryCatalog::default() };
        let entries = vec![RegistryEntry { id: "a", data: None }];
        assert_eq!(catalog.record_registry(RegistryData { registry: "r", entries }), Err(CatalogError::EntryLimit));
        catalog.name_bytes = MAX_NAME_BYTES - 20;
        assert_eq!(catalog.record_features(vec!["vanilla", "other:b"]), Err(CatalogError::NameBudget));
        assert_eq!(catalog.features(), None);
        assert_eq!(catalog.name_bytes, MAX_NAME_BYTES - 20);
        assert_eq!(catalog.record_features(vec!["valid"; MAX_FEATURES + 1]), Err(CatalogError::FeatureLimit));
        for id in 0..MAX_REGISTRIES {
            catalog.registries.insert(id.to_string(), RegistryMetadata { entries: vec![] });
        }
        assert_eq!(catalog.record_registry(RegistryData { registry: "r", entries: vec![] }), Err(CatalogError::RegistryLimit));
        assert_eq!(catalog.registries.len(), MAX_REGISTRIES);
    }
}

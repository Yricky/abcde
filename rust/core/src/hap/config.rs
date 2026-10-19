//! Typed module.json and name-cache data; unknown JSON fields remain available.
use super::HapError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HapConfig {
    pub app: AppConfig,
    pub module: ModuleConfig,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub bundle_name: String,
    #[serde(default = "app_bundle_type")]
    pub bundle_type: String,
    #[serde(default)]
    pub debug: bool,
    pub icon: String,
    pub label: String,
    pub version_code: i32,
    pub version_name: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}
fn app_bundle_type() -> String {
    "app".into()
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleConfig {
    pub name: String,
    #[serde(rename = "type")]
    pub module_type: String,
    #[serde(default)]
    pub src_entry: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub process: Option<String>,
    #[serde(default)]
    pub main_element: Option<String>,
    pub device_types: Vec<String>,
    pub delivery_with_install: bool,
    pub installation_free: bool,
    #[serde(default)]
    pub virtual_machine: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}
impl HapConfig {
    pub fn parse(bytes: &[u8]) -> Result<Self, HapError> {
        serde_json::from_slice(bytes).map_err(|error| HapError::Config(error.to_string()))
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NameCache {
    #[serde(rename = "obfName")]
    pub obf_name: String,
    #[serde(rename = "IdentifierCache")]
    pub identifier_cache: BTreeMap<String, String>,
    #[serde(rename = "MemberMethodCache")]
    pub member_method_cache: BTreeMap<String, String>,
}
impl NameCache {
    pub fn parse(bytes: &[u8]) -> Result<Self, HapError> {
        serde_json::from_slice(bytes).map_err(|error| HapError::Config(error.to_string()))
    }
    pub fn identifier(&self, key: &str) -> Option<&str> {
        self.identifier_cache.get(key).map(String::as_str)
    }
    pub fn member_method(&self, key: &str) -> Option<&str> {
        self.member_method_cache.get(key).map(String::as_str)
    }
}

impl AppConfig {
    pub fn icon_reference(&self) -> crate::resindex::IndexString {
        crate::resindex::IndexString::new(self.icon.clone())
    }
    pub fn label_reference(&self) -> crate::resindex::IndexString {
        crate::resindex::IndexString::new(self.label.clone())
    }
}

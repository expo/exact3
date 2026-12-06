//! Pure source-derived Host Support Table for native modules (LLP 1172.008 E7).
//!
//! Declared support derives solely from schema predicates and compiled implementation
//! bindings. Qualification receipts never enter this table, breaking any build/receipt cycle.

use crate::digest::target_schema_digest;
use crate::{ModuleSchema, ReceiptClass, SchemaError, SupportPredicate, Target, SLICE_PREDICATE};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum DeclaredSupportStatus {
    Supported { binding: String },
    DeclaredRefusal { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportRow {
    pub package_id: String,
    pub provider: String,
    pub slice: String,
    pub target: Target,
    pub status: DeclaredSupportStatus,
    pub min_os: Option<String>,
    pub predicates: Vec<SupportPredicate>,
    pub receipt_class: ReceiptClass,
    pub target_schema_digest: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostSupportTable {
    pub rows: Vec<SupportRow>,
}

impl HostSupportTable {
    /// Generates the deterministic native-module rows of the host-support table
    /// purely from validated schemas and compiled binding declarations (LLP 1172.008 E7).
    pub fn generate(schemas: &[&ModuleSchema]) -> Result<Self, Vec<SchemaError>> {
        let mut errors = Vec::new();
        for schema in schemas {
            if let Err(mut e) = schema.validate() {
                errors.append(&mut e);
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }

        let mut sorted: Vec<&ModuleSchema> = schemas.to_vec();
        sorted.sort_by(|a, b| a.package_id.cmp(&b.package_id));

        let mut rows = Vec::new();
        for schema in sorted {
            let mut providers: Vec<_> = schema.providers.iter().collect();
            providers.sort_by(|a, b| a.name.cmp(&b.name));
            let mut slices: Vec<_> = schema.slices.iter().collect();
            slices.sort_by(|a, b| a.name.cmp(&b.name));

            for provider in providers {
                let mut targets: Vec<_> = provider.targets.iter().collect();
                targets.sort_by_key(|t| t.target);
                for slice in &slices {
                    for ts in &targets {
                        let status = match ts.refusal_for_slice(&slice.name) {
                            None => DeclaredSupportStatus::Supported {
                                binding: ts.binding.clone().unwrap_or_default(),
                            },
                            Some(reason) => DeclaredSupportStatus::DeclaredRefusal { reason },
                        };
                        let digest =
                            target_schema_digest(schema, &provider.name, &slice.name, ts.target)
                                .map_err(|msg| {
                                    vec![SchemaError {
                                code: "module.support.digest",
                                path: format!(
                                    "{}:{}:{}",
                                    schema.package_id, provider.name, slice.name
                                ),
                                message: msg,
                                fix: "ensure schema provider and slice declarations are valid"
                                    .into(),
                            }]
                                })?;
                        rows.push(SupportRow {
                            package_id: schema.package_id.clone(),
                            provider: provider.name.clone(),
                            slice: slice.name.clone(),
                            target: ts.target,
                            status,
                            min_os: ts.min_os.clone(),
                            predicates: ts
                                .predicates
                                .iter()
                                .filter(|p| p.field != SLICE_PREDICATE)
                                .cloned()
                                .collect(),
                            receipt_class: ts.receipt_class,
                            target_schema_digest: digest,
                        });
                    }
                }
            }
        }

        Ok(Self { rows })
    }

    pub fn lookup(
        &self,
        package_id: &str,
        provider: &str,
        slice: &str,
        target: Target,
    ) -> Option<&SupportRow> {
        self.rows.iter().find(|r| {
            r.package_id == package_id
                && r.provider == provider
                && r.slice == slice
                && r.target == target
        })
    }

    /// Evaluates whether a given `(package, provider, slice, target)` supports the supplied
    /// option values according to its immutable schema predicates.
    pub fn evaluate_declared_support(
        &self,
        package_id: &str,
        provider: &str,
        slice: &str,
        target: Target,
        options: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        let Some(row) = self.lookup(package_id, provider, slice, target) else {
            return Err(format!(
                "{package_id} ({provider}/{slice}) is undeclared for target {}",
                target.as_str()
            ));
        };
        match &row.status {
            DeclaredSupportStatus::DeclaredRefusal { reason } => Err(format!(
                "{package_id} ({provider}/{slice}) is a declared refusal on {}: {reason}",
                target.as_str()
            )),
            DeclaredSupportStatus::Supported { .. } => {
                for pred in &row.predicates {
                    if let Some(val) = options.get(&pred.field) {
                        if !pred.allowed_values.iter().any(|a| a == val) {
                            return Err(format!(
                                "{package_id} ({provider}/{slice}) on {} refuses option {}={:?}; allowed: {}",
                                target.as_str(),
                                pred.field,
                                val,
                                pred.allowed_values.join(", ")
                            ));
                        }
                    }
                }
                Ok(())
            }
        }
    }
}

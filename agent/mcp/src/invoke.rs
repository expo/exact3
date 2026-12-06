//! Receipt-verified, approval-gated `invoke` handler with cumulative session budgets and O(1)
//! epoch-nonce replay protection (LLP 1213.002 D2, LLP 1216.000 D2–D4).

use exact_operation::{
    authorize_and_evaluate_with_nonce, verify_receipt_with_nonce, CommitReceipt, DelegationDenial,
    EffectClass, Evaluation, ReceiptCheck, Value as OpValue, Verdict,
};
use serde_json::{json, Map, Value};

use crate::tools::{
    decode_args, denial_json, effect_str, hex_string, materialize_handoff_url, refusal_name,
    reject_unknown_keys, to_owned_value, verdict_str, OwnedArg,
};
use crate::{
    budget_exceeded_detail, ApprovalRequest, CommittedChange, McpSession, OperationHost,
    OwnedValue, VerifiedDiff, VerifiedFieldDiff,
};

impl<H: OperationHost> McpSession<H> {
    pub(crate) fn tool_invoke(
        &mut self,
        args: &Map<String, Value>,
    ) -> Result<(Value, bool), (i32, String)> {
        reject_unknown_keys(args, &["operation", "args", "receipt"])?;
        let Some(op_name) = args.get("operation").and_then(Value::as_str) else {
            return Err((-32602, "invoke requires string `operation`".into()));
        };
        let Some(op_args) = args.get("args").and_then(Value::as_object) else {
            return Err((-32602, "invoke requires object `args`".into()));
        };
        let receipt = match args.get("receipt") {
            None | Some(Value::Null) => None,
            Some(Value::String(hex)) => match CommitReceipt::from_hex(hex) {
                Some(parsed) => Some(parsed),
                None => {
                    self.record_audit(
                        op_name,
                        "invoke",
                        "invalid_receipt",
                        false,
                        None,
                        0,
                        0,
                        0,
                        None,
                    );
                    return Ok((
                        json!({
                            "ok": false,
                            "committed": false,
                            "error": "invalid_receipt",
                            "message": "receipt must be a 64-character hexadecimal SHA-256 digest"
                        }),
                        true,
                    ));
                }
            },
            Some(_) => {
                return Err((
                    -32602,
                    "invoke `receipt` must be a 64-character hex string".into(),
                ))
            }
        };

        let (owned, named_args, handoff) = match self.operations.get(op_name) {
            None => {
                return Ok((
                    json!({
                        "ok": false,
                        "committed": false,
                        "error": "unknown_operation",
                        "operation": op_name
                    }),
                    true,
                ));
            }
            Some(op) => match decode_args(op, op_args) {
                Ok(v) => {
                    let named: Vec<(String, OwnedValue)> = op
                        .param_names
                        .iter()
                        .zip(&v)
                        .map(|(n, arg)| (n.clone(), arg.to_owned_value()))
                        .collect();
                    let url = materialize_handoff_url(op, &v);
                    (v, named, url)
                }
                Err(msg) => {
                    self.record_audit(
                        op_name,
                        "invoke",
                        "invalid_arguments",
                        false,
                        receipt.map(hex_string),
                        0,
                        0,
                        0,
                        None,
                    );
                    return Ok((
                        json!({
                            "ok": false,
                            "committed": false,
                            "error": "invalid_arguments",
                            "operation": op_name,
                            "message": msg
                        }),
                        true,
                    ));
                }
            },
        };

        // Evaluate under DelegationPolicy and epoch nonce; capture verified diffs and owned changes
        // before releasing snapshot.
        let eval_result = {
            let op = self.operations.get(op_name).expect("checked above");
            let form = op.form.form();
            let op_values: Vec<OpValue<'_>> = owned.iter().map(OwnedArg::as_op).collect();
            let snapshot = self.host.snapshot();
            let policy = self.policy.as_policy();
            let nonce = Some(self.commit_epoch);
            let mut eval = Evaluation::new();
            match authorize_and_evaluate_with_nonce(
                &form, &op_values, &snapshot, &policy, receipt, nonce, &mut eval,
            ) {
                Err(err) => Err(err.to_string()),
                Ok(Err(denial)) => Ok(Err((denial, eval.reads().count()))),
                Ok(Ok(dry)) => {
                    let refusal = match dry.verdict {
                        Verdict::Refused(code) => Some(refusal_name(op, code)),
                        _ => None,
                    };
                    let read_count = eval.reads().count();
                    let mut committed_changes = Vec::new();
                    let mut verified_diffs = Vec::new();
                    for change in eval.changes() {
                        let key: Vec<OwnedValue> =
                            change.key.iter().copied().map(to_owned_value).collect();
                        let fields: Vec<(u32, OwnedValue)> = change
                            .fields()
                            .map(|(f, v)| (f, to_owned_value(v)))
                            .collect();
                        let diff_fields: Vec<VerifiedFieldDiff> = change
                            .diffs(&snapshot)
                            .map(|(field, before, after)| VerifiedFieldDiff {
                                field,
                                field_name: self
                                    .field_names
                                    .get(&(change.collection, field))
                                    .cloned(),
                                before: before.map(to_owned_value),
                                after: to_owned_value(after),
                                redacted: self.is_redacted(change.collection, field),
                            })
                            .collect();
                        verified_diffs.push(VerifiedDiff {
                            collection: change.collection,
                            collection_name: self.collection_names.get(&change.collection).cloned(),
                            key: key.clone(),
                            fields: diff_fields,
                        });
                        committed_changes.push(CommittedChange {
                            collection: change.collection,
                            key,
                            fields,
                        });
                    }
                    Ok(Ok((
                        dry,
                        refusal,
                        read_count,
                        committed_changes,
                        verified_diffs,
                    )))
                }
            }
        };

        match eval_result {
            Err(msg) => {
                self.record_audit(op_name, "invoke", "read_error", false, None, 0, 0, 0, None);
                Ok((
                    json!({
                        "ok": false,
                        "committed": false,
                        "operation": op_name,
                        "error": "read_error",
                        "message": msg
                    }),
                    true,
                ))
            }
            Ok(Err((denial, read_count))) => {
                let op = self.operations.get(op_name);
                let (code, detail) = denial_json(denial, op, self.commit_epoch);
                self.record_audit(
                    op_name,
                    "invoke",
                    code,
                    false,
                    receipt.map(hex_string),
                    read_count,
                    0,
                    0,
                    None,
                );
                Ok((
                    json!({
                        "ok": false,
                        "committed": false,
                        "operation": op_name,
                        "denial": code,
                        "detail": detail,
                    }),
                    true,
                ))
            }
            Ok(Ok((dry, refusal, read_count, committed_changes, verified_diffs))) => {
                let hex = hex_string(dry.receipt);
                match dry.verdict {
                    Verdict::Changed => {
                        if let Some(detail) =
                            self.check_commit_budget(dry.changed_rows, dry.changed_fields)
                        {
                            self.record_audit(
                                op_name,
                                "invoke",
                                "session_budget_exceeded",
                                false,
                                Some(hex),
                                read_count,
                                dry.changed_rows,
                                dry.changed_fields,
                                handoff,
                            );
                            return Ok((
                                json!({
                                    "ok": false,
                                    "committed": false,
                                    "operation": op_name,
                                    "denial": "session_budget_exceeded",
                                    "detail": detail,
                                }),
                                true,
                            ));
                        }

                        let req = ApprovalRequest {
                            delegate_id: &self.delegate_id,
                            operation: op_name,
                            receipt: dry.receipt,
                            changed_rows: dry.changed_rows,
                            changed_fields: dry.changed_fields,
                            arguments: &named_args,
                            diffs: &verified_diffs,
                            handoff_url: handoff.as_deref(),
                        };
                        if let Err(reason) = self.host.approve(&req) {
                            self.record_audit(
                                op_name,
                                "invoke",
                                "approval_denied",
                                false,
                                Some(hex),
                                read_count,
                                dry.changed_rows,
                                dry.changed_fields,
                                handoff,
                            );
                            return Ok((
                                json!({
                                    "ok": false,
                                    "committed": false,
                                    "operation": op_name,
                                    "denial": "approval_denied",
                                    "message": reason,
                                }),
                                true,
                            ));
                        }

                        // Re-verify receipt on a fresh snapshot after blocking approval (TOCTOU).
                        let post_approval = {
                            let op = self.operations.get(op_name).expect("checked above");
                            let form = op.form.form();
                            let op_values: Vec<OpValue<'_>> =
                                owned.iter().map(OwnedArg::as_op).collect();
                            let snapshot = self.host.snapshot();
                            let mut recheck = Evaluation::new();
                            verify_receipt_with_nonce(
                                &form,
                                &op_values,
                                &snapshot,
                                dry.receipt,
                                Some(self.commit_epoch),
                                &mut recheck,
                            )
                            .map_err(|e| e.to_string())
                        };
                        match post_approval {
                            Err(msg) => {
                                self.record_audit(
                                    op_name,
                                    "invoke",
                                    "read_error",
                                    false,
                                    Some(hex),
                                    read_count,
                                    0,
                                    0,
                                    None,
                                );
                                return Ok((
                                    json!({
                                        "ok": false,
                                        "committed": false,
                                        "operation": op_name,
                                        "error": "read_error",
                                        "message": msg,
                                    }),
                                    true,
                                ));
                            }
                            Ok(ReceiptCheck::Drifted {
                                actual_verdict,
                                actual_changed_rows,
                                actual_changed_fields,
                            }) => {
                                let op = self.operations.get(op_name);
                                let (code, detail) = denial_json(
                                    DelegationDenial::ReceiptDrifted {
                                        actual_verdict,
                                        actual_changed_rows,
                                        actual_changed_fields,
                                    },
                                    op,
                                    self.commit_epoch,
                                );
                                self.record_audit(
                                    op_name,
                                    "invoke",
                                    code,
                                    false,
                                    Some(hex),
                                    read_count,
                                    0,
                                    0,
                                    None,
                                );
                                return Ok((
                                    json!({
                                        "ok": false,
                                        "committed": false,
                                        "operation": op_name,
                                        "denial": code,
                                        "detail": detail,
                                    }),
                                    true,
                                ));
                            }
                            Ok(ReceiptCheck::Valid(_)) => {}
                        }

                        if let Err(err) = self.host.commit(op_name, &committed_changes) {
                            self.record_audit(
                                op_name,
                                "invoke",
                                "commit_error",
                                false,
                                Some(hex),
                                read_count,
                                dry.changed_rows,
                                dry.changed_fields,
                                handoff,
                            );
                            return Ok((
                                json!({
                                    "ok": false,
                                    "committed": false,
                                    "operation": op_name,
                                    "error": "commit_error",
                                    "message": err,
                                }),
                                true,
                            ));
                        }
                        self.commit_epoch = self.commit_epoch.saturating_add(1);
                        self.usage.commits = self.usage.commits.saturating_add(1);
                        self.usage.changed_rows = self
                            .usage
                            .changed_rows
                            .saturating_add(dry.changed_rows as u64);
                        self.usage.changed_fields = self
                            .usage
                            .changed_fields
                            .saturating_add(dry.changed_fields as u64);
                        self.record_audit(
                            op_name,
                            "invoke",
                            "committed",
                            true,
                            Some(hex.clone()),
                            read_count,
                            dry.changed_rows,
                            dry.changed_fields,
                            handoff.clone(),
                        );
                        Ok((
                            json!({
                                "ok": true,
                                "effect": effect_str(dry.effect),
                                "committed": true,
                                "operation": op_name,
                                "receipt": hex,
                                "commit_epoch": self.commit_epoch,
                                "changed_rows": dry.changed_rows,
                                "changed_fields": dry.changed_fields,
                                "handoff_url": handoff,
                            }),
                            false,
                        ))
                    }
                    Verdict::Unchanged => {
                        let outcome = if dry.effect == EffectClass::ReadOnly {
                            "read_only"
                        } else {
                            "unchanged"
                        };
                        self.record_audit(
                            op_name,
                            "invoke",
                            outcome,
                            false,
                            Some(hex.clone()),
                            read_count,
                            0,
                            0,
                            handoff.clone(),
                        );
                        let mut body = Map::new();
                        body.insert("ok".into(), Value::Bool(true));
                        body.insert(
                            "effect".into(),
                            Value::String(effect_str(dry.effect).into()),
                        );
                        body.insert("committed".into(), Value::Bool(false));
                        if dry.effect == EffectClass::Mutating {
                            body.insert("unchanged".into(), Value::Bool(true));
                        }
                        body.insert("operation".into(), Value::String(op_name.into()));
                        body.insert("receipt".into(), Value::String(hex));
                        body.insert(
                            "handoff_url".into(),
                            handoff.map_or(Value::Null, Value::String),
                        );
                        Ok((Value::Object(body), false))
                    }
                    other => {
                        self.record_audit(
                            op_name,
                            "invoke",
                            verdict_str(other),
                            false,
                            Some(hex.clone()),
                            read_count,
                            0,
                            0,
                            None,
                        );
                        Ok((
                            json!({
                                "ok": false,
                                "committed": false,
                                "operation": op_name,
                                "verdict": verdict_str(other),
                                "refusal_code": refusal,
                            }),
                            true,
                        ))
                    }
                }
            }
        }
    }

    fn check_commit_budget(&self, changed_rows: usize, changed_fields: usize) -> Option<Value> {
        if self.usage.commits >= self.budget.max_commits {
            return Some(budget_exceeded_detail(
                "max_commits",
                self.usage.commits,
                self.budget.max_commits,
                1,
                false,
            ));
        }
        let rows_u64 = changed_rows as u64;
        if self
            .usage
            .changed_rows
            .checked_add(rows_u64)
            .is_none_or(|total| total > self.budget.max_total_changed_rows)
        {
            return Some(budget_exceeded_detail(
                "max_total_changed_rows",
                self.usage.changed_rows,
                self.budget.max_total_changed_rows,
                rows_u64,
                self.usage.changed_rows < self.budget.max_total_changed_rows,
            ));
        }
        let fields_u64 = changed_fields as u64;
        if self
            .usage
            .changed_fields
            .checked_add(fields_u64)
            .is_none_or(|total| total > self.budget.max_total_changed_fields)
        {
            return Some(budget_exceeded_detail(
                "max_total_changed_fields",
                self.usage.changed_fields,
                self.budget.max_total_changed_fields,
                fields_u64,
                self.usage.changed_fields < self.budget.max_total_changed_fields,
            ));
        }
        None
    }
}

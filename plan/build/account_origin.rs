//! Account origin envelope codegen split from `build.rs` to respect the 1,500-line cap.

use crate::{collection, Field};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AccountOrigin {
    account_origin_frame: [String; 3],
    account_origin_policies: BTreeMap<String, u8>,
    account_origin_part: Vec<Field>,
}

pub(crate) fn generate_account_origin(dir: &Path, table: AccountOrigin, digest: u64) {
    let [header, blocks @ ..] = table.account_origin_frame.each_ref().map(String::as_str);
    assert_eq!(header, "digest:u64");
    let order = blocks.map(|block| match block {
        "settings:bytes32" => 0,
        "origin_envelope:bytes32" => 1,
        _ => panic!("unknown account origin frame block {block}"),
    });
    assert_ne!(order[0], order[1]);
    let policies = table.account_origin_policies;
    assert_eq!(policies.len(), 1);
    let mut out = format!(
        "/// The digest of an account origin envelope.\n\
         pub const ACCOUNT_ORIGIN_DIGEST: u64 = {digest:#018x};\n\
         /// Seal an account's sole-copy rows at sign-out.\n\
         pub const ACCOUNT_POLICY_KEEP_SEALED: u8 = {};\n\
         const ACCOUNT_BLOCK_ORDER: [usize; 2] = {order:?};\n",
        policies["keep_sealed"]
    );
    collection::write_codec(
        &mut out,
        "AccountPartition",
        &table.account_origin_part,
        &[],
    );
    std::fs::write(dir.join("account_collection.rs"), out)
        .expect("write the account origin format");
}

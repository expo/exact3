use crate::{Product, Result, Sizes};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ledger {
    hello: LedgerRow,
    reference: LedgerRow,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LedgerRow {
    measured: Sizes,
    ceiling: Sizes,
}

impl Ledger {
    pub fn measured(&self, product: Product) -> Sizes {
        self.row(product).measured
    }

    pub fn read(input: &str) -> Result<Self> {
        let ledger: Self =
            toml::from_str(input).map_err(|error| format!("read android/ledger.toml: {error}"))?;
        for (name, product) in [("hello", Product::Hello), ("reference", Product::Reference)] {
            let ceiling = ledger.ceiling(product);
            for (part, limit) in ceiling.parts() {
                if limit % 4096 != 0 {
                    return Err(format!(
                        "android/ledger.toml {name}.{part} ceiling {limit} B must be a multiple of 4096 B"
                    ));
                }
            }
            ledger.measured(product).check(ceiling)?;
        }
        Ok(ledger)
    }

    pub fn ceiling(&self, product: Product) -> Sizes {
        self.row(product).ceiling
    }

    fn row(&self, product: Product) -> &LedgerRow {
        match product {
            Product::Hello => &self.hello,
            Product::Reference => &self.reference,
        }
    }
}

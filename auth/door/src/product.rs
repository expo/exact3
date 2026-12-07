//! The account product's entry (LLP 1172.026.006 §8). A product whose admitted plan declares
//! `partition account keep-sealed` launches through [`AccountDoor::launch`]: the door decodes
//! the account envelope, refuses any other, selects the collection's links from the admitted
//! plan, and opens every engine, inside a partition or outside any, as the product's build
//! selected it. No other product links this crate (P9).
use crate::{AccountDoor, Directories, DoorConfig, Opener, SharedStore};
use exact_engine_api::{Platform, Viewport};
use exact_engine_calls::AccountSources;
use exact_engine_interim::{Calling, Links};
use exact_engine_origin::{Collecting, Origin, OriginSource};
use exact_runner::runner::Draws;
use exact_secrets::LeasedBackend;
use exact_store_api::StoreDirectory;
use std::{rc::Rc, sync::Arc};

/// What an account product's build selects for its engine.
#[derive(Clone)]
pub struct Product {
    /// The engine links generated from the admitted plan.
    pub links: Links,
    /// The session number every engine opens on.
    pub session: u64,
    pub viewport: Viewport,
    /// The host's text measure, made for each engine.
    pub platform: Rc<dyn Fn() -> Box<dyn Platform>>,
    /// A fresh row key for each add.
    pub draw: Rc<dyn Fn() -> [u8; 16]>,
}

impl Product {
    /// The product's engine: the account sources over the selected collection, with the
    /// product's links.
    pub fn opener(self) -> Opener {
        Rc::new(move |selection, launched| {
            let draw = self.draw.clone();
            let origin = Origin {
                app_id: launched.app_id,
                epoch: launched.epoch,
                draws: Draws::Live(Box::new(move || draw())),
            };
            let (session, viewport, links) = (self.session, self.viewport, self.links);
            let platform = (self.platform)();
            let inner = |plan: exact_plan::Plan, _: &_| {
                let plan = plan.encode();
                Calling::<OriginSource<AccountSources>>::from_plan_inputs::<true>(
                    &plan, session, platform, viewport, links,
                )
            };
            Collecting::opened_with_application(selection, session, viewport, origin, inner)
        })
    }
}

impl<'a, B: LeasedBackend + 'static> AccountDoor<'a, B> {
    /// Launch the account product: [`AccountDoor::open`] with the engine `product` selects.
    pub fn launch(
        config: DoorConfig,
        product: Product,
        backend: &'a SharedStore<B>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        Self::open(config, backend, product.opener(), wake)
    }
}

impl<'a, B: LeasedBackend + 'static, D: StoreDirectory + 'static> AccountDoor<'a, B, D> {
    /// [`AccountDoor::launch`], each account's partition in the directory `directories` makes.
    pub fn launch_in(
        config: DoorConfig,
        product: Product,
        backend: &'a SharedStore<B>,
        directories: Directories<D>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        Self::open_in(config, backend, directories, product.opener(), wake)
    }
}

//! The account link's start (LLP 1172.026 §1.2): an account envelope in its account's own
//! directory. A product with no account partition never names this module, so it links none
//! of it, its refusal included.
use super::*;

/// Why an account's directory refuses an installation envelope: its rows have no account.
const INSTALLATION: &str =
    "it declares no account partition, and an account's directory holds only an account's collection";

/// One account's origin directory, `<base>/Accounts/<account_key>/Origin`
/// ([`account_directory`]): the directory an account envelope starts in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountDirectory(PathBuf);

impl AccountDirectory {
    /// The account `account_key`'s directory under `base`, touching no file.
    pub fn new(base: &Path, account_key: &str) -> Result<Self, StartRefused> {
        account_directory(base, account_key).map(Self)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// [`start_admitted`] of an account envelope in its account's directory. The envelope's
/// account sources are the host's, so they are not refused; an installation envelope is
/// refused here, before any file, since its rows have no account.
#[allow(clippy::too_many_arguments)]
pub fn start_account<D, F, E, S: SelectCollection>(
    plan: CollectionPlan,
    links: ProductLinks<S>,
    account: AccountDirectory,
    directory: F,
    catalog: Catalog,
    silent: Duration,
    wake: impl Fn() + Send + Sync + 'static,
    open: impl FnOnce(Launched, S::Checked) -> Result<E, String> + 'static,
) -> Result<Starting<E>, StartRefused>
where
    D: StoreDirectory,
    F: FnOnce() -> D + Send + 'static,
    E: Collection,
    S::Checked: 'static,
{
    let path = account.0;
    let refused = |name: &str, why| StartRefused {
        name: name.into(),
        path: path.clone(),
        why,
    };
    let name = plan.declaration().name.clone();
    let app_id = plan.plan().app_id.clone();
    if app_id.is_empty() {
        return Err(refused(&name, Why::NoAppId));
    }
    if plan.account_partition().is_none() {
        return Err(refused(&name, Why::Envelope(INSTALLATION.into())));
    }
    let ProductLinks {
        collection,
        writer: origin_links,
    } = links;
    if plan.projected_order().is_some() != origin_links.is_some() {
        return Err(refused(&name, Why::product_links(&name)));
    }
    let selection = collection
        .select(plan)
        .map_err(|_| refused(&name, Why::product_links(&name)))?;
    let schema =
        catalog(selection.borrow(), &app_id).map_err(|e| refused(&name, Why::Catalog(e)))?;
    let (send, reports) = mpsc::channel();
    let answers = send.clone();
    let launch = Start {
        directory,
        path: path.clone(),
        schema,
        origin_links,
        app_id: app_id.clone(),
        name: name.clone(),
    };
    // A report the owner no longer receives goes back to the worker, which drops it
    // outside its inbox's lock.
    let reply = move |report| send.send(report).map_err(|error| error.0);
    let worker = Worker::start_reporting(launch, reply, wake);
    let worker = worker.map_err(|why| refused(&name, Why::Store(why)))?;
    Ok(Starting {
        phase: Some(Phase::Launching(Box::new(move |launched| {
            open(launched, selection)
        }))),
        writer: Writer {
            worker: Some(worker),
            joins: false,
        },
        reports,
        answers,
        name,
        path,
        app_id,
        silent,
        since: Instant::now(),
    })
}

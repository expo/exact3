//! The selected development reader borrows the engine; release never instantiates this call.
use super::*;
impl<S: Answering> Interim<S> {
    pub fn read_development<T>(
        &self,
        read: impl FnOnce(&Runner<S>, &Plan, &Path) -> Result<T, String>,
    ) -> Result<T, String> {
        read(
            self.runner
                .as_ref()
                .ok_or("open a URL before reading development facts")?,
            &self.plan,
            &self.app,
        )
    }

    /// The session number this engine was built with.
    pub fn session(&self) -> u64 {
        self.scene.session()
    }
}

impl<S: Answering> Interim<S> {
    /// The public extents of a shared use's enclosing callers when unique.
    pub fn enclosing_callers(&self, id: u32) -> Option<impl Iterator<Item = (&Path, [u32; 2])>> {
        self.map
            .as_ref()?
            .component_locations()?
            .enclosing(exact_plan::ComponentUsesId(id))
    }

    /// Node and call locations from the mounted development publication.
    pub fn development_locations(
        &self,
    ) -> Option<(
        &contract::DevelopmentTable,
        Option<&contract::ComponentLocations>,
    )> {
        let map = self.map.as_ref()?;
        Some((map.table()?, map.component_locations()))
    }

    /// Check a local Contract source reading before using it with this publication.
    pub fn check_contract_revision(&self, revision: &str, file: &str) -> Result<(), String> {
        let current = self
            .development_locations()
            .and_then(|(table, _)| table.contract_revision());
        if current == Some(revision) {
            return Ok(());
        }
        Err(format!(
            "{file}: the source differs from the mounted publication; reopen the app"
        ))
    }

    pub(super) fn site(&mut self, node: Node) -> Option<Site> {
        let runner = self.runner.as_ref()?;
        let map = self.map.as_ref()?;
        // A plan with no shared uses names a node's site without its instance frames.
        let (site, use_id) = if self.plan.component_uses.is_empty() {
            (runner.plan_site_of(node)?, None)
        } else {
            #[cfg(debug_assertions)]
            if let Some(visits) = map.visits() {
                visits.set(visits.get() + 1);
            }
            let (site, use_id) = runner.read_at_site(node, |site, use_id, _| (site, use_id))?;
            let views = contract::resolved_use::UseViews::new(&self.plan);
            (site, views.resolve(site, use_id)?.use_id)
        };
        let source = map.at(build::At::Node(site.0 as usize), &mut self.at.files)?;
        let instance = use_id.and_then(|id| {
            let source = map.at(build::At::ComponentUse(id), &mut self.at.files)?;
            Some(ComponentUseSource {
                use_id: id.0,
                file: self
                    .at
                    .files
                    .get(source.file as usize)?
                    .to_str()
                    .map(str::to_owned),
                source,
            })
        });
        let style: Json = serde_json::from_str(&agent::node(runner, node)).ok()?;
        let tokens = style["style"]
            .as_object()?
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v["token"]["text"].as_str()?.into())))
            .collect();
        let contract_revision = instance
            .as_ref()
            .and_then(|_| map.table()?.contract_revision())
            .map(str::to_owned);
        Some(Site {
            source,
            tokens,
            contract_revision,
            instance,
        })
    }
}

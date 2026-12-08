use super::{Face, PlanBuilder, ValueAt};
use crate::generated::*;
use crate::value::Value;
use crate::{Bytes, Code, StrId};

impl PlanBuilder {
    /// A declared font family and its faces (LLP 1019 D1–D2).
    pub fn font_family(&mut self, name: &str, faces: &[Face<'_>]) -> FamiliesId {
        let start = self.plan.faces.len() as u32;
        for face in faces {
            let source = self.str(face.source);
            self.plan.faces.push(FacesRow {
                source,
                weight: face.weight[0],
                weight_max: face.weight[1],
                stretch_min: face.stretch[0],
                stretch_max: face.stretch[1],
                italic: face.italic,
            });
        }
        let name = self.str(name);
        self.plan.families.push(FamiliesRow {
            name,
            faces: FacesRange {
                start,
                len: faces.len() as u32,
            },
        });
        FamiliesId(self.plan.families.len() as u32 - 1)
    }

    /// A `@keyframes` rule, its body as CSS text (LLP 1055 D5).
    pub fn keyframes(&mut self, name: &str, css: &str) -> KeyframesId {
        let (name, css) = (self.str(name), self.str(css));
        self.plan.keyframes.push(KeyframesRow { name, css });
        KeyframesId(self.plan.keyframes.len() as u32 - 1)
    }

    /// A declared sound (LLP 1096 D1): its path, its length in frames at its
    /// own rate, its channels and its digest.
    pub fn sound(&mut self, src: &str, frames: u32, rate: u32, channels: u8, digest: &str) {
        let (src, digest) = (self.str(src), self.str(digest));
        self.plan.sounds.push(SoundsRow {
            src,
            frames,
            rate,
            channels,
            digest,
        });
    }

    /// A `@color-profile` (LLP 1100 D3): its dashed name, ICC file and
    /// rendering intent.
    pub fn color_profile(&mut self, name: &str, src: &str, intent: &str) -> ProfilesId {
        let (name, src, intent) = (self.str(name), self.str(src), self.str(intent));
        self.plan.profiles.push(ProfilesRow { name, src, intent });
        ProfilesId(self.plan.profiles.len() as u32 - 1)
    }

    /// One colour `theme` entry (LLP 1095 D4): its name, the role it
    /// overrides (`""` for none) and the colour text it stands for.
    pub fn theme_entry(&mut self, name: &str, role: &str, value: &str) -> ThemeId {
        self.theme_token(name, role, value, 0, &[])
    }

    /// A `theme` entry of `kind` (LLP 1121 D3: 0 a colour, 1 a length, 2 a
    /// number) that varies by the app's axes (D5): its value for every full
    /// tuple, in tuple order; `value` is the default's.
    pub fn theme_token(
        &mut self,
        name: &str,
        role: &str,
        value: &str,
        kind: u8,
        slices: &[&str],
    ) -> ThemeId {
        let (name, role) = (self.str(name), self.str(role));
        // The values wait for `finish`; the empty string stands until then.
        let pending = self.str("");
        let start = self.plan.theme_slices.len() as u32;
        for s in slices {
            self.values.push((
                ValueAt::Slice(self.plan.theme_slices.len()),
                (*s).to_string(),
            ));
            self.plan
                .theme_slices
                .push(ThemeSlicesRow { value: pending });
        }
        self.values
            .push((ValueAt::Theme(self.plan.theme.len()), value.to_string()));
        let value = pending;
        let slices = ThemeSlicesRange {
            start,
            len: slices.len() as u32,
        };
        self.plan.theme.push(ThemeRow {
            name,
            role,
            value,
            kind,
            slices,
        });
        ThemeId(self.plan.theme.len() as u32 - 1)
    }

    /// One app axis (LLP 1121 D5): its name and values, the first the default.
    pub fn axis(&mut self, name: &str, values: &[&str]) {
        let (name, values) = (self.str(name), self.str(&values.join("|")));
        self.plan.axes.push(AxesRow { name, values });
    }

    /// An icon token the plan keeps (LLP 1121 D10): its SF Symbol, the
    /// SVG's viewBox and joined `d`, and the SVG's path, each empty for none.
    pub fn icon(&mut self, name: &str, sf: &str, view_box: &str, path: &str, svg: &str) {
        let row = IconsRow {
            name: self.str(name),
            sf: self.str(sf),
            view_box: self.str(view_box),
            path: crate::IconPathId(self.str(path).0),
            svg: self.str(svg),
        };
        self.plan.icons.push(row);
    }

    /// An ordered CSS font fallback list (one to 64 members).
    pub fn font_stack(&mut self, members: &[(StackMemberKind, Option<FamiliesId>)]) -> StacksId {
        let start = self.plan.stack_members.len() as u32;
        for (kind, family) in members {
            self.plan.stack_members.push(StackMembersRow {
                kind: *kind,
                family: *family,
            });
        }
        self.plan.stacks.push(StacksRow {
            members: StackMembersRange {
                start,
                len: members.len() as u32,
            },
        });
        StacksId(self.plan.stacks.len() as u32 - 1)
    }

    /// A state slot.
    pub fn slot(&mut self, name: &str, ty: TypesId, init: Code) -> SlotsId {
        let name = self.str(name);
        self.plan.slots.push(SlotsRow {
            name,
            ty,
            init,
            owner: None,
            late: false,
            persist: false,
        });
        SlotsId(self.plan.slots.len() as u32 - 1)
    }

    /// One app-wide query declaration; the lowerer supplies the sorted set.
    pub fn query_param(&mut self, name: &str) {
        let name = self.str(name);
        self.plan.query_params.push(QueryParamsRow { name });
    }

    /// A route in declaration order. @ref LLP 1038 D2.
    pub fn route(
        &mut self,
        name: &str,
        pattern: &str,
        parent: Option<RoutesId>,
        tab: bool,
        notfound: bool,
    ) -> RoutesId {
        let name = self.str(name);
        let pattern = self.str(pattern);
        self.plan.routes.push(RoutesRow {
            name,
            pattern,
            parent,
            tab,
            notfound,
            render: RenderPolicy::Client,
            activate: ActivatePolicy::Inferred,
            paint: PaintPolicy::Settled,
            pages: StrId(0),
            pages_args: Bytes { offset: 0, len: 0 },
            presentation: RoutePresentation::Push,
            detents: StrId(0),
        });
        let id = RoutesId(self.plan.routes.len() as u32 - 1);
        self.plan.routes[id.0 as usize].pages = self.str("");
        self.plan.routes[id.0 as usize].pages_args = self.no_data();
        self.plan.routes[id.0 as usize].detents = self.str("");
        id
    }

    /// Set a route's presentation and optional comma-separated static sheet detents (`LLP 1209` D2/D3).
    pub fn set_route_presentation(
        &mut self,
        id: RoutesId,
        presentation: RoutePresentation,
        detents: &str,
    ) {
        let detents = self.str(detents);
        let row = &mut self.plan.routes[id.0 as usize];
        row.presentation = presentation;
        row.detents = detents;
    }

    /// Declare one route-scoped typed path or query parameter (`LLP 1209` D2/D4).
    #[allow(clippy::too_many_arguments)]
    pub fn route_param(
        &mut self,
        route: RoutesId,
        name: &str,
        is_query: bool,
        kind: RouteParamKind,
        identity: bool,
        required: bool,
        default_value: &str,
        enum_values: &str,
    ) -> RouteParamsId {
        let name = self.str(name);
        let default_value = self.str(default_value);
        let enum_values = self.str(enum_values);
        self.plan.route_params.push(RouteParamsRow {
            route,
            name,
            is_query,
            kind,
            identity,
            required,
            default_value,
            enum_values,
        });
        RouteParamsId(self.plan.route_params.len() as u32 - 1)
    }

    /// Declare one static acyclic single-hop redirect rule (`LLP 1209` D1/D2/D4).
    pub fn redirect(
        &mut self,
        from_pattern: &str,
        to_route: RoutesId,
        param_map: &str,
        status: u32,
    ) -> RedirectsId {
        let from_pattern = self.str(from_pattern);
        let param_map = self.str(param_map);
        self.plan.redirects.push(RedirectsRow {
            from_pattern,
            to_route,
            param_map,
            status,
        });
        RedirectsId(self.plan.redirects.len() as u32 - 1)
    }

    /// Declare one route guard (`when <pred> else redirect <target>`, `LLP 1212`, `LLP 1212.001`).
    pub fn route_guard(
        &mut self,
        route: RoutesId,
        predicate: Code,
        redirect_to: RoutesId,
        slot_name: &str,
    ) -> RouteGuardsId {
        self.route_guard_full(route, predicate, redirect_to, slot_name, &[], "", None)
    }

    /// Declare one route guard with optional settled-guard resource dependencies,
    /// `pending=` component name, and synthesized `@route_hold` slot (`LLP 1212.001` D2).
    #[allow(clippy::too_many_arguments)]
    pub fn route_guard_full(
        &mut self,
        route: RoutesId,
        predicate: Code,
        redirect_to: RoutesId,
        slot_name: &str,
        resource_indices: &[u32],
        pending_component: &str,
        hold_slot: Option<SlotsId>,
    ) -> RouteGuardsId {
        let slot_name = self.str(slot_name);
        let pending_component = self.str(pending_component);
        let res_str = resource_indices
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let resources = self.str(&res_str);
        self.plan.route_guards.push(RouteGuardsRow {
            route,
            predicate,
            redirect_to,
            slot_name,
            resources,
            pending_component,
            hold_slot,
        });
        RouteGuardsId(self.plan.route_guards.len() as u32 - 1)
    }

    /// Declare an adaptive split column on a parent route (`LLP 1212.000` D2).
    pub fn route_split(&mut self, route: RoutesId, width: u32, min_width: u32) -> RouteSplitsId {
        self.route_split_bounds(route, width, min_width, 0, 0)
    }

    /// Declare an adaptive split column with optional user-resizable pane bounds (`LLP 1212.002` D2).
    pub fn route_split_bounds(
        &mut self,
        route: RoutesId,
        width: u32,
        min_width: u32,
        min_pane: u32,
        max_pane: u32,
    ) -> RouteSplitsId {
        self.plan.route_splits.push(RouteSplitsRow {
            route,
            width,
            min_width,
            min_pane,
            max_pane,
        });
        RouteSplitsId(self.plan.route_splits.len() as u32 - 1)
    }

    /// Declare a non-default inbound window targeting policy on a route (`LLP 1212.000` D3).
    pub fn route_window(&mut self, route: RoutesId, policy: u32) -> RouteWindowsId {
        self.plan
            .route_windows
            .push(RouteWindowsRow { route, policy });
        RouteWindowsId(self.plan.route_windows.len() as u32 - 1)
    }

    /// The source that lists a parameterized route's pages, with its
    /// arguments (LLP 1048.000 D2).
    pub fn set_route_pages(&mut self, id: RoutesId, source: &str, args: &[Value]) {
        let source = self.str(source);
        let args = self.data(&Value::list(args.to_vec()));
        let row = &mut self.plan.routes[id.0 as usize];
        row.pages = source;
        row.pages_args = args;
    }

    /// A route's declared render, activation and first-paint policies (LLP
    /// 1048.003 D5, LLP 1048.005); a route declares none is `client`,
    /// activation inferred, painted settled.
    pub fn set_route_policy(
        &mut self,
        id: RoutesId,
        render: RenderPolicy,
        activate: ActivatePolicy,
        paint: PaintPolicy,
    ) {
        let row = &mut self.plan.routes[id.0 as usize];
        row.render = render;
        row.activate = activate;
        row.paint = paint;
    }

    /// The root slot filled with the launch location. @ref LLP 1038 D2/D5.
    pub fn set_router(&mut self, slot: SlotsId) {
        self.plan.router = Some(slot);
    }

    /// One locale's texts, `(key, text)` sorted by key, and its format data
    /// (`""` for none); the first locale is the base. @ref LLP 1060 D3;
    /// LLP 1054.000.003 D6.
    pub fn locale(
        &mut self,
        name: &str,
        rtl: bool,
        format: &str,
        texts: &[(&str, &str)],
    ) -> LocalesId {
        let start = self.plan.texts.len() as u32;
        for (key, text) in texts {
            let key = self.str(key);
            let text = self.str(text);
            self.plan.texts.push(TextsRow { key, text });
        }
        let name = self.str(name);
        let format = self.str(format);
        self.plan.locales.push(LocalesRow {
            name,
            rtl,
            format,
            texts: TextsRange {
                start,
                len: texts.len() as u32,
            },
        });
        LocalesId(self.plan.locales.len() as u32 - 1)
    }

    /// The root slot holding the resolved locale. @ref LLP 1060 D4.
    pub fn set_locale(&mut self, slot: SlotsId) {
        self.plan.locale = Some(slot);
    }

    /// The root slot holding the locale the formatters format in.
    /// @ref LLP 1054.000.003 D6.
    pub fn set_format(&mut self, slot: SlotsId) {
        self.plan.format = Some(slot);
    }
}

use super::*;

impl Context {
    pub fn render_pass(
        self: &Rc<Self>,
        attachments: &[vk::AttachmentDescription],
        colors: &[vk::AttachmentReference],
        resolves: &[vk::AttachmentReference],
        depth: Option<vk::AttachmentReference>,
    ) -> Result<Owned<vk::RenderPass>> {
        #[cfg(test)]
        crate::model::render_pass(attachments, self.profile.render_pass2);
        self.inject(Point::RenderPass)?;
        // SAFETY: Attachment roles and formats are preflighted. All scratch records outlive creation.
        let pass = unsafe {
            if self.profile.render_pass2 == Path::Legacy {
                let mut subpass = vk::SubpassDescription::default()
                    .pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS)
                    .color_attachments(colors);
                if !resolves.is_empty() {
                    subpass = subpass.resolve_attachments(resolves);
                }
                if let Some(depth) = &depth {
                    subpass = subpass.depth_stencil_attachment(depth);
                }
                self.raw.create_render_pass(
                    &vk::RenderPassCreateInfo::default()
                        .attachments(attachments)
                        .subpasses(std::slice::from_ref(&subpass)),
                    None,
                )
            } else {
                let attachments: Vec<_> = attachments
                    .iter()
                    .map(|a| {
                        vk::AttachmentDescription2::default()
                            .format(a.format)
                            .samples(a.samples)
                            .load_op(a.load_op)
                            .store_op(a.store_op)
                            .stencil_load_op(a.stencil_load_op)
                            .stencil_store_op(a.stencil_store_op)
                            .initial_layout(a.initial_layout)
                            .final_layout(a.final_layout)
                    })
                    .collect();
                let reference = |a: &vk::AttachmentReference| {
                    vk::AttachmentReference2::default()
                        .attachment(a.attachment)
                        .layout(a.layout)
                };
                let colors: Vec<_> = colors.iter().map(reference).collect();
                let resolves: Vec<_> = resolves.iter().map(reference).collect();
                let depth = depth.as_ref().map(reference);
                let mut subpass = vk::SubpassDescription2::default()
                    .pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS)
                    .color_attachments(&colors);
                if !resolves.is_empty() {
                    subpass = subpass.resolve_attachments(&resolves);
                }
                if let Some(depth) = &depth {
                    subpass = subpass.depth_stencil_attachment(depth);
                }
                let info = vk::RenderPassCreateInfo2::default()
                    .attachments(&attachments)
                    .subpasses(std::slice::from_ref(&subpass));
                if let Some(ext) = &self.extensions.render_pass2 {
                    ext.create_render_pass2(&info, None)
                } else {
                    self.raw.create_render_pass2(&info, None)
                }
            }
        }?;
        Ok(Owned::new(pass, self))
    }
}

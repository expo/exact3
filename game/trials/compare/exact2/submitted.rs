// The trial appends these accessors in the external build. They borrow the active
// camera draw's buffers after its queue has drained.
impl<const ASSETS: bool> RendererWithAssets<ASSETS> {
    /// The camera slot list, poses, materials, indices and vertices for a single culled batch.
    pub fn camera_buffers(&self) -> [(&wgpu::Buffer, u64, u64); 5] {
        assert!(!self.cull.direct && self.cull.groups.len() == 1);
        let group = &self.cull.groups[0];
        assert!(
            !group.mirrored,
            "the forward cube draw uses outward winding"
        );
        let mesh = &self.meshes[self.batches[group.batch].mesh.0];
        let poses = &self.transforms[self.current];
        [
            (
                &self.cull.compacted.raw,
                u64::from(self.cull.region(0)) * 4,
                u64::from(group.range.end - group.range.start) * 4,
            ),
            (&poses.raw, 0, poses.live),
            (&self.materials.raw, 0, self.materials.live),
            (
                &self.indices.raw,
                u64::from(mesh.indices.start) * 4,
                u64::from(mesh.indices.end - mesh.indices.start) * 4,
            ),
            (
                &self.vertices.raw,
                mesh.base_vertex as u64 * size_of::<Vertex>() as u64,
                mesh.vertex_bytes,
            ),
        ]
    }
}

use super::{
    CaptureExtent, CaptureResult, D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS,
    DXGI_FORMAT_R8G8B8A8_UNORM, ID3D11Device, ID3D11DeviceContext, ID3D11ShaderResourceView,
    ID3D11UnorderedAccessView, Instant, THREAD_GROUP, TemporalShaders, capture_gpu_error,
    create_srv, create_texture, create_uav, dispatch, texture_desc,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT,
};

struct Plane {
    srv: ID3D11ShaderResourceView,
    uav: ID3D11UnorderedAccessView,
}

impl Plane {
    fn new(
        device: &ID3D11Device,
        extent: CaptureExtent,
        format: DXGI_FORMAT,
    ) -> CaptureResult<Self> {
        let desc = texture_desc(
            extent,
            format,
            (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_UNORDERED_ACCESS)
                .0
                .cast_unsigned(),
            0,
        );
        let texture = create_texture(device, &desc, None).map_err(capture_gpu_error)?;
        Ok(Self {
            srv: create_srv(device, &texture).map_err(capture_gpu_error)?,
            uav: create_uav(device, &texture).map_err(capture_gpu_error)?,
        })
    }
}

/// Private to one route and plan generation. The producer can retry a frame
/// without advancing either the temporal response or the scene-cut baseline.
pub(super) struct History {
    pub(super) committed_at: Option<Instant>,
    committed: Plane,
    staged: Plane,
    incoming: Plane,
    deltas: Plane,
    weight: Plane,
    groups: CaptureExtent,
}

impl History {
    pub(super) fn new(device: &ID3D11Device, output: CaptureExtent) -> CaptureResult<Self> {
        let groups = CaptureExtent::try_new(
            output.width().div_ceil(THREAD_GROUP),
            output.height().div_ceil(THREAD_GROUP),
        )?;
        Ok(Self {
            committed_at: None,
            committed: Plane::new(device, output, DXGI_FORMAT_R32G32B32A32_FLOAT)?,
            staged: Plane::new(device, output, DXGI_FORMAT_R32G32B32A32_FLOAT)?,
            incoming: Plane::new(device, output, DXGI_FORMAT_R8G8B8A8_UNORM)?,
            deltas: Plane::new(device, groups, DXGI_FORMAT_R32_FLOAT)?,
            weight: Plane::new(device, CaptureExtent::try_new(1, 1)?, DXGI_FORMAT_R32_FLOAT)?,
            groups,
        })
    }

    pub(super) fn stage(
        &self,
        context: &ID3D11DeviceContext,
        shaders: &TemporalShaders,
        desktop: &ID3D11ShaderResourceView,
        cursor: Option<ID3D11ShaderResourceView>,
        target: &ID3D11UnorderedAccessView,
    ) {
        let previous = self.committed_at.map(|_| self.committed.srv.clone());
        dispatch(
            context,
            &shaders.reduce,
            &[Some(desktop.clone()), cursor, previous.clone()],
            &[
                Some(self.incoming.uav.clone()),
                None,
                Some(self.deltas.uav.clone()),
            ],
            self.groups.width(),
            self.groups.height(),
        );
        dispatch(
            context,
            &shaders.weight,
            &[
                Some(self.incoming.srv.clone()),
                None,
                None,
                Some(self.deltas.srv.clone()),
            ],
            &[None, None, Some(self.weight.uav.clone())],
            1,
            1,
        );
        dispatch(
            context,
            &shaders.blend,
            &[
                Some(self.incoming.srv.clone()),
                None,
                previous,
                Some(self.weight.srv.clone()),
            ],
            &[Some(target.clone()), Some(self.staged.uav.clone())],
            self.groups.width(),
            self.groups.height(),
        );
    }

    pub(super) fn commit(&mut self, captured_at: Instant) {
        self.committed_at = Some(captured_at);
        std::mem::swap(&mut self.committed, &mut self.staged);
    }
}

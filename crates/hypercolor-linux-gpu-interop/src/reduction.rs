//! GPU reduction of imported SDR desktops into tightly packed RGBA8 planes.
//!
//! A plan owns one pair of device and readback buffers per physical route.
//! Its caller supplies exact sampling spans, including any crop and transform.

use std::time::Duration;

use hypercolor_color::lut::{linear_to_srgb_u8, srgb_u8_to_linear};
use wgpu::util::DeviceExt;

const TRANSFER_BYTES: u64 = (256 + 4096) * 4;
const SHAPE_BYTES: u64 = 24 * 4;
const SPAN_BYTES: u64 = 5 * 4;
const GROUP_SIDE: u32 = 8;

/// Storage-space support for one output coordinate, with normalized weights.
#[derive(Clone, Copy, Debug)]
pub struct SamplingSpan {
    /// First storage pixel, inclusive.
    pub start: u32,
    /// Storage pixel just past the last tap.
    pub end: u32,
    /// First tap weight. A one-pixel span uses only this weight.
    pub first: f32,
    /// Common weight for taps strictly between the two edges.
    pub inner: f32,
    /// Final tap weight when there are at least two taps.
    pub last: f32,
}

/// Logical output columns and rows projected into storage coordinates.
pub struct SamplingGrid<X, Y> {
    /// One span per logical output column.
    pub columns: X,
    /// One span per logical output row.
    pub rows: Y,
    /// Logical columns select storage rows, and logical rows select storage columns.
    pub transposed: bool,
    /// Store blue first for consumers requesting BGRA instead of RGBA.
    pub bgra: bool,
    /// Optional LED white-point and exposure correction in linear light.
    pub calibration: Option<SdrCalibration>,
}

/// Prepared color constants for a non-default SDR calibration.
#[derive(Clone, Copy)]
pub struct SdrCalibration {
    /// Rows mapping source to target primaries, padded to four entries.
    pub source_to_target: [[f32; 4]; 3],
    /// The source luminance coefficients and linear exposure multiplier.
    pub source_luminance_and_exposure: [f32; 4],
}

/// The capture worker can renegotiate shared memory if native reduction fails.
#[derive(Debug, thiserror::Error)]
pub enum ReductionError {
    /// Dimensions or resources do not fit this adapter.
    #[error("screen reduction dimensions exceed available resources")]
    Geometry,
    /// A projected span escapes its texture axis or has invalid weights.
    #[error("invalid screen reduction sampling span")]
    Span,
    /// The source changed dimensions or has no suitable RGBA view.
    #[error("screen texture does not match the prepared reduction")]
    Texture,
    /// Device validation, allocation or driver error.
    #[error(transparent)]
    Device(#[from] wgpu::Error),
    /// The device could not complete the requested submission.
    #[error(transparent)]
    Poll(#[from] wgpu::PollError),
    /// Mapping a prepared buffer failed.
    #[error(transparent)]
    Mapping(#[from] wgpu::MapRangeError),
}

type Result<T> = std::result::Result<T, ReductionError>;

struct Route {
    bindings: wgpu::BindGroup,
    groups: [u32; 3],
    output: wgpu::Buffer,
    readback: wgpu::Buffer,
    mapped: Option<wgpu::BufferView>,
    selected: bool,
}

/// The shader and submission queue shared by every plan on a capture device.
#[derive(Clone)]
pub struct ReductionPipeline {
    device: wgpu::Device,
    queue: wgpu::Queue,
    compute: wgpu::ComputePipeline,
}

impl ReductionPipeline {
    /// Compile before the producer starts sending frames. The shader is
    /// independent of both the captured display and the requested planes.
    ///
    /// # Errors
    ///
    /// Returns the device error if the shader or pipeline cannot be created.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Self> {
        checked(device, || {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("screen reduction"),
                source: wgpu::ShaderSource::Wgsl(include_str!("reduction.wgsl").into()),
            });
            let compute = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("screen reduction"),
                layout: None,
                module: &module,
                entry_point: Some("reduce"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            });
            Ok(Self {
                device: device.clone(),
                queue: queue.clone(),
                compute,
            })
        })
    }
}

/// Device resources for one set of physical screen reductions.
pub struct ReductionBatch {
    source_extent: [u32; 2],
    pipeline: ReductionPipeline,
    transfer: wgpu::Buffer,
    opacity: [wgpu::Buffer; 2],
    routes: Box<[Route]>,
}

/// Borrowed CPU views of completed planes. Dropping the batch of views
/// returns every selected staging buffer, including on publication failure.
pub struct ReducedPlanes<'a> {
    routes: &'a mut [Route],
}

impl ReducedPlanes<'_> {
    /// Selected route indices and their packed RGBA8 pixels, in plan order.
    pub fn iter(&self) -> impl Iterator<Item = (usize, &[u8])> {
        self.routes
            .iter()
            .enumerate()
            .filter_map(|(index, route)| route.mapped.as_deref().map(|pixels| (index, pixels)))
    }
}

impl Drop for ReducedPlanes<'_> {
    fn drop(&mut self) {
        for route in &mut *self.routes {
            if route.mapped.take().is_some() {
                route.readback.unmap();
            }
        }
    }
}

fn checked<T>(device: &wgpu::Device, run: impl FnOnce() -> Result<T>) -> Result<T> {
    let allocation = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = run();
    let validation = pollster::block_on(validation.pop());
    let internal = pollster::block_on(internal.pop());
    let allocation = pollster::block_on(allocation.pop());
    if let Some(error) = validation.or(internal).or(allocation) {
        return Err(error.into());
    }
    result
}

/// Allocate a pair of owned desktop textures that outlive the producer's buffer lease.
///
/// # Errors
///
/// Rejects unsupported formats, oversized extents and device allocation failures.
pub fn capture_textures(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> Result<[wgpu::Texture; 2]> {
    let limit = device.limits().max_texture_dimension_2d;
    if width == 0 || height == 0 || width.max(height) > limit {
        return Err(ReductionError::Geometry);
    }
    if !matches!(
        format,
        wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm
    ) {
        return Err(ReductionError::Texture);
    }
    checked(device, || {
        Ok(std::array::from_fn(|_| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("captured desktop"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        }))
    })
}

struct Layout {
    pixels: u64,
    spans: u64,
    scratch: u64,
    slices: u32,
}

fn sizes([x, y]: [u32; 2], [width, height]: [u32; 2]) -> Result<Layout> {
    if width == 0 || height == 0 || x == 0 || y == 0 {
        return Err(ReductionError::Geometry);
    }
    // Both the flattened texel and span indices are u32 in WGSL.
    let source_count = x.checked_mul(y).ok_or(ReductionError::Geometry)?;
    let count = u64::from(width.checked_mul(height).ok_or(ReductionError::Geometry)?);
    let spans = u64::from(width.checked_add(height).ok_or(ReductionError::Geometry)?) * SPAN_BYTES;
    // Split large footprints across lanes. Keep the final linear sum small
    // even for a single output pixel covering an entire desktop.
    let footprint = u64::from(source_count).div_ceil(count);
    let slices = if footprint > 256 {
        footprint.div_ceil(128).min(65_536)
    } else {
        1
    };
    let scratch = if slices > 1 { count * slices * 16 } else { 0 };
    Ok(Layout {
        pixels: count * 4,
        spans,
        scratch,
        slices: u32::try_from(slices).map_err(|_| ReductionError::Geometry)?,
    })
}

impl ReductionBatch {
    /// Account for retained route metadata, tap tables, constants, device
    /// output and staging planes. The source texture belongs to its producer.
    ///
    /// # Errors
    ///
    /// Rejects empty dimensions and arithmetic exceeding shader addressability.
    pub fn quote(source: [u32; 2], targets: impl IntoIterator<Item = [u32; 2]>) -> Result<u64> {
        let overhead = TRANSFER_BYTES + 8;
        targets.into_iter().try_fold(overhead, |total, target| {
            let layout = sizes(source, target)?;
            total
                .checked_add(
                    size_of::<Route>() as u64
                        + SHAPE_BYTES
                        + layout.spans
                        + 2 * layout.pixels
                        + layout.scratch,
                )
                .ok_or(ReductionError::Geometry)
        })
    }

    /// Build all sampling tables once. No full-size CPU image is required.
    ///
    /// # Errors
    ///
    /// Returns an error if a grid escapes the source or exceeds device limits.
    pub fn new<X, Y>(
        pipeline: &ReductionPipeline,
        source_extent: [u32; 2],
        grids: impl ExactSizeIterator<Item = SamplingGrid<X, Y>>,
    ) -> Result<Self>
    where
        X: ExactSizeIterator<Item = SamplingSpan>,
        Y: ExactSizeIterator<Item = SamplingSpan>,
    {
        let device = &pipeline.device;
        let limits = device.limits();
        if source_extent
            .iter()
            .any(|n| *n == 0 || *n > limits.max_texture_dimension_2d)
        {
            return Err(ReductionError::Geometry);
        }
        checked(device, || {
            let layout = pipeline.compute.get_bind_group_layout(1);
            let mut routes = Vec::new();
            routes
                .try_reserve_exact(grids.len())
                .map_err(|_| ReductionError::Geometry)?;
            for grid in grids {
                routes.push(Route::prepare(device, &layout, source_extent, grid)?);
            }
            let transfer = transfer_buffer(device)?;
            let opacity = [0_u32, 1].map(|value| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("screen alpha policy"),
                    contents: &value.to_le_bytes(),
                    usage: wgpu::BufferUsages::UNIFORM,
                })
            });
            Ok(Self {
                source_extent,
                pipeline: pipeline.clone(),
                transfer,
                opacity,
                routes: routes.into_boxed_slice(),
            })
        })
    }

    /// Dispatch only due physical routes in one submission and map just
    /// their output planes. The source must use the plan's device.
    ///
    /// # Errors
    ///
    /// Rejects a mismatched texture, device errors and unsuccessful readbacks.
    pub fn execute(
        &mut self,
        frame: &wgpu::Texture,
        force_opaque: bool,
        selected: impl Fn(usize) -> bool,
    ) -> Result<ReducedPlanes<'_>> {
        if [frame.width(), frame.height()] != self.source_extent
            || !matches!(
                frame.format(),
                wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm
            )
            || !frame.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING)
            || frame.dimension() != wgpu::TextureDimension::D2
            || frame.depth_or_array_layers() != 1
            || frame.sample_count() != 1
        {
            return Err(ReductionError::Texture);
        }
        let mut count = 0;
        for (index, route) in self.routes.iter_mut().enumerate() {
            route.selected = selected(index);
            count += usize::from(route.selected);
        }
        if count == 0 {
            return Ok(ReducedPlanes {
                routes: &mut self.routes,
            });
        }
        let device = &self.pipeline.device;
        let submitted = checked(device, || {
            let view = frame.create_view(&wgpu::TextureViewDescriptor::default());
            let source = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("screen source"),
                layout: &self.pipeline.compute.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: self.opacity[usize::from(force_opaque)].as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: self.transfer.as_entire_binding(),
                    },
                ],
            });
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("screen reductions"),
            });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
                pass.set_pipeline(&self.pipeline.compute);
                pass.set_bind_group(0, &source, &[]);
                for route in self.routes.iter().filter(|route| route.selected) {
                    pass.set_bind_group(1, &route.bindings, &[]);
                    let [x, y, groups] = route.groups;
                    pass.dispatch_workgroups(x, y, groups);
                    // Collapse the partial plane in place before the final
                    // pass so a single output never sums more than 128 taps.
                    if groups > 2 {
                        pass.dispatch_workgroups(x, y, 2);
                    }
                    if groups > 1 {
                        pass.dispatch_workgroups(x.div_ceil(GROUP_SIDE), y.div_ceil(GROUP_SIDE), 1);
                    }
                }
            }
            for route in self.routes.iter().filter(|route| route.selected) {
                encoder.copy_buffer_to_buffer(
                    &route.output,
                    0,
                    &route.readback,
                    0,
                    route.readback.size(),
                );
                // A simultaneous producer submit can run mapping callbacks
                // on its own thread. Check the mapping itself after the wait.
                encoder.map_buffer_on_submit(&route.readback, wgpu::MapMode::Read, .., |_| {});
            }
            Ok(self.pipeline.queue.submit([encoder.finish()]))
        })?;
        device.poll(wgpu::PollType::Wait {
            submission_index: Some(submitted),
            timeout: Some(Duration::from_secs(1)),
        })?;
        let planes = ReducedPlanes {
            routes: &mut self.routes,
        };
        for route in planes.routes.iter_mut().filter(|route| route.selected) {
            route.mapped = Some(route.readback.get_mapped_range(..)?);
        }
        Ok(planes)
    }
}

fn transfer_buffer(device: &wgpu::Device) -> Result<wgpu::Buffer> {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("screen sRGB transfer"),
        size: TRANSFER_BYTES,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: true,
    });
    {
        let mut mapped = buffer.get_mapped_range_mut(..)?;
        let decoded = (0..=255_u8).map(|code| srgb_u8_to_linear(code).to_le_bytes());
        let encoded = (0..4096_u16)
            .map(|bin| u32::from(linear_to_srgb_u8(f32::from(bin) / 4095.0)).to_le_bytes());
        for (i, value) in decoded.chain(encoded).enumerate() {
            mapped.slice(i * 4..i * 4 + 4).copy_from_slice(&value);
        }
    }
    buffer.unmap();
    Ok(buffer)
}

impl Route {
    fn prepare<X, Y>(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        source: [u32; 2],
        grid: SamplingGrid<X, Y>,
    ) -> Result<Self>
    where
        X: ExactSizeIterator<Item = SamplingSpan>,
        Y: ExactSizeIterator<Item = SamplingSpan>,
    {
        let width = u32::try_from(grid.columns.len()).map_err(|_| ReductionError::Geometry)?;
        let height = u32::try_from(grid.rows.len()).map_err(|_| ReductionError::Geometry)?;
        let sizes = sizes(source, [width, height])?;
        let limits = device.limits();
        let maximum = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size);
        if (sizes.pixels + sizes.scratch).max(sizes.spans) > maximum {
            return Err(ReductionError::Geometry);
        }
        let spans = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("screen sampling spans"),
            usage: wgpu::BufferUsages::STORAGE,
            size: sizes.spans,
            mapped_at_creation: true,
        });
        let taps = {
            let mut mapped = spans.get_mapped_range_mut(..)?;
            let column_axis = usize::from(grid.transposed);
            let x_max = write_axis(&mut mapped, 0, width, source[column_axis], grid.columns)?;
            let y_max = write_axis(
                &mut mapped,
                width,
                height,
                source[1 - column_axis],
                grid.rows,
            )?;
            u64::from(x_max) * u64::from(y_max)
        };
        spans.unmap();
        let slices = if taps > 256 { sizes.slices } else { 1 };
        let groups = if slices > 1 {
            // Z == 1 identifies the final pass, including direct reductions.
            [
                width,
                height,
                slices.div_ceil(GROUP_SIDE * GROUP_SIDE).max(2),
            ]
        } else {
            [width.div_ceil(GROUP_SIDE), height.div_ceil(GROUP_SIDE), 1]
        };
        if groups
            .into_iter()
            .any(|n| n > limits.max_compute_workgroups_per_dimension)
        {
            return Err(ReductionError::Geometry);
        }
        let mut params = [0_u32; 24];
        params[..6].copy_from_slice(&[
            width,
            height,
            u32::from(grid.transposed),
            slices,
            u32::from(grid.bgra),
            u32::from(grid.calibration.is_some()),
        ]);
        if let Some(calibration) = grid.calibration {
            let constants = calibration
                .source_to_target
                .into_iter()
                .flatten()
                .chain(calibration.source_luminance_and_exposure);
            for (dst, value) in params[8..].iter_mut().zip(constants) {
                *dst = value.to_bits();
            }
        }
        let mut bytes = [0_u8; SHAPE_BYTES as usize];
        for (dst, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(params) {
            *dst = value.to_le_bytes();
        }
        let shape = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("screen shape"),
            contents: &bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("screen reduced pixels"),
            size: sizes.pixels + sizes.scratch,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("screen reduced readback"),
            size: sizes.pixels,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("screen reduction route"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: shape.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: spans.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        Ok(Self {
            bindings,
            groups,
            output,
            readback,
            mapped: None,
            selected: false,
        })
    }
}

fn write_axis(
    mapped: &mut wgpu::BufferViewMut,
    start: u32,
    len: u32,
    extent: u32,
    mut spans: impl Iterator<Item = SamplingSpan>,
) -> Result<u32> {
    let mut maximum = 0;
    let mut offset = start as usize * SPAN_BYTES as usize;
    for _ in 0..len {
        let span = spans.next().ok_or(ReductionError::Span)?;
        if span.start >= span.end
            || span.end > extent
            || [span.first, span.inner, span.last]
                .iter()
                .any(|v| !(0.0..=1.0).contains(v))
        {
            return Err(ReductionError::Span);
        }
        let taps = span.end - span.start;
        let total = if taps == 1 {
            span.first
        } else {
            span.first + span.last + (taps - 2) as f32 * span.inner
        };
        if (total - 1.0).abs() > 4.0 * f32::EPSILON {
            return Err(ReductionError::Span);
        }
        maximum = maximum.max(taps);
        for word in [
            span.start,
            span.end,
            span.first.to_bits(),
            span.inner.to_bits(),
            span.last.to_bits(),
        ] {
            mapped
                .slice(offset..offset + 4)
                .copy_from_slice(&word.to_le_bytes());
            offset += 4;
        }
    }
    if spans.next().is_some() {
        return Err(ReductionError::Span);
    }
    Ok(maximum)
}

use pollster::block_on;
use wgpu::*;

const COPY_FLAG: DownlevelFlags = DownlevelFlags::DEPTH_TEXTURE_AND_BUFFER_COPIES;
const DEPTH_STENCIL: TextureFormat = TextureFormat::Depth32FloatStencil8;
const COLOR: TextureFormat = TextureFormat::Rgba8Unorm;
const SIZE: Extent3d = Extent3d {
    width: 2,
    height: 2,
    depth_or_array_layers: 1,
};
const ENCODER_LAYOUT: TexelCopyBufferLayout = TexelCopyBufferLayout {
    offset: 0,
    bytes_per_row: Some(COPY_BYTES_PER_ROW_ALIGNMENT),
    rows_per_image: Some(SIZE.height),
};

fn main() {
    #[cfg(target_os = "horizon")]
    {
        bevy_horizon::logging::init_switch_logging("depth_stencil_copy");
        let instance = wgpu_deko3d::instance();
        let adapter =
            block_on(instance.request_adapter(&RequestAdapterOptions::default())).unwrap();
        probe(&adapter, false);
        bevy_horizon::logging::flush_switch_logs();
    }

    #[cfg(not(target_os = "horizon"))]
    {
        use wgpu_hal::{Instance as _, api::Vulkan};

        let instance = Instance::new(InstanceDescriptor {
            backends: Backends::VULKAN,
            ..InstanceDescriptor::new_without_display_handle()
        });
        // SAFETY: Both adapters come from this live Vulkan instance. The second adapter
        // advertises a strict subset of the capabilities provided by the driver.
        let hal = unsafe { instance.as_hal::<Vulkan>() }.unwrap();
        let enumerate = || {
            unsafe { hal.enumerate_adapters(None) }
                .into_iter()
                .next()
                .unwrap()
        };
        let adapter = unsafe { instance.create_adapter_from_hal(enumerate()) };
        probe(&adapter, true);
        let mut restricted = enumerate();
        restricted.capabilities.downlevel.flags.remove(COPY_FLAG);
        let adapter = unsafe { instance.create_adapter_from_hal(restricted) };
        probe(&adapter, false);
    }
}

fn probe(adapter: &Adapter, supports_copies: bool) {
    println!(
        "{}: depth/stencil buffer copies = {supports_copies}",
        adapter.get_info().name
    );
    assert_eq!(
        adapter
            .get_downlevel_capabilities()
            .flags
            .contains(COPY_FLAG),
        supports_copies
    );
    let (device, queue) = block_on(adapter.request_device(&DeviceDescriptor {
        required_features: Features::DEPTH32FLOAT_STENCIL8,
        ..DeviceDescriptor::default()
    }))
    .unwrap();
    let depth_stencil = texture(
        &device,
        DEPTH_STENCIL,
        TextureUsages::COPY_SRC | TextureUsages::COPY_DST,
    );
    check_stencil_transfers(&device, &queue, &depth_stencil, supports_copies);
    check_render(&device, &queue, &depth_stencil);
}

fn texture(device: &Device, format: TextureFormat, usage: TextureUsages) -> Texture {
    device.create_texture(&TextureDescriptor {
        label: None,
        size: SIZE,
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage: usage | TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    })
}

fn check_stencil_transfers(device: &Device, queue: &Queue, texture: &Texture, supported: bool) {
    let buffer = device.create_buffer(&BufferDescriptor {
        label: None,
        size: u64::from(COPY_BYTES_PER_ROW_ALIGNMENT * SIZE.height),
        usage: BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let linear = TexelCopyBufferInfo {
        buffer: &buffer,
        layout: ENCODER_LAYOUT,
    };
    let stencil = TexelCopyTextureInfo {
        aspect: TextureAspect::StencilOnly,
        ..texture.as_image_copy()
    };

    for to_texture in [true, false] {
        let operation = if to_texture {
            "copy_buffer_to_texture"
        } else {
            "copy_texture_to_buffer"
        };
        let scope = device.push_error_scope(ErrorFilter::Validation);
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
        if to_texture {
            encoder.copy_buffer_to_texture(linear, stencil, SIZE);
        } else {
            encoder.copy_texture_to_buffer(stencil, linear, SIZE);
        }
        // wgpu may defer reporting an encoder error until finish. Don't submit these copies.
        drop(encoder.finish());
        check_scope(scope, operation, supported);
    }

    let scope = device.push_error_scope(ErrorFilter::Validation);
    queue.write_texture(
        stencil,
        &[7, 13, 53, 91],
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(SIZE.width),
            rows_per_image: Some(SIZE.height),
        },
        SIZE,
    );
    check_scope(scope, "write_texture", supported);
}

fn check_scope(scope: ErrorScopeGuard, operation: &str, supported: bool) {
    let error = block_on(scope.pop());
    if supported {
        assert!(error.is_none(), "{operation}: {error:?}");
        println!("{operation}: valid stencil-only request accepted");
    } else {
        let Some(Error::Validation { description, .. }) = error else {
            panic!("{operation}: expected a validation error, got {error:?}");
        };
        assert!(
            description.contains(
                "Downlevel flags DownlevelFlags(DEPTH_TEXTURE_AND_BUFFER_COPIES) are required"
            ),
            "{operation}: {description}"
        );
        println!("{operation}: rejected by the depth/stencil buffer-copy flag");
    }
}

fn check_render(device: &Device, queue: &Queue, depth_stencil: &Texture) {
    let color = texture(
        device,
        COLOR,
        TextureUsages::COPY_SRC | TextureUsages::COPY_DST,
    );
    let pixels = [
        [17, 43, 97, 255],
        [31, 79, 19, 255],
        [113, 3, 139, 255],
        [7, 53, 137, 255],
    ];
    queue.write_texture(
        color.as_image_copy(),
        pixels.as_flattened(),
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(SIZE.width * 4),
            rows_per_image: Some(SIZE.height),
        },
        SIZE,
    );

    let shader = device.create_shader_module(ShaderModuleDescriptor {
        label: None,
        source: ShaderSource::Wgsl(
            r#"
            struct Varying {
                @builtin(position) pos: vec4f,
                @location(0) color: vec3f,
            }
            @vertex fn vs(@builtin(vertex_index) index: u32) -> Varying {
                let xy = array(vec2f(-1., -1.), vec2f(3., -1.), vec2f(-1., 3.));
                let draw = index / 3u;
                let z = array(0.25, 0.125, 0.75);
                let colors = array(vec3f(0., 1., 0.), vec3f(1., 0., 0.), vec3f(0., 0., 1.));
                return Varying(vec4f(xy[index % 3u], z[draw], 1.), colors[draw]);
            }
            @fragment fn fs(in: Varying) -> @location(0) vec4f {
                return vec4f(in.color, 1.);
            }
        "#
            .into(),
        ),
    });
    let stencil_equal = StencilFaceState {
        compare: CompareFunction::Equal,
        ..StencilFaceState::IGNORE
    };
    let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: PrimitiveState::default(),
        depth_stencil: Some(DepthStencilState {
            format: DEPTH_STENCIL,
            depth_write_enabled: Some(false),
            depth_compare: Some(CompareFunction::Less),
            stencil: StencilState {
                front: stencil_equal,
                back: stencil_equal,
                read_mask: 0xff,
                write_mask: 0,
            },
            bias: DepthBiasState::default(),
        }),
        multisample: MultisampleState::default(),
        fragment: Some(FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(COLOR.into())],
        }),
        multiview_mask: None,
        cache: None,
    });
    let view = color.create_view(&TextureViewDescriptor::default());
    let depth_view = depth_stencil.create_view(&TextureViewDescriptor::default());
    let readback = device.create_buffer(&BufferDescriptor {
        label: None,
        size: u64::from(COPY_BYTES_PER_ROW_ALIGNMENT * SIZE.height),
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(0.5),
                    store: StoreOp::Store,
                }),
                stencil_ops: Some(Operations {
                    load: LoadOp::Clear(17),
                    store: StoreOp::Store,
                }),
            }),
            ..RenderPassDescriptor::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_scissor_rect(0, 0, 1, 1);
        pass.set_stencil_reference(17);
        pass.draw(0..3, 0..1); // green passes both tests
        pass.set_stencil_reference(18);
        pass.draw(3..6, 0..1); // red fails stencil
        pass.set_stencil_reference(17);
        pass.draw(6..9, 0..1); // blue fails depth
    }
    encoder.copy_texture_to_buffer(
        color.as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &readback,
            layout: ENCODER_LAYOUT,
        },
        SIZE,
    );
    queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    let (send, receive) = std::sync::mpsc::channel();
    slice.map_async(MapMode::Read, move |result| send.send(result).unwrap());
    device.poll(PollType::wait_indefinitely()).unwrap();
    receive.recv().unwrap().unwrap();
    let bytes = slice.get_mapped_range().unwrap();
    let second_row = COPY_BYTES_PER_ROW_ALIGNMENT as usize;
    assert_eq!(&bytes[0..4], &[0, 255, 0, 255]);
    assert_eq!(&bytes[4..8], &pixels[1]);
    assert_eq!(
        &bytes[second_row..second_row + 8],
        pixels[2..].as_flattened()
    );
    println!("color upload/readback and depth/stencil rendering passed");
}

use glam::Vec3;
use hs_gis::{GeoTransform, Raster};
use hs_render::terrain_renderer::{COLOR_FORMAT, TerrainStyle};
use hs_render::{OrbitCamera, TerrainMesh, TerrainRenderer};

fn cone() -> Raster {
    let n = 101;
    let geo = GeoTransform::north_up(1000.0, 2000.0 + n as f64, 1.0);
    let mut data = Vec::new();
    for r in 0..n {
        for c in 0..n {
            let (x, y) = geo.pixel_center(c as f64, r as f64);
            let d = ((x - 1050.5).powi(2) + (y - 2050.5).powi(2)).sqrt();
            data.push((100.0 + (30.0 - d * 0.5).max(0.0)) as f32);
        }
    }
    data[0] = f32::NAN;
    Raster::new(n, n, geo, None, data).unwrap()
}

#[test]
fn mesh_skips_nodata_and_picks_heights() {
    let r = cone();
    let m = TerrainMesh::from_raster(&r, 2048);
    assert_eq!(m.step, 1);
    assert_eq!(m.vertices.len(), 101 * 101);
    // 2 triángulos por celda menos los que tocan el vértice NoData (1 en la esquina)
    assert_eq!(m.indices.len() / 3, 100 * 100 * 2 - 1);
    // rayo vertical sobre la cima
    let (wx, wy) = (1050.5, 2050.5);
    let origin = Vec3::new(
        (wx - m.origin_xy.0) as f32,
        (wy - m.origin_xy.1) as f32,
        500.0,
    );
    let hit = m.pick(origin, Vec3::new(0.0, 0.0, -1.0), 1.0).unwrap();
    let (_, _, z) = m.to_world(hit);
    assert!((z - 130.0).abs() < 0.6, "{z}");
    // con exageración la cota devuelta es la real
    let origin = Vec3::new(origin.x, origin.y, 5000.0);
    let hit = m.pick(origin, Vec3::new(0.0, 0.0, -1.0), 5.0).unwrap();
    assert!((m.to_world(hit).2 - 130.0).abs() < 0.6);
}

#[test]
fn downsamples_large_rasters() {
    let r = cone();
    let m = TerrainMesh::from_raster(&r, 30);
    assert!(m.step >= 4);
    assert!(m.vertices.len() <= 30 * 30);
}

#[test]
fn renders_offscreen_when_an_adapter_exists() {
    let instance = wgpu::Instance::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: false,
        ..Default::default()
    })) else {
        eprintln!("sin adaptador gráfico: test de render omitido");
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let r = cone();
    let mesh = TerrainMesh::from_raster(&r, 512);
    let mut tr = TerrainRenderer::new(&device, &mesh);
    let cam = OrbitCamera::framing(mesh.extent);
    let style = TerrainStyle::default();
    let (w, h) = (256u32, 192u32);
    tr.render(&device, &queue, (w, h), &cam, &style, &mesh);

    let bpr = (w * 4).div_ceil(256) * 256;
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (bpr * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        tr.color_texture().unwrap().as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bpr),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([enc.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = buf.slice(..).get_mapped_range().unwrap().to_vec();
    assert_eq!(COLOR_FORMAT, wgpu::TextureFormat::Rgba8UnormSrgb);
    let px = |x: u32, y: u32| {
        let i = (y * bpr + x * 4) as usize;
        [data[i], data[i + 1], data[i + 2]]
    };
    let corner = px(0, 0);
    let center = px(w / 2, h / 2);
    assert_ne!(center, corner, "el centro debe mostrar terreno, no fondo");
    let painted = (0..h)
        .step_by(4)
        .flat_map(|y| (0..w).step_by(4).map(move |x| (x, y)))
        .filter(|&(x, y)| px(x, y) != corner)
        .count();
    assert!(painted > 200, "pocos píxeles de terreno: {painted}");
}

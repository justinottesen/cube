//! Renders the cube to PNG files without opening a window, to check the
//! drawing by eye: `cargo run --example snapshot -- OUTPUT_DIR`.

use std::path::Path;

use cube::moves::{Face, Move};
use cube::render::scene::Turning;
use cube::render::{CubeRenderer, Scene};
use cube::state::CubeState;
use eframe::wgpu;

/// A multiple of 64 keeps each row of pixels aligned the way the GPU wants.
const SIZE: u32 = 768;

fn main() {
    let dir = std::env::args().nth(1).expect("usage: snapshot OUTPUT_DIR");
    let (device, queue) = pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let adapter = instance.request_adapter(&wgpu::RequestAdapterOptions::default()).await.expect("no GPU adapter");
        println!("rendering with {}", adapter.get_info().name);
        adapter.request_device(&wgpu::DeviceDescriptor::default()).await.expect("no GPU device")
    });
    let mut renderer = CubeRenderer::new(&device);

    let turn = |face, prime| Move::new(face, prime);
    let mut scrambled = CubeState::SOLVED;
    for mv in [turn(Face::R, false), turn(Face::U, false), turn(Face::F, true), turn(Face::L, false), turn(Face::D, true), turn(Face::B, false)] {
        scrambled.apply(mv);
    }
    let half = std::f32::consts::FRAC_PI_4;
    let scenes = [
        ("solved", Scene::at_home(CubeState::SOLVED)),
        ("after_r", Scene { turning: Some(Turning::of_move(turn(Face::R, false), 1.0)), ..Scene::at_home(CubeState::SOLVED) }),
        ("mid_u", Scene { turning: Some(Turning::of_move(turn(Face::U, false), 0.4)), ..Scene::at_home(CubeState::SOLVED) }),
        ("scrambled", Scene::at_home(scrambled)),
        // The tracker's x rotation: the front face comes up on top.
        ("rotated_x", Scene { pose: [-half.sin(), 0.0, 0.0, half.cos()], ..Scene::at_home(CubeState::SOLVED) }),
        // The tracker's y rotation: the right face comes round to the front.
        ("rotated_y", Scene { pose: [0.0, 0.0, -half.sin(), half.cos()], ..Scene::at_home(CubeState::SOLVED) }),
    ];
    for (name, scene) in scenes {
        renderer.render(&device, &queue, &scene, [SIZE, SIZE]);
        let pixels = read_back(&device, &queue, renderer.image().unwrap());
        let path = Path::new(&dir).join(format!("{name}.png"));
        let mut encoder = png::Encoder::new(std::fs::File::create(&path).unwrap(), SIZE, SIZE);
        encoder.set_color(png::ColorType::Rgba);
        encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
        println!("wrote {}", path.display());
    }
}

fn read_back(device: &wgpu::Device, queue: &wgpu::Queue, image: &wgpu::Texture) -> Vec<u8> {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (SIZE * SIZE * 4) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        image.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIZE * 4), rows_per_image: None },
        },
        image.size(),
    );
    queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |result| result.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    buffer.slice(..).get_mapped_range().unwrap().to_vec()
}

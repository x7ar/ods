//! The 3D figure. It listens to the microphone, looks at the mouse and taps along with the keys.
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::*;

/// Pixels along each side of its picture.
const SIZE: u32 = 512;

/// As the program on the graphics card reads it.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Pose {
    pub time: f32,
    /// How far it is open, like the rest from 0 to 1.
    pub mouth: f32,
    /// From -1 to 1.
    pub look: [f32; 2],
    pub who: f32,
    pub blink: f32,
    pub left: f32,
    pub right: f32,
    pub fur: [f32; 4],
}

pub struct Figure {
    context: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    pose: ID3D11Buffer,
    pub texture: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
}

/// Compiled by build.rs from figure.hlsl.
const VERTEX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vertex"));
const PIXEL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/pixel"));

impl Figure {
    pub fn new(device: &ID3D11Device) -> Result<Figure> {
        unsafe {
            let (mut vertex, mut pixel, mut pose, mut texture, mut view) = (None, None, None, None, None);
            device.CreateVertexShader(VERTEX, None, Some(&mut vertex))?;
            device.CreatePixelShader(PIXEL, None, Some(&mut pixel))?;
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: size_of::<Pose>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            device.CreateBuffer(&desc, None, Some(&mut pose))?;
            let desc = D3D11_TEXTURE2D_DESC {
                Width: SIZE,
                Height: SIZE,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                ..Default::default()
            };
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture = texture.unwrap();
            device.CreateRenderTargetView(&texture, None, Some(&mut view))?;
            let context = device.GetImmediateContext()?;
            Ok(Figure { context, vertex: vertex.unwrap(), pixel: pixel.unwrap(), pose: pose.unwrap(), texture, view: view.unwrap() })
        }
    }

    pub fn draw(&self, pose: &Pose) {
        let c = &self.context;
        unsafe {
            // The encoder uses the same device from other threads.
            let lock = c.cast::<ID3D11Multithread>().ok();
            if let Some(l) = &lock {
                l.Enter();
            }
            c.UpdateSubresource(&self.pose, 0, None, pose as *const Pose as _, 0, 0);
            let area = D3D11_VIEWPORT { Width: SIZE as f32, Height: SIZE as f32, MaxDepth: 1.0, ..Default::default() };
            c.RSSetViewports(Some(&[area]));
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vertex, None);
            c.PSSetShader(&self.pixel, None);
            c.PSSetConstantBuffers(0, Some(&[Some(self.pose.clone())]));
            c.OMSetRenderTargets(Some(&[Some(self.view.clone())]), None);
            c.Draw(3, 0);
            c.OMSetRenderTargets(None, None);
            if let Some(l) = &lock {
                l.Leave();
            }
        }
    }
}

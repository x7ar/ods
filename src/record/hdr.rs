//! Screens in HDR. Windows would cut off everything brighter than 80 nits in an ordinary picture of
//! them, and they show even plain white much brighter. So their pictures are taken with all of their
//! light, and turned into ordinary ones here.
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Devices::Display::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::*;

/// The light of a screen in HDR, where 1 is 80 nits.
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    /// Ordinary white, which the user sets in Windows.
    pub white: f32,
    /// The brightest it can show.
    pub peak: f32,
}

/// The light of this screen, unless it shows ordinary colours.
pub fn light(monitor: isize) -> Option<Light> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let cards = (0..).map_while(|i| factory.EnumAdapters1(i).ok());
        let mut outputs = cards.flat_map(|c| (0..).map_while(move |i| c.EnumOutputs(i).ok()));
        let screen = outputs.find_map(|o| o.cast::<IDXGIOutput6>().ok()?.GetDesc1().ok().filter(|d| d.Monitor.0 as isize == monitor))?;
        (screen.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020)
            .then(|| Light { white: white(&screen.DeviceName).unwrap_or(2.5), peak: screen.MaxLuminance / 80.0 })
    }
}

/// How bright Windows shows ordinary white on the screen of this name.
unsafe fn white(name: &[u16; 32]) -> Option<f32> {
    unsafe {
        let (mut paths, mut modes) = (0, 0);
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes).ok().ok()?;
        let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        let (p, m) = (path.as_mut_ptr(), mode.as_mut_ptr());
        QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, p, &mut modes, m, None).ok().ok()?;
        path.iter().take(paths as usize).find_map(|p| {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            source.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of_val(&source) as u32,
                adapterId: p.sourceInfo.adapterId,
                id: p.sourceInfo.id,
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0 || source.viewGdiDeviceName != *name {
                return None;
            }
            let mut level = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
            level.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                size: size_of_val(&level) as u32,
                adapterId: p.targetInfo.adapterId,
                id: p.targetInfo.id,
            };
            let known = DisplayConfigGetDeviceInfo(&mut level.header) == 0 && level.SDRWhiteLevel > 0;
            known.then_some(level.SDRWhiteLevel as f32 / 1000.0)
        })
    }
}

/// How pictures of a screen with this light are taken.
pub fn format(light: Option<Light>) -> DirectXPixelFormat {
    if light.is_some() { DirectXPixelFormat::R16G16B16A16Float } else { DirectXPixelFormat::B8G8R8A8UIntNormalized }
}

/// Compiled by build.rs from hdr.hlsl.
const VERTEX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hdr_vertex"));
const PIXEL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hdr_pixel"));

/// Makes ordinary pictures of those in HDR.
pub struct Tone {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    light: ID3D11Buffer,
    size: (u32, u32),
    texture: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
}

impl Tone {
    pub fn new(device: &ID3D11Device, size: (u32, u32), light: Light) -> Result<Tone> {
        unsafe {
            let (mut vertex, mut pixel, mut buffer, mut texture, mut view) = (None, None, None, None, None);
            device.CreateVertexShader(VERTEX, None, Some(&mut vertex))?;
            device.CreatePixelShader(PIXEL, None, Some(&mut pixel))?;
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: size_of::<Light>() as u32,
                Usage: D3D11_USAGE_IMMUTABLE,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            let data = D3D11_SUBRESOURCE_DATA { pSysMem: &light as *const Light as _, ..Default::default() };
            device.CreateBuffer(&desc, Some(&data), Some(&mut buffer))?;
            let desc = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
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
            Ok(Tone {
                device: device.clone(),
                context: device.GetImmediateContext()?,
                vertex: vertex.unwrap(),
                pixel: pixel.unwrap(),
                light: buffer.unwrap(),
                size,
                texture,
                view: view.unwrap(),
            })
        }
    }

    /// The same texture every time.
    pub fn ordinary(&self, from: &ID3D11Texture2D) -> Result<ID3D11Texture2D> {
        let c = &self.context;
        unsafe {
            let mut source = None;
            self.device.CreateShaderResourceView(from, None, Some(&mut source))?;
            // The encoder uses the same device from other threads.
            let lock = c.cast::<ID3D11Multithread>().ok();
            if let Some(l) = &lock {
                l.Enter();
            }
            let area = D3D11_VIEWPORT { Width: self.size.0 as f32, Height: self.size.1 as f32, MaxDepth: 1.0, ..Default::default() };
            c.RSSetViewports(Some(&[area]));
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vertex, None);
            c.PSSetShader(&self.pixel, None);
            c.PSSetConstantBuffers(0, Some(&[Some(self.light.clone())]));
            c.PSSetShaderResources(0, Some(&[source]));
            c.OMSetRenderTargets(Some(&[Some(self.view.clone())]), None);
            c.Draw(3, 0);
            c.OMSetRenderTargets(None, None);
            // Windows cannot draw its next picture into a texture that is still bound here.
            c.PSSetShaderResources(0, Some(&[None]));
            if let Some(l) = &lock {
                l.Leave();
            }
        }
        Ok(self.texture.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A half float, for numbers that are neither tiny nor negative.
    fn half(x: f32) -> u16 {
        if x < 6.2e-5 { 0 } else { ((x.to_bits() >> 13) - (112 << 10)) as u16 }
    }

    /// What it costs to ask, to be looked at by hand.
    #[test]
    #[ignore]
    fn asks_quickly() {
        for s in crate::record::screens::screens() {
            let t = std::time::Instant::now();
            let light = (0..20).map(|_| light(s.monitor)).next_back();
            println!("{light:?} in {:?}", t.elapsed() / 20);
        }
    }

    #[test]
    fn keeps_ordinary_colours_and_saves_the_bright_ones() {
        let light = Light { white: 3.0, peak: 19.0 };
        let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        // As Windows shows them: greys and a colour from an ordinary program, then ever brighter light, then bright red.
        let mut colours: Vec<[f32; 3]> = [0.0, 40.0, 128.0, 200.0, 225.0].map(|v: f32| [linear(v / 255.0); 3]).to_vec();
        colours.push([200.0, 100.0, 50.0].map(|v: f32| linear(v / 255.0)));
        colours.extend([1.0, 1.5, 2.0, 4.0, 19.0 / 3.0, 40.0].map(|v| [v; 3]));
        colours.push([4.0, 1.0, 0.0]);
        let data: Vec<u16> = colours.iter().flat_map(|c| [c[0], c[1], c[2], 1.0 / 3.0].map(|x| half(x * light.white))).collect();
        let size = (colours.len() as u32, 1);
        let (d, c) = crate::record::card::device(None).unwrap();
        let out = unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: 1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let from = D3D11_SUBRESOURCE_DATA { pSysMem: data.as_ptr() as _, SysMemPitch: size.0 * 8, ..Default::default() };
            let (mut hdr, mut copy) = (None, None);
            d.CreateTexture2D(&desc, Some(&from), Some(&mut hdr)).unwrap();
            let made = Tone::new(&d, size, light).unwrap().ordinary(&hdr.unwrap()).unwrap();
            (desc.Format, desc.Usage, desc.BindFlags) = (DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_STAGING, 0);
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            d.CreateTexture2D(&desc, None, Some(&mut copy)).unwrap();
            let copy = copy.unwrap();
            c.CopyResource(&copy, &made);
            let mut map = Default::default();
            c.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            std::slice::from_raw_parts(map.pData as *const [u8; 4], colours.len()).to_vec()
        };
        let out: Vec<[u8; 3]> = out.iter().map(|p| [p[2], p[1], p[0]]).collect();
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1);
        for (got, want) in out.iter().zip([[0; 3], [40; 3], [128; 3], [200; 3], [225; 3], [200, 100, 50]]) {
            assert!(near(*got, want), "{got:?} {want:?}");
        }
        // White stays white to the eye, and what is brighter can still be told apart up to the peak.
        let bright: Vec<u8> = out[6..12].iter().map(|p| p[0]).collect();
        assert!(bright[0] >= 240 && bright.is_sorted() && bright[0] + 5 < bright[2] && bright[3] < bright[4], "{bright:?}");
        assert_eq!(bright[4..], [255, 255]);
        assert!(out[12][0] > 245 && out[12][1] < 150 && out[12][2] == 0, "{:?}", out[12]);
    }
}

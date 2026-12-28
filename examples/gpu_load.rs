//! Stand-in for a heavy game: an uncapped full-screen shader on the primary screen.
//! Prints average fps and the 1% low, to compare with and without a recording running.
//! Usage: gpu_load <seconds> <shader iterations> [fps limit, 0 = none] [1 = on the leftmost screen]
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const SHADER: &str = r#"
cbuffer C : register(b0) { float t; int iters; float2 res; };
float4 vs(uint i : SV_VertexID) : SV_Position { return float4((i << 1 & 2) * 2.0 - 1, (i & 2) * -2.0 + 1, 0, 1); }
float4 ps(float4 p : SV_Position) : SV_Target {
    float2 u = p.xy / res.y * 6 + float2(t * 0.7, t * 0.3); float3 c = 0;
    [loop] for (int i = 0; i < iters; i++) {
        u = float2(u.x * 0.8 - u.y * 0.6, u.x * 0.6 + u.y * 0.8) * 1.07 + sin(u.yx * 1.3 + t) * 0.5;
        c += 0.5 + 0.5 * cos(u.xyx + float3(0, 2, 4));
    }
    return float4(frac(c / iters * 3), 1);
}"#;

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, w, l) }
}

unsafe fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    unsafe {
        let mut blob = None;
        D3DCompile(SHADER.as_ptr() as _, SHADER.len(), None, None, None, entry, target, 0, 0, &mut blob, None)?;
        let b = blob.unwrap();
        Ok(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec())
    }
}

fn main() -> Result<()> {
    let arg = |n: usize, d: u32| std::env::args().nth(n).and_then(|a| a.parse().ok()).unwrap_or(d);
    let (secs, iters, limit) = (arg(1, 8), arg(2, 60), arg(3, 0));
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst = GetModuleHandleW(None)?;
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst.into(), lpszClassName: w!("gpu_load"), ..Default::default() };
        RegisterClassW(&wc);
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let x = if arg(4, 0) == 1 { GetSystemMetrics(SM_XVIRTUALSCREEN) } else { 0 };
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            w!("gpu_load"),
            w!("gpu_load"),
            WS_POPUP | WS_VISIBLE,
            x,
            0,
            sw,
            sh,
            None,
            None,
            Some(inst.into()),
            None,
        )?;
        let desc = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC { Width: sw as u32, Height: sh as u32, Format: DXGI_FORMAT_R8G8B8A8_UNORM, ..Default::default() },
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 3,
            OutputWindow: hwnd,
            Windowed: true.into(),
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            Flags: DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32,
        };
        let (mut sc, mut dev, mut ctx) = (None, None, None);
        D3D11CreateDeviceAndSwapChain(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            None,
            D3D11_SDK_VERSION,
            Some(&desc),
            Some(&mut sc),
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )?;
        let (sc, dev, ctx) = (sc.unwrap(), dev.unwrap(), ctx.unwrap());
        let back: ID3D11Texture2D = sc.GetBuffer(0)?;
        let mut rtv = None;
        dev.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
        let (mut vs, mut ps, mut cb) = (None, None, None);
        dev.CreateVertexShader(&compile(s!("vs"), s!("vs_5_0"))?, None, Some(&mut vs))?;
        dev.CreatePixelShader(&compile(s!("ps"), s!("ps_5_0"))?, None, Some(&mut ps))?;
        dev.CreateBuffer(
            &D3D11_BUFFER_DESC { ByteWidth: 16, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() },
            None,
            Some(&mut cb),
        )?;
        let cb = cb.unwrap();
        ctx.VSSetShader(&vs.unwrap(), None);
        ctx.PSSetShader(&ps.unwrap(), None);
        ctx.PSSetConstantBuffers(0, Some(&[Some(cb.clone())]));
        ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        // Many small draws, as games do: one huge draw would block every other program's GPU work.
        let (tw, th) = (sw as f32 / 16.0, sh as f32 / 9.0);
        let tiles: Vec<_> = (0..144)
            .map(|i| D3D11_VIEWPORT {
                TopLeftX: (i % 16) as f32 * tw,
                TopLeftY: (i / 16) as f32 * th,
                Width: tw,
                Height: th,
                MaxDepth: 1.0,
                ..Default::default()
            })
            .collect();

        let start = Instant::now();
        let (mut last, mut times) = (start, Vec::new());
        while start.elapsed().as_secs() < secs as u64 {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
            let data = (start.elapsed().as_secs_f32(), iters, sw as f32, sh as f32);
            let data: [u32; 4] = [data.0.to_bits(), data.1, data.2.to_bits(), data.3.to_bits()];
            ctx.UpdateSubresource(&cb, 0, None, data.as_ptr() as _, 0, 0);
            ctx.OMSetRenderTargets(Some(&[rtv.clone()]), None);
            for t in &tiles {
                ctx.RSSetViewports(Some(std::slice::from_ref(t)));
                ctx.Draw(3, 0);
            }
            if limit > 0 {
                std::thread::sleep((last + Duration::from_secs_f64(1.0 / limit as f64)).saturating_duration_since(Instant::now()));
            }
            sc.Present(0, DXGI_PRESENT_ALLOW_TEARING).ok()?;
            let now = Instant::now();
            // The first second is start-up noise.
            if start.elapsed().as_secs_f32() > 1.0 {
                times.push((now - last).as_secs_f64());
            }
            last = now;
        }
        times.sort_by(|a, b| b.total_cmp(a));
        let worst = &times[..(times.len() / 100).max(1)];
        println!(
            "avg {:.1} fps, 1% low {:.1} fps",
            times.len() as f64 / times.iter().sum::<f64>(),
            worst.len() as f64 / worst.iter().sum::<f64>()
        );
    }
    Ok(())
}

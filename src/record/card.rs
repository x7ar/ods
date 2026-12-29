//! The graphics cards of this computer, and the device on the one that the user has chosen.
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::*;

pub struct Card {
    pub name: String,
    pub driver: String,
    pub adapter: IDXGIAdapter1,
}

/// Without the one that Windows only imitates.
// shortcut: two cards of the same model count as one, which is the first; tell them apart by their
// place in the computer if anybody has such a pair.
pub fn list() -> Vec<Card> {
    let mut list: Vec<Card> = vec![];
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return list };
    for i in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else { break };
        let Ok(d) = (unsafe { adapter.GetDesc1() }) else { continue };
        let name = String::from_utf16_lossy(&d.Description).trim_end_matches('\0').trim().to_string();
        // One card can be there once for each program that adds screens to it.
        if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || list.iter().any(|c| c.name == name) {
            continue;
        }
        let v = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }.unwrap_or(0) as u64;
        let driver = [48, 32, 16, 0].map(|b| (v >> b & 0xffff).to_string()).join(".");
        list.push(Card { name, driver, adapter });
    }
    list
}

/// The card of this name, if there is one. An empty name leaves the choice to Windows.
pub fn find(name: &str) -> Option<Card> {
    if name.is_empty() { None } else { list().into_iter().find(|c| c.name == name) }
}

/// `NVIDIA GeForce RTX 3070` without what does not tell it from others.
pub fn short(name: &str) -> String {
    let word = |w: &&str| !["NVIDIA", "GeForce", "AMD", "Intel", "Graphics"].contains(w);
    let plain = name.replace("(R)", "").replace("(TM)", "");
    let words: Vec<_> = plain.split_whitespace().filter(word).collect();
    // `AMD Radeon Graphics` still says something, `Intel Graphics` would not.
    if words.is_empty() { plain } else { words.join(" ") }
}

/// A device that can record: on this card, or on the one Windows takes first.
pub fn device(card: Option<&Card>) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut d, mut c) = (None, None);
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
    let kind = if card.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
    let (none, version) = (HMODULE::default(), D3D11_SDK_VERSION);
    let on: Option<IDXGIAdapter> = card.map(|c| c.adapter.cast()).transpose()?;
    unsafe { D3D11CreateDevice(on.as_ref(), kind, none, flags, None, version, Some(&mut d), None, Some(&mut c))? };
    Ok((d.unwrap(), c.unwrap()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_short() {
        let names = ["NVIDIA GeForce RTX 3070", "Intel(R) UHD Graphics 730", "AMD Radeon(TM) Graphics", "Intel(R) Graphics"];
        assert_eq!(names.map(short), ["RTX 3070", "UHD 730", "Radeon", "Intel Graphics"]);
    }

    #[test]
    fn a_chosen_card_gives_the_device() {
        assert!(find("").is_none() && find("no such card").is_none());
        for card in list() {
            assert!(find(&card.name).is_some());
            let (d, _) = device(Some(&card)).unwrap();
            let on = unsafe { d.cast::<IDXGIDevice>().and_then(|d| d.GetAdapter()).and_then(|a| a.GetDesc()).unwrap() };
            assert_eq!(on.AdapterLuid, unsafe { card.adapter.GetDesc1() }.unwrap().AdapterLuid);
        }
    }
}

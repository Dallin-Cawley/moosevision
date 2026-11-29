//! Pick the inference engine and GPU, the same way on every platform (port of `onnx/gpus.py`).
//!
//! The first engine in `MOOSEVISION_PROVIDERS` that is built into this binary is used:
//! CUDA (NVIDIA), MIGraphX (AMD on Linux), DirectML (any GPU on Windows), else the CPU.
//! `MOOSEVISION_GPU` picks the GPU: `auto` = the card with the most dedicated video memory
//! (never the integrated GPU or Windows' software renderer), a number, or part of its name.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    pub index: i32,
    pub name: String,
    pub vendor: String,
    pub dedicated_mb: u64,
    pub software: bool,
}

impl std::fmt::Display for Adapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.dedicated_mb >= 1024 {
            write!(f, "{} ({:.0} GB dedicated)", self.name, self.dedicated_mb as f64 / 1024.0)
        } else {
            write!(f, "{} ({} MB dedicated)", self.name, self.dedicated_mb)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Cuda,
    MiGraphX,
    DirectML,
    Cpu,
}

impl Provider {
    pub fn parse(s: &str) -> Option<Provider> {
        match s.trim().to_lowercase().trim_end_matches("executionprovider") {
            "cuda" => Some(Provider::Cuda),
            "migraphx" => Some(Provider::MiGraphX),
            "directml" | "dml" => Some(Provider::DirectML),
            "cpu" => Some(Provider::Cpu),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::Cuda => "CUDA",
            Provider::MiGraphX => "MIGraphX",
            Provider::DirectML => "DirectML",
            Provider::Cpu => "CPU",
        }
    }

    /// Built into this binary (cargo features).
    pub fn compiled(self) -> bool {
        match self {
            Provider::Cuda => cfg!(feature = "cuda"),
            Provider::MiGraphX => cfg!(feature = "migraphx"),
            Provider::DirectML => cfg!(feature = "directml"),
            Provider::Cpu => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub provider: Provider,
    pub device_id: i32,
    pub description: String,
}

pub fn choose_adapter<'a>(setting: &str, adapters: &'a [Adapter]) -> Option<&'a Adapter> {
    let text = setting.trim().to_lowercase();
    if let Ok(idx) = text.parse::<i32>() {
        if let Some(a) = adapters.iter().find(|a| a.index == idx) {
            return Some(a); // a number is an index if such a GPU exists, else part of a name ("7900")
        }
    }
    let hardware = adapters.iter().filter(|a| !a.software);
    if text.is_empty() || text == "auto" {
        return hardware.max_by_key(|a| (a.dedicated_mb, -a.index));
    }
    hardware.into_iter().find(|a| a.name.to_lowercase().contains(&text))
}

/// First usable engine from `wanted`; the CPU is always the fallback.
pub fn plan(wanted: &[String], gpu: &str, adapters: &[Adapter]) -> Result<Plan, String> {
    let explicit = !matches!(gpu.trim().to_lowercase().as_str(), "" | "auto");
    for p in wanted.iter().filter_map(|s| Provider::parse(s)).filter(|p| p.compiled()) {
        match p {
            Provider::Cpu => break,
            Provider::DirectML => match choose_adapter(gpu, adapters) {
                Some(a) => {
                    return Ok(Plan { provider: p, device_id: a.index, description: format!("GPU: {a} via DirectML (device {})", a.index) });
                }
                None if explicit => {
                    let names: Vec<String> = adapters.iter().map(|a| format!("{}: {}", a.index, a.name)).collect();
                    return Err(format!(
                        "MOOSEVISION_GPU={gpu:?} matches no GPU (available: {}). Run `moosevision doctor`, or use auto.",
                        if names.is_empty() { "none found".into() } else { names.join(", ") }
                    ));
                }
                None => continue, // no usable GPU: try the next engine
            },
            Provider::Cuda | Provider::MiGraphX => {
                let dev = gpu.trim().parse::<i32>().unwrap_or(0);
                return Ok(Plan { provider: p, device_id: dev, description: format!("GPU: device {dev} via {}", p.name()) });
            }
        }
    }
    Ok(Plan { provider: Provider::Cpu, device_id: 0, description: "CPU".into() })
}

/// GPUs as DirectML numbers them (DXGI enumeration order). Empty on other platforms.
#[cfg(windows)]
pub fn list_adapters() -> Vec<Adapter> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
    let mut out = Vec::new();
    // SAFETY: plain COM calls; every returned interface is reference-counted and released on drop.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return out };
        let mut i = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            if let Ok(desc) = adapter.GetDesc1() {
                let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
                out.push(Adapter {
                    index: i as i32,
                    name: String::from_utf16_lossy(&desc.Description[..end]).trim().to_string(),
                    vendor: vendor(desc.VendorId),
                    dedicated_mb: (desc.DedicatedVideoMemory / (1024 * 1024)) as u64,
                    software: desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0,
                });
            }
            i += 1;
        }
    }
    out
}

#[cfg(not(windows))]
pub fn list_adapters() -> Vec<Adapter> {
    Vec::new()
}

#[cfg_attr(not(windows), allow(dead_code))]
fn vendor(id: u32) -> String {
    match id {
        0x1002 => "AMD".into(),
        0x10DE => "NVIDIA".into(),
        0x8086 => "Intel".into(),
        0x1414 => "Microsoft".into(),
        other => format!("{other:#x}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ads() -> Vec<Adapter> {
        vec![
            Adapter { index: 0, name: "AMD Radeon(TM) Graphics".into(), vendor: "AMD".into(), dedicated_mb: 485, software: false },
            Adapter { index: 1, name: "NVIDIA GeForce RTX 4070".into(), vendor: "NVIDIA".into(), dedicated_mb: 12282, software: false },
            Adapter { index: 2, name: "Microsoft Basic Render Driver".into(), vendor: "Microsoft".into(), dedicated_mb: 0, software: true },
        ]
    }

    #[test]
    fn choose() {
        let a = ads();
        assert_eq!(choose_adapter("auto", &a).unwrap().index, 1);
        assert_eq!(choose_adapter("0", &a).unwrap().index, 0);
        assert_eq!(choose_adapter("rtx", &a).unwrap().index, 1);
        assert_eq!(choose_adapter("4070", &a).unwrap().index, 1);
        assert!(choose_adapter("Arc", &a).is_none());
        assert!(choose_adapter("auto", &a[2..]).is_none());
    }

    #[test]
    fn cpu_when_nothing_else_is_built_in() {
        let wanted: Vec<String> = ["cuda", "migraphx", "directml", "cpu"].iter().map(|s| s.to_string()).collect();
        let p = plan(&wanted, "auto", &[]).unwrap();
        if !cfg!(any(feature = "cuda", feature = "migraphx", feature = "directml")) {
            assert_eq!(p.provider, Provider::Cpu);
        }
    }
}

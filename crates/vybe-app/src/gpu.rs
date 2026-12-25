//! The graphics cards in this computer, for the Preferences lists.

use egui_wgpu::wgpu;

/// A graphics card, by one of the drivers that can talk to it.
#[derive(Debug, Clone, PartialEq)]
pub struct Adapter {
    pub name: String,
    pub backend: wgpu::Backend,
    pub kind: wgpu::DeviceType,
}

impl Adapter {
    pub fn of(info: &wgpu::AdapterInfo) -> Self {
        Self {
            name: info.name.clone(),
            backend: info.backend,
            kind: info.device_type,
        }
    }

    /// What settings remember it by.
    pub fn id(&self) -> String {
        self.name.clone()
    }

    pub fn label(&self) -> String {
        let kind = match self.kind {
            wgpu::DeviceType::DiscreteGpu => "dedicated",
            wgpu::DeviceType::IntegratedGpu => "built in",
            wgpu::DeviceType::VirtualGpu => "virtual",
            _ => "other",
        };
        format!("{} ({kind}, {:?})", self.name, self.backend)
    }
}

/// Each card once, by its best driver: Vulkan, Metal or DirectX before OpenGL. Software
/// stand-ins aren't cards. Dedicated cards come first.
pub fn cards(found: impl IntoIterator<Item = Adapter>) -> Vec<Adapter> {
    let rank = |a: &Adapter| {
        let driver = match a.backend {
            wgpu::Backend::Gl => 1,
            _ => 0,
        };
        let kind = match a.kind {
            wgpu::DeviceType::DiscreteGpu => 0,
            wgpu::DeviceType::IntegratedGpu => 1,
            _ => 2,
        };
        (kind, driver)
    };
    let mut found: Vec<_> = found
        .into_iter()
        .filter(|a| a.kind != wgpu::DeviceType::Cpu)
        .collect();
    found.sort_by_key(rank);
    let mut out: Vec<Adapter> = Vec::new();
    for a in found {
        // The same card by another driver has the same name; OpenGL often adds to it.
        let same = |b: &Adapter| {
            b.name == a.name
                || (a.backend == wgpu::Backend::Gl
                    && b.backend != wgpu::Backend::Gl
                    && a.name.contains(&b.name))
        };
        if !out.iter().any(same) {
            out.push(a);
        }
    }
    out
}

/// The cards present now.
pub fn detect() -> Vec<Adapter> {
    let instance = wgpu::Instance::default();
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    cards(adapters.iter().map(|a| Adapter::of(&a.get_info())))
}

/// Makes the viewport use the card called `wanted`, when it's there and can draw on the
/// window; otherwise the system's choice.
pub fn prefer(options: &mut eframe::NativeOptions, wanted: String) {
    let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup else {
        return;
    };
    setup.native_adapter_selector = Some(std::sync::Arc::new(move |adapters, surface| {
        let usable = |a: &&wgpu::Adapter| surface.is_none_or(|s| a.is_surface_supported(s));
        let seen: Vec<_> = adapters
            .iter()
            .filter(usable)
            .map(|a| Adapter::of(&a.get_info()))
            .collect();
        let chosen = pick(&seen, &wanted).ok_or("no graphics card can draw the window")?;
        adapters
            .iter()
            .filter(usable)
            .nth(chosen)
            .cloned()
            .ok_or_else(|| "the graphics card went away".into())
    }));
}

/// The index of the adapter to use: the one called `wanted` by its best driver, else the
/// first real card, else whatever there is.
fn pick(seen: &[Adapter], wanted: &str) -> Option<usize> {
    let best = cards(seen.iter().cloned());
    let card = best
        .iter()
        .find(|c| c.id() == wanted)
        .or_else(|| best.first())
        .or_else(|| seen.first())?;
    seen.iter().position(|a| a == card)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::{Backend, DeviceType};

    fn a(name: &str, backend: Backend, kind: DeviceType) -> Adapter {
        Adapter {
            name: name.into(),
            backend,
            kind,
        }
    }

    fn seen() -> Vec<Adapter> {
        vec![
            a("llvmpipe", Backend::Vulkan, DeviceType::Cpu),
            a("Mesa Arc Graphics (MTL)", Backend::Gl, DeviceType::Other),
            a("Arc Graphics", Backend::Vulkan, DeviceType::IntegratedGpu),
            a("RTX 4070", Backend::Vulkan, DeviceType::DiscreteGpu),
        ]
    }

    #[test]
    fn each_card_is_listed_once_without_software() {
        let names: Vec<_> = cards(seen()).iter().map(|c| c.name.clone()).collect();
        assert_eq!(names, ["RTX 4070", "Arc Graphics"]);
        // Two cards whose names overlap are two cards.
        let two = cards([
            a("RTX 4070", Backend::Vulkan, DeviceType::DiscreteGpu),
            a("RTX 4070 Ti", Backend::Vulkan, DeviceType::DiscreteGpu),
        ]);
        assert_eq!(two.len(), 2);
    }

    #[test]
    fn the_wanted_card_is_picked_or_another_that_works() {
        assert_eq!(pick(&seen(), "Arc Graphics"), Some(2));
        assert_eq!(pick(&seen(), "A card that was taken out"), Some(3));
        assert_eq!(pick(&seen()[..1], "x"), Some(0));
        assert_eq!(pick(&[], "x"), None);
    }
}

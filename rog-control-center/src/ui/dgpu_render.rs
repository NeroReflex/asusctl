//! Detect the dGPU's DRM render node, for COSMIC_RENDER_DEVICE.
#![allow(dead_code)] // temporary, until the GUI uses it

use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderNode {
    pub name: String, // e.g. "renderD129"
    pub vendor: u32,  // PCI vendor id: 0x10de NVIDIA, 0x8086 Intel, 0x1002 AMD
    pub boot_vga: bool,
}

pub fn list_render_nodes() -> Vec<RenderNode> {
    list_from(Path::new("/sys/class/drm"))
}

fn list_from(root: &Path) -> Vec<RenderNode> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return out;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with("renderD") {
            continue;
        }
        let dev = e.path().join("device");
        let Some(vendor) = fs::read_to_string(dev.join("vendor"))
            .ok()
            .and_then(|s| u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok())
        else {
            continue;
        };
        let boot_vga = fs::read_to_string(dev.join("boot_vga"))
            .map(|s| s.trim() == "1")
            .unwrap_or(false);
        out.push(RenderNode { name, vendor, boot_vga });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The dGPU is the one non-boot node, and only if that is unambiguous:
/// at least two nodes, exactly one boot GPU, exactly one other.
pub fn find_dgpu(nodes: &[RenderNode]) -> Option<&RenderNode> {
    if nodes.len() < 2 || nodes.iter().filter(|n| n.boot_vga).count() != 1 {
        return None;
    }
    let mut others = nodes.iter().filter(|n| !n.boot_vga);
    let first = others.next()?;
    if others.next().is_some() {
        return None;
    }
    Some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(name: &str, vendor: u32, boot: bool) -> RenderNode {
        RenderNode { name: name.into(), vendor, boot_vga: boot }
    }

    #[test]
    fn picks_the_non_boot_node() {
        let v = vec![n("renderD128", 0x8086, true), n("renderD129", 0x10de, false)];
        assert_eq!(find_dgpu(&v).unwrap().name, "renderD129");
    }

    #[test]
    fn single_gpu_or_ambiguous_gives_none() {
        assert!(find_dgpu(&[n("renderD128", 0x8086, true)]).is_none());
        let v = vec![
            n("renderD128", 0x8086, true),
            n("renderD129", 0x10de, false),
            n("renderD130", 0x1002, false),
        ];
        assert!(find_dgpu(&v).is_none());
    }

    #[test]
    fn print_real_nodes() {
        let nodes = list_render_nodes();
        println!("{nodes:#?}");
        println!("dgpu: {:?}", find_dgpu(&nodes));
    }
}

//! Read/write ~/.config/environment.d/cosmic-gpu.conf (COSMIC_RENDER_DEVICE).
#![allow(dead_code)] // temporary, until the GUI uses it

use std::io;
use std::path::{Path, PathBuf};
use std::{env, fs};

use super::dgpu_render::RenderNode;

const VAR: &str = "COSMIC_RENDER_DEVICE";

pub fn config_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("environment.d").join("cosmic-gpu.conf"))
}

/// True if the file holds only COSMIC_RENDER_DEVICE lines (plus blanks/comments),
/// so it is safe for us to rewrite or delete.
fn is_ours(content: &str) -> bool {
    content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .all(|l| l.starts_with(&format!("{VAR}=")))
}

pub fn is_enabled(path: &Path, node: &RenderNode) -> bool {
    let want = format!("{VAR}={}", node.name);
    fs::read_to_string(path)
        .map(|s| s.lines().any(|l| l.trim() == want))
        .unwrap_or(false)
}

pub fn enable(path: &Path, node: &RenderNode) -> io::Result<()> {
    if let Ok(existing) = fs::read_to_string(path) {
        if !is_ours(&existing) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "cosmic-gpu.conf has other settings; not overwriting it",
            ));
        }
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, format!("{VAR}={}\n", node.name))
}

pub fn disable(path: &Path) -> io::Result<()> {
    match fs::read_to_string(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(existing) if is_ours(&existing) => fs::remove_file(path),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cosmic-gpu.conf has other settings; not deleting it",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> RenderNode {
        RenderNode { name: "renderD129".into(), vendor: 0x10de, boot_vga: false }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = env::temp_dir().join(format!("dgpu_conf_{}_{}", std::process::id(), name));
        let _ = fs::remove_dir_all(&d);
        d.join("environment.d").join("cosmic-gpu.conf")
    }

    #[test]
    fn enable_then_disable() {
        let p = tmp("roundtrip");
        assert!(!is_enabled(&p, &node()));
        enable(&p, &node()).unwrap();
        assert!(is_enabled(&p, &node()));
        disable(&p).unwrap();
        assert!(!p.exists());
        disable(&p).unwrap(); // already gone is fine
    }

    #[test]
    fn refuses_files_with_other_settings() {
        let p = tmp("foreign");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, "FOO=bar\nCOSMIC_RENDER_DEVICE=renderD128\n").unwrap();
        assert!(enable(&p, &node()).is_err());
        assert!(disable(&p).is_err());
        assert!(p.exists());
    }

    #[test]
    fn replaces_a_stale_node() {
        let p = tmp("stale");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, "COSMIC_RENDER_DEVICE=renderD130\n").unwrap();
        enable(&p, &node()).unwrap();
        assert!(is_enabled(&p, &node()));
    }
}

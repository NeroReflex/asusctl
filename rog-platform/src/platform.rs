use std::fmt::Display;
use std::path::{Path, PathBuf};

use log::{info, warn};
use serde::{Deserialize, Serialize};
use zbus::zvariant::{OwnedValue, Type, Value};

use crate::error::{PlatformError, Result};
use crate::{
    has_attr, read_attr_string, read_attr_string_array, to_device, watch_attr, write_attr_string,
};

/// Per-handler platform profile class devices (kernel 6.14+).
const PLATFORM_PROFILE_CLASS: &str = "/sys/class/platform-profile";

/// The "platform" device provides access to things like:
/// - `dgpu_disable`
/// - `egpu_enable`
/// - `panel_od`
/// - `gpu_mux`
/// - various CPU an GPU tunings
/// - `keyboard_mode`, set keyboard RGB mode and speed
/// - `keyboard_state`, set keyboard power states
#[derive(Debug, PartialEq, Eq, PartialOrd, Clone)]
pub struct RogPlatform {
    path: PathBuf,
    pp_path: PathBuf,
}

impl RogPlatform {
    has_attr!(
        /// The acpi platform_profile support
        "platform_profile" pp_path
    );
    watch_attr!(
        /// The acpi platform_profile support
        "platform_profile" pp_path
    );
    has_attr!(
        /// The acpi platform_profile support
        "platform_profile_choices" pp_path
    );
    watch_attr!(
        /// The acpi platform_profile support
        "platform_profile_choices" pp_path
    );

    /// The acpi platform_profile. Reports `quiet` when the low-power profile
    /// is split across handlers (see [`Self::split_low_power_handlers`]).
    pub fn get_platform_profile(&self) -> Result<String> {
        let profile = read_attr_string(&to_device(&self.pp_path)?, "platform_profile")?;
        if profile.trim() == "custom" && self.split_low_power_active() {
            return Ok(<&str>::from(PlatformProfile::Quiet).to_owned());
        }
        Ok(profile)
    }

    /// Set the acpi platform_profile. `quiet`/`low-power` are written to each
    /// handler directly when the legacy interface can't express them.
    pub fn set_platform_profile(&self, value: &str) -> Result<()> {
        let profile = PlatformProfile::from(value);
        if matches!(profile, PlatformProfile::Quiet | PlatformProfile::LowPower)
            && let Some(handlers) = self.split_low_power_handlers()
        {
            return write_handler_profiles(&handlers);
        }
        write_attr_string(&mut to_device(&self.pp_path)?, "platform_profile", value)
    }

    /// The acpi platform_profile_choices, plus `Quiet` when the low-power
    /// profile is only reachable per handler.
    pub fn get_platform_profile_choices(&self) -> Result<Vec<PlatformProfile>> {
        let mut choices = self.legacy_platform_profile_choices()?;
        if self.split_low_power_handlers().is_some() {
            choices.insert(0, PlatformProfile::Quiet);
        }
        Ok(choices)
    }

    fn legacy_platform_profile_choices(&self) -> Result<Vec<PlatformProfile>> {
        read_attr_string_array(&to_device(&self.pp_path)?, "platform_profile_choices")
    }

    /// With several platform_profile handlers the legacy interface only lists
    /// the choices common to all of them. On Intel Panther Lake the SoC Power
    /// Slider offers `low-power` while asus-wmi offers `quiet`, so neither is
    /// listed although both mean the same thing. Returns, for every handler,
    /// the name of its low-power profile, or `None` if the legacy interface
    /// already works or some handler has no low-power profile.
    fn split_low_power_handlers(&self) -> Option<Vec<(PathBuf, &'static str)>> {
        let legacy = self.legacy_platform_profile_choices().ok()?;
        if legacy.contains(&PlatformProfile::Quiet) || legacy.contains(&PlatformProfile::LowPower) {
            return None;
        }

        let entries = std::fs::read_dir(PLATFORM_PROFILE_CLASS).ok()?;
        let mut handlers = Vec::new();
        for entry in entries.flatten() {
            let dir = entry.path();
            let choices = read_trimmed(&dir.join("choices"))?;
            let choices: Vec<&str> = choices.split_whitespace().collect();
            let name = if choices.contains(&"quiet") {
                "quiet"
            } else if choices.contains(&"low-power") {
                "low-power"
            } else {
                return None;
            };
            handlers.push((dir, name));
        }
        let split = handlers.len() > 1
            && handlers.iter().any(|(_, n)| *n == "quiet")
            && handlers.iter().any(|(_, n)| *n == "low-power");
        split.then_some(handlers)
    }

    /// Whether every handler is currently in its low-power profile.
    fn split_low_power_active(&self) -> bool {
        self.split_low_power_handlers().is_some_and(|handlers| {
            handlers
                .iter()
                .all(|(dir, name)| read_trimmed(&dir.join("profile")).is_some_and(|p| p == *name))
        })
    }

    pub fn new() -> Result<Self> {
        let mut enumerator = udev::Enumerator::new().map_err(|err| {
            warn!("{}", err);
            PlatformError::Udev("enumerator failed".into(), err)
        })?;
        enumerator.match_subsystem("platform").map_err(|err| {
            warn!("{}", err);
            PlatformError::Udev("match_subsystem failed".into(), err)
        })?;
        enumerator.match_sysname("asus-nb-wmi").map_err(|err| {
            warn!("{}", err);
            PlatformError::Udev("match_subsystem failed".into(), err)
        })?;

        if let Some(device) = (enumerator.scan_devices().map_err(|err| {
            warn!("{}", err);
            PlatformError::Udev("scan_devices failed".into(), err)
        })?)
        .next()
        {
            info!("Found platform support at {:?}", device.sysname());
            return Ok(Self {
                path: device.syspath().to_owned(),
                pp_path: PathBuf::from("/sys/firmware/acpi"),
            });
        }
        Err(PlatformError::MissingFunction(
            "asus-nb-wmi not found".into(),
        ))
    }
}

/// Write each handler's profile. If one fails, the handlers already written are
/// put back so they don't end up in different modes.
fn write_handler_profiles(handlers: &[(PathBuf, &str)]) -> Result<()> {
    let mut written: Vec<(PathBuf, String)> = Vec::new();
    for (dir, name) in handlers {
        let path = dir.join("profile");
        let previous = read_trimmed(&path);
        if let Err(e) = std::fs::write(&path, name) {
            for (path, previous) in written {
                if let Err(e) = std::fs::write(&path, previous) {
                    warn!("Could not restore {}: {e}", path.display());
                }
            }
            return Err(PlatformError::IoPath(path.display().to_string(), e));
        }
        if let Some(previous) = previous {
            written.push((path, previous));
        }
    }
    Ok(())
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_owned())
}

impl Default for RogPlatform {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            pp_path: PathBuf::new(),
        }
    }
}

#[repr(u8)]
#[derive(
    Serialize, Deserialize, Default, Type, Value, OwnedValue, Debug, PartialEq, Eq, Clone, Copy,
)]
pub enum GpuMode {
    Optimus = 0,
    Integrated = 1,
    Egpu = 2,
    Vfio = 3,
    Ultimate = 4,
    #[default]
    Error = 254,
    NotSupported = 255,
}

impl From<u8> for GpuMode {
    fn from(v: u8) -> Self {
        match v {
            0 => GpuMode::Optimus,
            1 => GpuMode::Integrated,
            2 => GpuMode::Egpu,
            3 => GpuMode::Vfio,
            4 => GpuMode::Ultimate,
            5 => GpuMode::Error,
            _ => GpuMode::NotSupported,
        }
    }
}

impl From<GpuMode> for u8 {
    fn from(v: GpuMode) -> Self {
        v as u8
    }
}

impl Display for GpuMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GpuMode::Optimus => write!(f, "Optimus"),
            GpuMode::Integrated => write!(f, "Integrated"),
            GpuMode::Egpu => write!(f, "eGPU"),
            GpuMode::Vfio => write!(f, "VFIO"),
            GpuMode::Ultimate => write!(f, "Ultimate"),
            GpuMode::Error => write!(f, "Error"),
            GpuMode::NotSupported => write!(f, "Not Supported"),
        }
    }
}

#[repr(u32)]
#[derive(
    Deserialize,
    Serialize,
    Default,
    Type,
    Value,
    OwnedValue,
    Debug,
    PartialEq,
    Eq,
    Ord,
    PartialOrd,
    Hash,
    Clone,
    Copy,
)]
#[zvariant(signature = "u")]
/// `platform_profile` in asus_wmi
pub enum PlatformProfile {
    #[default]
    Balanced = 0,
    Performance = 1,
    Quiet = 2,
    LowPower = 3,
    Custom = 4,
}

impl PlatformProfile {
    pub fn next(current: Self, choices: &[Self]) -> Self {
        match current {
            Self::Balanced => Self::Performance,
            Self::Performance => {
                if choices.contains(&Self::LowPower) {
                    Self::LowPower
                } else {
                    Self::Quiet
                }
            }
            Self::Quiet | Self::LowPower | Self::Custom => Self::Balanced,
        }
    }

    /// `Quiet` and `LowPower` are the same semantic profile; which name the
    /// kernel exposes depends on the registered platform_profile handlers.
    /// Substitute the equivalent name when the requested one is unavailable.
    pub fn resolve_alias(self, choices: &[Self]) -> Self {
        if choices.contains(&self) {
            return self;
        }
        let alias = match self {
            Self::Quiet => Self::LowPower,
            Self::LowPower => Self::Quiet,
            _ => return self,
        };
        if choices.contains(&alias) {
            info!("Profile {self} is not exposed by the kernel, using {alias} instead");
            alias
        } else {
            self
        }
    }
}

impl From<i32> for PlatformProfile {
    fn from(num: i32) -> Self {
        match num {
            0 => Self::Balanced,
            1 => Self::Performance,
            2 => Self::Quiet,
            3 => Self::LowPower,
            4 => Self::Custom,
            _ => {
                warn!("Unknown number for PlatformProfile: {}", num);
                Self::Balanced
            }
        }
    }
}

impl From<PlatformProfile> for i32 {
    fn from(p: PlatformProfile) -> Self {
        p as i32
    }
}

impl From<&PlatformProfile> for &str {
    fn from(profile: &PlatformProfile) -> &'static str {
        match profile {
            PlatformProfile::Balanced => "balanced",
            PlatformProfile::Performance => "performance",
            PlatformProfile::Quiet => "quiet",
            PlatformProfile::LowPower => "low-power",
            PlatformProfile::Custom => "custom",
        }
    }
}

impl From<PlatformProfile> for &str {
    fn from(profile: PlatformProfile) -> &'static str {
        <&str>::from(&profile)
    }
}

impl From<String> for PlatformProfile {
    fn from(profile: String) -> Self {
        Self::from(profile.as_str())
    }
}

impl Display for PlatformProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "({})", <&str>::from(self))
    }
}

impl std::str::FromStr for PlatformProfile {
    type Err = PlatformError;

    fn from_str(profile: &str) -> Result<Self> {
        match profile
            .to_ascii_lowercase()
            .trim()
            .replace(|c| !char::is_alphabetic(c), "")
            .as_str()
        {
            "balanced" => Ok(PlatformProfile::Balanced),
            "performance" => Ok(PlatformProfile::Performance),
            "quiet" => Ok(PlatformProfile::Quiet),
            "lowpower" => Ok(PlatformProfile::LowPower),
            "custom" => Ok(PlatformProfile::Custom),
            _ => Err(PlatformError::NotSupported),
        }
    }
}

impl From<&str> for PlatformProfile {
    fn from(profile: &str) -> Self {
        match profile
            .to_ascii_lowercase()
            .trim()
            .replace(|c| !char::is_alphabetic(c), "")
            .as_str()
        {
            "balanced" => PlatformProfile::Balanced,
            "performance" => PlatformProfile::Performance,
            "quiet" => PlatformProfile::Quiet,
            "lowpower" => PlatformProfile::LowPower,
            "custom" => PlatformProfile::Custom,
            _ => {
                warn!("{profile} is unknown, using ThrottlePolicy::Balanced");
                PlatformProfile::Balanced
            }
        }
    }
}

/// CamelCase names of the properties. Intended for use with DBUS
#[repr(u8)]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type, PartialEq, PartialOrd)]
#[zvariant(signature = "s")]
pub enum Properties {
    ChargeControlEndThreshold,
    DgpuDisable,
    GpuMuxMode,
    PostAnimationSound,
    PanelOd,
    MiniLedMode,
    EgpuEnable,
    ThrottlePolicy,
}

pub fn get_fan_rpms() -> (i32, i32, i32) {
    let mut cpu = 0;
    let mut gpu = 0;
    let mut mid = 0;
    if let Ok(entries) = std::fs::read_dir("/sys/class/hwmon") {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Ok(name) = std::fs::read_to_string(path.join("name"))
                && name.trim() == "asus"
            {
                if let Ok(v) = std::fs::read_to_string(path.join("fan1_input")) {
                    cpu = v.trim().parse().unwrap_or(0);
                }
                if let Ok(v) = std::fs::read_to_string(path.join("fan2_input")) {
                    gpu = v.trim().parse().unwrap_or(0);
                }
                if let Ok(v) = std::fs::read_to_string(path.join("fan3_input")) {
                    mid = v.trim().parse().unwrap_or(0);
                }
                break;
            }
        }
    }
    (cpu, gpu, mid)
}

#[cfg(test)]
mod tests {
    use crate::platform::{PlatformProfile, write_handler_profiles};

    #[test]
    fn failed_handler_write_restores_the_others() {
        let root = std::env::temp_dir().join(format!("rog-platform-test-{}", std::process::id()));
        let first = root.join("platform-profile-0");
        let missing = root.join("platform-profile-1");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::write(first.join("profile"), "balanced\n").unwrap();

        let result = write_handler_profiles(&[
            (first.clone(), "low-power"),
            (missing, "quiet"),
        ]);
        let profile = std::fs::read_to_string(first.join("profile")).unwrap();
        std::fs::remove_dir_all(&root).unwrap();

        assert!(result.is_err());
        assert_eq!(profile, "balanced");
    }

    // asus-wmi only ever exposes these
    const ASUS_WMI: &[PlatformProfile] = &[
        PlatformProfile::Quiet,
        PlatformProfile::Balanced,
        PlatformProfile::Performance,
    ];
    // amd-pmf exposes low-power instead, with quiet as a hidden choice
    const AMD_PMF: &[PlatformProfile] = &[
        PlatformProfile::LowPower,
        PlatformProfile::Balanced,
        PlatformProfile::Performance,
    ];

    #[test]
    fn alias_substitutes_when_name_is_absent() {
        assert_eq!(
            PlatformProfile::LowPower.resolve_alias(ASUS_WMI),
            PlatformProfile::Quiet
        );
        assert_eq!(
            PlatformProfile::Quiet.resolve_alias(AMD_PMF),
            PlatformProfile::LowPower
        );
    }

    #[test]
    fn alias_is_a_no_op_when_name_is_available() {
        assert_eq!(
            PlatformProfile::Quiet.resolve_alias(ASUS_WMI),
            PlatformProfile::Quiet
        );
        assert_eq!(
            PlatformProfile::LowPower.resolve_alias(AMD_PMF),
            PlatformProfile::LowPower
        );
        for profile in [
            PlatformProfile::Balanced,
            PlatformProfile::Performance,
        ] {
            assert_eq!(profile.resolve_alias(ASUS_WMI), profile);
            assert_eq!(profile.resolve_alias(AMD_PMF), profile);
        }
    }

    #[test]
    fn alias_does_not_invent_an_unavailable_profile() {
        // Custom has no equivalent, and neither variant is available here
        assert_eq!(
            PlatformProfile::Custom.resolve_alias(ASUS_WMI),
            PlatformProfile::Custom
        );
        let no_quiet = [
            PlatformProfile::Balanced,
            PlatformProfile::Performance,
        ];
        assert_eq!(
            PlatformProfile::Quiet.resolve_alias(&no_quiet),
            PlatformProfile::Quiet
        );
        assert_eq!(
            PlatformProfile::LowPower.resolve_alias(&no_quiet),
            PlatformProfile::LowPower
        );
    }
}

use std::env;

use dmi_id::DMIID;
use log::{error, info, warn};
use serde::{Deserialize, Serialize};

use crate::keyboard::AdvancedAuraType;
use crate::{AuraModeNum, AuraZone, PowerZones};

pub const ASUS_LED_MODE_CONF: &str = "/usr/share/asusd/aura_support.ron";
pub const ASUS_LED_MODE_USER_CONF: &str = "/etc/asusd/asusd_user_ledmodes.ron";

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct LedSupportData {
    /// This can be many different types of name:
    /// - `/sys/class/dmi/id/board_name` (must use for laptops)
    /// - The device name from `lsusb`
    ///
    /// The laptop board_name is found via `cat /sys/class/dmi/id/board_name`,
    /// e.g `GU603ZW`. The match doesn't have to be the complete model
    /// number as it is typically broken down such:
    /// - GU = product
    /// - 603 = model/platform
    /// - Z = variant/year or perhaps dGPU model (such as RTX 3xxx)
    /// - W = possibly dGPU model (such as RTX 3060Ti)
    ///
    /// If using a device name the match is similar to the above where it can be
    /// partial, so `ASUSTek Computer, Inc. ROG STRIX Arion` can be `STRIX
    /// Arion` for short. Case insensitive.
    pub device_name: String,
    /// The product ID (usb only)
    /// Example of using a product ID is:
    /// ```ignore
    /// $ lsusb
    /// $ Bus 003 Device 003: ID 0b05:19b6 ASUSTek Computer, Inc. N-KEY Device
    /// ```
    /// here `19b6` is all that is required. Case insensitive.
    #[serde(default)]
    pub product_id: String,
    /// Keyboard or device LED layout, this is the name of the externally
    /// defined layout file. Optional, can be an empty string
    #[serde(default)]
    pub layout_name: String,
    /// If empty will default to `Static` mode
    pub basic_modes: Vec<AuraModeNum>,
    /// Available on some laptops. This is where the keyboard may be split in to
    /// 4 zones and may have a logo and lightbar.
    ///
    /// Ignored if empty.
    #[serde(default)]
    pub basic_zones: Vec<AuraZone>,
    /// `Zoned` or `PerKey`.
    // TODO: remove and use layouts only
    #[serde(default)]
    pub advanced_type: AdvancedAuraType,
    /// If empty will default to `Keyboard` power zone
    pub power_zones: Vec<PowerZones>,
}

impl LedSupportData {
    /// Find the data for the device. This function will check DMI info for
    /// matches against laptops first, then will proceed with matching the
    /// `device_name` if there are no DMI matches.
    pub fn get_data(product_id: &str) -> Self {
        let mut dmi = DMIID::new().unwrap_or_default();
        if let Ok(board_name) = env::var("BOARD_NAME") {
            dmi.board_name = board_name;
        }
        // let prod_family = dmi.product_family().expect("Could not get
        // product_family");

        if let Some(data) = LedSupportFile::load_from_support_db() {
            return data.match_device(&dmi.board_name, product_id);
        }
        info!("Using generic LED control for keyboard brightness only. No aura_support file found");
        let mut data = LedSupportData::default();
        data.power_zones.push(PowerZones::Keyboard);
        data
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct LedSupportFile(Vec<LedSupportData>);

impl LedSupportFile {
    pub fn get(&self) -> &[LedSupportData] {
        &self.0
    }

    /// The list is stored in ordered format, so the iterator must be reversed
    /// to ensure we match to *whole names* first before doing a glob match
    fn match_device(&self, device_name: &str, product_id: &str) -> LedSupportData {
        for config in self.0.iter().rev() {
            if device_name.contains(&config.device_name) {
                info!("Matched to {}", config.device_name);
                if !config.product_id.is_empty() {
                    info!("Checking product ID");
                    if config.product_id == product_id {
                        info!("Matched to {}", config.product_id);
                        return config.clone();
                    } else {
                        continue;
                    }
                }
                return config.clone();
            }
        }
        warn!(
            "the aura_support.ron file has no entry for this model: {device_name}, {product_id}. \
             Using a default"
        );
        LedSupportData {
            device_name: device_name.to_owned(),
            product_id: product_id.to_owned(),
            layout_name: "Default".to_owned(),
            basic_modes: vec![AuraModeNum::Static],
            basic_zones: vec![],
            advanced_type: AdvancedAuraType::None,
            power_zones: vec![PowerZones::Keyboard],
        }
    }

    /// Combine the default entries with the user's. `match_device` checks the
    /// sorted list from the end, so a user entry placed after a default entry
    /// of the same name is the one that matches.
    fn merge(mut defaults: Self, mut user: Self) -> Self {
        defaults.0.append(&mut user.0);
        // Stable sort: entries with the same name keep default-then-user order
        defaults.0.sort_by(|a, b| a.device_name.cmp(&b.device_name));
        defaults
    }

    /// Load `LedSupportFile` from the `aura_support.ron` file at
    /// `/usr/share/asusd/aura_support.ron` and append with data from
    /// `/etc/asusd/asusd_user_ledmodes.ron` if that file is available.
    ///
    /// Returns `None` if neither file exists or does not parse correctly.
    pub fn load_from_support_db() -> Option<Self> {
        let mut loaded = false;
        let mut defaults = LedSupportFile::default();
        let mut user = LedSupportFile::default();
        if let Ok(file) = std::fs::read_to_string(ASUS_LED_MODE_USER_CONF) {
            if file.is_empty() {
                warn!("{} is empty", ASUS_LED_MODE_USER_CONF);
            } else {
                match ron::from_str::<LedSupportFile>(&file) {
                    Ok(tmp) => {
                        user = tmp;
                        info!(
                            "Loaded user-defined LED support data from {}",
                            ASUS_LED_MODE_USER_CONF
                        );
                    }
                    Err(e) => {
                        error!("Could not deserialise {}: {}", ASUS_LED_MODE_USER_CONF, e);
                    }
                }
            }
        }
        // Load the default LED support data
        if let Ok(file) = std::fs::read_to_string(ASUS_LED_MODE_CONF) {
            if file.is_empty() {
                warn!("{} is empty", ASUS_LED_MODE_CONF);
            } else {
                match ron::from_str::<LedSupportFile>(&file) {
                    Ok(tmp) => {
                        defaults = tmp;
                        loaded = true;
                        info!(
                            "Loaded default LED support data from {}",
                            ASUS_LED_MODE_CONF
                        );
                    }
                    Err(e) => {
                        error!("Could not deserialise {}: {}", ASUS_LED_MODE_CONF, e);
                    }
                }
            }
        }
        if loaded {
            return Some(Self::merge(defaults, user));
        }

        // If the system-wide files were not found (typical in CI or
        // development environments), attempt to load the bundled
        // `data/aura_support.ron` from the crate so tests and local runs
        // behave the same as when the package is installed.
        // Attempt to load a bundled `aura_support.ron` included at compile time.
        // Using `include_str!` ensures the data is available regardless of
        // runtime `CARGO_MANIFEST_DIR` or CI environment differences.
        let bundled_buf = include_str!("../data/aura_support.ron");
        if !bundled_buf.is_empty() {
            if let Ok(bundled) = ron::from_str::<LedSupportFile>(bundled_buf) {
                info!("Loaded bundled LED support data (embedded)");
                return Some(Self::merge(bundled, user));
            } else {
                warn!("Could not parse embedded bundled data file");
            }
        }

        warn!("Does {} exist?", ASUS_LED_MODE_USER_CONF);
        None
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::path::PathBuf;

    use ron::ser::PrettyConfig;

    use super::LedSupportData;
    use crate::aura_detection::{LedSupportFile, PowerZones};
    use crate::keyboard::{AdvancedAuraType, LedCode};
    // use crate::zoned::Zone;
    use crate::{AuraModeNum, AuraZone};

    #[test]
    fn check_data_parse() {
        let led = LedSupportData {
            device_name: "Test".to_owned(),
            product_id: String::new(),
            layout_name: "ga401".to_owned(),
            basic_modes: vec![AuraModeNum::Static],
            basic_zones: vec![
                AuraZone::Key1,
                AuraZone::Logo,
                AuraZone::BarLeft,
            ],
            advanced_type: AdvancedAuraType::Zoned(vec![LedCode::LightbarRight]),
            power_zones: vec![
                PowerZones::Keyboard,
                PowerZones::RearGlow,
            ],
        };

        assert!(ron::to_string(&led).is_ok());
        // assert_eq!(json, String::new());
    }

    #[test]
    fn check_data_file_parse() -> Result<(), Box<dyn std::error::Error>> {
        let mut data = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        data.push("data/aura_support.ron");

        let buf = std::fs::read_to_string(&data)?;

        let tmp = ron::from_str::<LedSupportFile>(&buf)?;

        // Ensure the data is sorted
        let mut tmp_sort = tmp.clone();
        tmp_sort.0.sort_by(|a, b| a.product_id.cmp(&b.product_id));
        tmp_sort.0.sort_by(|a, b| a.device_name.cmp(&b.device_name));
        for model in tmp_sort.0.iter_mut() {
            model.basic_modes.sort_by_key(|a| *a as u8);
        }
        if tmp != tmp_sort {
            let sorted = ron::ser::to_string_pretty(&tmp_sort, PrettyConfig::new().depth_limit(2))?;
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&data)?;
            file.write_all(sorted.as_bytes())?;
            panic!(
                "aura_support.ron not sorted, should be {sorted}. File rewritten with correct \
                 order, run test again"
            )
        }

        let my_config = PrettyConfig::new().depth_limit(2);
        println!("RON: {}", ron::ser::to_string_pretty(&tmp, my_config)?);
        Ok(())
    }

    #[test]
    fn find_data_file_groups() -> Result<(), Box<dyn std::error::Error>> {
        let mut data = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        data.push("data/aura_support.ron");

        let buf = std::fs::read_to_string(&data)?;

        let tmp = ron::from_str::<LedSupportFile>(&buf)?;

        let mut modes: HashMap<Vec<AuraModeNum>, Vec<String>> = HashMap::new();

        for entry in tmp.0 {
            if let Some(modes) = modes.get_mut(&entry.basic_modes) {
                modes.push(entry.device_name);
            } else {
                modes.insert(entry.basic_modes, vec![entry.device_name]);
            }
        }
        dbg!(modes);
        Ok(())

        // let my_config = PrettyConfig::new().depth_limit(2);
        // println!(
        //     "RON: {}",
        //     ron::ser::to_string_pretty(&tmp, my_config).unwrap()
        // );
    }

    #[test]
    fn user_entry_overrides_default_with_same_name() {
        let entry = |modes: Vec<AuraModeNum>| LedSupportData {
            device_name: "G814FP".into(),
            basic_modes: modes,
            ..Default::default()
        };
        let defaults = LedSupportFile(vec![
            LedSupportData {
                device_name: "G814".into(),
                ..Default::default()
            },
            entry(vec![AuraModeNum::Static]),
            LedSupportData {
                device_name: "G814J".into(),
                ..Default::default()
            },
        ]);
        let user = LedSupportFile(vec![entry(
            vec![
                AuraModeNum::Static,
                AuraModeNum::Rain,
            ],
        )]);
        let merged = LedSupportFile::merge(defaults, user);
        assert_eq!(
            merged.match_device("G814FP", "").basic_modes,
            vec![
                AuraModeNum::Static,
                AuraModeNum::Rain
            ]
        );
        // Other models still match their own entries
        assert_eq!(merged.match_device("G814JIR", "").device_name, "G814J");
    }
}

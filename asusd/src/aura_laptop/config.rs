use std::collections::BTreeMap;

use config_traits::{StdConfig, StdConfigLoad};
use log::{debug, info, warn};
use rog_aura::aura_detection::LedSupportData;
use rog_aura::keyboard::LaptopAuraPower;
use rog_aura::{
    AuraDeviceType, AuraEffect, AuraModeNum, AuraZone, Direction, GRADIENT, LedBrightness, Speed,
};
use serde::{Deserialize, Serialize};

use crate::error::RogError;

#[derive(Deserialize, Serialize, Default, Debug, Clone)]
// #[serde(default)]
pub struct AuraConfig {
    #[serde(skip)]
    pub led_type: AuraDeviceType,
    #[serde(skip)]
    pub support_data: LedSupportData,
    pub config_name: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub ally_fix: Option<bool>,
    pub brightness: LedBrightness,
    pub current_mode: AuraModeNum,
    pub builtins: BTreeMap<AuraModeNum, AuraEffect>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub multizone: Option<BTreeMap<AuraModeNum, Vec<AuraEffect>>>,
    pub multizone_on: bool,
    pub enabled: LaptopAuraPower,
    #[serde(skip)]
    pub per_key_mode_active: bool,
}

impl StdConfig for AuraConfig {
    fn new() -> Self {
        Self::default()
    }

    fn file_name(&self) -> String {
        if self.config_name.is_empty() {
            log::warn!("Config file name is empty, falling back to aura.ron");
            return "aura.ron".to_string();
        }
        self.config_name.to_owned()
    }

    fn config_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(crate::CONFIG_PATH_BASE)
    }
}

impl StdConfigLoad for AuraConfig {}

impl AuraConfig {
    /// Detect the keyboard type and load from default DB if data available
    pub fn new(prod_id: &str) -> Self {
        info!("Setting up AuraConfig for {prod_id:?}");
        // create a default config here
        let device_type = AuraDeviceType::from(prod_id);
        if device_type == AuraDeviceType::Unknown {
            warn!("idProduct:{prod_id:?} is unknown");
        }
        let support_data = LedSupportData::get_data(prod_id);
        let enabled = LaptopAuraPower::new(device_type, &support_data);
        let mut config = AuraConfig {
            led_type: device_type,
            support_data,
            config_name: format!("aura_{prod_id}.ron"),
            ally_fix: None,
            brightness: LedBrightness::Med,
            current_mode: AuraModeNum::Static,
            builtins: BTreeMap::new(),
            multizone: None,
            multizone_on: false,
            enabled,
            per_key_mode_active: false,
        };

        for n in &config.support_data.basic_modes {
            debug!("creating default for {n}");
            config
                .builtins
                .insert(*n, AuraEffect::default_with_mode(*n));
        }
        if !config.support_data.basic_zones.is_empty() {
            for n in &config.support_data.basic_modes {
                let mut default = vec![];
                for (i, tmp) in config.support_data.basic_zones.iter().enumerate() {
                    default.push(AuraEffect {
                        mode: *n,
                        zone: *tmp,
                        colour1: *GRADIENT.get(i).unwrap_or(&GRADIENT[0]),
                        colour2: *GRADIENT.get(GRADIENT.len() - i).unwrap_or(&GRADIENT[6]),
                        speed: Speed::Med,
                        direction: Direction::Left,
                    });
                }
                config.multizone.get_or_insert_default().insert(*n, default);
            }
        }
        config
    }

    /// Set the mode data, current mode, and if multizone enabled.
    ///
    /// Multipurpose, will accept `AuraEffect` with zones and put in the correct
    /// store.
    pub fn set_builtin(&mut self, effect: AuraEffect) {
        self.current_mode = effect.mode;
        if effect.zone() == AuraZone::None {
            self.builtins.insert(*effect.mode(), effect);
            self.multizone_on = false;
        } else {
            if let Some(multi) = self.multizone.as_mut() {
                if let Some(fx_vec) = multi.get_mut(effect.mode()) {
                    for fx in fx_vec.iter_mut() {
                        if fx.zone == effect.zone {
                            *fx = effect;
                            return;
                        }
                    }
                    fx_vec.push(effect);
                } else {
                    multi.insert(*effect.mode(), vec![effect]);
                }
            } else {
                let mut tmp = BTreeMap::new();
                tmp.insert(*effect.mode(), vec![effect]);
                self.multizone = Some(tmp);
            }
            self.multizone_on = true;
        }
    }

    /// Create a default for the `current_mode` if multizone and no config
    /// exists.
    pub fn create_multizone_default(&mut self) -> Result<(), RogError> {
        let mut default = vec![];
        for (i, tmp) in self.support_data.basic_zones.iter().enumerate() {
            default.push(AuraEffect {
                mode: self.current_mode,
                zone: *tmp,
                colour1: *GRADIENT.get(i).unwrap_or(&GRADIENT[0]),
                colour2: *GRADIENT.get(GRADIENT.len() - i).unwrap_or(&GRADIENT[6]),
                speed: Speed::Med,
                direction: Direction::Left,
            });
        }
        if default.is_empty() {
            return Err(RogError::AuraEffectNotSupported);
        }

        self.multizone
            .get_or_insert_default()
            .insert(self.current_mode, default);
        Ok(())
    }

    /// Reload the config from disk then verify and update it if required.
    /// Always rewrites the file to disk.
    pub fn load_and_update_config(prod_id: &str) -> AuraConfig {
        // New loads data from the DB also
        let mut config_init = AuraConfig::new(prod_id);
        let mut config_loaded = config_init.clone().load();
        // update the initialised data with what we loaded from disk
        for (mode, effect) in &mut config_init.builtins {
            if let Some(loaded) = config_loaded.builtins.get(mode) {
                *effect = loaded.clone();
            }
        }
        // Then replace just incase the initialised data contains new modes added
        config_loaded.builtins = config_init.builtins;
        config_loaded.support_data = config_init.support_data;
        config_loaded.led_type = config_init.led_type;
        config_loaded.ally_fix = config_init.ally_fix;

        for enabled_init in &mut config_init.enabled.states {
            if let Some(enabled) = config_loaded
                .enabled
                .states
                .iter()
                .find(|e| e.zone == enabled_init.zone)
            {
                *enabled_init = *enabled;
            }
        }
        config_loaded.enabled = config_init.enabled;

        if let (Some(mut multizone_init), Some(multizone_loaded)) =
            (config_init.multizone, config_loaded.multizone.as_mut())
        {
            let data = LedSupportData::get_data(prod_id);
            for (mode, mode_effects) in multizone_init.iter_mut() {
                if let Some(loaded) = multizone_loaded.get(mode) {
                    *mode_effects = loaded
                        .iter()
                        .filter(|m| data.basic_modes.contains(&m.mode))
                        .cloned()
                        .collect();
                }
            }
            *multizone_loaded = multizone_init;
        }

        config_loaded.write();
        config_loaded
    }
}

impl AuraConfig {
    /// Re-read the config file, keeping the runtime-only fields.
    ///
    /// `read()` replaces the whole config with the file contents, but
    /// `support_data` and `led_type` aren't stored in the file. Keep the ones
    /// found at start-up instead of falling back to their defaults.
    pub fn reload_from_disk(&mut self) {
        let mut from_file = self.clone();
        from_file.read();
        self.replace_keeping_runtime_fields(from_file);
    }

    /// Take everything from `from_file` except `support_data` and `led_type`,
    /// which only exist at runtime.
    fn replace_keeping_runtime_fields(&mut self, from_file: Self) {
        let support_data = std::mem::take(&mut self.support_data);
        let led_type = self.led_type;
        *self = from_file;
        self.support_data = support_data;
        self.led_type = led_type;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard};

    use rog_aura::keyboard::AuraPowerState;
    use rog_aura::{
        AuraEffect, AuraModeNum, AuraZone, Colour, Direction, LedBrightness, PowerZones, Speed,
    };

    use super::AuraConfig;

    #[test]
    fn reload_keeps_runtime_fields() {
        use rog_aura::AuraDeviceType;
        use rog_aura::aura_detection::LedSupportData;

        let mut config = AuraConfig {
            led_type: AuraDeviceType::LaptopKeyboardTuf,
            support_data: LedSupportData {
                device_name: "TEST".to_owned(),
                basic_modes: vec![
                    AuraModeNum::Static,
                    AuraModeNum::Breathe,
                ],
                basic_zones: vec![AuraZone::Key1],
                ..Default::default()
            },
            ..Default::default()
        };

        // A round trip through RON is what read() parses: the runtime fields are gone.
        let mut from_file: AuraConfig = ron::from_str(&ron::to_string(&config).unwrap()).unwrap();
        assert!(from_file.support_data.basic_modes.is_empty());
        assert_eq!(from_file.led_type, AuraDeviceType::LaptopKeyboard2021);

        // File-backed fields come from the file; runtime fields are kept.
        from_file.current_mode = AuraModeNum::Breathe;
        config.replace_keeping_runtime_fields(from_file);
        assert_eq!(config.current_mode, AuraModeNum::Breathe);
        assert_eq!(config.led_type, AuraDeviceType::LaptopKeyboardTuf);
        assert_eq!(config.support_data.device_name, "TEST");
        assert_eq!(
            config.support_data.basic_modes,
            vec![
                AuraModeNum::Static,
                AuraModeNum::Breathe
            ]
        );
        assert_eq!(config.support_data.basic_zones, vec![AuraZone::Key1]);
    }

    // Global mutex to serialize tests that rely on process-wide environment
    // variables
    static TEST_MUTEX: Mutex<()> = Mutex::new(());

    fn test_lock() -> MutexGuard<'static, ()> {
        TEST_MUTEX.lock().expect("TEST_MUTEX poisoned")
    }

    #[test]
    fn set_multizone_4key_config() {
        let _guard = test_lock();
        unsafe { std::env::set_var("BOARD_NAME", "") };
        let mut config = AuraConfig::new("19b6");

        let effect = AuraEffect {
            colour1: Colour {
                r: 0xff,
                g: 0x00,
                b: 0xff,
            },
            zone: AuraZone::Key1,
            ..Default::default()
        };
        config.set_builtin(effect);

        assert!(config.multizone.is_some());

        let effect = AuraEffect {
            colour1: Colour {
                r: 0x00,
                g: 0xff,
                b: 0xff,
            },
            zone: AuraZone::Key2,
            ..Default::default()
        };
        config.set_builtin(effect);

        let effect = AuraEffect {
            colour1: Colour {
                r: 0xff,
                g: 0xff,
                b: 0x00,
            },
            zone: AuraZone::Key3,
            ..Default::default()
        };
        config.set_builtin(effect);

        let effect = AuraEffect {
            colour1: Colour {
                r: 0x00,
                g: 0xff,
                b: 0x00,
            },
            zone: AuraZone::Key4,
            ..Default::default()
        };
        let effect_clone = effect.clone();
        config.set_builtin(effect);
        // This should replace existing
        config.set_builtin(effect_clone);

        let res = config.multizone.unwrap();
        let sta = res.get(&AuraModeNum::Static).unwrap();
        assert_eq!(sta.len(), 4);
        assert_eq!(
            sta[0].colour1,
            Colour {
                r: 0xff,
                g: 0x00,
                b: 0xff
            }
        );
        assert_eq!(
            sta[1].colour1,
            Colour {
                r: 0x00,
                g: 0xff,
                b: 0xff
            }
        );
        assert_eq!(
            sta[2].colour1,
            Colour {
                r: 0xff,
                g: 0xff,
                b: 0x00
            }
        );
        assert_eq!(
            sta[3].colour1,
            Colour {
                r: 0x00,
                g: 0xff,
                b: 0x00
            }
        );
    }

    #[test]
    fn set_multizone_multimode_config() {
        let _guard = test_lock();
        unsafe { std::env::set_var("BOARD_NAME", "") };
        let mut config = AuraConfig::new("19b6");

        let effect = AuraEffect {
            zone: AuraZone::Key1,
            ..Default::default()
        };
        config.set_builtin(effect);

        assert!(config.multizone.is_some());

        let effect = AuraEffect {
            zone: AuraZone::Key2,
            mode: AuraModeNum::Breathe,
            ..Default::default()
        };
        config.set_builtin(effect);

        let effect = AuraEffect {
            zone: AuraZone::Key3,
            mode: AuraModeNum::Comet,
            ..Default::default()
        };
        config.set_builtin(effect);

        let effect = AuraEffect {
            zone: AuraZone::Key4,
            mode: AuraModeNum::Pulse,
            ..Default::default()
        };
        config.set_builtin(effect);

        let res = config.multizone.unwrap();
        let sta = res.get(&AuraModeNum::Static).unwrap();
        assert_eq!(sta.len(), 1);

        let sta = res.get(&AuraModeNum::Breathe).unwrap();
        assert_eq!(sta.len(), 1);

        let sta = res.get(&AuraModeNum::Comet).unwrap();
        assert_eq!(sta.len(), 1);

        let sta = res.get(&AuraModeNum::Pulse).unwrap();
        assert_eq!(sta.len(), 1);
    }

    #[test]
    fn verify_0x1866_g531i() {
        let _guard = test_lock();
        unsafe { std::env::set_var("BOARD_NAME", "G513I") };
        let mut config = AuraConfig::new("1866");

        assert_eq!(config.brightness, LedBrightness::Med);
        assert_eq!(config.builtins.len(), 5);
        assert_eq!(
            config.builtins.first_entry().unwrap().get(),
            &AuraEffect {
                mode: AuraModeNum::Static,
                zone: AuraZone::None,
                colour1: Colour { r: 166, g: 0, b: 0 },
                colour2: Colour { r: 0, g: 0, b: 0 },
                speed: Speed::Med,
                direction: Direction::Right
            }
        );
        assert_eq!(config.enabled.states.len(), 2);
        assert_eq!(
            config.enabled.states[0],
            AuraPowerState {
                zone: PowerZones::Keyboard,
                boot: true,
                awake: true,
                sleep: true,
                shutdown: true
            }
        );
        assert_eq!(
            config.enabled.states[1],
            AuraPowerState {
                zone: PowerZones::Lightbar,
                boot: true,
                awake: true,
                sleep: true,
                shutdown: true
            }
        );
    }

    #[test]
    fn verify_0x19b6_g634j() {
        let _guard = test_lock();
        unsafe { std::env::set_var("BOARD_NAME", "G634J") };
        let mut config = AuraConfig::new("19b6");

        assert_eq!(config.brightness, LedBrightness::Med);
        assert_eq!(config.builtins.len(), 12);
        assert_eq!(
            config.builtins.first_entry().unwrap().get(),
            &AuraEffect {
                mode: AuraModeNum::Static,
                zone: AuraZone::None,
                colour1: Colour { r: 166, g: 0, b: 0 },
                colour2: Colour { r: 0, g: 0, b: 0 },
                speed: Speed::Med,
                direction: Direction::Right
            }
        );
        assert_eq!(config.enabled.states.len(), 4);
        assert_eq!(
            config.enabled.states[0],
            AuraPowerState {
                zone: PowerZones::Keyboard,
                boot: true,
                awake: true,
                sleep: true,
                shutdown: true
            }
        );
    }
}

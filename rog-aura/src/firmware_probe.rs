//! Ask the laptop keyboard firmware what kind of backlight it has.
//!
//! One `board_name` can cover several keyboards. For example, the G614JIR
//! ships with both 4-zone and per-key RGB. `aura_support.ron` can only describe
//! one of them. The firmware does report its own backlight type, so that answer
//! is used to drop modes the hardware can't run.
//!
//! The answer both removes modes from zoned keyboards and adds the per-key
//! modes to per-key keyboards whose entry describes the zoned variant.
//!
//! The query is the one G-Helper sends (`AsusHid::AuraProbe`). Write the
//! `PROBE_PRIMERS` and then `PROBE_QUERY` as output reports. Then read feature
//! report `0x5d`. The reply echoes the query and carries the backlight type at
//! byte 9.

use crate::AuraModeNum;
use crate::aura_detection::LedSupportData;
use crate::keyboard::AdvancedAuraType;

/// Report ID used by laptop aura keyboards.
pub const AURA_REPORT_ID: u8 = 0x5d;

/// Output reports sent before the query.
pub const PROBE_PRIMERS: [&[u8]; 2] = [
    &[
        AURA_REPORT_ID, 0xb9,
    ],
    &[
        AURA_REPORT_ID, b'A', b'S', b'U', b'S', b' ', b'T', b'e', b'c', b'h', b'.', b'I', b'n',
        b'c', b'.',
    ],
];

/// Output report that selects the capability block read back by the feature
/// report.
pub const PROBE_QUERY: [u8; 6] = [
    AURA_REPORT_ID, 0x05, 0x20, 0x31, 0x00, 0x20,
];

/// Size of the `0x5d` feature report including the report ID.
pub const PROBE_REPLY_LEN: usize = 64;

/// Built-in effects only keyboards with per-key LEDs run. On zoned or
/// single-zone keyboards the firmware accepts the command and shows nothing.
pub const PER_KEY_ONLY_MODES: [AuraModeNum; 7] = [
    AuraModeNum::Star,
    AuraModeNum::Rain,
    AuraModeNum::Highlight,
    AuraModeNum::Laser,
    AuraModeNum::Ripple,
    AuraModeNum::Comet,
    AuraModeNum::Flash,
];

/// Backlight hardware as reported by the firmware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirmwareBacklight {
    SingleZone,
    MultiZone,
    PerKey,
}

/// Decoded reply to the capability query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirmwareAuraInfo {
    pub backlight: Option<FirmwareBacklight>,
    /// Raw type byte. Kept for logging when it isn't a known value.
    pub type_byte: u8,
    /// Two-digit year in BCD-like form, e.g. `0x24` for 2024 models.
    pub year: u8,
    pub has_logo: bool,
    pub has_lightbar: bool,
}

impl FirmwareAuraInfo {
    /// Parse the `0x5d` feature report read after `PROBE_QUERY`. Returns `None`
    /// when the reply doesn't echo the query, which means the firmware doesn't
    /// support it.
    pub fn parse(reply: &[u8]) -> Option<Self> {
        if reply.len() < 18 || reply[..PROBE_QUERY.len()] != PROBE_QUERY {
            return None;
        }
        let type_byte = reply[9];
        let backlight = match type_byte {
            0x02 => Some(FirmwareBacklight::MultiZone),
            0x03 => Some(FirmwareBacklight::PerKey),
            0x04 => Some(FirmwareBacklight::SingleZone),
            _ => None,
        };
        let feat1 = reply[13];
        Some(Self {
            backlight,
            type_byte,
            year: reply[10],
            has_logo: feat1 & 0x01 != 0,
            has_lightbar: feat1 & 0x02 != 0,
        })
    }
}

/// Modes changed by `LedSupportData::match_firmware`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FirmwareModeChanges {
    pub removed: Vec<AuraModeNum>,
    pub added: Vec<AuraModeNum>,
}

impl FirmwareModeChanges {
    pub fn is_empty(&self) -> bool {
        self.removed.is_empty() && self.added.is_empty()
    }
}

impl LedSupportData {
    /// Match the support data to the keyboard the firmware reports.
    ///
    /// One `aura_support.ron` entry can only describe one variant of a model
    /// that ships with both keyboards:
    /// - Zoned or single-zone firmware: per-key-only modes are removed.
    /// - Per-key firmware on an entry with no per-key modes at all (the entry
    ///   describes the zoned variant): the per-key modes are added. An entry
    ///   that already lists some of them is trusted and left alone.
    /// - Unknown type: nothing changes.
    pub fn match_firmware(&mut self, info: &FirmwareAuraInfo) -> FirmwareModeChanges {
        let mut changes = FirmwareModeChanges::default();
        match info.backlight {
            None => {}
            Some(FirmwareBacklight::PerKey) => {
                if !self
                    .basic_modes
                    .iter()
                    .any(|m| PER_KEY_ONLY_MODES.contains(m))
                {
                    changes.added = PER_KEY_ONLY_MODES.to_vec();
                    self.basic_modes.extend(PER_KEY_ONLY_MODES);
                    self.basic_modes.sort();
                }
            }
            Some(FirmwareBacklight::MultiZone | FirmwareBacklight::SingleZone) => {
                changes.removed = self
                    .basic_modes
                    .iter()
                    .copied()
                    .filter(|m| PER_KEY_ONLY_MODES.contains(m))
                    .collect();
                self.basic_modes.retain(|m| !PER_KEY_ONLY_MODES.contains(m));
                if matches!(self.advanced_type, AdvancedAuraType::PerKey) {
                    self.advanced_type = AdvancedAuraType::None;
                }
            }
        }
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PowerZones;
    use crate::aura_detection::LedSupportFile;

    /// Reply captured from a G614JIR with the 4-zone keyboard.
    const G614JIR_4ZONE: [u8; 24] = [
        0x5d, 0x05, 0x20, 0x31, 0x00, 0x20, 0x03, 0x01, 0x00, 0x02, 0x24, 0x05, 0x02, 0x02, 0x46,
        0x03, 0x11, 0x01, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];

    fn g614jir_entry() -> LedSupportData {
        LedSupportData {
            device_name: "G614JIR".into(),
            product_id: String::new(),
            layout_name: "g513i-per-key".into(),
            basic_modes: vec![
                AuraModeNum::Static,
                AuraModeNum::Breathe,
                AuraModeNum::RainbowCycle,
                AuraModeNum::RainbowWave,
                AuraModeNum::Star,
                AuraModeNum::Rain,
                AuraModeNum::Highlight,
                AuraModeNum::Laser,
                AuraModeNum::Ripple,
                AuraModeNum::Pulse,
                AuraModeNum::Comet,
                AuraModeNum::Flash,
            ],
            basic_zones: vec![],
            advanced_type: AdvancedAuraType::PerKey,
            power_zones: vec![
                PowerZones::Keyboard,
                PowerZones::Lightbar,
            ],
        }
    }

    #[test]
    fn parses_g614jir_multizone_reply() {
        let info = FirmwareAuraInfo::parse(&G614JIR_4ZONE).unwrap();
        assert_eq!(info.backlight, Some(FirmwareBacklight::MultiZone));
        assert_eq!(info.year, 0x24);
        assert!(info.has_lightbar);
        assert!(!info.has_logo);
    }

    #[test]
    fn rejects_reply_without_query_echo() {
        let mut reply = G614JIR_4ZONE;
        reply[2] = 0xff;
        assert_eq!(FirmwareAuraInfo::parse(&reply), None);
        assert_eq!(FirmwareAuraInfo::parse(&[0x5d; 8]), None);
    }

    #[test]
    fn multizone_drops_per_key_modes() {
        let mut data = g614jir_entry();
        let info = FirmwareAuraInfo::parse(&G614JIR_4ZONE).unwrap();
        let changes = data.match_firmware(&info);
        assert_eq!(changes.removed, PER_KEY_ONLY_MODES.to_vec());
        assert!(changes.added.is_empty());
        assert_eq!(
            data.basic_modes,
            vec![
                AuraModeNum::Static,
                AuraModeNum::Breathe,
                AuraModeNum::RainbowCycle,
                AuraModeNum::RainbowWave,
                AuraModeNum::Pulse,
            ]
        );
        assert_eq!(data.advanced_type, AdvancedAuraType::None);
    }

    #[test]
    fn per_key_entry_and_unknown_types_change_nothing() {
        for type_byte in [
            0x03, 0x00, 0x7f,
        ] {
            let mut reply = G614JIR_4ZONE;
            reply[9] = type_byte;
            let info = FirmwareAuraInfo::parse(&reply).unwrap();
            let mut data = g614jir_entry();
            assert!(data.match_firmware(&info).is_empty());
            assert_eq!(data, g614jir_entry());
        }
    }

    /// The G814FP entry describes the 4-zone variant; the per-key variant
    /// answers 0x03 (issue 500)
    #[test]
    fn per_key_firmware_on_zoned_entry_adds_per_key_modes() {
        let mut data = g614jir_entry();
        data.basic_modes.retain(|m| !PER_KEY_ONLY_MODES.contains(m));
        data.advanced_type = AdvancedAuraType::None;
        let mut reply = G614JIR_4ZONE;
        reply[9] = 0x03;
        let info = FirmwareAuraInfo::parse(&reply).unwrap();
        let changes = data.match_firmware(&info);
        assert_eq!(changes.added, PER_KEY_ONLY_MODES.to_vec());
        assert!(changes.removed.is_empty());
        // Back to the full per-key list, in mode order
        assert_eq!(data.basic_modes, g614jir_entry().basic_modes);
        assert_eq!(data.advanced_type, AdvancedAuraType::None);
    }

    /// The real G814FP entry describes the 4-zone variant. The per-key
    /// variant answers 0x03 (issue 500) and gets the per-key modes back.
    #[test]
    fn g814fp_per_key_variant_gets_per_key_modes() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/data/aura_support.ron");
        let file: LedSupportFile = ron::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let entry = file
            .get()
            .iter()
            .find(|d| d.device_name == "G814FP")
            .unwrap()
            .clone();
        let mut reply = G614JIR_4ZONE;
        reply[9] = 0x03;
        let mut per_key = entry.clone();
        let changes = per_key.match_firmware(&FirmwareAuraInfo::parse(&reply).unwrap());
        assert_eq!(changes.added, PER_KEY_ONLY_MODES.to_vec());
        assert!(per_key.basic_modes.contains(&AuraModeNum::Rain));
        // The 4-zone variant keeps the entry as it is
        let mut zoned = entry.clone();
        assert!(
            zoned
                .match_firmware(&FirmwareAuraInfo::parse(&G614JIR_4ZONE).unwrap())
                .is_empty()
        );
        assert_eq!(zoned, entry);
    }
}

use std::sync::Arc;

use config_traits::{StdConfig, StdConfigLoad};
use log::{debug, error, info};
use rog_anime::AnimeType;
use rog_anime::error::AnimeError;
use rog_anime::usb::get_anime_type;
use rog_aura::AuraDeviceType;
use rog_aura::firmware_probe::{
    AURA_REPORT_ID, FirmwareAuraInfo, PROBE_PRIMERS, PROBE_QUERY, PROBE_REPLY_LEN,
};
use rog_platform::hid_raw::HidRaw;
use rog_platform::keyboard_led::KeyboardBacklight;
use rog_platform::usb_raw::USBRaw;
use rog_scsi::{ScsiType, open_device};
use rog_slash::SlashType;
use rog_slash::error::SlashError;
use tokio::sync::Mutex;

use crate::aura_anime::AniMe;
use crate::aura_anime::config::AniMeConfig;
use crate::aura_laptop::Aura;
use crate::aura_laptop::config::AuraConfig;
use crate::aura_scsi::ScsiAura;
use crate::aura_scsi::config::ScsiConfig;
use crate::aura_slash::Slash;
use crate::aura_slash::config::SlashConfig;
use crate::error::RogError;

pub enum _DeviceHandle {
    /// The AniMe devices require USBRaw as they are not HID devices
    Usb(USBRaw),
    HidRaw(HidRaw),
    LedClass(KeyboardBacklight),
    /// TODO
    MulticolourLed,
    None,
}

#[derive(Clone)]
pub enum DeviceHandle {
    Aura(Aura),
    Slash(Slash),
    /// The AniMe devices require USBRaw as they are not HID devices
    AniMe(AniMe),
    Scsi(ScsiAura),
    Ally(Arc<Mutex<HidRaw>>),
    OldAura(Arc<Mutex<HidRaw>>),
    /// TUF laptops have an aditional set of attributes added to the LED /sysfs/
    TufLedClass(Arc<Mutex<HidRaw>>),
    /// TODO
    MulticolourLed,
    None,
}

impl DeviceHandle {
    /// Try Slash HID. If one exists it is initialsed and returned.
    pub async fn new_slash_hid(
        device: Arc<Mutex<HidRaw>>,
        prod_id: &str,
    ) -> Result<Self, RogError> {
        debug!("Testing for HIDRAW Slash");
        let slash_type = SlashType::from_dmi();
        if matches!(slash_type, SlashType::Unsupported)
            || slash_type
                .prod_id_str()
                .to_lowercase()
                .trim_start_matches("0x")
                != prod_id
        {
            log::info!("Unknown or invalid slash: {prod_id:?}, skipping");
            return Err(RogError::NotFound("No slash device".to_string()));
        }
        info!("Found slash type {slash_type:?}: {prod_id}");

        let mut config = SlashConfig::new().load();
        config.slash_type = slash_type;
        let slash = Slash::new(Some(device), None, Arc::new(Mutex::new(config)));
        slash.do_initialization().await?;
        Ok(Self::Slash(slash))
    }

    /// Try Slash USB. If one exists it is initialsed and returned.
    pub async fn new_slash_usb() -> Result<Self, RogError> {
        debug!("Testing for USB Slash");
        let slash_type = SlashType::from_dmi();
        if matches!(slash_type, SlashType::Unsupported) {
            return Err(RogError::Slash(SlashError::NoDevice));
        }

        if let Ok(usb) = USBRaw::new(slash_type.prod_id()) {
            info!("Found Slash USB {slash_type:?}");

            let mut config = SlashConfig::new().load();
            config.slash_type = slash_type;
            let slash = Slash::new(
                None,
                Some(Arc::new(Mutex::new(usb))),
                Arc::new(Mutex::new(config)),
            );
            slash.do_initialization().await?;
            Ok(Self::Slash(slash))
        } else {
            Err(RogError::NotFound("No slash device found".to_string()))
        }
    }

    /// Try AniMe Matrix HID. If one exists it is initialsed and returned.
    pub async fn maybe_anime_hid(
        _device: Arc<Mutex<HidRaw>>,
        _prod_id: &str,
    ) -> Result<Self, RogError> {
        // TODO: can't use HIDRAW for anime at the moment
        Err(RogError::NotFound(
            "Can't use anime over hidraw yet. Skip.".to_string(),
        ))

        // debug!("Testing for HIDRAW AniMe");
        // let anime_type = AnimeType::from_dmi();
        // dbg!(prod_id);
        // if matches!(anime_type, AnimeType::Unsupported) || prod_id != "193b"
        // {     log::info!("Unknown or invalid AniMe: {prod_id:?},
        // skipping");     return Err(RogError::NotFound("No
        // anime-matrix device".to_string())); }
        // info!("Found AniMe Matrix HIDRAW {anime_type:?}: {prod_id}");

        // let mut config = AniMeConfig::new().load();
        // config.anime_type = anime_type;
        // let mut anime = AniMe::new(Some(device), None,
        // Arc::new(Mutex::new(config))); anime.do_initialization().
        // await?; Ok(Self::AniMe(anime))
    }

    pub async fn maybe_anime_usb() -> Result<Self, RogError> {
        debug!("Testing for USB AniMe");
        let anime_type = get_anime_type();
        if matches!(anime_type, AnimeType::Unsupported) {
            info!("No Anime Matrix capable laptop found");
            return Err(RogError::Anime(AnimeError::NoDevice));
        }

        if let Ok(usb) = USBRaw::new(0x193b) {
            info!("Found AniMe Matrix USB {anime_type:?}");

            let mut config = AniMeConfig::new().load();
            config.anime_type = anime_type;
            let mut anime = AniMe::new(
                None,
                Some(Arc::new(Mutex::new(usb))),
                Arc::new(Mutex::new(config)),
            );
            anime.do_initialization().await?;
            Ok(Self::AniMe(anime))
        } else {
            Err(RogError::NotFound(
                "No AnimeMatrix device found".to_string(),
            ))
        }
    }

    pub async fn maybe_scsi(dev_node: &str, prod_id: &str) -> Result<Self, RogError> {
        debug!("Testing for SCSI");
        let prod_id = ScsiType::from(prod_id);
        if prod_id == ScsiType::Unsupported {
            log::info!("Unknown or invalid SCSI: {prod_id:?}, skipping");
            return Err(RogError::NotFound("No SCSI device".to_string()));
        }
        info!("Found SCSI device {prod_id:?} on {dev_node}");

        let mut config = ScsiConfig::new().load();
        config.dev_type = AuraDeviceType::ScsiExtDisk;
        let dev = Arc::new(Mutex::new(open_device(dev_node)?));
        let scsi = ScsiAura::new(dev, Arc::new(Mutex::new(config)));
        scsi.do_initialization().await?;
        Ok(Self::Scsi(scsi))
    }

    pub async fn maybe_laptop_aura(
        device: Option<Arc<Mutex<HidRaw>>>,
        prod_id: &str,
    ) -> Result<Self, RogError> {
        debug!("Testing for laptop aura");
        let aura_type = AuraDeviceType::from(prod_id);
        if !matches!(
            aura_type,
            AuraDeviceType::LaptopKeyboard2021
                | AuraDeviceType::LaptopKeyboardPre2021
                | AuraDeviceType::LaptopKeyboardTuf
                | AuraDeviceType::Ally
        ) {
            log::info!("Unknown or invalid laptop aura: {prod_id:?}, skipping");
            return Err(RogError::NotFound("No laptop aura device".to_string()));
        }
        info!("Found laptop aura type {prod_id:?}");

        let backlight = KeyboardBacklight::new()
            .map_err(|e| error!("Keyboard backlight error: {e:?}"))
            .map_or(None, |k| {
                info!("Found sysfs backlight control");
                Some(Arc::new(Mutex::new(k)))
            });

        // Only 2021+ N-KEY keyboards are known to answer the capability query
        let firmware = match (&device, aura_type) {
            (Some(hid), AuraDeviceType::LaptopKeyboard2021) => probe_firmware(&*hid.lock().await),
            _ => None,
        };

        // Load saved mode, colours, brightness, power from disk; apply on reload
        let mut config = AuraConfig::load_and_update_config(prod_id, firmware.as_ref());
        config.led_type = aura_type;
        let aura = Aura {
            hid: device,
            backlight,
            config: Arc::new(Mutex::new(config)),
        };
        aura.do_initialization().await?;
        Ok(Self::Aura(aura))
    }
}

/// Ask the keyboard firmware for its backlight type. Any failure means
/// "unknown", and the `aura_support.ron` entry is then used as-is.
fn probe_firmware(hid: &HidRaw) -> Option<FirmwareAuraInfo> {
    let pad = |msg: &[u8]| {
        let mut buf = [0u8; PROBE_REPLY_LEN];
        buf[..msg.len()].copy_from_slice(msg);
        buf
    };
    for msg in PROBE_PRIMERS
        .iter()
        .copied()
        .chain([PROBE_QUERY.as_slice()])
    {
        if let Err(e) = hid.write_bytes(&pad(msg)) {
            debug!("Aura firmware probe write failed: {e:?}");
            return None;
        }
    }
    let mut reply = [0u8; PROBE_REPLY_LEN];
    reply[0] = AURA_REPORT_ID;
    let len = match hid.get_feature_report(&mut reply) {
        Ok(len) => len.min(reply.len()),
        Err(e) => {
            debug!("Aura firmware probe read failed: {e:?}");
            return None;
        }
    };
    // Parse only what the device sent, so a short reply is rejected
    let info = FirmwareAuraInfo::parse(&reply[..len]);
    match &info {
        Some(i) => info!(
            "Aura firmware probe: backlight={:?} type=0x{:02x} year=0x{:02x} logo={} lightbar={}",
            i.backlight, i.type_byte, i.year, i.has_logo, i.has_lightbar
        ),
        None => debug!(
            "Aura firmware probe: no usable reply {:02x?}",
            &reply[..len]
        ),
    }
    info
}

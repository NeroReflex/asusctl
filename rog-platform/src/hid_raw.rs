use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::PathBuf;

use log::{info, warn};
use udev::Device;

use crate::error::{PlatformError, Result};

/// A USB device that utilizes hidraw for I/O
#[derive(Debug)]
pub struct HidRaw {
    /// The path to the `/dev/<name>` of the device
    devfs_path: PathBuf,
    /// The product ID. The vendor ID is not kept
    prod_id: String,
    _device_bcd: u32,
    /// Retaining a handle to the file for the duration of `HidRaw`
    file: RefCell<File>,
}

impl HidRaw {
    pub fn new(id_product: &str) -> Result<Self> {
        let mut enumerator = udev::Enumerator::new().map_err(|err| {
            warn!("{}", err);
            PlatformError::Udev("enumerator failed".into(), err)
        })?;

        enumerator.match_subsystem("hidraw").map_err(|err| {
            warn!("{}", err);
            PlatformError::Udev("match_subsystem failed".into(), err)
        })?;

        for endpoint in enumerator
            .scan_devices()
            .map_err(|e| PlatformError::IoPath("enumerator".to_owned(), e))?
        {
            if let Some(usb_device) = endpoint
                .parent_with_subsystem_devtype("usb", "usb_device")
                .map_err(|e| {
                    PlatformError::IoPath(endpoint.devpath().to_string_lossy().to_string(), e)
                })?
                && let Some(dev_node) = endpoint.devnode()
                && let Some(this_id_product) = usb_device.attribute_value("idProduct")
            {
                if this_id_product != id_product {
                    continue;
                }
                let dev_path = endpoint.devpath().to_string_lossy();
                if dev_path.contains("virtual") {
                    info!(
                        "Using device at: {:?} for <TODO: label control> control",
                        dev_node
                    );
                }
                return Ok(Self {
                    file: RefCell::new(OpenOptions::new().write(true).open(dev_node)?),
                    devfs_path: dev_node.to_owned(),
                    prod_id: this_id_product.to_string_lossy().into(),
                    _device_bcd: usb_device
                        .attribute_value("bcdDevice")
                        .unwrap_or_default()
                        .to_string_lossy()
                        .parse()
                        .unwrap_or_default(),
                });
            }
        }
        Err(PlatformError::MissingFunction(format!(
            "hidraw dev {} not found",
            id_product
        )))
    }

    /// Make `HidRaw` device from a udev device
    pub fn from_device(endpoint: Device) -> Result<Self> {
        if let Some(parent) = endpoint
            .parent_with_subsystem_devtype("usb", "usb_device")
            .map_err(|e| {
                PlatformError::IoPath(endpoint.devpath().to_string_lossy().to_string(), e)
            })?
            && let Some(dev_node) = endpoint.devnode()
            && let Some(id_product) = parent.attribute_value("idProduct")
        {
            return Ok(Self {
                file: RefCell::new(OpenOptions::new().write(true).open(dev_node)?),
                devfs_path: dev_node.to_owned(),
                prod_id: id_product.to_string_lossy().into(),
                _device_bcd: endpoint
                    .attribute_value("bcdDevice")
                    .unwrap_or_default()
                    .to_string_lossy()
                    .parse()
                    .unwrap_or_default(),
            });
        }
        Err(PlatformError::MissingFunction(
            "hidraw dev no dev path".to_string(),
        ))
    }

    pub fn prod_id(&self) -> &str {
        &self.prod_id
    }

    /// Write an array of raw bytes to the device using the hidraw interface
    pub fn write_bytes(&self, message: &[u8]) -> Result<()> {
        if let Ok(mut file) = self.file.try_borrow_mut() {
            // TODO: re-get the file if error?
            file.write_all(message).map_err(|e| {
                PlatformError::IoPath(self.devfs_path.to_string_lossy().to_string(), e)
            })?;
        }
        Ok(())
    }

    /// Read a feature report with `HIDIOCGFEATURE`. `buf[0]` must hold the
    /// report ID. On success the report (ID included) is written into `buf`
    /// and the number of bytes the device returned is given back.
    ///
    /// Opens its own read-write handle because the handle kept by `HidRaw`
    /// is write-only.
    pub fn get_feature_report(&self, buf: &mut [u8]) -> Result<usize> {
        let path = || self.devfs_path.to_string_lossy().to_string();
        // The ioctl size field is 14 bits wide
        if buf.is_empty() || buf.len() >= 1 << 14 {
            return Err(PlatformError::IoPath(
                path(),
                std::io::Error::from(std::io::ErrorKind::InvalidInput),
            ));
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.devfs_path)
            .map_err(|e| PlatformError::IoPath(path(), e))?;
        // SAFETY: `buf` is a valid, exclusively borrowed buffer whose length is
        // the one encoded in the request, and `file` stays open for the call.
        let res = unsafe {
            libc::ioctl(
                file.as_raw_fd(),
                hidiocgfeature(buf.len()),
                buf.as_mut_ptr(),
            )
        };
        if res < 0 {
            return Err(PlatformError::IoPath(
                path(),
                std::io::Error::last_os_error(),
            ));
        }
        Ok(res as usize)
    }
}

/// `HIDIOCGFEATURE(len)` from `linux/hidraw.h`:
/// `_IOC(_IOC_READ | _IOC_WRITE, 'H', 0x07, len)`.
const fn hidiocgfeature(len: usize) -> libc::Ioctl {
    const IOC_WRITE: u64 = 1;
    const IOC_READ: u64 = 2;
    (((IOC_READ | IOC_WRITE) << 30) | ((len as u64) << 16) | ((b'H' as u64) << 8) | 0x07)
        as libc::Ioctl
}

#[cfg(test)]
mod tests {
    use super::hidiocgfeature;

    #[test]
    fn hidiocgfeature_matches_kernel_encoding() {
        // HIDIOCGFEATURE(64) as computed by the C macro
        // Compare as u32: `libc::Ioctl` is a signed c_int on musl
        assert_eq!(hidiocgfeature(64) as u32, 0xc040_4807);
    }
}

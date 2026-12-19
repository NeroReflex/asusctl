use std::sync::Arc;

use log::{error, info};
use rog_dbus::asus_armoury::AsusArmouryProxy;
use rog_dbus::zbus_system76_power::System76PowerProxy;
use rog_dbus::zbus_xgm_led::XgmLedProxy;
use rog_platform::asus_armoury::FirmwareAttribute;
use slint::{ComponentHandle, SharedString, Weak};

use super::{dgpu_conf, dgpu_render, show_toast};
use crate::zbus_proxies::find_iface_async;
use crate::{GPUPageData, MainWindow};

/// A selectable GPU mode. These map 1:1 onto the strings understood by
/// `system76-power graphics <mode>`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GpuMode {
    Integrated, // iGPU only, dGPU powered off
    Hybrid,     // iGPU drives the displays, dGPU available for offload
    Compute,    // iGPU drives the displays, dGPU reserved for CUDA/VM work
    Nvidia,     // dGPU only
}

impl GpuMode {
    /// All modes, in display order.
    const ALL: [GpuMode; 4] = [
        GpuMode::Integrated,
        GpuMode::Hybrid,
        GpuMode::Compute,
        GpuMode::Nvidia,
    ];

    fn label(self) -> &'static str {
        match self {
            GpuMode::Integrated => "Integrated",
            GpuMode::Hybrid => "Hybrid",
            GpuMode::Compute => "Compute",
            GpuMode::Nvidia => "NVIDIA",
        }
    }

    /// The mode string used by system76-power.
    fn as_s76(self) -> &'static str {
        match self {
            GpuMode::Integrated => "integrated",
            GpuMode::Hybrid => "hybrid",
            GpuMode::Compute => "compute",
            GpuMode::Nvidia => "nvidia",
        }
    }

    fn from_s76(s: &str) -> Option<Self> {
        match s.trim() {
            "integrated" => Some(GpuMode::Integrated),
            "hybrid" => Some(GpuMode::Hybrid),
            "compute" => Some(GpuMode::Compute),
            "nvidia" => Some(GpuMode::Nvidia),
            _ => None,
        }
    }
}

/// GPU switching through the `system76-power` daemon (`com.system76.PowerDaemon`).
///
/// This replaces the ASUS firmware path (`dgpu_disable` / `gpu_mux_mode`),
/// which does not work well on Pop!_OS.
struct GpuCaps {
    s76: System76PowerProxy<'static>,
}

impl GpuCaps {
    /// Connect to system76-power. Returns `None` if the daemon is missing or
    /// reports that this machine has no switchable GPU.
    async fn discover() -> Option<Self> {
        let conn = zbus::Connection::system()
            .await
            .map_err(|e| error!("setup_gpu: failed to connect to system bus: {e:?}"))
            .ok()?;
        let s76 = System76PowerProxy::builder(&conn)
            .build()
            .await
            .map_err(|e| error!("setup_gpu: failed to build system76-power proxy: {e:?}"))
            .ok()?;
        match s76.get_switchable().await {
            Ok(true) => Some(GpuCaps { s76 }),
            Ok(false) => {
                info!("setup_gpu: system76-power reports no switchable GPU");
                None
            }
            Err(e) => {
                error!("setup_gpu: system76-power not reachable (is it running?): {e:?}");
                None
            }
        }
    }

    /// Modes offered in the dropdown, in display order.
    fn modes(&self) -> Vec<GpuMode> {
        GpuMode::ALL.to_vec()
    }

    /// Read the configured mode from system76-power.
    async fn current_mode(&self) -> GpuMode {
        match self.s76.get_graphics().await {
            Ok(s) => GpuMode::from_s76(&s).unwrap_or_else(|| {
                error!("setup_gpu: unknown graphics mode from system76-power: {s:?}");
                GpuMode::Hybrid
            }),
            Err(e) => {
                error!("setup_gpu: failed to read graphics mode: {e:?}");
                GpuMode::Hybrid
            }
        }
    }

    /// Ask system76-power to switch to `mode`.
    async fn apply(&self, mode: GpuMode) -> zbus::Result<()> {
        self.s76.set_graphics(mode.as_s76()).await
    }
}

/// Index of `mode` within `modes`, defaulting to 0 if not found.
fn index_of(modes: &[GpuMode], mode: GpuMode) -> i32 {
    modes.iter().position(|m| *m == mode).unwrap_or(0) as i32
}

fn set_dropdown_enabled(handle: &Weak<MainWindow>, enabled: bool) {
    handle
        .upgrade_in_event_loop(move |h| {
            h.global::<GPUPageData>().set_gpu_dropdown_enabled(enabled);
        })
        .unwrap_or_else(|e| error!("setup_gpu: failed to set dropdown state: {e:?}"));
}

/// Disable the dropdown, apply `mode`, toast the result, then refresh + re-enable.
fn set_gpu_mode(caps: Arc<GpuCaps>, handle: Weak<MainWindow>, mode: GpuMode) {
    // Called from the slint callback on the event-loop thread, so disable the
    // dropdown synchronously here: a second selection can't slip in while
    // system76-power is still rebuilding its configuration (this can take a
    // while, it may regenerate the initramfs).
    if let Some(h) = handle.upgrade() {
        h.global::<GPUPageData>().set_gpu_dropdown_enabled(false);
    }

    tokio::spawn(async move {
        let result = caps.apply(mode).await;
        show_toast(
            SharedString::from(format!(
                "GPU mode set to {} — reboot required for changes to apply.",
                mode.label()
            )),
            SharedString::from("Failed to set GPU mode"),
            handle.clone(),
            result,
        );

        // Reflect the (possibly unchanged) configured state back into the dropdown.
        let new_index = index_of(&caps.modes(), caps.current_mode().await);
        handle
            .upgrade_in_event_loop(move |h| {
                h.global::<GPUPageData>().set_gpu_mode_index(new_index);
            })
            .unwrap_or_else(|e| error!("setup_gpu: failed to refresh mode: {e:?}"));

        set_dropdown_enabled(&handle, true);
    });
}

fn set_apu_mem(proxy: AsusArmouryProxy<'static>, handle: Weak<MainWindow>, value: i32) {
    let p = proxy.clone();
    let w = handle.clone();
    tokio::spawn(async move {
        let result = p.set_current_value(value).await;
        show_toast(
            SharedString::from(
                "Reserved GPU memory updated — reboot required for changes to apply.",
            ),
            SharedString::from("Failed to set reserved GPU memory"),
            w.clone(),
            result,
        );

        // Refresh the dropdown to show the (possibly unchanged) hardware state.
        let new_current = p.current_value().await.unwrap_or(value);
        let choices = p.possible_values().await.unwrap_or_default();
        let new_index = choices.iter().position(|v| *v == new_current).unwrap_or(0) as i32;
        w.upgrade_in_event_loop(move |h| {
            h.global::<GPUPageData>().set_apu_mem_index(new_index);
        })
        .unwrap_or_else(|e| error!("setup_gpu: failed to refresh apu_mem index: {e:?}"));
    });
}

fn apu_mem_val_to_label(value: i32) -> SharedString {
    if value == 0 {
        SharedString::from("AUTO")
    } else {
        SharedString::from(format!("{}G", value))
    }
}

// Populate GPU page choices and wire the `cb_set_gpu_mode` callback
pub fn setup_gpu_page(ui: &MainWindow) {
    let handle = ui.as_weak();

    // --- COSMIC dGPU render device toggle (~/.config/environment.d/cosmic-gpu.conf) ---
    let nodes = dgpu_render::list_render_nodes();
    if let (Some(node), Some(conf_path)) = (
        dgpu_render::find_dgpu(&nodes).cloned(),
        dgpu_conf::config_path(),
    ) {
        let enabled = dgpu_conf::is_enabled(&conf_path, &node);
        let handle_dgpu = handle.clone();
        if let Err(e) = handle.upgrade_in_event_loop(move |h| {
            let gpu = h.global::<GPUPageData>();
            gpu.set_dgpu_render_available(true);
            gpu.set_dgpu_render_enabled(enabled);

            let conf_path_cb = conf_path.clone();
            let node_cb = node.clone();
            let handle_cb = handle_dgpu.clone();
            gpu.on_cb_set_dgpu_render(move |checked| {
                let res = if checked {
                    dgpu_conf::enable(&conf_path_cb, &node_cb)
                } else {
                    dgpu_conf::disable(&conf_path_cb)
                };
                let (ok_msg, err_msg) = if checked {
                    (
                        "COSMIC dGPU render enabled — log out and back in to apply.",
                        "Failed to enable COSMIC dGPU render",
                    )
                } else {
                    (
                        "COSMIC dGPU render disabled — log out and back in to apply.",
                        "Failed to disable COSMIC dGPU render",
                    )
                };
                show_toast(
                    SharedString::from(ok_msg),
                    SharedString::from(err_msg),
                    handle_cb.clone(),
                    res.map_err(|e| zbus::Error::Failure(e.to_string())),
                );
                let actual = dgpu_conf::is_enabled(&conf_path_cb, &node_cb);
                let _ = handle_cb.upgrade_in_event_loop(move |h| {
                    h.global::<GPUPageData>().set_dgpu_render_enabled(actual);
                });
            });
        }) {
            error!("setup_gpu_page: failed to wire dGPU render toggle: {e:?}");
        }
    }

    tokio::spawn(async move {
        // --- GPU mode (system76-power) ---
        if let Some(caps) = GpuCaps::discover().await {
            let caps = Arc::new(caps);
            let modes = caps.modes();
            let current_index = index_of(&modes, caps.current_mode().await);
            let choices: Vec<SharedString> = modes
                .iter()
                .map(|m| SharedString::from(m.label()))
                .collect();

            let caps_cb = caps.clone();
            let handle_cb = handle.clone();
            if let Err(e) = handle.upgrade_in_event_loop(move |handle| {
                let global = handle.global::<GPUPageData>();
                global.set_gpu_modes(choices.as_slice().into());
                global.set_gpu_switchable(true);
                global.set_gpu_dropdown_enabled(true);
                global.set_gpu_mode_index(current_index);

                global.on_cb_set_gpu_mode(move |index| {
                    let Some(mode) = modes.get(index as usize).copied() else {
                        return;
                    };
                    set_gpu_mode(caps_cb.clone(), handle_cb.clone(), mode);
                });
            }) {
                error!("setup_gpu_page: upgrade_in_event_loop: {e:?}");
            }
        }

        // --- APU mem ---
        let apu_mem_proxy: Option<AsusArmouryProxy<'static>> = async {
            let Ok(attrs) = find_iface_async::<AsusArmouryProxy>("xyz.ljones.AsusArmoury").await
            else {
                error!("setup_gpu: failed to find AsusArmoury proxies for apu_mem");
                return None;
            };
            for attr in attrs {
                match attr.name().await {
                    Ok(FirmwareAttribute::ApuMem) => return Some(attr),
                    Ok(_) => {}
                    Err(e) => error!("setup_gpu: failed to read attribute name: {e:?}"),
                }
            }
            None
        }
        .await;

        if let Some(proxy) = apu_mem_proxy {
            let possible = proxy.possible_values().await.unwrap_or_default();
            let current = proxy.current_value().await.unwrap_or(0);
            let apu_choices: Vec<SharedString> =
                possible.iter().map(|v| apu_mem_val_to_label(*v)).collect();
            let apu_index = possible.iter().position(|v| *v == current).unwrap_or(0) as i32;

            let proxy_cb = proxy.clone();
            let handle_cb = handle.clone();
            if let Err(e) = handle.upgrade_in_event_loop(move |h| {
                let global = h.global::<GPUPageData>();
                global.set_apu_mem_present(true);
                global.set_apu_mem_choices(apu_choices.as_slice().into());
                global.set_apu_mem_index(apu_index);
                let weak_handle = h.as_weak();
                global.on_cb_set_apu_mem(move |index| {
                    let Some(value) = possible.get(index as usize).copied() else {
                        return;
                    };
                    // Disable the dropdown while applying
                    weak_handle
                        .upgrade_in_event_loop(move |h| {
                            h.global::<GPUPageData>().set_apu_mem_index(index);
                        })
                        .unwrap_or_else(|e| {
                            error!("setup_gpu: failed to set apu_mem index: {e:?}")
                        });
                    set_apu_mem(proxy_cb.clone(), handle_cb.clone(), value);
                });
            }) {
                error!("setup_gpu: failed to wire apu_mem callback: {e:?}");
            }
        }

        // --- XG Mobile LED ---
        let xgm_results: Option<(XgmLedProxy<'static>, bool)> = async {
            let Ok(mut proxies) = find_iface_async::<XgmLedProxy>("xyz.ljones.XgmLed").await else {
                info!("setup_gpu: no XG Mobile LED interface");
                return None;
            };
            let xgm_proxy = proxies.pop()?;
            let enabled = xgm_proxy.xgm_led_enabled().await.unwrap_or(false);
            Some((xgm_proxy, enabled))
        }
        .await;
        if let Some((xgm_proxy, enabled)) = xgm_results {
            let handle_xgm = handle.clone();
            if let Err(e) = handle.upgrade_in_event_loop(move |h| {
                h.global::<GPUPageData>().set_has_xgm_led(true);
                h.global::<GPUPageData>().set_xgm_led_enabled(enabled);
            }) {
                error!("setup_gpu: failed to set XGM LED initial state: {e:?}");
            }

            // Wire callback
            let proxy_cb = xgm_proxy.clone();
            let handle_cb = handle_xgm.clone();
            if let Err(e) = handle_xgm.upgrade_in_event_loop(move |h| {
                h.global::<GPUPageData>()
                    .on_cb_set_xgm_led_enabled(move |checked| {
                        let p = proxy_cb.clone();
                        let w = handle_cb.clone();
                        tokio::spawn(async move {
                            let res = p.set_xgm_led_enabled(checked).await;
                            show_toast(
                                SharedString::from("XG Mobile LED updated"),
                                SharedString::from("Failed to set XG Mobile LED"),
                                w,
                                res,
                            );
                        });
                    });
            }) {
                error!("setup_gpu: failed to wire XGM LED callback: {e:?}");
            }

            // Listen for property changes
            let proxy_stream = xgm_proxy.clone();
            let handle_stream = handle.clone();
            tokio::spawn(async move {
                use futures_util::StreamExt;
                let mut stream = proxy_stream.receive_xgm_led_enabled_changed().await;
                while let Some(e) = stream.next().await {
                    if let Ok(enabled) = e.get().await {
                        handle_stream
                            .upgrade_in_event_loop(move |h| {
                                h.global::<GPUPageData>().set_xgm_led_enabled(enabled);
                            })
                            .ok();
                    }
                }
            });
        }
    });
}

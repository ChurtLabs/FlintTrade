//! The graphics check at start: is the desk drawn by a graphics card, or by
//! the processor?
//!
//! GPUI reports its adapter only through a window, so the check reads it as
//! the main window is created, before its first frame. On Linux the
//! renderer is wgpu over Vulkan and the adapter is named by the driver
//! (`llvmpipe`, `lavapipe` and SwiftShader are software). On Windows it is
//! Direct3D 11 (the Microsoft Basic Render Driver is software). On macOS
//! GPUI draws with Metal and names no adapter; every Mac that runs it has
//! a graphics processor.

use gpui_kit::GpuSpecs;

/// Adapter names that mean drawing on the processor, in lower case.
const SOFTWARE_NAMES: &[&str] = &[
    "llvmpipe",
    "lavapipe",
    "softpipe",
    "swiftshader",
    "swrast",
    "microsoft basic render driver",
    "warp",
];

/// What the check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GpuCheck {
    /// A graphics card.
    Hardware {
        /// The adapter's name.
        device: String,
        /// The driver's name and details.
        driver: String,
    },
    /// Software rendering on the processor.
    Software {
        /// The adapter's name.
        device: String,
        /// The driver's name and details.
        driver: String,
    },
    /// macOS: GPUI draws with Metal and reports no adapter.
    Metal,
    /// No adapter was reported at all.
    Unknown,
}

impl GpuCheck {
    /// Whether the top bar should say the chart may be slow.
    #[must_use]
    pub fn is_slow(&self) -> bool {
        matches!(self, Self::Software { .. } | Self::Unknown)
    }

    /// One line for the terminal and the log.
    #[must_use]
    pub fn line(&self) -> String {
        match self {
            Self::Hardware { device, driver } => {
                format!("gpu: {device} ({driver})")
            }
            Self::Software { device, driver } => {
                format!("gpu: software rendering on {device} ({driver}); the chart may be slow")
            }
            Self::Metal => "gpu: Metal (macOS names no adapter)".into(),
            Self::Unknown => "gpu: no graphics adapter reported; the chart may be slow".into(),
        }
    }

    /// The `--gpu-info` report.
    #[must_use]
    pub fn report(&self) -> String {
        let (kind, device, driver) = match self {
            Self::Hardware { device, driver } => {
                ("graphics card", device.as_str(), driver.as_str())
            }
            Self::Software { device, driver } => (
                "software (no graphics card)",
                device.as_str(),
                driver.as_str(),
            ),
            Self::Metal => ("graphics processor (Metal)", "not reported on macOS", ""),
            Self::Unknown => ("unknown (no adapter reported)", "", ""),
        };
        let mut out = String::from("flinttrade-desk gpu-info\n");
        out.push_str(&format!(
            "os                {} {}\n",
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
        out.push_str(&format!("rendering         {kind}\n"));
        if !device.is_empty() {
            out.push_str(&format!("adapter           {device}\n"));
        }
        if !driver.is_empty() {
            out.push_str(&format!("driver            {driver}\n"));
        }
        out.push_str(&format!(
            "chart             {}\n",
            if self.is_slow() {
                "may be slow"
            } else {
                "drawn by the graphics processor"
            }
        ));
        out
    }
}

/// Whether an adapter's name is a software renderer.
#[must_use]
pub fn is_software_name(name: &str) -> bool {
    let name = name.to_lowercase();
    SOFTWARE_NAMES.iter().any(|soft| {
        // "warp" must be a word on its own, not part of a longer name.
        if *soft == "warp" {
            name.split(|c: char| !c.is_ascii_alphanumeric())
                .any(|word| word == "warp")
        } else {
            name.contains(soft)
        }
    })
}

/// Classifies what GPUI reported. `mac` says the desk runs on macOS, where
/// no report is normal.
#[must_use]
pub fn classify(specs: Option<&GpuSpecs>, mac: bool) -> GpuCheck {
    let Some(specs) = specs else {
        return if mac {
            GpuCheck::Metal
        } else {
            GpuCheck::Unknown
        };
    };
    let device = specs.device_name.trim().to_owned();
    let driver = [specs.driver_name.trim(), specs.driver_info.trim()]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    let software = specs.is_software_emulated
        || is_software_name(&device)
        || is_software_name(&specs.driver_name);
    if device.is_empty() && !software {
        return if mac {
            GpuCheck::Metal
        } else {
            GpuCheck::Unknown
        };
    }
    if software {
        GpuCheck::Software { device, driver }
    } else {
        GpuCheck::Hardware { device, driver }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn specs(device: &str, driver: &str, emulated: bool) -> GpuSpecs {
        GpuSpecs {
            is_software_emulated: emulated,
            device_name: device.into(),
            driver_name: driver.into(),
            driver_info: String::new(),
        }
    }

    #[::core::prelude::v1::test]
    fn software_renderers_are_named_as_such() {
        for name in [
            "llvmpipe (LLVM 19.1.7, 256 bits)",
            "LLVMPIPE",
            "lavapipe",
            "SwiftShader Device (Subzero)",
            "Google SwiftShader",
            "softpipe",
            "Microsoft Basic Render Driver",
            "Mesa swrast",
            "WARP",
        ] {
            assert!(is_software_name(name), "{name}");
        }
        for name in [
            "NVIDIA GeForce RTX 4070",
            "AMD Radeon RX 7800 XT (RADV NAVI32)",
            "Intel(R) UHD Graphics 770",
            "Apple M4",
            "Warpspeed GPU",
            "",
        ] {
            assert!(!is_software_name(name), "{name}");
        }
    }

    #[::core::prelude::v1::test]
    fn a_report_is_classified_by_flag_and_by_name() {
        let gpu = classify(
            Some(&specs("NVIDIA GeForce RTX 4070", "NVIDIA", false)),
            false,
        );
        assert_eq!(
            gpu,
            GpuCheck::Hardware {
                device: "NVIDIA GeForce RTX 4070".into(),
                driver: "NVIDIA".into()
            }
        );
        assert!(!gpu.is_slow());

        // The renderer's own flag.
        let gpu = classify(Some(&specs("Some CPU device", "", true)), false);
        assert!(matches!(gpu, GpuCheck::Software { .. }));
        assert!(gpu.is_slow());

        // The name alone, when the flag is not set.
        let gpu = classify(
            Some(&specs(
                "llvmpipe (LLVM 19.1.7, 256 bits)",
                "llvmpipe",
                false,
            )),
            false,
        );
        assert!(matches!(gpu, GpuCheck::Software { .. }));
        assert!(gpu.line().contains("llvmpipe"), "{}", gpu.line());

        // The driver's name alone.
        let gpu = classify(Some(&specs("Unnamed device", "lavapipe", false)), false);
        assert!(matches!(gpu, GpuCheck::Software { .. }));
    }

    #[::core::prelude::v1::test]
    fn no_report_is_metal_on_a_mac_and_unknown_elsewhere() {
        assert_eq!(classify(None, true), GpuCheck::Metal);
        assert!(!GpuCheck::Metal.is_slow());
        assert_eq!(classify(None, false), GpuCheck::Unknown);
        assert!(GpuCheck::Unknown.is_slow());
        assert_eq!(
            classify(Some(&specs("  ", "", false)), false),
            GpuCheck::Unknown
        );
    }

    #[::core::prelude::v1::test]
    fn the_driver_details_are_joined() {
        let mut s = specs("AMD Radeon", "radv", false);
        s.driver_info = "Mesa 25.2.0".into();
        assert_eq!(
            classify(Some(&s), false),
            GpuCheck::Hardware {
                device: "AMD Radeon".into(),
                driver: "radv, Mesa 25.2.0".into()
            }
        );
    }

    #[::core::prelude::v1::test]
    fn the_report_names_the_adapter() {
        let report = GpuCheck::Software {
            device: "llvmpipe".into(),
            driver: "Mesa".into(),
        }
        .report();
        assert!(report.starts_with("flinttrade-desk gpu-info\n"), "{report}");
        assert!(report.contains("rendering         software (no graphics card)"));
        assert!(report.contains("adapter           llvmpipe"));
        assert!(report.contains("chart             may be slow"));
        let report = GpuCheck::Metal.report();
        assert!(report.contains("Metal"), "{report}");
    }
}

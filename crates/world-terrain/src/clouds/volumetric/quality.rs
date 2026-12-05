//! Launch settings for the continuous cumulus render passes.

use super::CloudSource;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Integration {
    V1,
    V2,
    Reference,
}

#[derive(Clone, Copy)]
pub(super) struct Quality {
    pub integration: Integration,
    pub debug: u32,
    pub settings: u32,
    pub divisor: u32,
}

impl Quality {
    pub fn from_env(source: CloudSource) -> Self {
        if source != CloudSource::Cumulus && !source.uses_reference_volume() {
            return Self {
                integration: Integration::V1,
                debug: 0,
                settings: 0,
                divisor: 2,
            };
        }
        let integration = match std::env::var("IGOR_CLOUD_RENDERER").as_deref() {
            Ok("v1") => Integration::V1,
            Ok("reference") => Integration::Reference,
            _ => Integration::V2,
        };
        let debug = match std::env::var("IGOR_CLOUD_DEBUG").as_deref() {
            Ok("density") => 1,
            Ok("optical-depth") => 2,
            Ok("direct") => 3,
            Ok("transmittance") => 4,
            Ok("raw") => 5,
            Ok("samples") => 6,
            _ => 0,
        };
        let settings = match integration {
            Integration::V1 => std::env::var("IGOR_CLOUD_PROBE")
                .unwrap_or_default()
                .split(',')
                .fold(0, |flags, probe| {
                    flags
                        | match probe {
                            "step" => 1,
                            "sun" => 2,
                            "reuse" => 4,
                            "footprint" => 8,
                            "temporal" => 16,
                            "upscale" => 32,
                            "cutoff" => 64,
                            "multiple" => 128,
                            _ => 0,
                        }
                }),
            Integration::V2 => std::env::var("IGOR_CLOUD_PROBE")
                .unwrap_or_default()
                .split(',')
                .fold(0, |flags, probe| {
                    flags
                        | match probe {
                            "upscale" => 32,
                            "aerial" => 256,
                            _ => 0,
                        }
                }),
            Integration::Reference => {
                let view = setting("IGOR_CLOUD_REFERENCE_STEPS", 384, 192, 768);
                let sun = setting("IGOR_CLOUD_REFERENCE_SUN_STEPS", 10, 8, 12);
                view | (sun << 16)
            }
        };
        let divisor = if std::env::var("IGOR_CLOUD_RESOLUTION").as_deref() == Ok("full") {
            1
        } else {
            2
        };
        Self {
            integration,
            debug,
            settings,
            divisor,
        }
    }

    pub fn diagnostics(self) -> bool {
        self.debug != 0 || (self.integration != Integration::Reference && self.settings != 0)
    }
}

fn setting(name: &str, default: u32, minimum: u32, maximum: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(default)
        .clamp(minimum, maximum)
}

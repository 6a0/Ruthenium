//! Ruthenium can't draw on this computer: no Vulkan, no graphics card that can run it, or
//! its graphics failed to start. Nothing of its own can show that, so a system dialog says
//! it in plain words, with what usually fixes it.

use std::fmt;

/// Why the client couldn't start drawing, with what to tell the player.
#[derive(Debug)]
pub struct CannotDraw {
    why: Why,
    /// The technical message, for the log and the dialog's last lines.
    detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Why {
    /// No Vulkan driver at all, or one older than 1.2.
    NoVulkan,
    /// Graphics cards there are, and none can run it: each one's name and reasons.
    NoCard(Vec<String>),
    /// The window couldn't open.
    NoWindow,
    /// Something else failed on the way.
    Failed,
}

const TITLE: &str = "Ruthenium can't start";

impl CannotDraw {
    /// SDL couldn't start: without its Vulkan loader there is no Vulkan driver.
    pub fn platform(e: ruthenium_platform::Error) -> CannotDraw {
        CannotDraw {
            why: if e.vulkan_missing() {
                Why::NoVulkan
            } else {
                Why::Failed
            },
            detail: e.to_string(),
        }
    }

    pub fn window(e: ruthenium_platform::Error) -> CannotDraw {
        CannotDraw {
            why: Why::NoWindow,
            detail: e.to_string(),
        }
    }

    /// The GPU couldn't be set up: `e` is a [`ruthenium_gpu::Error`] or something it
    /// wraps.
    pub fn gpu(e: Box<dyn std::error::Error>) -> CannotDraw {
        let why = match e.downcast_ref::<ruthenium_gpu::Error>() {
            Some(ruthenium_gpu::Error::Unsupported(_)) => Why::NoVulkan,
            Some(ruthenium_gpu::Error::NoSuitableDevice(rejected)) if rejected.is_empty() => {
                Why::NoVulkan
            }
            Some(ruthenium_gpu::Error::NoSuitableDevice(rejected)) => Why::NoCard(
                rejected
                    .iter()
                    .map(|r| format!("{}: {}", r.name, r.reasons.join(", ")))
                    .collect(),
            ),
            Some(ruthenium_gpu::Error::Vk {
                result: ruthenium_gpu::vk::Result::ERROR_INCOMPATIBLE_DRIVER,
                ..
            }) => Why::NoVulkan,
            _ => Why::Failed,
        };
        CannotDraw {
            why,
            detail: e.to_string(),
        }
    }

    /// What the dialog says.
    pub fn message(&self) -> String {
        let fix = if cfg!(target_os = "macos") {
            "Updating macOS usually fixes this."
        } else if cfg!(windows) {
            "Installing the latest driver from your graphics card's maker (AMD, Intel or NVIDIA) usually fixes this."
        } else {
            "Updating your graphics driver (Mesa, or NVIDIA's) usually fixes this."
        };
        let detail = self.detail.trim();
        match &self.why {
            Why::NoVulkan => format!(
                "Ruthenium needs a graphics card that supports Vulkan, and this computer's graphics driver offers none that is recent enough.\n\n{fix}"
            ),
            Why::NoCard(cards) => format!(
                "This computer's graphics card can't run Ruthenium: it needs Vulkan 1.3, or 1.2 with a few features the driver doesn't offer.\n\n{fix}\n\n{}",
                cards.join("\n")
            ),
            Why::NoWindow => format!("Ruthenium couldn't open its window.\n\n{detail}"),
            Why::Failed => {
                format!("Ruthenium couldn't start its graphics.\n\n{fix}\n\n{detail}")
            }
        }
    }

    /// Says so in the system's dialog; when none can show (no display), the log has said
    /// it already.
    pub fn tell(&self) {
        if let Err(e) = ruthenium_platform::show_error(TITLE, &self.message()) {
            eprintln!("ruthenium: no dialog to say so: {e}");
        }
    }
}

/// What a notice says when no graphics card is in use and the processor draws the game (a
/// software driver such as llvmpipe): the title, and why the cards there are were passed
/// over.
pub fn drawn_by_processor(skipped: &[ruthenium_gpu::Rejected]) -> (&'static str, String) {
    let why = match skipped {
        [] => "No graphics card with a Vulkan driver was found.".to_owned(),
        cards => {
            let cards: Vec<String> = (cards.iter())
                .map(|r| format!("{} ({})", r.name, r.reasons.join(", ")))
                .collect();
            format!("Can't use {}.", cards.join(" or "))
        }
    };
    (
        "Your graphics card isn't being used",
        format!("The processor draws the game, which is slow. {why}"),
    )
}

impl fmt::Display for CannotDraw {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.detail.trim_end())
    }
}

impl std::error::Error for CannotDraw {}

#[cfg(test)]
mod tests {
    use super::*;
    use ruthenium_gpu::{Error, Rejected, vk};

    fn from(e: Error) -> CannotDraw {
        CannotDraw::gpu(Box::new(e))
    }

    #[test]
    fn no_driver_and_an_old_one_read_as_no_vulkan() {
        for e in [
            Error::NoSuitableDevice(Vec::new()),
            Error::Unsupported("the Vulkan loader is 1.1".into()),
            Error::Vk {
                call: "vkCreateInstance",
                result: vk::Result::ERROR_INCOMPATIBLE_DRIVER,
            },
        ] {
            let c = from(e);
            assert_eq!(c.why, Why::NoVulkan, "{c}");
            assert!(c.message().starts_with("Ruthenium needs a graphics card"));
            assert!(c.message().contains("usually fixes this."));
        }
    }

    #[test]
    fn a_game_drawn_by_the_processor_says_which_card_was_passed_over() {
        let (_, none) = drawn_by_processor(&[]);
        assert!(none.ends_with("No graphics card with a Vulkan driver was found."));
        let (_, kepler) = drawn_by_processor(&[Rejected {
            name: "NVIDIA GeForce GT 710".into(),
            reasons: vec!["no dynamicRendering".into()],
        }]);
        assert!(
            kepler.ends_with("Can't use NVIDIA GeForce GT 710 (no dynamicRendering)."),
            "{kepler}"
        );
    }

    #[test]
    fn cards_that_fall_short_are_named_with_their_reasons() {
        let c = from(Error::NoSuitableDevice(vec![Rejected {
            name: "GeForce GT 710".into(),
            reasons: vec!["driver supports Vulkan 1.1 (needs 1.2)".into()],
        }]));
        let m = c.message();
        assert!(m.starts_with("This computer's graphics card can't run Ruthenium"));
        assert!(
            m.ends_with("GeForce GT 710: driver supports Vulkan 1.1 (needs 1.2)"),
            "{m}"
        );
    }

    #[test]
    fn anything_else_gives_the_details() {
        let c = from(Error::Vk {
            call: "vkCreateDevice",
            result: vk::Result::ERROR_DEVICE_LOST,
        });
        assert_eq!(c.why, Why::Failed);
        let m = c.message();
        assert!(m.starts_with("Ruthenium couldn't start its graphics."));
        assert!(m.ends_with(&c.to_string()), "{m}");
        let c = CannotDraw::gpu("the surface is gone".into());
        assert_eq!(c.why, Why::Failed);
    }
}

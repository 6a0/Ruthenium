//! Container Preview: a container item's tooltip shows its slots with what they hold, as
//! its block's window has them, where the game lists the first five stacks by name
//! (`ItemContainerContents.addToTooltip`). Everything shown comes from the stack's own
//! `container` component, which the server sends; Server-dependent all the same (user,
//! 2026-12-04; LabyMod lets servers deny it as `container_preview`), on until a server
//! says otherwise.
//!
//! The tooltip is the game's to draw (`ruthenium_ui::hud`'s container screens, read from
//! [`container_preview_style`] each frame): the module has no part on the HUD.

use ruthenium_ui::hud::ContainerPreviewStyle;
use ruthenium_ui::modern::Symbol;

use crate::module::{
    Category, Gate, HudCtx, HudModule, Painter, Policy, SettingDef, by_id, hidden,
};
use crate::place::{Anchor, Placement};
use crate::profile::Profile;

/// Its settings, in order.
const PREVIEW_LINES: usize = 0;

#[derive(Debug)]
pub(crate) struct ContainerPreview;

impl HudModule for ContainerPreview {
    fn id(&self) -> &'static str {
        "container_preview"
    }
    fn name(&self) -> &'static str {
        "Container Preview"
    }
    fn about(&self) -> &'static str {
        "A shulker box's or chest's tooltip shows its slots with what they hold"
    }
    fn category(&self) -> Category {
        Category::Interface
    }
    fn symbol(&self) -> Symbol {
        Symbol::ContainerPreview
    }
    fn policy(&self) -> Policy {
        Policy::ServerDependent { default_on: true }
    }
    fn on_hud(&self) -> bool {
        false
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopLeft, 0.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; PREVIEW_LINES + 1] = [SettingDef::switch(
            "lines",
            "Item List",
            "The game's list of what it holds stays under the slots",
            false,
        )];
        &SETTINGS
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// How container items' tooltips show what they hold while the module is on and
/// allowed; `None`: as the game shows it. The HUD being hidden (F1) does not matter:
/// a container screen draws its tooltips all the same.
pub fn container_preview_style(
    profile: &Profile,
    gate: &Gate<'_>,
) -> Option<ContainerPreviewStyle> {
    let i = by_id(ContainerPreview.id())?;
    let state = profile.state(i);
    let gate = Gate {
        hud_hidden: false,
        ..*gate
    };
    if hidden(&ContainerPreview, state.enabled, &gate).is_some() {
        return None;
    }
    let settings = ContainerPreview.settings();
    let value = |k: usize| state.values.get(k).copied().unwrap_or(settings[k].default);
    Some(ContainerPreviewStyle {
        lines: value(PREVIEW_LINES) != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::ServerPolicy;

    #[test]
    fn tooltips_show_slots_while_the_module_is_on_and_the_server_allows_it() {
        let mut profile = Profile::default();
        let i = by_id("container_preview").unwrap();
        let open = ServerPolicy::default();
        fn gate(server: &ServerPolicy, hud_hidden: bool) -> Gate<'_> {
            Gate {
                hud_hidden,
                reduced_debug_info: false,
                server,
            }
        }
        assert_eq!(
            container_preview_style(&profile, &gate(&open, false)),
            None,
            "off at first"
        );
        profile.state_mut(i).enabled = true;
        let plain = ContainerPreviewStyle { lines: false };
        assert_eq!(
            container_preview_style(&profile, &gate(&open, false)),
            Some(plain)
        );
        // F1 hides the HUD, not a container screen's tooltips; less debug information
        // hides nothing here.
        assert_eq!(
            container_preview_style(&profile, &gate(&open, true)),
            Some(plain)
        );
        let reduced = Gate {
            reduced_debug_info: true,
            ..gate(&open, false)
        };
        assert_eq!(container_preview_style(&profile, &reduced), Some(plain));
        // A server turns it off by its id, or with everything it may.
        for strict in [
            ServerPolicy::disabling(&["container_preview"]),
            ServerPolicy::read(br#"{"version":1,"disable":["*"]}"#).unwrap(),
        ] {
            assert_eq!(
                container_preview_style(&profile, &gate(&strict, false)),
                None
            );
        }
        // The game's list kept under the slots.
        profile.state_mut(i).values[PREVIEW_LINES] = 1;
        assert_eq!(
            container_preview_style(&profile, &gate(&open, false)),
            Some(ContainerPreviewStyle { lines: true })
        );
        assert!(!ContainerPreview.on_hud());
    }
}

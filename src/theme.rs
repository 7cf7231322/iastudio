use eframe::egui::{self, Color32};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    #[serde(alias = "NoirViolet", alias = "Graphite", alias = "Ocean")]
    Monochrome,
}

impl Theme {
    pub const ALL: [Self; 1] = [Self::Monochrome];

    pub fn label(self) -> &'static str {
        "Noir et blanc"
    }
    pub fn accent(self) -> Color32 {
        Color32::from_gray(240)
    }
    pub fn surface(self) -> Color32 {
        Color32::from_gray(24)
    }
    pub fn border(self) -> Color32 {
        Color32::from_gray(55)
    }

    pub fn apply(self, ctx: &egui::Context) {
        let gray = Color32::from_gray;
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = gray(17);
        visuals.window_fill = self.surface();
        visuals.extreme_bg_color = gray(12);
        visuals.faint_bg_color = gray(29);
        visuals.window_stroke = egui::Stroke::new(1.0_f32, self.border());
        visuals.hyperlink_color = gray(225);
        visuals.warn_fg_color = gray(225);
        visuals.error_fg_color = gray(240);
        visuals.code_bg_color = gray(30);
        for (state, fill) in [
            (&mut visuals.widgets.noninteractive, 23),
            (&mut visuals.widgets.inactive, 31),
            (&mut visuals.widgets.hovered, 52),
            (&mut visuals.widgets.active, 70),
            (&mut visuals.widgets.open, 47),
        ] {
            state.bg_fill = gray(fill);
            state.weak_bg_fill = gray(fill);
            state.bg_stroke.color = gray(70);
            state.fg_stroke.color = gray(232);
        }
        visuals.selection.bg_fill = gray(64);
        visuals.selection.stroke.color = gray(244);
        ctx.set_visuals(visuals);
        ctx.style_mut(|style| {
            style.spacing.item_spacing = egui::vec2(8.0, 7.0);
            style.spacing.button_padding = egui::vec2(9.0, 5.0);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_saved_themes_to_monochrome() {
        for name in ["NoirViolet", "Graphite", "Ocean", "Monochrome"] {
            let theme: Theme = serde_json::from_str(&format!("\"{name}\"")).unwrap();
            assert_eq!(theme, Theme::default());
        }
    }
}

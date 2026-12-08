use eframe::egui::{self, Color32};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    NoirViolet,
    Graphite,
    Ocean,
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::NoirViolet, Self::Graphite, Self::Ocean];

    pub fn label(self) -> &'static str {
        match self {
            Self::NoirViolet => "Noir & Violet",
            Self::Graphite => "Graphite",
            Self::Ocean => "Bleu & Menthe",
        }
    }

    pub fn accent(self) -> Color32 {
        match self {
            Self::NoirViolet => Color32::from_rgb(168, 85, 247),
            Self::Graphite => Color32::from_rgb(125, 232, 195),
            Self::Ocean => Color32::from_rgb(91, 214, 190),
        }
    }

    pub fn surface(self) -> Color32 {
        match self {
            Self::NoirViolet => Color32::from_rgb(17, 13, 29),
            Self::Graphite => Color32::from_rgb(21, 25, 32),
            Self::Ocean => Color32::from_rgb(13, 24, 36),
        }
    }

    pub fn border(self) -> Color32 {
        match self {
            Self::NoirViolet => Color32::from_rgb(53, 42, 72),
            Self::Graphite => Color32::from_rgb(49, 58, 70),
            Self::Ocean => Color32::from_rgb(38, 62, 76),
        }
    }

    pub fn apply(self, ctx: &egui::Context) {
        let (base, surface, raised, line, accent, hover) = match self {
            Self::NoirViolet => (
                Color32::from_rgb(9, 7, 17),
                Color32::from_rgb(17, 13, 29),
                Color32::from_rgb(24, 19, 41),
                Color32::from_rgb(53, 42, 72),
                Color32::from_rgb(139, 92, 246),
                Color32::from_rgb(57, 43, 82),
            ),
            Self::Graphite => (
                Color32::from_rgb(14, 17, 22),
                Color32::from_rgb(21, 25, 32),
                Color32::from_rgb(30, 36, 45),
                Color32::from_rgb(49, 58, 70),
                Color32::from_rgb(125, 232, 195),
                Color32::from_rgb(43, 58, 68),
            ),
            Self::Ocean => (
                Color32::from_rgb(8, 15, 23),
                Color32::from_rgb(13, 24, 36),
                Color32::from_rgb(19, 34, 48),
                Color32::from_rgb(38, 62, 76),
                Color32::from_rgb(91, 214, 190),
                Color32::from_rgb(34, 63, 73),
            ),
        };
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = base;
        visuals.window_fill = surface;
        visuals.extreme_bg_color = base;
        visuals.faint_bg_color = surface;
        visuals.window_stroke = egui::Stroke::new(1.0_f32, line);
        visuals.widgets.inactive.bg_fill = raised;
        visuals.widgets.inactive.weak_bg_fill = raised;
        visuals.widgets.inactive.fg_stroke.color = Color32::from_rgb(222, 225, 235);
        visuals.widgets.hovered.bg_fill = hover;
        visuals.widgets.hovered.weak_bg_fill = hover;
        visuals.selection.bg_fill = accent;
        ctx.set_visuals(visuals);
        ctx.style_mut(|style| {
            style.spacing.item_spacing = egui::vec2(8.0, 8.0);
            style.spacing.button_padding = egui::vec2(9.0, 5.0);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_theme_is_the_requested_violet_theme() {
        assert_eq!(Theme::default(), Theme::NoirViolet);
        assert_eq!(Theme::NoirViolet.label(), "Noir & Violet");
    }
}

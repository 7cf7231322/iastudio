use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Preset {
    Rapide,
    #[default]
    Equilibre,
    RaisonnementPousse,
    CodeEtApplication,
}

impl Preset {
    pub const ALL: [Self; 4] = [
        Self::Rapide,
        Self::Equilibre,
        Self::RaisonnementPousse,
        Self::CodeEtApplication,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rapide => "Rapide",
            Self::Equilibre => "Équilibré",
            Self::RaisonnementPousse => "Raisonnement poussé",
            Self::CodeEtApplication => "Code & Application",
        }
    }

    pub fn route(self) -> Route {
        match self {
            Self::Rapide => Route {
                effort: 0,
                timeout_secs: 60,
                fallback: true,
            },
            Self::Equilibre => Route {
                effort: 1,
                timeout_secs: 120,
                fallback: false,
            },
            Self::RaisonnementPousse => Route {
                effort: 2,
                timeout_secs: 240,
                fallback: false,
            },
            Self::CodeEtApplication => Route {
                effort: 1,
                timeout_secs: 180,
                fallback: false,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route {
    pub effort: u8,
    pub timeout_secs: u64,
    pub fallback: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_keep_effort_and_deadline_in_supported_ranges() {
        for preset in Preset::ALL {
            let route = preset.route();
            assert!(route.effort <= 2);
            assert!((20..=300).contains(&route.timeout_secs));
        }
        assert!(
            Preset::Rapide.route().timeout_secs < Preset::RaisonnementPousse.route().timeout_secs
        );
        assert!(Preset::Rapide.route().fallback);
        assert!(!Preset::Equilibre.route().fallback);
    }
}

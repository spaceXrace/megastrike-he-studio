//! Game sensitivity presets -> exact cm/360° & deg/count calculator.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GamePreset {
    CustomCm360,
    Valorant,
    Cs2ApexSource,
    Overwatch2,
    RainbowSixSiege,
    FortniteSlider,
    CallOfDuty,
    QuakeDiabotical,
    Aimlabs,
}

impl GamePreset {
    pub const ALL: [GamePreset; 9] = [
        Self::Valorant,
        Self::Cs2ApexSource,
        Self::Overwatch2,
        Self::RainbowSixSiege,
        Self::FortniteSlider,
        Self::CallOfDuty,
        Self::QuakeDiabotical,
        Self::Aimlabs,
        Self::CustomCm360,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::CustomCm360 => "Custom (cm / 360°)",
            Self::Valorant => "Valorant",
            Self::Cs2ApexSource => "CS2 / Apex / Source",
            Self::Overwatch2 => "Overwatch 2",
            Self::RainbowSixSiege => "Rainbow Six Siege (0.02 mult)",
            Self::FortniteSlider => "Fortnite (% Slider)",
            Self::CallOfDuty => "Call of Duty / Warzone",
            Self::QuakeDiabotical => "Quake / Reflex / Diabotical",
            Self::Aimlabs => "Aimlabs",
        }
    }

    /// Degrees of yaw per 1 raw mouse count at sensitivity = 1.0.
    pub fn yaw_deg_per_count(self) -> f64 {
        match self {
            Self::CustomCm360 => 0.0,
            Self::Valorant => 0.07,
            Self::Cs2ApexSource => 0.022,
            Self::Overwatch2 => 0.0066,
            Self::RainbowSixSiege => 0.005729578, // default MouseSensitivityMultiplierUnit = 0.02
            Self::FortniteSlider => 0.005555,
            Self::CallOfDuty => 0.0066,
            Self::QuakeDiabotical => 0.022,
            Self::Aimlabs => 0.05,
        }
    }

    pub fn default_sens(self) -> f64 {
        match self {
            Self::CustomCm360 => 35.0,
            Self::Valorant => 0.25,
            Self::Cs2ApexSource => 0.80,
            Self::Overwatch2 => 2.65,
            Self::RainbowSixSiege => 4.0,
            Self::FortniteSlider => 4.2,
            Self::CallOfDuty => 2.65,
            Self::QuakeDiabotical => 0.80,
            Self::Aimlabs => 0.35,
        }
    }

    pub fn default_fov(self) -> f64 {
        match self {
            Self::Valorant => 103.0,
            Self::Cs2ApexSource => 106.26,
            Self::Overwatch2 => 103.0,
            Self::RainbowSixSiege => 90.0,
            Self::FortniteSlider => 80.0,
            Self::CallOfDuty => 120.0,
            Self::QuakeDiabotical => 106.0,
            Self::Aimlabs => 103.0,
            Self::CustomCm360 => 103.0,
        }
    }

    /// Compute exact cm/360° from mouse DPI and in-game sensitivity (or direct cm/360°).
    pub fn cm_per_360(self, dpi: f64, in_game_sens: f64) -> f64 {
        let dpi = dpi.max(50.0);
        let sens = in_game_sens.max(0.001);
        match self {
            Self::CustomCm360 => sens,
            _ => {
                let deg_per_count = sens * self.yaw_deg_per_count();
                let counts_per_360 = 360.0 / deg_per_count;
                (counts_per_360 / dpi) * 2.54
            }
        }
    }

    /// Compute degrees of camera rotation per 1 raw mouse count.
    pub fn deg_per_count(self, dpi: f64, in_game_sens: f64) -> f64 {
        let cm360 = self.cm_per_360(dpi, in_game_sens).max(1.0);
        let counts_per_360 = (cm360 / 2.54) * dpi.max(50.0);
        360.0 / counts_per_360
    }
}

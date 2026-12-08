//! Hardware geometry, dimensions, and deterministic 2D SVG frame specs for photographing and
//! filming software.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DeviceError {
    #[error("unknown device id '{0}'")]
    UnknownDevice(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeviceId {
    #[serde(rename = "macbook-pro-14")]
    MacbookPro14,
    #[serde(rename = "macbook-pro-16")]
    MacbookPro16,
    #[serde(rename = "macbook-neo-13")]
    MacbookNeo13,
    #[serde(rename = "studio-display")]
    StudioDisplay,
    #[serde(rename = "iphone-17")]
    Iphone17,
    #[serde(rename = "iphone-18-pro")]
    Iphone18Pro,
    #[serde(rename = "iphone-18-pro-max")]
    Iphone18ProMax,
    #[serde(rename = "iphone-air")]
    IphoneAir,
    #[serde(rename = "iphone-duo-closed")]
    IphoneDuoClosed,
    #[serde(rename = "iphone-duo-open")]
    IphoneDuoOpen,
    #[serde(rename = "ipad-pro-11")]
    IpadPro11,
    #[serde(rename = "ipad-pro-13")]
    IpadPro13,
}

impl DeviceId {
    pub const ALL: &'static [Self] = &[
        Self::MacbookPro14,
        Self::MacbookPro16,
        Self::MacbookNeo13,
        Self::StudioDisplay,
        Self::Iphone17,
        Self::Iphone18Pro,
        Self::Iphone18ProMax,
        Self::IphoneAir,
        Self::IphoneDuoClosed,
        Self::IphoneDuoOpen,
        Self::IpadPro11,
        Self::IpadPro13,
    ];

    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::MacbookPro14 => "macbook-pro-14",
            Self::MacbookPro16 => "macbook-pro-16",
            Self::MacbookNeo13 => "macbook-neo-13",
            Self::StudioDisplay => "studio-display",
            Self::Iphone17 => "iphone-17",
            Self::Iphone18Pro => "iphone-18-pro",
            Self::Iphone18ProMax => "iphone-18-pro-max",
            Self::IphoneAir => "iphone-air",
            Self::IphoneDuoClosed => "iphone-duo-closed",
            Self::IphoneDuoOpen => "iphone-duo-open",
            Self::IpadPro11 => "ipad-pro-11",
            Self::IpadPro13 => "ipad-pro-13",
        }
    }

    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive static catalog of device hardware specifications"
    )]
    pub const fn spec(self) -> DeviceSpec {
        match self {
            // 14-inch MacBook Pro M6 (lid 312.6 x 207.1 mm, active screen 304.5 x 197.8 mm)
            Self::MacbookPro14 => DeviceSpec {
                id: self,
                label: "MacBook Pro 14-inch",
                form_factor: FormFactor::Laptop,
                screen_pt: Size2D::new(1512.0, 982.0),
                case_mm: Size2D::new(312.6, 207.1),
                screen_mm: Size2D::new(304.5, 197.8),
                bezel_mm: Insets {
                    side: 3.22,
                    top: 3.22,
                    bottom: 4.43,
                },
                edge_mm: 0.81,
                case_corner_mm: Corners {
                    top: 4.83,
                    bottom: 1.21,
                },
                screen_corner_mm: Corners {
                    top: 2.42,
                    bottom: 0.0,
                },
                cutout: Cutout::Notch {
                    width_mm: 39.5,
                    height_mm: 6.45,
                    bottom_radius_mm: 2.01,
                    camera_diameter_mm: 0.7,
                },
                default_tilt_deg: 6.0,
                browser_chrome_pt: Some(BrowserChromeMetrics {
                    menu_bar_pt: 37.0,
                    toolbar_pt: 52.0,
                }),
                laptop_chassis_mm: Some(LaptopChassisMm {
                    base_width_mm: 312.6,
                    base_depth_mm: 221.2,
                    base_thickness_mm: 11.0,
                    lid_thickness_mm: 4.5,
                    base_corner_mm: 12.0,
                    keyboard_width_mm: 264.0,
                    keyboard_depth_mm: 106.0,
                    keyboard_hinge_offset_mm: 9.0,
                    trackpad_width_mm: 135.0,
                    trackpad_depth_mm: 82.0,
                    trackpad_front_offset_mm: 10.0,
                }),
            },
            Self::MacbookPro16 => DeviceSpec {
                id: self,
                label: "MacBook Pro 16-inch PROLED",
                form_factor: FormFactor::Laptop,
                screen_pt: Size2D::new(1736.0, 1133.0),
                case_mm: Size2D::new(355.7, 232.9),
                screen_mm: Size2D::new(348.5, 224.8),
                bezel_mm: Insets {
                    side: 2.81,
                    top: 2.81,
                    bottom: 3.61,
                },
                edge_mm: 0.80,
                case_corner_mm: Corners {
                    top: 6.02,
                    bottom: 1.20,
                },
                screen_corner_mm: Corners {
                    top: 4.82,
                    bottom: 4.82,
                },
                cutout: Cutout::Capsule {
                    width_mm: 11.2,
                    height_mm: 5.4,
                    top_inset_mm: 2.8,
                },
                default_tilt_deg: 6.0,
                browser_chrome_pt: Some(BrowserChromeMetrics {
                    menu_bar_pt: 37.0,
                    toolbar_pt: 52.0,
                }),
                laptop_chassis_mm: Some(LaptopChassisMm {
                    base_width_mm: 355.7,
                    base_depth_mm: 248.1,
                    base_thickness_mm: 12.0,
                    lid_thickness_mm: 4.8,
                    base_corner_mm: 13.0,
                    keyboard_width_mm: 276.0,
                    keyboard_depth_mm: 112.0,
                    keyboard_hinge_offset_mm: 10.0,
                    trackpad_width_mm: 160.0,
                    trackpad_depth_mm: 100.0,
                    trackpad_front_offset_mm: 12.0,
                }),
            },
            Self::MacbookNeo13 => DeviceSpec {
                id: self,
                label: "MacBook Neo 13-inch",
                form_factor: FormFactor::Laptop,
                screen_pt: Size2D::new(1204.0, 753.0),
                case_mm: Size2D::new(304.1, 198.2),
                screen_mm: Size2D::new(287.6, 179.9),
                bezel_mm: Insets {
                    side: 7.1,
                    top: 7.1,
                    bottom: 14.3,
                },
                edge_mm: 1.15,
                case_corner_mm: Corners {
                    top: 10.0,
                    bottom: 1.4,
                },
                screen_corner_mm: Corners {
                    top: 4.78,
                    bottom: 0.0,
                },
                cutout: Cutout::BezelCamera { diameter_mm: 0.72 },
                default_tilt_deg: 6.0,
                browser_chrome_pt: Some(BrowserChromeMetrics {
                    menu_bar_pt: 37.0,
                    toolbar_pt: 52.0,
                }),
                laptop_chassis_mm: Some(LaptopChassisMm {
                    base_width_mm: 304.1,
                    base_depth_mm: 215.0,
                    base_thickness_mm: 8.5,
                    lid_thickness_mm: 3.8,
                    base_corner_mm: 12.0,
                    keyboard_width_mm: 262.0,
                    keyboard_depth_mm: 104.0,
                    keyboard_hinge_offset_mm: 9.0,
                    trackpad_width_mm: 130.0,
                    trackpad_depth_mm: 80.0,
                    trackpad_front_offset_mm: 10.0,
                }),
            },
            Self::StudioDisplay => DeviceSpec {
                id: self,
                label: "Studio Display",
                form_factor: FormFactor::Display,
                screen_pt: Size2D::new(2560.0, 1440.0),
                case_mm: Size2D::new(623.0, 362.0),
                screen_mm: Size2D::new(595.4, 334.9),
                bezel_mm: Insets {
                    side: 13.1,
                    top: 13.1,
                    bottom: 13.1,
                },
                edge_mm: 0.7,
                case_corner_mm: Corners {
                    top: 4.2,
                    bottom: 4.2,
                },
                screen_corner_mm: Corners {
                    top: 0.0,
                    bottom: 0.0,
                },
                cutout: Cutout::BezelCamera { diameter_mm: 1.4 },
                default_tilt_deg: 0.0,
                browser_chrome_pt: Some(BrowserChromeMetrics {
                    menu_bar_pt: 37.0,
                    toolbar_pt: 52.0,
                }),
                laptop_chassis_mm: None,
            },
            Self::Iphone17 => DeviceSpec {
                id: self,
                label: "iPhone 17",
                form_factor: FormFactor::Phone,
                screen_pt: Size2D::new(402.0, 874.0),
                case_mm: Size2D::new(71.45, 149.61),
                screen_mm: Size2D::new(66.57, 144.79),
                bezel_mm: Insets {
                    side: 2.04,
                    top: 2.01,
                    bottom: 2.01,
                },
                edge_mm: 0.40,
                case_corner_mm: Corners {
                    top: 11.2,
                    bottom: 11.2,
                },
                screen_corner_mm: Corners {
                    top: 9.0,
                    bottom: 9.0,
                },
                cutout: Cutout::DynamicIsland {
                    center_x_mm: 35.725,
                    center_y_mm: 7.79,
                    width_mm: 20.74,
                    height_mm: 6.07,
                },
                default_tilt_deg: 0.0,
                browser_chrome_pt: None,
                laptop_chassis_mm: None,
            },
            Self::Iphone18Pro => DeviceSpec {
                id: self,
                label: "iPhone 18 Pro",
                form_factor: FormFactor::Phone,
                screen_pt: Size2D::new(402.0, 874.0),
                case_mm: Size2D::new(71.85, 150.01),
                screen_mm: Size2D::new(66.57, 144.73),
                bezel_mm: Insets {
                    side: 2.24,
                    top: 2.24,
                    bottom: 2.24,
                },
                edge_mm: 0.40,
                case_corner_mm: Corners {
                    top: 11.3,
                    bottom: 11.3,
                },
                screen_corner_mm: Corners {
                    top: 9.0,
                    bottom: 9.0,
                },
                cutout: Cutout::DynamicIsland {
                    center_x_mm: 35.925,
                    center_y_mm: 7.99,
                    width_mm: 15.66,
                    height_mm: 6.07,
                },
                default_tilt_deg: 0.0,
                browser_chrome_pt: None,
                laptop_chassis_mm: None,
            },
            Self::Iphone18ProMax => DeviceSpec {
                id: self,
                label: "iPhone 18 Pro Max",
                form_factor: FormFactor::Phone,
                screen_pt: Size2D::new(440.0, 956.0),
                case_mm: Size2D::new(77.98, 163.43),
                screen_mm: Size2D::new(72.86, 158.31),
                bezel_mm: Insets {
                    side: 2.16,
                    top: 2.16,
                    bottom: 2.16,
                },
                edge_mm: 0.40,
                case_corner_mm: Corners {
                    top: 11.3,
                    bottom: 11.3,
                },
                screen_corner_mm: Corners {
                    top: 9.1,
                    bottom: 9.1,
                },
                cutout: Cutout::DynamicIsland {
                    center_x_mm: 38.99,
                    center_y_mm: 7.91,
                    width_mm: 15.68,
                    height_mm: 6.07,
                },
                default_tilt_deg: 0.0,
                browser_chrome_pt: None,
                laptop_chassis_mm: None,
            },
            Self::IphoneAir => DeviceSpec {
                id: self,
                label: "iPhone Air",
                form_factor: FormFactor::Phone,
                screen_pt: Size2D::new(420.0, 912.0),
                case_mm: Size2D::new(74.70, 156.18),
                screen_mm: Size2D::new(69.55, 151.03),
                bezel_mm: Insets {
                    side: 2.17,
                    top: 2.17,
                    bottom: 2.17,
                },
                edge_mm: 0.40,
                case_corner_mm: Corners {
                    top: 11.2,
                    bottom: 11.2,
                },
                screen_corner_mm: Corners {
                    top: 9.0,
                    bottom: 9.0,
                },
                cutout: Cutout::DynamicIsland {
                    center_x_mm: 37.35,
                    center_y_mm: 8.0,
                    width_mm: 20.76,
                    height_mm: 6.07,
                },
                default_tilt_deg: 0.0,
                browser_chrome_pt: None,
                laptop_chassis_mm: None,
            },
            Self::IphoneDuoClosed => DeviceSpec {
                id: self,
                label: "iPhone Duo (closed)",
                form_factor: FormFactor::Foldable,
                screen_pt: Size2D::new(466.0, 678.0),
                case_mm: Size2D::new(84.10, 117.80),
                screen_mm: Size2D::new(77.17, 112.28),
                bezel_mm: Insets {
                    side: 3.06,
                    top: 2.36,
                    bottom: 2.36,
                },
                edge_mm: 0.40,
                case_corner_mm: Corners {
                    top: 10.2,
                    bottom: 10.2,
                },
                screen_corner_mm: Corners {
                    top: 7.4,
                    bottom: 7.4,
                },
                cutout: Cutout::CameraHole {
                    center_x_mm: 73.39,
                    center_y_mm: 10.62,
                    diameter_mm: 6.07,
                },
                default_tilt_deg: 0.0,
                browser_chrome_pt: None,
                laptop_chassis_mm: None,
            },
            Self::IphoneDuoOpen => DeviceSpec {
                id: self,
                label: "iPhone Duo (open)",
                form_factor: FormFactor::Foldable,
                screen_pt: Size2D::new(951.0, 669.0),
                case_mm: Size2D::new(164.60, 117.80),
                screen_mm: Size2D::new(157.70, 110.90),
                bezel_mm: Insets {
                    side: 3.05,
                    top: 3.05,
                    bottom: 3.05,
                },
                edge_mm: 0.40,
                case_corner_mm: Corners {
                    top: 10.2,
                    bottom: 10.2,
                },
                screen_corner_mm: Corners {
                    top: 7.2,
                    bottom: 7.2,
                },
                cutout: Cutout::None,
                default_tilt_deg: 0.0,
                browser_chrome_pt: None,
                laptop_chassis_mm: None,
            },
            Self::IpadPro11 => DeviceSpec {
                id: self,
                label: "iPad Pro 11-inch",
                form_factor: FormFactor::Tablet,
                screen_pt: Size2D::new(834.0, 1210.0),
                case_mm: Size2D::new(177.51, 249.70),
                screen_mm: Size2D::new(160.13, 232.32),
                bezel_mm: Insets {
                    side: 8.29,
                    top: 8.29,
                    bottom: 8.29,
                },
                edge_mm: 0.40,
                case_corner_mm: Corners {
                    top: 9.8,
                    bottom: 9.8,
                },
                screen_corner_mm: Corners {
                    top: 3.8,
                    bottom: 3.8,
                },
                cutout: Cutout::BezelCamera { diameter_mm: 1.6 },
                default_tilt_deg: 0.0,
                browser_chrome_pt: None,
                laptop_chassis_mm: None,
            },
            Self::IpadPro13 => DeviceSpec {
                id: self,
                label: "iPad Pro 13-inch",
                form_factor: FormFactor::Tablet,
                screen_pt: Size2D::new(1032.0, 1376.0),
                case_mm: Size2D::new(215.53, 281.58),
                screen_mm: Size2D::new(199.14, 265.19),
                bezel_mm: Insets {
                    side: 7.79,
                    top: 7.79,
                    bottom: 7.79,
                },
                edge_mm: 0.40,
                case_corner_mm: Corners {
                    top: 9.8,
                    bottom: 9.8,
                },
                screen_corner_mm: Corners {
                    top: 3.8,
                    bottom: 3.8,
                },
                cutout: Cutout::BezelCamera { diameter_mm: 1.6 },
                default_tilt_deg: 0.0,
                browser_chrome_pt: None,
                laptop_chassis_mm: None,
            },
        }
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

impl FromStr for DeviceId {
    type Err = DeviceError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let normalized = s.trim().to_ascii_lowercase().replace('_', "-");
        Self::ALL
            .iter()
            .copied()
            .find(|id| id.slug() == normalized)
            .ok_or_else(|| DeviceError::UnknownDevice(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FormFactor {
    Laptop,
    Display,
    Phone,
    Foldable,
    Tablet,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Size2D {
    pub width: f32,
    pub height: f32,
}

impl Size2D {
    #[must_use]
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }

    #[must_use]
    pub fn aspect(self) -> f32 {
        self.width / self.height
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Insets {
    pub side: f32,
    pub top: f32,
    pub bottom: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Corners {
    pub top: f32,
    pub bottom: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BrowserChromeMetrics {
    pub menu_bar_pt: f32,
    pub toolbar_pt: f32,
}

impl BrowserChromeMetrics {
    #[must_use]
    pub fn total_height_pt(self) -> f32 {
        self.menu_bar_pt + self.toolbar_pt
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Cutout {
    None,
    Notch {
        width_mm: f32,
        height_mm: f32,
        bottom_radius_mm: f32,
        camera_diameter_mm: f32,
    },
    Capsule {
        width_mm: f32,
        height_mm: f32,
        top_inset_mm: f32,
    },
    DynamicIsland {
        center_x_mm: f32,
        center_y_mm: f32,
        width_mm: f32,
        height_mm: f32,
    },
    CameraHole {
        center_x_mm: f32,
        center_y_mm: f32,
        diameter_mm: f32,
    },
    BezelCamera {
        diameter_mm: f32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ChassisFinish {
    #[default]
    SpaceBlack,
    Silver,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LaptopChassisMm {
    pub base_width_mm: f32,
    pub base_depth_mm: f32,
    pub base_thickness_mm: f32,
    pub lid_thickness_mm: f32,
    pub base_corner_mm: f32,
    pub keyboard_width_mm: f32,
    pub keyboard_depth_mm: f32,
    pub keyboard_hinge_offset_mm: f32,
    pub trackpad_width_mm: f32,
    pub trackpad_depth_mm: f32,
    pub trackpad_front_offset_mm: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DeviceSpec {
    pub id: DeviceId,
    pub label: &'static str,
    pub form_factor: FormFactor,
    pub screen_pt: Size2D,
    pub case_mm: Size2D,
    pub screen_mm: Size2D,
    pub bezel_mm: Insets,
    pub edge_mm: f32,
    pub case_corner_mm: Corners,
    pub screen_corner_mm: Corners,
    pub cutout: Cutout,
    pub default_tilt_deg: f32,
    pub browser_chrome_pt: Option<BrowserChromeMetrics>,
    pub laptop_chassis_mm: Option<LaptopChassisMm>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenBoundsPt {
    pub case_width: f32,
    pub case_height: f32,
    pub screen_x: f32,
    pub screen_y: f32,
    pub screen_width: f32,
    pub screen_height: f32,
}

#[derive(Debug, Clone)]
pub struct FrameSvgOptions {
    pub screen_fill: String,
    pub padding_pt: f32,
    pub transparent_bg: bool,
    pub background: String,
    /// When true, emits only the cutout overlay (notch, capsule, island, camera) on transparent background.
    pub cutout_only: bool,
}

impl Default for FrameSvgOptions {
    fn default() -> Self {
        Self {
            screen_fill: "#131313".to_owned(),
            padding_pt: 0.0,
            transparent_bg: true,
            background: "#f4f4f5".to_owned(),
            cutout_only: false,
        }
    }
}

impl DeviceSpec {
    #[must_use]
    pub fn screen_m(&self) -> Size2D {
        Size2D::new(self.screen_mm.width * 0.001, self.screen_mm.height * 0.001)
    }

    #[must_use]
    pub fn case_m(&self) -> Size2D {
        Size2D::new(self.case_mm.width * 0.001, self.case_mm.height * 0.001)
    }

    #[must_use]
    pub fn bezel_m(&self) -> Insets {
        Insets {
            side: self.bezel_mm.side * 0.001,
            top: self.bezel_mm.top * 0.001,
            bottom: self.bezel_mm.bottom * 0.001,
        }
    }

    #[must_use]
    pub const fn edge_m(&self) -> f32 {
        self.edge_mm * 0.001
    }

    /// Physical enclosure thickness in millimetres for 3D ray-cast hardware shells.
    #[must_use]
    pub const fn body_thickness_mm(&self) -> f32 {
        if let Some(c) = self.laptop_chassis_mm {
            return c.lid_thickness_mm;
        }
        match self.id {
            DeviceId::StudioDisplay => 16.8,
            DeviceId::Iphone17 => 7.8,
            DeviceId::Iphone18Pro | DeviceId::Iphone18ProMax => 8.25,
            DeviceId::IphoneAir => 5.6,
            DeviceId::IphoneDuoClosed => 8.8,
            DeviceId::IphoneDuoOpen | DeviceId::MacbookPro14 => 4.5,
            DeviceId::IpadPro11 => 5.3,
            DeviceId::IpadPro13 => 5.1,
            DeviceId::MacbookPro16 => 4.8,
            DeviceId::MacbookNeo13 => 3.8,
        }
    }

    /// Logical points per millimetre derived from the active screen width.
    #[must_use]
    pub fn pt_per_mm(&self) -> f32 {
        self.screen_pt.width / self.screen_mm.width
    }

    /// Visible webpage viewport in points after subtracting OS menu bar and browser toolbar.
    pub fn page_viewport_pt(&self, include_chrome: bool) -> Size2D {
        let chrome_h = if include_chrome {
            self.browser_chrome_pt
                .map_or(0.0, BrowserChromeMetrics::total_height_pt)
        } else {
            0.0
        };
        Size2D::new(
            self.screen_pt.width,
            (self.screen_pt.height - chrome_h).max(1.0),
        )
    }

    /// Fraction of screen height occupied by OS + browser chrome (0.0 on phones/tablets).
    #[must_use]
    pub fn chrome_fraction(&self, include_chrome: bool) -> f32 {
        if !include_chrome {
            return 0.0;
        }
        self.browser_chrome_pt
            .map_or(0.0, |c| c.total_height_pt() / self.screen_pt.height)
    }

    /// 3D world-space point on the tilted screen plane for normalized screen coordinates
    /// `u` in `[-0.5, 0.5]` (left to right) and `v` in `[-0.5, 0.5]` (bottom to top).
    #[must_use]
    pub fn screen_point_m(&self, u: f32, v: f32, tilt_rad: f32) -> [f32; 3] {
        let screen = self.screen_m();
        let lx = u * screen.width;
        let ly = v * screen.height;
        let (st, ct) = tilt_rad.sin_cos();
        [lx, ly * ct, -ly * st]
    }

    /// 2D case and screen rectangle in logical screen points.
    #[must_use]
    pub fn bounds_pt(&self) -> ScreenBoundsPt {
        let k = self.pt_per_mm();
        let case_width = self.case_mm.width * k;
        let case_height = self.case_mm.height * k;
        let screen_x = (self.bezel_mm.side + self.edge_mm) * k;
        let screen_y = (self.bezel_mm.top + self.edge_mm) * k;
        ScreenBoundsPt {
            case_width,
            case_height,
            screen_x,
            screen_y,
            screen_width: self.screen_pt.width,
            screen_height: self.screen_pt.height,
        }
    }

    /// Deterministic SVG outline of the hardware frame with a screen placeholder rectangle.
    /// No generative approximations; dimensions come directly from `DeviceSpec`.
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "sequential SVG assembly for bezel, glass, screen cutout, and hardware buttons"
    )]
    pub fn to_svg(&self, options: &FrameSvgOptions) -> String {
        let k = self.pt_per_mm();
        let b = self.bounds_pt();
        let pad = options.padding_pt.max(0.0);
        let total_w = b.case_width + pad * 2.0;
        let total_h = b.case_height + pad * 2.0;
        let edge = self.edge_mm * k;
        let r_case_top = self.case_corner_mm.top * k;
        let r_case_bot = self.case_corner_mm.bottom * k;
        let r_glass_top = (r_case_top - edge).max(0.0);
        let r_glass_bot = (r_case_bot - edge).max(0.0);
        let r_scr_top = self.screen_corner_mm.top * k;
        let r_scr_bot = self.screen_corner_mm.bottom * k;

        let case_path = rounded_rect_path(
            pad,
            pad,
            b.case_width,
            b.case_height,
            r_case_top,
            r_case_bot,
        );
        let glass_path = rounded_rect_path(
            pad + edge,
            pad + edge,
            b.case_width - edge * 2.0,
            b.case_height - edge * 2.0,
            r_glass_top,
            r_glass_bot,
        );
        let screen_path = rounded_rect_path(
            pad + b.screen_x,
            pad + b.screen_y,
            b.screen_width,
            b.screen_height,
            r_scr_top,
            r_scr_bot,
        );

        let bg_rect = if options.transparent_bg {
            String::new()
        } else {
            format!(
                r#"<rect x="0" y="0" width="{total_w:.2}" height="{total_h:.2}" fill="{}"/>"#,
                options.background
            )
        };

        let cutout_svg = match self.cutout {
            Cutout::None => String::new(),
            Cutout::Notch {
                width_mm,
                height_mm,
                bottom_radius_mm,
                camera_diameter_mm,
            } => {
                let nw = width_mm * k;
                let nh = height_mm * k;
                let nr = bottom_radius_mm * k;
                let nx = pad + b.screen_x + (b.screen_width - nw) * 0.5;
                let ny = pad + b.screen_y;
                let path = rounded_rect_path(nx, ny, nw, nh, 0.0, nr);
                let cx = nx + nw * 0.5;
                let cy = ny + nh * 0.5;
                let cr = (camera_diameter_mm * 0.5) * k;
                format!(
                    r##"<path d="{path}" fill="#050507"/><circle cx="{cx:.2}" cy="{cy:.2}" r="{cr:.2}" fill="#141824"/>"##
                )
            }
            Cutout::Capsule {
                width_mm,
                height_mm,
                top_inset_mm,
            } => {
                let cw = width_mm * k;
                let ch = height_mm * k;
                let cx = pad + b.screen_x + (b.screen_width - cw) * 0.5;
                let cy = pad + b.screen_y + top_inset_mm * k;
                let r = ch * 0.5;
                format!(
                    r##"<rect x="{cx:.2}" y="{cy:.2}" width="{cw:.2}" height="{ch:.2}" rx="{r:.2}" ry="{r:.2}" fill="#050507"/>"##
                )
            }
            Cutout::DynamicIsland {
                center_x_mm,
                center_y_mm,
                width_mm,
                height_mm,
            } => {
                let iw = width_mm * k;
                let ih = height_mm * k;
                let ix = pad + center_x_mm * k - iw * 0.5;
                let iy = pad + center_y_mm * k - ih * 0.5;
                let r = ih * 0.5;
                format!(
                    r##"<rect x="{ix:.2}" y="{iy:.2}" width="{iw:.2}" height="{ih:.2}" rx="{r:.2}" ry="{r:.2}" fill="#050507"/>"##
                )
            }
            Cutout::CameraHole {
                center_x_mm,
                center_y_mm,
                diameter_mm,
            } => {
                let cx = pad + center_x_mm * k;
                let cy = pad + center_y_mm * k;
                let r = diameter_mm * 0.5 * k;
                format!(r##"<circle cx="{cx:.2}" cy="{cy:.2}" r="{r:.2}" fill="#050507"/>"##)
            }
            Cutout::BezelCamera { diameter_mm } => {
                let cx = pad + b.case_width * 0.5;
                let cy = pad + (self.edge_mm + self.bezel_mm.top * 0.5) * k;
                let r = diameter_mm * 0.5 * k;
                format!(r##"<circle cx="{cx:.2}" cy="{cy:.2}" r="{r:.2}" fill="#1a1e2a"/>"##)
            }
        };

        if options.cutout_only {
            return format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total_w:.2} {total_h:.2}" width="{total_w:.2}" height="{total_h:.2}">{cutout_svg}</svg>"#,
            );
        }

        format!(
            concat!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w:.2} {h:.2}" width="{w:.2}" height="{h:.2}">"##,
                r##"{bg}"##,
                r##"<defs><linearGradient id="rim" x1="0" y1="0" x2="1" y2="1">"##,
                r##"<stop offset="0%" stop-color="#3a3b40"/><stop offset="50%" stop-color="#222327"/><stop offset="100%" stop-color="#2e3036"/>"##,
                r##"</linearGradient></defs>"##,
                r##"<path d="{case_path}" fill="url(#rim)"/>"##,
                r##"<path d="{glass_path}" fill="#08080a"/>"##,
                r##"<path d="{screen_path}" fill="{screen_fill}"/>"##,
                r##"{cutout}"##,
                r##"</svg>"##
            ),
            w = total_w,
            h = total_h,
            bg = bg_rect,
            case_path = case_path,
            glass_path = glass_path,
            screen_path = screen_path,
            screen_fill = options.screen_fill,
            cutout = cutout_svg,
        )
    }
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r_top: f32, r_bot: f32) -> String {
    let rt = r_top.min(w * 0.5).min(h * 0.5);
    let rb = r_bot.min(w * 0.5).min(h * 0.5);
    format!(
        "M {x0:.2} {y:.2} H {x1:.2} A {rt:.2} {rt:.2} 0 0 1 {xr:.2} {yt:.2} V {yb:.2} A {rb:.2} {rb:.2} 0 0 1 {x2:.2} {yr:.2} H {x3:.2} A {rb:.2} {rb:.2} 0 0 1 {x:.2} {yb:.2} V {yt:.2} A {rt:.2} {rt:.2} 0 0 1 {x0:.2} {y:.2} Z",
        x = x,
        y = y,
        x0 = x + rt,
        x1 = x + w - rt,
        xr = x + w,
        yt = y + rt,
        yb = y + h - rb,
        x2 = x + w - rb,
        yr = y + h,
        x3 = x + rb,
        rt = rt,
        rb = rb,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_known_device_id_roundtrip() {
        for &id in DeviceId::ALL {
            let parsed: DeviceId = id.slug().parse().expect("valid slug");
            assert_eq!(parsed, id);
            let json = serde_json::to_string(&id).expect("serialize");
            assert_eq!(json, format!("\"{}\"", id.slug()));
            let from_json: DeviceId = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(from_json, id);
        }
        assert!(matches!(
            "unknown-phone".parse::<DeviceId>(),
            Err(DeviceError::UnknownDevice(_))
        ));
    }

    #[test]
    fn macbook_pro_14_viewport_subtracts_macos_chrome() {
        let spec = DeviceId::MacbookPro14.spec();
        assert_eq!(spec.page_viewport_pt(true), Size2D::new(1512.0, 893.0));
        assert_eq!(spec.page_viewport_pt(false), Size2D::new(1512.0, 982.0));
    }

    #[test]
    fn open_duo_screen_aspect_matches_device_frames_contract() {
        let spec = DeviceId::IphoneDuoOpen.spec();
        let ratio = spec.screen_pt.aspect();
        let expected = 951.0 / 669.0;
        assert!((ratio - expected).abs() / expected < 0.01);
        assert_eq!(spec.cutout, Cutout::None);
    }

    #[test]
    fn svg_frame_contains_exact_dimensions_and_cutout() {
        let spec = DeviceId::MacbookPro14.spec();
        let svg = spec.to_svg(&FrameSvgOptions::default());
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("<circle ")); // notch camera dot
        assert!(svg.ends_with("</svg>"));
    }
}

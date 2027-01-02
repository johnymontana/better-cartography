//! Distribution metadata has its own allowlisted wire type. Never serialize
//! the project's profile, scene, private receipt or editable layer bindings.
use super::*;
use std::collections::BTreeSet;

const WRITER: &str = "scene-artist-kit/1";
pub(crate) const ALLOWED: &[&str] = &[
    "manifest.json",
    "terrain.glb",
    "tint.png",
    "validity.png",
    "water.png",
    "routes.json",
    "height.tif",
    "normals.png",
    "occlusion.png",
    "camera.json",
    "annotations.json",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    crs: String,
    vertical_reference: String,
    origin_enh_m: [f64; 3],
    crop_m: [f64; 4],
    pixel_corner_transform: [f64; 6],
    control_pixel: [u32; 2],
    control_xyz_m: [f64; 3],
    control_enh_m: [f64; 3],
}

fn reference(datum: Option<&str>) -> &'static str {
    // Source-supplied vertical names and WKT can contain arbitrary private text.
    match datum {
        Some("NAVD88") => "NAVD88",
        Some("EGM96") => "EGM96",
        Some("EGM2008") => "EGM2008",
        Some("LN02") => "LN02",
        Some("LHN95") => "LHN95",
        _ => "Unverified",
    }
}

impl Registration {
    fn new(s: &SceneSurface, clip: Bbox, model: &GlbMetrics) -> Result<Self, SessionError> {
        let step = s.resolution_m;
        let (w, h) = (s.width as usize, s.height as usize);
        let i = (0..(h - 1) * w)
            .find(|&i| {
                i % w != w - 1
                    && [i, i + 1, i + w, i + w + 1]
                        .into_iter()
                        .all(|p| s.heights_m[p].is_some())
            })
            .ok_or_else(|| invalid("No complete terrain cell for registration."))?;
        let (col, row) = ((i % w) as u32, (i / w) as u32);
        let e = s.easting_m + f64::from(col) * step;
        let n = s.northing_m - f64::from(row) * step;
        let z = f64::from(s.heights_m[i].ok_or_else(|| invalid("Missing registration sample."))?);
        let [east, north, pivot] = model.origin_m;
        Ok(Self {
            crs: s.grid_crs.clone(),
            vertical_reference: reference(s.datum.as_deref()).into(),
            origin_enh_m: model.origin_m,
            crop_m: [clip.min_x, clip.min_y, clip.max_x, clip.max_y],
            pixel_corner_transform: [
                s.easting_m - step / 2.,
                step,
                0.,
                s.northing_m + step / 2.,
                0.,
                -step,
            ],
            control_pixel: [col, row],
            control_xyz_m: [e - east, (z - pivot) * model.height_factor, north - n],
            control_enh_m: [e, n, z],
        })
    }

    fn matches(&self, manifest: &KitManifest) -> bool {
        let [west, dx, rx, north, ry, dy] = self.pixel_corner_transform;
        let [e0, n0, h0] = self.origin_enh_m;
        let [e, n, h] = self.control_enh_m;
        let [x, y, z] = self.control_xyz_m;
        let [col, row] = self.control_pixel;
        let [left, bottom, right, top] = self.crop_m;
        let step = manifest.spacing_m;
        let close = |a: f64, b: f64| (a - b).abs() <= 0.01_f64.min(step * 0.01);
        let cols = f64::from(manifest.width);
        let rows = f64::from(manifest.height);
        matches!(carto_core::Crs::parse_auth_string(&self.crs),carto_core::Crs::Epsg{code} if code > 0 && self.crs==format!("EPSG:{code}"))
            && self.vertical_reference == reference(Some(&self.vertical_reference))
            && dx == step
            && dy == -step
            && rx == 0.
            && ry == 0.
            && col < manifest.width
            && row < manifest.height
            && close(e0, west + cols * step / 2.)
            && close(n0, north - rows * step / 2.)
            && close(e, west + (f64::from(col) + 0.5) * step)
            && close(n, north - (f64::from(row) + 0.5) * step)
            && close(e, e0 + x)
            && close(n, n0 - z)
            && close(h, h0 + y / manifest.height_factor)
            && left <= west + step / 2. + 0.001
            && right >= west + (cols - 0.5) * step - 0.001
            && top >= north - step / 2. - 0.001
            && bottom <= north - (rows - 0.5) * step + 0.001
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct KitManifest {
    writer: String,
    version: u32,
    options: KitOptions,
    width: u32,
    height: u32,
    spacing_m: f64,
    height_factor: f64,
    vertices: u32,
    triangles: u32,
    max_coordinate_error_m: f64,
    max_simplification_error_m: f64,
    texture_bytes: u64,
    decoded_bytes: u64,
    route_triangles: u32,
    routes: u32,
    water: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    geographic: Option<Registration>,
    conventions: Vec<String>,
    omissions: Vec<String>,
    attribution: Vec<String>,
    pub(crate) files: Vec<BuildArtifact>,
}

impl KitManifest {
    pub(super) fn new(
        grant: &KitGrant,
        s: &SceneSurface,
        settings: &ProfileSettings,
        model: GlbMetrics,
        parts: GlbComponents,
    ) -> Result<Self, SessionError> {
        let options = grant.options;
        let geographic = options
            .geographic
            .then(|| Registration::new(s, settings.clip, &model))
            .transpose()?;
        let mut result = Self {
            writer: WRITER.into(),
            version: 1,
            options,
            geographic,
            width: s.width,
            height: s.height,
            spacing_m: s.resolution_m,
            height_factor: model.height_factor,
            vertices: model.vertices,
            triangles: model.triangles,
            max_coordinate_error_m: model.max_coordinate_error_m,
            max_simplification_error_m: model.max_simplification_error_m,
            texture_bytes: parts.texture_bytes,
            decoded_bytes: parts.decoded_bytes(&model),
            route_triangles: parts.route_triangles,
            routes: parts.routes,
            water: parts.water,
            conventions: Vec::new(),
            omissions: Vec::new(),
            attribution: grant.credits.attribution.clone(),
            files: Vec::new(),
        };
        result.conventions = result.instructions();
        result.omissions = result.exclusions();
        Ok(result)
    }

    fn instructions(&self) -> Vec<String> {
        let mut v = vec![
            "Local glTF metres. +X east, +Y up, +Z south. Divide local Y by height_factor for true scale about the Y = 0 pivot.".into(),
            "Vertices and triangles count Land. Water reuses the Land mesh. Route triangles are additional. GLB decoded bytes include the meshes and decoded RGBA textures once.".into(),
            "North first. Zero-based column i, row j. UV = ((i + 0.5)/width, (j + 0.5)/height).".into(),
            "Sample centres in metres. X = (i - (width - 1)/2) × spacing_m, Z = (j - (height - 1)/2) × spacing_m.".into(),
            "Replace the Land base color with tint.png, unshaded sRGB with straight alpha. In validity.png, 255 marks a used sample and 0 marks a gap.".into(),
        ];
        if self.water {
            v.push("water.png contains linear coverage from 0 to 255 for Water, displayed 0.5 m above Land.".into());
        }
        if self.routes > 0 {
            v.push("routes.json uses local XYZ metres on Land. The ribbon meshes add a 1 m display offset.".into());
        }
        if self.options.normals {
            v.push("normals.png encodes object-space XYZ as linear RGB = (normal + 1) / 2. Alpha marks validity.".into());
        }
        if self.options.occlusion {
            v.push("occlusion.png estimates visibility from adjacent samples. Linear 255 is open. This local approximation excludes cast shadows.".into());
        }
        if self.options.camera {
            v.push("camera.json describes the saved orthographic camera in local XYZ at the model height factor.".into());
        }
        if self.options.annotations {
            v.push(
                "annotations.json contains generated route captions at local XYZ points on Land."
                    .into(),
            );
        }
        if self.options.geographic {
            v.push("E = origin_enh_m[0] + X, N = origin_enh_m[1] - Z, H = origin_enh_m[2] + Y / height_factor. The third origin component is the height pivot. Crop order is west, south, east, north. Control pixel order is column, row.".into());
        }
        if self.options.height {
            v.push("height.tif contains original, unscaled Float32 metres. NaN marks gaps. The GDAL transform starts at the northwest pixel corner.".into());
        }
        v
    }

    fn exclusions(&self) -> Vec<String> {
        let mut v = vec!["Source paths, names, identifiers, fields, authored annotations, fonts, photos and unselected features.".into()];
        if !self.options.geographic {
            v.push("Geographic registration and absolute height reference.".into());
        }
        let names = self.expected();
        v.extend(
            ALLOWED
                .iter()
                .filter(|n| !names.contains(**n))
                .map(|n| (*n).into()),
        );
        v
    }

    pub(crate) fn expected(&self) -> BTreeSet<&'static str> {
        let mut set = BTreeSet::from(["manifest.json", "terrain.glb", "tint.png", "validity.png"]);
        for (enabled, name) in [
            (self.water, "water.png"),
            (self.routes > 0, "routes.json"),
            (self.options.height, "height.tif"),
            (self.options.normals, "normals.png"),
            (self.options.occlusion, "occlusion.png"),
            (self.options.camera, "camera.json"),
            (self.options.annotations, "annotations.json"),
        ] {
            if enabled {
                set.insert(name);
            }
        }
        set
    }

    pub(crate) fn validate(&self) -> Result<(), SessionError> {
        self.options.validate(self.routes > 0)?;
        let n = u64::from(self.width) * u64::from(self.height);
        // Land uses 32-byte vertices. Each route triangle has three distinct
        // 24-byte vertices. Every index triplet takes another 12 bytes.
        let mesh_bytes = 32 * u64::from(self.vertices)
            + 12 * u64::from(self.triangles)
            + (3 * 24 + 12) * u64::from(self.route_triangles);
        if self.writer != WRITER
            || self.version != 1
            || self.width < 2
            || self.height < 2
            || geometry::scratch_bytes(n).is_err()
            || self.spacing_m <= 0.
            || !(0.5..=4.).contains(&self.height_factor)
            || self.vertices < 4
            || u64::from(self.vertices) > n
            || self.triangles < 2
            || !self.triangles.is_multiple_of(2)
            || self.triangles > 2 * (self.width - 1) * (self.height - 1)
            || !(0.0..=0.01).contains(&self.max_coordinate_error_m)
            || self.max_simplification_error_m != 0.
            || self.texture_bytes != n * 4 * (1 + u64::from(self.water))
            || self.decoded_bytes != mesh_bytes + self.texture_bytes
            || self.route_triangles < self.routes
            || (self.routes == 0 && self.route_triangles != 0)
            || self.routes as usize > carto_core::scene_feature::MAX_FEATURES
            || self.options.geographic != self.geographic.is_some()
            || self
                .geographic
                .as_ref()
                .is_some_and(|geo| !geo.matches(self))
            || self.conventions != self.instructions()
            || self.omissions != self.exclusions()
            || self.attribution.is_empty()
            || self
                .attribution
                .iter()
                .any(|c| !crate::scene_transfer::public_credit(c))
        {
            return Err(invalid(
                "Inconsistent registration or delivery settings in manifest.json.",
            ));
        }
        let mut names = self.expected();
        names.remove("manifest.json");
        for file in &self.files {
            if !names.remove(file.name.as_str())
                || file.bytes == 0
                || (file.name == "terrain.glb" && file.bytes <= mesh_bytes)
                || file.sha256.len() != 64
                || !file.sha256.bytes().all(|c| c.is_ascii_hexdigit())
            {
                return Err(invalid(format!(
                    "Unexpected or invalid entry for {} in manifest.json.",
                    file.name
                )));
            }
        }
        if let Some(missing) = names.first() {
            return Err(invalid(format!("Missing {missing} in manifest.json.")));
        }
        Ok(())
    }

    pub(crate) fn report(mut self, manifest: BuildArtifact, total: u64) -> KitReport {
        let manifest_sha256 = manifest.sha256.clone();
        self.files.push(manifest);
        KitReport {
            options: self.options,
            width: self.width,
            height: self.height,
            spacing_m: self.spacing_m,
            height_factor: self.height_factor,
            vertices: self.vertices,
            triangles: self.triangles,
            routes: self.routes,
            water: self.water,
            artifact_bytes: total,
            files: self.files,
            omissions: self.omissions,
            manifest_sha256,
        }
    }
}

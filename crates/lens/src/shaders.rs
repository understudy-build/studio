pub const MIPMAP_WGSL: &str = r#"
struct VsOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  var positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>( 3.0, -1.0),
    vec2<f32>(-1.0,  3.0),
  );
  let p = positions[vid];
  var out: VsOut;
  out.pos = vec4<f32>(p, 0.0, 1.0);
  out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  return out;
}

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  return textureSample(src_tex, src_samp, in.uv);
}
"#;

pub const SCENE_WGSL: &str = r#"
struct VsOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  var positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>( 3.0, -1.0),
    vec2<f32>(-1.0,  3.0),
  );
  let p = positions[vid];
  var out: VsOut;
  out.pos = vec4<f32>(p, 0.0, 1.0);
  out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  return out;
}

struct SceneUniforms {
  cam_pos: vec4<f32>,        // xyz = pos, w = tan_half_vfov
  cam_right: vec4<f32>,      // xyz = right, w = res_x
  cam_up: vec4<f32>,         // xyz = up, w = res_y
  cam_fwd: vec4<f32>,        // xyz = forward, w = lid_tilt_rad
  screen_dims: vec4<f32>,    // x = screen_w_m, y = screen_h_m, z = lid_w_m, w = lid_h_m
  bezel_dims: vec4<f32>,     // x = bezel_top_m, y = bezel_bot_m, z = edge_m, w = chrome_frac
  corners: vec4<f32>,        // x = scr_r_top_m, y = scr_r_bot_m, z = lid_r_top_m, w = lid_r_bot_m
  page_params: vec4<f32>,    // x = scroll_pt, y = page_view_h_pt, z = page_total_h_pt, w = screen_bright
  env_params: vec4<f32>,     // x = hdri_rot, y = hdri_exposure, z = glare, w = finish_mode (0=space_black, 1=silver)
  chassis_dims: vec4<f32>,   // x = base_w_m, y = base_d_m, z = base_thick_m, w = lid_thick_m (0 = no laptop base)
  chassis_extra: vec4<f32>,  // x = base_corner_m, y = kb_w_m, z = kb_d_m, w = kb_hinge_off_m
  trackpad_dims: vec4<f32>,  // x = tp_w_m, y = tp_d_m, z = tp_front_off_m, w = desk_enabled (1.0 or 0.0)
};

@group(0) @binding(0) var<uniform> u: SceneUniforms;
@group(0) @binding(1) var page_tex: texture_2d<f32>;
@group(0) @binding(2) var chrome_tex: texture_2d<f32>;
@group(0) @binding(3) var hdri_tex: texture_2d<f32>;
@group(0) @binding(4) var desk_tex: texture_2d<f32>;
@group(0) @binding(5) var aniso_samp: sampler;
@group(0) @binding(6) var hdri_samp: sampler;
@group(0) @binding(7) var desk_samp: sampler;

struct SceneOut {
  @location(0) color: vec4<f32>,
  @location(1) depth: f32,
};

const PI: f32 = 3.14159265359;

fn sample_hdri_raw(dir: vec3<f32>, lod: f32) -> vec3<f32> {
  let ca = cos(u.env_params.x);
  let sa = sin(u.env_params.x);
  let d = vec3<f32>(ca * dir.x - sa * dir.z, dir.y, sa * dir.x + ca * dir.z);
  let hu = atan2(d.z, d.x) / (2.0 * PI) + 0.5;
  let hv = acos(clamp(d.y, -1.0, 1.0)) / PI;
  return textureSampleLevel(hdri_tex, hdri_samp, vec2<f32>(hu, hv), lod).rgb * u.env_params.y;
}

fn sample_hdri(dir: vec3<f32>, lod: f32) -> vec3<f32> {
  let c = sample_hdri_raw(dir, lod);
  return c / (vec3<f32>(1.0) + c * 0.65);
}

fn sd_round_rect(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
  let rr = select(r.zw, r.xy, p.x > 0.0);
  let rad = select(rr.y, rr.x, p.y > 0.0);
  let q = abs(p) - b + vec2<f32>(rad);
  return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - rad;
}

fn sd_round_rect_sym(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
  let q = abs(p) - b + vec2<f32>(r);
  return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - r;
}

// Extruded rounded rectangle along axis `d_axis` with smooth bevel `bevel`
fn sd_extruded(d2: f32, half_h: f32, axis_pos: f32, bevel: f32) -> f32 {
  let w = vec2<f32>(d2 + bevel, abs(axis_pos) - (half_h - bevel));
  return min(max(w.x, w.y), 0.0) + length(max(w, vec2<f32>(0.0))) - bevel;
}

fn ray_aabb(ro: vec3<f32>, rd: vec3<f32>, bmin: vec3<f32>, bmax: vec3<f32>) -> vec2<f32> {
  let inv = vec3<f32>(1.0) / select(rd, vec3<f32>(1e-6), abs(rd) < vec3<f32>(1e-6));
  let t0 = (bmin - ro) * inv;
  let t1 = (bmax - ro) * inv;
  let tmin = max(max(min(t0.x, t1.x), min(t0.y, t1.y)), min(t0.z, t1.z));
  let tmax = min(min(max(t0.x, t1.x), max(t0.y, t1.y)), max(t0.z, t1.z));
  return vec2<f32>(max(tmin, 0.0), tmax);
}

// Laptop chassis geometry parameters derived in world space
struct ChassisGeo {
  hinge_y: f32,
  hinge_z: f32,
  y_top: f32,
  y_desk: f32,
  z_back: f32,
  z_front: f32,
  z_center: f32,
  y_center: f32,
};

fn compute_chassis_geo() -> ChassisGeo {
  let tilt = u.cam_fwd.w;
  let ct = cos(tilt);
  let st = sin(tilt);
  let ly_hinge = -(u.screen_dims.y * 0.5 + u.bezel_dims.y + u.bezel_dims.z);
  let hinge_y = ly_hinge * ct;
  let hinge_z = -ly_hinge * st;
  let base_d = u.chassis_dims.y;
  let base_t = u.chassis_dims.z;
  let lid_t = u.chassis_dims.w;
  let y_top = hinge_y - 0.0005;
  // Base sits 1.8mm above desk on low-profile feet for the signature floating shadow seam
  let y_desk = y_top - base_t - 0.0018;
  let z_back = hinge_z - lid_t * 0.85;
  let z_front = z_back + base_d;
  return ChassisGeo(
    hinge_y,
    hinge_z,
    y_top,
    y_desk,
    z_back,
    z_front,
    (z_back + z_front) * 0.5,
    y_top - base_t * 0.5,
  );
}

// Evaluate modern MacBook Pro 14/16-inch ANSI keyboard layout inside keyboard coordinates:
// kx in [0, kb_w], kz in [0, kb_d]. Returns vec4(d_key, local_x, local_z, flags):
// flags: 0 = regular key, 1 = Touch ID key (top-right circular ring)
fn eval_keyboard_key(kx: f32, kz: f32, kb_w: f32, kb_d: f32) -> vec4<f32> {
  // Modern Apple Silicon MacBook Pro uses 6 FULL-HEIGHT rows!
  let row_h = kb_d / 6.0;
  let row_idx = clamp(i32(floor(kz / row_h)), 0, 5);
  let row_local_z = kz - f32(row_idx) * row_h;

  // Total horizontal key units per row = 14.5u across kb_w (~18.2mm/u)
  let unit = kb_w / 14.5;
  let xu = kx / unit;

  var k_start_u: f32 = 0.0;
  var k_end_u: f32 = 1.0;
  var z0: f32 = 0.0;
  var z1: f32 = row_h;
  var flag: f32 = 0.0;

  if (row_idx == 0) {
    // Full-height function row: Esc (1.5u), F1..F12 (12 x 1.0u), Touch ID (1.0u)
    if (xu < 1.5) {
      k_start_u = 0.0; k_end_u = 1.5;
    } else if (xu >= 13.5) {
      k_start_u = 13.5; k_end_u = 14.5; flag = 1.0;
    } else {
      let idx = floor(xu - 1.5);
      k_start_u = 1.5 + idx; k_end_u = k_start_u + 1.0;
    }
  } else if (row_idx == 1) {
    // Number row: 13 x 1.0u + Delete (1.5u)
    if (xu >= 13.0) {
      k_start_u = 13.0; k_end_u = 14.5;
    } else {
      let idx = floor(xu);
      k_start_u = idx; k_end_u = idx + 1.0;
    }
  } else if (row_idx == 2) {
    // QWERTY row: Tab (1.5u) + 13 x 1.0u
    if (xu < 1.5) {
      k_start_u = 0.0; k_end_u = 1.5;
    } else {
      let idx = floor(xu - 1.5);
      k_start_u = 1.5 + idx; k_end_u = k_start_u + 1.0;
    }
  } else if (row_idx == 3) {
    // ASDF row: Caps (1.75u) + 11 x 1.0u + Return (1.75u)
    if (xu < 1.75) {
      k_start_u = 0.0; k_end_u = 1.75;
    } else if (xu >= 12.75) {
      k_start_u = 12.75; k_end_u = 14.5;
    } else {
      let idx = floor(xu - 1.75);
      k_start_u = 1.75 + idx; k_end_u = k_start_u + 1.0;
    }
  } else if (row_idx == 4) {
    // ZXCV row: Shift (2.25u) + 10 x 1.0u + Shift (2.25u)
    if (xu < 2.25) {
      k_start_u = 0.0; k_end_u = 2.25;
    } else if (xu >= 12.25) {
      k_start_u = 12.25; k_end_u = 14.5;
    } else {
      let idx = floor(xu - 2.25);
      k_start_u = 2.25 + idx; k_end_u = k_start_u + 1.0;
    }
  } else {
    // Bottom modifier row: fn(1) ctrl(1) opt(1) cmd(1.25) space(5.0) cmd(1.25) opt(1) + inverted-T arrows(3)
    if (xu < 3.0) {
      let idx = floor(xu);
      k_start_u = idx; k_end_u = idx + 1.0;
    } else if (xu < 4.25) {
      k_start_u = 3.0; k_end_u = 4.25;
    } else if (xu < 9.25) {
      k_start_u = 4.25; k_end_u = 9.25;
    } else if (xu < 10.5) {
      k_start_u = 9.25; k_end_u = 10.5;
    } else if (xu < 11.5) {
      k_start_u = 10.5; k_end_u = 11.5;
    } else if (xu < 12.5) {
      // Left arrow (half-height, bottom half)
      k_start_u = 11.5; k_end_u = 12.5;
      z0 = row_h * 0.5; z1 = row_h;
    } else if (xu < 13.5) {
      // Up / Down split half-height arrows
      k_start_u = 12.5; k_end_u = 13.5;
      if (row_local_z < row_h * 0.5) {
        z0 = 0.0; z1 = row_h * 0.5;
      } else {
        z0 = row_h * 0.5; z1 = row_h;
      }
    } else {
      // Right arrow (half-height, bottom half)
      k_start_u = 13.5; k_end_u = 14.5;
      z0 = row_h * 0.5; z1 = row_h;
    }
  }

  let key_x0 = k_start_u * unit;
  let key_w = (k_end_u - k_start_u) * unit;
  let key_h = z1 - z0;
  let gap = 0.0017;
  let local_x = kx - key_x0 - key_w * 0.5;
  let local_z = row_local_z - (z0 + key_h * 0.5);
  let d_key = sd_round_rect_sym(
    vec2<f32>(local_x, local_z),
    vec2<f32>(max(key_w * 0.5 - gap * 0.5, 0.0015), max(key_h * 0.5 - gap * 0.5, 0.0015)),
    0.0014,
  );
  return vec4<f32>(d_key, local_x, local_z, flag);
}

// Signed distance to the modern unibody MacBook Pro 3D chassis:
// Sculpted flat-wall + tapered-underbelly base, CNC thumb notch, recessed black keyboard tray
// with physically raised keycaps, side I/O port cutouts, 4 low-profile feet, dark clutch hinge, and thin lid slab.
// Returns vec2(dist, material_id):
//   1.0 = lid aluminium, 2.0 = base aluminium, 3.0 = dark clutch hinge, 4.0 = black keycap / tray, 5.0 = dark port cavity
fn map_chassis(p: vec3<f32>, g: ChassisGeo) -> vec2<f32> {
  let tilt = u.cam_fwd.w;
  let ct = cos(tilt);
  let st = sin(tilt);
  let sx = vec3<f32>(1.0, 0.0, 0.0);
  let sy = vec3<f32>(0.0, ct, -st);
  let sn = vec3<f32>(0.0, st, ct);

  let lx = dot(p, sx);
  let ly = dot(p, sy);
  let lz = dot(p, sn);

  let lid_offset = vec2<f32>(0.0, (u.bezel_dims.x - u.bezel_dims.y) * 0.5);
  let lid_d2 = sd_round_rect(
    vec2<f32>(lx, ly) - lid_offset,
    vec2<f32>(u.screen_dims.z * 0.5, u.screen_dims.w * 0.5),
    vec4<f32>(u.corners.z, u.corners.w, u.corners.z, u.corners.w),
  );
  let lid_t = max(u.chassis_dims.w, 0.0044);
  // Crisp thin lid slab with tight 0.55mm bevel rim
  let d_lid = sd_extruded(lid_d2, lid_t * 0.5, lz + lid_t * 0.5 + 0.00015, 0.00055);

  var res = vec2<f32>(d_lid, 1.0);

  if (u.chassis_dims.z > 0.001) {
    let base_w = u.chassis_dims.x;
    let base_d = u.chassis_dims.y;
    let base_t = u.chassis_dims.z;
    let base_r = u.chassis_extra.x;

    // Signature modern MacBook Pro side profile:
    // Crisp flat vertical upper wall (top 55%) + smooth inward-curved underbelly on lower 45%
    let y_norm = clamp((g.y_top - p.y) / base_t, 0.0, 1.0);
    let belly_curve = max(y_norm - 0.52, 0.0) / 0.48;
    let under_inset = belly_curve * belly_curve * 0.0075;

    let base_d2 = sd_round_rect_sym(
      vec2<f32>(p.x, p.z - g.z_center),
      vec2<f32>(base_w * 0.5 - under_inset, base_d * 0.5 - under_inset),
      max(base_r - under_inset * 0.6, 0.004),
    );
    var d_base = sd_extruded(base_d2, base_t * 0.5, p.y - g.y_center, 0.00075);

    // Precision CNC front thumb notch (88mm wide, 2.5mm deep curved pill lip)
    let scoop_p = vec3<f32>(p.x, p.y - (g.y_top + 0.0004), p.z - (g.z_front + 0.0008));
    let scoop_d2 = sd_round_rect_sym(scoop_p.xz, vec2<f32>(0.044, 0.0042), 0.0038);
    let d_scoop = sd_extruded(scoop_d2, 0.0025, scoop_p.y, 0.0009);
    d_base = max(d_base, -d_scoop);

    // Recessed keyboard well (1.2mm deep anodized black tray)
    let kb_w = u.chassis_extra.y;
    let kb_d = u.chassis_extra.z;
    let kb_z0 = g.z_back + u.chassis_extra.w;
    let kb_zc = kb_z0 + kb_d * 0.5;
    let well_d2 = sd_round_rect_sym(
      vec2<f32>(p.x, p.z - kb_zc),
      vec2<f32>(kb_w * 0.5 + 0.0030, kb_d * 0.5 + 0.0030),
      0.0055,
    );
    let d_well_cut = sd_extruded(well_d2, 0.0012, p.y - g.y_top, 0.0004);
    d_base = max(d_base, -d_well_cut);

    // Side I/O port cutouts on the flat vertical walls (HDMI, USB-C, SDXC on right; MagSafe, 2x USB-C, jack on left)
    var hit_port = false;
    let port_y = g.y_top - base_t * 0.42;
    if (abs(p.y - port_y) < 0.0045 && abs(abs(p.x) - base_w * 0.5) < 0.0045) {
      var d_port: f32 = 1.0;
      if (p.x > 0.0) {
        // Right side: HDMI (z_back+32mm), USB-C (z_back+54mm), SDXC slot (z_back+78mm)
        let d_hdmi = sd_extruded(sd_round_rect_sym(vec2<f32>(p.z - (g.z_back + 0.032), p.y - port_y), vec2<f32>(0.0072, 0.0022), 0.0006), 0.003, p.x - base_w * 0.5, 0.0002);
        let d_usbc = sd_extruded(sd_round_rect_sym(vec2<f32>(p.z - (g.z_back + 0.054), p.y - port_y), vec2<f32>(0.0044, 0.0014), 0.0012), 0.003, p.x - base_w * 0.5, 0.0002);
        let d_sd = sd_extruded(sd_round_rect_sym(vec2<f32>(p.z - (g.z_back + 0.080), p.y - port_y), vec2<f32>(0.0125, 0.0013), 0.0006), 0.003, p.x - base_w * 0.5, 0.0002);
        d_port = min(d_hdmi, min(d_usbc, d_sd));
      } else {
        // Left side: MagSafe 3 (z_back+28mm), 2x USB-C (z_back+48mm, 64mm), 3.5mm jack (z_back+82mm)
        let d_mag = sd_extruded(sd_round_rect_sym(vec2<f32>(p.z - (g.z_back + 0.028), p.y - port_y), vec2<f32>(0.0075, 0.0018), 0.0015), 0.003, p.x + base_w * 0.5, 0.0002);
        let d_u1 = sd_extruded(sd_round_rect_sym(vec2<f32>(p.z - (g.z_back + 0.048), p.y - port_y), vec2<f32>(0.0044, 0.0014), 0.0012), 0.003, p.x + base_w * 0.5, 0.0002);
        let d_u2 = sd_extruded(sd_round_rect_sym(vec2<f32>(p.z - (g.z_back + 0.064), p.y - port_y), vec2<f32>(0.0044, 0.0014), 0.0012), 0.003, p.x + base_w * 0.5, 0.0002);
        let d_jack = sd_extruded(length(vec2<f32>(p.z - (g.z_back + 0.082), p.y - port_y)) - 0.0018, 0.003, p.x + base_w * 0.5, 0.0002);
        d_port = min(min(d_mag, d_u1), min(d_u2, d_jack));
      }
      if (-d_port > d_base - 0.0003) {
        hit_port = true;
      }
      d_base = max(d_base, -d_port);
    }

    if (d_base < res.x) {
      res = vec2<f32>(d_base, select(2.0, 5.0, hit_port));
    }

    // 4 low-profile circular rubber feet underneath the tapered base
    let foot_x = abs(p.x) - (base_w * 0.5 - 0.028);
    let foot_z = abs(p.z - g.z_center) - (base_d * 0.5 - 0.026);
    let d_feet = sd_extruded(length(vec2<f32>(foot_x, foot_z)) - 0.009, 0.0012, p.y - (g.y_desk + 0.0010), 0.0004);
    if (d_feet < res.x) {
      res = vec2<f32>(d_feet, 3.0);
    }

    // Physically raised 3D keycaps inside the recessed black keyboard well
    if (well_d2 < 0.002 && p.y > g.y_top - 0.0025 && p.y < g.y_top + 0.0025) {
      let kx = p.x + kb_w * 0.5;
      let kz = p.z - kb_z0;
      if (kx > 0.0 && kx < kb_w && kz > 0.0 && kz < kb_d) {
        let key_info = eval_keyboard_key(kx, kz, kb_w, kb_d);
        // Keycap rises 0.9mm from well floor up to deck height (y_top - 0.0001)
        let d_cap = sd_extruded(key_info.x, 0.00055, p.y - (g.y_top - 0.00055), 0.00028);
        if (d_cap < res.x) {
          res = vec2<f32>(d_cap, 4.0);
        }
      }
    }

    // Dark recessed clutch hinge barrel spanning rear between lid and base
    let hp = vec3<f32>(p.x, p.y - (g.y_top + 0.0014), p.z - (g.hinge_z - 0.0008));
    let h_d2 = sd_round_rect_sym(hp.xy, vec2<f32>(base_w * 0.44, 0.0032), 0.0014);
    let d_hinge = sd_extruded(h_d2, 0.0046, hp.z, 0.0009);
    if (d_hinge < res.x) {
      res = vec2<f32>(d_hinge, 3.0);
    }
  }

  return res;
}

fn calc_chassis_normal(p: vec3<f32>, g: ChassisGeo) -> vec3<f32> {
  let e = 0.00022;
  let nx = map_chassis(p + vec3<f32>(e, 0.0, 0.0), g).x - map_chassis(p - vec3<f32>(e, 0.0, 0.0), g).x;
  let ny = map_chassis(p + vec3<f32>(0.0, e, 0.0), g).x - map_chassis(p - vec3<f32>(0.0, e, 0.0), g).x;
  let nz = map_chassis(p + vec3<f32>(0.0, 0.0, e), g).x - map_chassis(p - vec3<f32>(0.0, 0.0, e), g).x;
  return normalize(vec3<f32>(nx, ny, nz));
}

// Shade modern MacBook Pro unibody base: anodized aluminium deck, micro-perforated side speaker grilles,
// all-black recessed keyboard well (both Silver & Space Black), raised matte keys with subtle Touch ID ring,
// and Force Touch glass trackpad with CNC hairline.
fn shade_base_surface(p: vec3<f32>, n: vec3<f32>, rd: vec3<f32>, mat_id: f32, g: ChassisGeo) -> vec3<f32> {
  let is_silver = u.env_params.w > 0.5;
  var base_albedo = select(vec3<f32>(0.058, 0.060, 0.066), vec3<f32>(0.58, 0.59, 0.61), is_silver);
  var roughness: f32 = 0.25;
  var metallic: f32 = 0.88;
  var emissive = vec3<f32>(0.0);
  var surf_n = n;

  let kb_w = u.chassis_extra.y;
  let kb_d = u.chassis_extra.z;
  let kb_z0 = g.z_back + u.chassis_extra.w;
  let kb_zc = kb_z0 + kb_d * 0.5;

  // Raised 3D keycap material (mat_id == 4.0)
  if (mat_id > 3.5 && mat_id < 4.5) {
    let kx = p.x + kb_w * 0.5;
    let kz = p.z - kb_z0;
    let key_info = eval_keyboard_key(kx, kz, kb_w, kb_d);
    let edge = smoothstep(-0.0014, 0.0, key_info.x);
    base_albedo = mix(vec3<f32>(0.012, 0.012, 0.015), vec3<f32>(0.022, 0.024, 0.028), edge);
    roughness = 0.62;
    metallic = 0.04;

    // Touch ID key (top-right): glossy anodized circular ring
    if (key_info.w > 0.5 && n.y > 0.7) {
      let r = length(key_info.yz);
      let ring = 1.0 - smoothstep(0.0002, 0.00075, abs(r - 0.0052));
      base_albedo = mix(base_albedo, vec3<f32>(0.09, 0.095, 0.11), ring * 0.7);
      roughness = mix(roughness, 0.16, ring);
      metallic = mix(metallic, 0.75, ring);
    }
  } else if (n.y > 0.75 && p.y > g.y_top - 0.0025) {
    let d_well = sd_round_rect_sym(
      vec2<f32>(p.x, p.z - kb_zc),
      vec2<f32>(kb_w * 0.5 + 0.0030, kb_d * 0.5 + 0.0030),
      0.0055,
    );

    if (d_well < 0.0004) {
      // Modern MacBook Pro uses a matte JET-BLACK anodized keyboard well on BOTH Silver and Space Black!
      base_albedo = vec3<f32>(0.007, 0.007, 0.009);
      roughness = 0.52;
      metallic = 0.22;
      // Subtle warm-white keyboard backlight bleeding softly into the key gaps
      let kx = p.x + kb_w * 0.5;
      let kz = p.z - kb_z0;
      if (kx > 0.0 && kx < kb_w && kz > 0.0 && kz < kb_d) {
        let key_info = eval_keyboard_key(kx, kz, kb_w, kb_d);
        let gap_glow = smoothstep(0.0012, 0.0, abs(key_info.x));
        emissive = vec3<f32>(0.032, 0.033, 0.036) * gap_glow;
      }
    } else {
      // Signature MacBook Pro micro-perforated acoustic speaker grilles flanking left and right of keyboard!
      let spk_x_center = kb_w * 0.5 + 0.0135;
      let d_spk = sd_round_rect_sym(
        vec2<f32>(abs(p.x) - spk_x_center, p.z - kb_zc),
        vec2<f32>(0.0078, kb_d * 0.49),
        0.0022,
      );
      if (d_spk < 0.0) {
        // Staggered hexagonal micro-dot acoustic perforation grid (1.1mm pitch)
        let pitch = 0.00125;
        let gy = p.z / pitch;
        let row_parity = floor(gy) - 2.0 * floor(floor(gy) * 0.5);
        let gx = p.x / pitch + row_parity * 0.5;
        let cell = fract(vec2<f32>(gx, gy)) - vec2<f32>(0.5);
        let dot_hole = 1.0 - smoothstep(0.18, 0.29, length(cell));
        let grille_fade = smoothstep(0.0, -0.0012, d_spk);
        base_albedo = mix(base_albedo, vec3<f32>(0.006, 0.006, 0.008), dot_hole * grille_fade * 0.92);
        roughness = mix(roughness, 0.65, dot_hole * grille_fade);
      }

      // Force Touch glass trackpad: 135x82mm centered, 10mm from front edge
      let tp_w = u.trackpad_dims.x;
      let tp_d = u.trackpad_dims.y;
      let tp_zc = g.z_front - u.trackpad_dims.z - tp_d * 0.5;
      let d_tp = sd_round_rect_sym(
        vec2<f32>(p.x, p.z - tp_zc),
        vec2<f32>(tp_w * 0.5, tp_d * 0.5),
        0.0045,
      );
      let hairline = 1.0 - smoothstep(0.0, 0.00055, abs(d_tp));
      if (d_tp < 0.0) {
        roughness = 0.20;
        base_albedo = base_albedo * 0.97;
      }
      base_albedo = mix(base_albedo, vec3<f32>(0.005, 0.005, 0.007), hairline * 0.85);
    }

    // Subtle lid ambient occlusion near rear hinge
    let hinge_ao = smoothstep(0.0, 0.042, p.z - g.z_back);
    base_albedo = base_albedo * mix(0.68, 1.0, hinge_ao);
  }

  let v_dir = -rd;
  let r_dir = reflect(-v_dir, surf_n);
  let ndotv = clamp(dot(surf_n, v_dir), 0.0, 1.0);
  let f0 = mix(vec3<f32>(0.04), base_albedo, metallic);
  let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - ndotv, 5.0);

  let diff_env = sample_hdri(surf_n, 7.5);
  let spec_lod = mix(1.6, 6.2, roughness);
  let spec_env = sample_hdri(r_dir, spec_lod);

  let diffuse = base_albedo * (1.0 - metallic) * diff_env * 0.85;
  let specular = spec_env * fresnel * mix(1.0, 0.25, roughness);
  return diffuse + specular + emissive;
}

fn shade_desk(p: vec3<f32>, rd: vec3<f32>, g: ChassisGeo) -> vec3<f32> {
  // Tile real scanned wood/stone desk texture cleanly in world metres
  let uv = vec2<f32>(p.x * 1.45 + 0.5, p.z * 1.45 + 0.5);
  let srgb = textureSample(desk_tex, desk_samp, uv).rgb;
  let albedo = pow(max(srgb, vec3<f32>(0.0)), vec3<f32>(2.2));

  let n = vec3<f32>(0.0, 1.0, 0.0);
  let v_dir = -rd;
  let r_dir = reflect(-v_dir, n);
  let ndotv = clamp(dot(n, v_dir), 0.0, 1.0);
  let fresnel = 0.03 + 0.25 * pow(1.0 - ndotv, 5.0);

  let diff_env = sample_hdri(n, 7.8);
  let spec_env = sample_hdri(r_dir, 4.8);

  // Soft analytical contact shadow & ambient occlusion under the laptop base footprint
  var shadow: f32 = 1.0;
  if (u.chassis_dims.z > 0.001) {
    let base_w = u.chassis_dims.x;
    let base_d = u.chassis_dims.y;
    let base_r = u.chassis_extra.x;
    let d_foot = sd_round_rect_sym(
      vec2<f32>(p.x, p.z - g.z_center),
      vec2<f32>(base_w * 0.5, base_d * 0.5),
      base_r,
    );
    let tight_contact = smoothstep(-0.008, 0.018, d_foot);
    let wide_ao = smoothstep(-0.018, 0.105, d_foot);
    shadow = mix(0.08, 1.0, tight_contact) * mix(0.58, 1.0, wide_ao);
  }

  let col = (albedo * diff_env * 0.92 + spec_env * fresnel * 0.45) * shadow;
  // Softly blend distant horizon (> 1.8m) into blurred HDRI room to avoid any hard desk cutoff
  let dist_from_device = length(vec2<f32>(p.x, p.z - g.z_center));
  let horizon_fade = smoothstep(1.6, 2.8, dist_from_device);
  let bg = sample_hdri(rd, 5.5);
  return mix(col, bg, horizon_fade);
}

@fragment
fn fs_main(in: VsOut) -> SceneOut {
  let aspect = u.cam_right.w / u.cam_up.w;
  let ndc = vec2<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0);
  let rd = normalize(
    u.cam_right.xyz * (ndc.x * aspect * u.cam_pos.w) +
    u.cam_up.xyz * (ndc.y * u.cam_pos.w) +
    u.cam_fwd.xyz
  );
  let ro = u.cam_pos.xyz;

  let tilt = u.cam_fwd.w;
  let ct = cos(tilt);
  let st = sin(tilt);
  let sx = vec3<f32>(1.0, 0.0, 0.0);
  let sy = vec3<f32>(0.0, ct, -st);
  let sn = vec3<f32>(0.0, st, ct);

  let denom = dot(rd, sn);
  let t_plane = -dot(ro, sn) / select(denom, -1e-5, abs(denom) < 1e-5);
  let hit_plane = ro + rd * max(t_plane, 0.0);
  let lx = dot(hit_plane, sx);
  let ly = dot(hit_plane, sy);

  let sw = u.screen_dims.x;
  let sh = u.screen_dims.y;
  let lw = u.screen_dims.z;
  let lh = u.screen_dims.w;
  let edge = u.bezel_dims.z;

  let su = clamp(lx / sw + 0.5, 0.0, 1.0);
  let sv = clamp(0.5 - ly / sh, 0.0, 1.0);
  let chrome_frac = u.bezel_dims.w;

  // Evaluate screen & desk texture samples in uniform control flow for crisp mipmap/aniso gradients
  let chrome_v = clamp(sv / max(chrome_frac, 1e-4), 0.0, 1.0);
  let page_view_frac = clamp((sv - chrome_frac) / max(1.0 - chrome_frac, 1e-4), 0.0, 1.0);
  let page_y = u.page_params.x + page_view_frac * u.page_params.y;
  let pv = clamp(page_y / max(u.page_params.z, 1.0), 0.0, 1.0);

  let chrome_srgb = textureSample(chrome_tex, aniso_samp, vec2<f32>(su, chrome_v)).rgb;
  let page_srgb = textureSample(page_tex, aniso_samp, vec2<f32>(su, pv)).rgb;

  let g = compute_chassis_geo();
  let t_desk_raw = (g.y_desk - ro.y) / select(rd.y, -1e-5, abs(rd.y) < 1e-5);
  let desk_hit_p = ro + rd * max(t_desk_raw, 0.0);
  let desk_col_pre = shade_desk(desk_hit_p, rd, g);

  // Track nearest surface along ray
  var best_t: f32 = 1e6;
  var best_col = sample_hdri(rd, 5.5);
  var best_depth: f32 = 3.0;
  var hit_screen_front = false;

  // 1. Exact analytical hit against lid front glass & active screen
  if (denom < -1e-5 && t_plane > 0.0) {
    let lid_offset = vec2<f32>(0.0, (u.bezel_dims.x - u.bezel_dims.y) * 0.5);
    let d_lid = sd_round_rect(
      vec2<f32>(lx, ly) - lid_offset,
      vec2<f32>(lw * 0.5, lh * 0.5),
      vec4<f32>(u.corners.z, u.corners.w, u.corners.z, u.corners.w),
    );
    if (d_lid <= 0.0) {
      let d_screen = sd_round_rect(
        vec2<f32>(lx, ly),
        vec2<f32>(sw * 0.5, sh * 0.5),
        vec4<f32>(u.corners.x, u.corners.y, u.corners.x, u.corners.y),
      );
      let d_glass = sd_round_rect(
        vec2<f32>(lx, ly) - lid_offset,
        vec2<f32>(lw * 0.5 - edge, lh * 0.5 - edge),
        vec4<f32>(max(u.corners.z - edge, 0.0), max(u.corners.w - edge, 0.0), max(u.corners.z - edge, 0.0), max(u.corners.w - edge, 0.0)),
      );

      let v_dir = -rd;
      let r_dir = reflect(-v_dir, sn);
      let ndotv = clamp(dot(sn, v_dir), 0.0, 1.0);
      let fresnel = 0.025 + 0.35 * pow(1.0 - ndotv, 4.5);
      let glare = u.env_params.z;
      let glass_refl = (sample_hdri(r_dir, 4.8) * 0.65 + sample_hdri(r_dir, 6.8) * 0.35) * fresnel * glare;
      let wide_refl = sample_hdri(r_dir, 7.5) * (0.004 * glare);

      let is_silver = u.env_params.w > 0.5;
      let rim_tint = select(vec3<f32>(0.18, 0.19, 0.21), vec3<f32>(0.62, 0.63, 0.65), is_silver);

      var front_col: vec3<f32>;
      if (d_glass > 0.0) {
        front_col = sample_hdri(r_dir, 3.6) * rim_tint;
      } else {
        let bezel_col = vec3<f32>(0.003, 0.003, 0.004) + glass_refl * 1.4 + wide_refl;
        if (d_screen > 0.0) {
          front_col = bezel_col;
        } else {
          let srgb = select(page_srgb, chrome_srgb, sv < chrome_frac);
          let linear_screen = pow(max(srgb, vec3<f32>(0.0)), vec3<f32>(2.2)) * u.page_params.w;
          let view_falloff = mix(0.90, 1.0, pow(ndotv, 0.3));
          let screen_col = linear_screen * view_falloff + glass_refl + wide_refl;
          let edge_aa = smoothstep(0.0, -0.00018, d_screen);
          front_col = mix(bezel_col, screen_col, edge_aa);
        }
      }
      best_t = t_plane;
      best_col = front_col;
      best_depth = dot(hit_plane - ro, u.cam_fwd.xyz);
      hit_screen_front = true;
    }
  }

  // Fast path: when desk/chassis is disabled OR screen fills this pixel on a straight-on film shot,
  // still check chassis if enabled so the keyboard can properly occlude the bottom of the screen on steep angles!
  if (u.trackpad_dims.w > 0.5) {
    // 2. Analytical infinite desk plane (only if closer than current best)
    if (rd.y < -1e-5 && t_desk_raw > 0.0 && t_desk_raw < best_t) {
      best_t = t_desk_raw;
      best_col = desk_col_pre;
      best_depth = dot(desk_hit_p - ro, u.cam_fwd.xyz);
    }

    // 3. Bounded SDF raymarch against 3D lid shell + hinge + laptop base + keyboard + trackpad
    let half_w = max(u.chassis_dims.x, u.screen_dims.z) * 0.5 + 0.02;
    let bmin = vec3<f32>(-half_w, g.y_desk - 0.005, g.z_back - 0.14);
    let bmax = vec3<f32>(half_w, u.screen_dims.w * 0.55 + 0.03, g.z_front + 0.02);
    let box_hit = ray_aabb(ro, rd, bmin, bmax);

    if (box_hit.y > box_hit.x && box_hit.x < best_t) {
      // Skip marching inside the lid if we already hit the front screen cleanly unless ray can hit the base first
      let t_max = min(box_hit.y, best_t);
      var t = box_hit.x;
      for (var step: i32 = 0; step < 64; step = step + 1) {
        if (t >= t_max) {
          break;
        }
        let p = ro + rd * t;
        let m = map_chassis(p, g);
        if (m.x < 0.00028) {
          // Do not let lid-back SDF overwrite exact analytical front glass plane
          if (hit_screen_front && m.y < 1.5 && abs(t - t_plane) < 0.006) {
            break;
          }
          let n = calc_chassis_normal(p, g);
          var col: vec3<f32>;
          if (m.y > 4.5) {
            // Recessed I/O port interior (deep anodized dark metal)
            col = vec3<f32>(0.004, 0.004, 0.005) + sample_hdri(reflect(rd, n), 5.0) * 0.015;
          } else if (m.y > 3.5) {
            // Physically raised 3D matte black keycap
            col = shade_base_surface(p, n, rd, m.y, g);
          } else if (m.y > 2.5) {
            // Matte dark clutch hinge / rubber feet
            col = vec3<f32>(0.008, 0.008, 0.010) + sample_hdri(reflect(rd, n), 5.5) * 0.03;
          } else if (m.y > 1.5) {
            // Laptop unibody base + speaker grilles + keyboard tray + trackpad
            col = shade_base_surface(p, n, rd, m.y, g);
          } else {
            // Lid aluminium back & bevel rim
            let is_silver = u.env_params.w > 0.5;
            let lid_albedo = select(vec3<f32>(0.058, 0.060, 0.066), vec3<f32>(0.58, 0.59, 0.61), is_silver);
            let r_dir = reflect(rd, n);
            let ndotv = clamp(dot(n, -rd), 0.0, 1.0);
            let fres = lid_albedo + (vec3<f32>(1.0) - lid_albedo) * pow(1.0 - ndotv, 5.0);
            col = sample_hdri(r_dir, 3.0) * fres * 0.90 + lid_albedo * sample_hdri(n, 7.5) * 0.14;
          }
          best_t = t;
          best_col = col;
          best_depth = dot(p - ro, u.cam_fwd.xyz);
          break;
        }
        t = t + max(m.x * 0.88, 0.00045);
      }
    }
  }

  var out: SceneOut;
  out.color = vec4<f32>(best_col, 1.0);
  out.depth = best_depth;
  return out;
}
"#;

pub const DOF_WGSL: &str = r#"
struct VsOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  var positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>( 3.0, -1.0),
    vec2<f32>(-1.0,  3.0),
  );
  let p = positions[vid];
  var out: VsOut;
  out.pos = vec4<f32>(p, 0.0, 1.0);
  out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  return out;
}

struct DofUniforms {
  res: vec2<f32>,
  focus_dist: f32,
  f_number: f32,
  focal_len: f32,
  max_blur_px: f32,
  frame_seed: f32,
  halation: f32,
};

@group(0) @binding(0) var<uniform> u: DofUniforms;
@group(0) @binding(1) var color_tex: texture_2d<f32>;
@group(0) @binding(2) var depth_tex: texture_2d<f32>;
@group(0) @binding(3) var lin_samp: sampler;

const GOLDEN_ANGLE: f32 = 2.39996323;

fn compute_coc(s2: f32) -> f32 {
  let s1 = max(u.focus_dist, u.focal_len + 0.015);
  let c_sensor = (u.focal_len * u.focal_len) / (u.f_number * (s1 - u.focal_len)) * abs(s2 - s1) / max(s2, 0.015);
  let c_px = c_sensor * (u.res.y / 0.024);
  return min(c_px, u.max_blur_px);
}

fn hash12(p: vec2<f32>) -> f32 {
  var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
  p3 = p3 + vec3<f32>(dot(p3, vec3<f32>(p3.y, p3.z, p3.x) + vec3<f32>(33.33)));
  return fract((p3.x + p3.y) * p3.z);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let center_col = textureSampleLevel(color_tex, lin_samp, in.uv, 0.0).rgb;
  let max_pix = vec2<i32>(u.res) - vec2<i32>(1);
  let pix = clamp(vec2<i32>(in.pos.xy), vec2<i32>(0), max_pix);
  let center_depth = textureLoad(depth_tex, pix, 0).r;
  let center_coc = compute_coc(center_depth);

  // Quick 4-tap neighbor depth check so sharp pixels adjacent to blurred foreground still bleed cleanly,
  // while pixels deep inside the sharp focus band skip the gather loop completely.
  var max_near_coc = center_coc;
  if (center_coc < 1.0) {
    let d_l = textureLoad(depth_tex, clamp(pix + vec2<i32>(-6, 0), vec2<i32>(0), max_pix), 0).r;
    let d_r = textureLoad(depth_tex, clamp(pix + vec2<i32>( 6, 0), vec2<i32>(0), max_pix), 0).r;
    let d_u = textureLoad(depth_tex, clamp(pix + vec2<i32>( 0,-6), vec2<i32>(0), max_pix), 0).r;
    let d_d = textureLoad(depth_tex, clamp(pix + vec2<i32>( 0, 6), vec2<i32>(0), max_pix), 0).r;
    if (d_l < center_depth - 0.002) { max_near_coc = max(max_near_coc, compute_coc(d_l)); }
    if (d_r < center_depth - 0.002) { max_near_coc = max(max_near_coc, compute_coc(d_r)); }
    if (d_u < center_depth - 0.002) { max_near_coc = max(max_near_coc, compute_coc(d_u)); }
    if (d_d < center_depth - 0.002) { max_near_coc = max(max_near_coc, compute_coc(d_d)); }
  }

  var dof_col = center_col;
  if (max_near_coc > 0.55) {
    let sample_count: i32 = select(
      select(16, 32, max_near_coc >= 4.0),
      48,
      max_near_coc >= 14.0,
    );
    let texel = vec2<f32>(1.0) / u.res;
    var acc = center_col;
    var w_sum: f32 = 1.0;

    let gather_radius = max_near_coc;
    let r_step = gather_radius / sqrt(f32(sample_count));
    let rot_jitter = hash12(in.pos.xy + vec2<f32>(u.frame_seed * 3.17, 7.13)) * 6.2831853;
    let base_lod = max(0.0, log2(max(r_step * 1.15, 1.0)));

    for (var i: i32 = 1; i <= sample_count; i = i + 1) {
      let fi = f32(i) - 0.5;
      let theta = fi * GOLDEN_ANGLE + rot_jitter;
      let r = sqrt(fi) * r_step;
      let offset = vec2<f32>(cos(theta), sin(theta)) * r * texel;
      let uv = clamp(in.uv + offset, vec2<f32>(0.001), vec2<f32>(0.999));

      let s_pix = clamp(vec2<i32>(uv * u.res), vec2<i32>(0), max_pix);
      let s_depth = textureLoad(depth_tex, s_pix, 0).r;
      let s_coc = compute_coc(s_depth);
      let sample_lod = min(base_lod + 0.65, max(0.0, log2(max(s_coc * 0.52, 1.0))));
      let s_col = textureSampleLevel(color_tex, lin_samp, uv, sample_lod).rgb;

      let coc_test = select(min(s_coc, center_coc), s_coc, s_depth < center_depth - 0.0015);
      var w = smoothstep(r - 1.5, r + 1.5, coc_test);
      w = w / (0.35 + s_coc * 0.12);

      acc = acc + s_col * w;
      w_sum = w_sum + w;
    }
    dof_col = acc / w_sum;
  }

  if (u.halation > 0.001) {
    let halo = textureSampleLevel(color_tex, lin_samp, in.uv, 3.2).rgb * 0.55
             + textureSampleLevel(color_tex, lin_samp, in.uv, 4.6).rgb * 0.45;
    dof_col = dof_col + max(halo - vec3<f32>(0.08), vec3<f32>(0.0)) * u.halation;
  }

  return vec4<f32>(dof_col, 1.0);
}
"#;

pub const PACK_YUV420_WGSL: &str = r#"
struct PackParams {
  width: u32,
  height: u32,
  u_word_offset: u32,
  v_word_offset: u32,
};

@group(0) @binding(0) var<uniform> p: PackParams;
@group(0) @binding(1) var src_tex: texture_2d<f32>;
@group(0) @binding(2) var<storage, read_write> out_words: array<u32>;

fn luma_bt709_tv(rgb: vec3<f32>) -> u32 {
  let y = 0.2126 * rgb.r + 0.7152 * rgb.g + 0.0722 * rgb.b;
  return u32(clamp(round(16.0 + 219.0 * y), 16.0, 235.0));
}

fn cb_bt709_tv(rgb: vec3<f32>) -> u32 {
  let y = 0.2126 * rgb.r + 0.7152 * rgb.g + 0.0722 * rgb.b;
  let cb = (rgb.b - y) / 1.8556;
  return u32(clamp(round(128.0 + 224.0 * cb), 16.0, 240.0));
}

fn cr_bt709_tv(rgb: vec3<f32>) -> u32 {
  let y = 0.2126 * rgb.r + 0.7152 * rgb.g + 0.0722 * rgb.b;
  let cr = (rgb.r - y) / 1.5748;
  return u32(clamp(round(128.0 + 224.0 * cr), 16.0, 240.0));
}

@compute @workgroup_size(16, 16, 1)
fn pack_y(@builtin(global_invocation_id) gid: vec3<u32>) {
  let w4 = p.width / 4u;
  if (gid.x >= w4 || gid.y >= p.height) {
    return;
  }
  let x0 = i32(gid.x * 4u);
  let y = i32(gid.y);
  let y0 = luma_bt709_tv(textureLoad(src_tex, vec2<i32>(x0,     y), 0).rgb);
  let y1 = luma_bt709_tv(textureLoad(src_tex, vec2<i32>(x0 + 1, y), 0).rgb);
  let y2 = luma_bt709_tv(textureLoad(src_tex, vec2<i32>(x0 + 2, y), 0).rgb);
  let y3 = luma_bt709_tv(textureLoad(src_tex, vec2<i32>(x0 + 3, y), 0).rgb);
  out_words[gid.y * w4 + gid.x] = y0 | (y1 << 8u) | (y2 << 16u) | (y3 << 24u);
}

@compute @workgroup_size(16, 16, 1)
fn pack_uv(@builtin(global_invocation_id) gid: vec3<u32>) {
  let w8 = p.width / 8u;
  let h2 = p.height / 2u;
  if (gid.x >= w8 || gid.y >= h2) {
    return;
  }
  let y0 = i32(gid.y * 2u);
  var u_pack: u32 = 0u;
  var v_pack: u32 = 0u;
  for (var k: u32 = 0u; k < 4u; k = k + 1u) {
    let x0 = i32(gid.x * 8u + k * 2u);
    let c00 = textureLoad(src_tex, vec2<i32>(x0,     y0    ), 0).rgb;
    let c10 = textureLoad(src_tex, vec2<i32>(x0 + 1, y0    ), 0).rgb;
    let c01 = textureLoad(src_tex, vec2<i32>(x0,     y0 + 1), 0).rgb;
    let c11 = textureLoad(src_tex, vec2<i32>(x0 + 1, y0 + 1), 0).rgb;
    let avg = (c00 + c10 + c01 + c11) * 0.25;
    let shift = k * 8u;
    u_pack = u_pack | (cb_bt709_tv(avg) << shift);
    v_pack = v_pack | (cr_bt709_tv(avg) << shift);
  }
  let idx = gid.y * w8 + gid.x;
  out_words[p.u_word_offset + idx] = u_pack;
  out_words[p.v_word_offset + idx] = v_pack;
}
"#;

pub const FINISH_WGSL: &str = r#"
struct VsOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  var positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>( 3.0, -1.0),
    vec2<f32>(-1.0,  3.0),
  );
  let p = positions[vid];
  var out: VsOut;
  out.pos = vec4<f32>(p, 0.0, 1.0);
  out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  return out;
}

struct FinishUniforms {
  res: vec2<f32>,
  frame_seed: f32,
  grain_strength: f32,
};

@group(0) @binding(0) var<uniform> u: FinishUniforms;
@group(0) @binding(1) var dof_tex: texture_2d<f32>;
@group(0) @binding(2) var lin_samp: sampler;

fn tone_curve(x_in: f32) -> f32 {
  let x = max(x_in, 0.0);
  let toe = x * (0.98 + 0.02 * smoothstep(0.0, 0.10, x));
  let knee: f32 = 0.80;
  if (toe <= knee) {
    return toe;
  }
  let over = toe - knee;
  let headroom: f32 = 0.16;
  return knee + headroom * (1.0 - exp(-over / headroom));
}

fn hash12(p: vec2<f32>) -> f32 {
  var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
  p3 = p3 + vec3<f32>(dot(p3, vec3<f32>(p3.y, p3.z, p3.x) + vec3<f32>(33.33)));
  return fract((p3.x + p3.y) * p3.z);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let centered = in.uv - vec2<f32>(0.5);
  let r2 = dot(centered, centered);

  let ca_shift = centered * r2 * 0.0018;
  var col = vec3<f32>(
    textureSample(dof_tex, lin_samp, clamp(in.uv + ca_shift, vec2<f32>(0.0), vec2<f32>(1.0))).r,
    textureSample(dof_tex, lin_samp, in.uv).g,
    textureSample(dof_tex, lin_samp, clamp(in.uv - ca_shift, vec2<f32>(0.0), vec2<f32>(1.0))).b,
  );

  col = col * vec3<f32>(1.01, 1.00, 0.99);
  let vig = 1.0 - smoothstep(0.22, 0.82, length(centered)) * 0.18;
  col = col * vig;

  col = vec3<f32>(tone_curve(col.r), tone_curve(col.g), tone_curve(col.b));
  col = col * 0.995 + vec3<f32>(0.003);

  var srgb = pow(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));

  let g1 = hash12(in.pos.xy + vec2<f32>(u.frame_seed * 17.31, u.frame_seed * 43.17));
  let g2 = hash12(in.pos.xy * 0.73 + vec2<f32>(u.frame_seed * 29.7, u.frame_seed * 11.9));
  let grain = ((g1 + g2) - 1.0) * u.grain_strength;
  srgb = clamp(srgb + vec3<f32>(grain), vec3<f32>(0.0), vec3<f32>(1.0));

  return vec4<f32>(srgb, 1.0);
}
"#;

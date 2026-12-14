pub(crate) const PIPE_BLIT_WGSL: &str = "
struct PipeVs { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs_main(@builtin(vertex_index) vid: u32) -> PipeVs {
  let xy = vec2<f32>(f32((vid << 1u) & 2u), f32(vid & 2u));
  return PipeVs(vec4<f32>(xy.x * 2.0 - 1.0, 1.0 - xy.y * 2.0, 0.0, 1.0), xy);
}
@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;
@fragment fn fs_main(in: PipeVs) -> @location(0) vec4<f32> {
  return vec4<f32>(textureSample(src_tex, src_samp, in.uv).rgb, 0.0);
}
";

pub(crate) const STAGE_SHADER_VS_WGSL: &str = "
struct VsOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
};
@vertex fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  let xy = vec2<f32>(f32((vid << 1u) & 2u), f32(vid & 2u));
  return VsOut(vec4<f32>(xy.x * 2.0 - 1.0, 1.0 - xy.y * 2.0, 0.0, 1.0), xy);
}
";

pub(crate) const STAGE_SHADER_UNPACK_WGSL: &str = "
struct VsOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
};
@vertex fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  let xy = vec2<f32>(f32((vid << 1u) & 2u), f32(vid & 2u));
  return VsOut(vec4<f32>(xy.x * 2.0 - 1.0, 1.0 - xy.y * 2.0, 0.0, 1.0), xy);
}
@group(0) @binding(0) var shader_tex: texture_2d<f32>;
struct UnpackOut {
  @location(0) color: vec4<f32>,
  @location(1) coc: vec4<f32>,
};
@fragment fn fs_main(in: VsOut) -> UnpackOut {
  let s = textureLoad(shader_tex, vec2<i32>(in.pos.xy), 0);
  return UnpackOut(vec4<f32>(s.rgb, 1.0), vec4<f32>(s.a, 0.0, 0.0, 1.0));
}
";

pub(crate) const OVERLAY_PREMULT_WGSL: &str = "
struct OverlayVs { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs_main(@builtin(vertex_index) vid: u32) -> OverlayVs {
  let xy = vec2<f32>(f32((vid << 1u) & 2u), f32(vid & 2u));
  return OverlayVs(vec4<f32>(xy.x * 2.0 - 1.0, 1.0 - xy.y * 2.0, 0.0, 1.0), xy);
}
@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;
@fragment fn fs_main(in: OverlayVs) -> @location(0) vec4<f32> {
  let s = textureSample(src_tex, src_samp, in.uv);
  return vec4<f32>(s.rgb * s.a, s.a);
}
";

pub(crate) const MIPMAP_WGSL: &str = "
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
";

pub(crate) const SCENE_WGSL: &str = "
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
  env_params: vec4<f32>,     // x = hdri_lod_bias, y = hdri_exposure, z = glare, w = finish_mode (0=space_black, 1=silver)
  env_rot_cs: vec4<f32>,     // x = cos(hdri_rot), y = sin(hdri_rot), z = cos(lid_tilt), w = sin(lid_tilt)
  dof_params: vec4<f32>,     // x = focus_dist_s1, y = coc_scale, z = max_blur_px, w = unused
  chassis_dims: vec4<f32>,   // x = base_w_m, y = base_d_m, z = base_thick_m, w = lid_thick_m
  chassis_extra: vec4<f32>,  // x = base_corner_m, y = kb_w_m, z = kb_d_m, w = kb_hinge_off_m
  trackpad_dims: vec4<f32>,  // x = tp_w_m, y = tp_d_m, z = tp_front_off_m, w = desk_enabled (1.0 or 0.0)
  cutout_params: vec4<f32>,  // x = kind (0=none,1=notch,2=island,3=capsule,4=hole), y = w/d_m, z = h/inset_m, w = cx_m or r_bot
  cutout_extra: vec4<f32>,   // x = cy_m or cam_d, y = shell_kind (0=laptop,1=display,2=phone,3=tablet,4=foldable), z = body_thick_m, w = unused
  fx_cursor: vec4<f32>,      // x = u, y = v, z = opacity, w = scale
  fx_ripple: vec4<f32>,      // x = u, y = v, z = progress (0..1), w = radius_uv
  fx_spotlight: vec4<f32>,   // x = u0, y = v0, z = u1, w = v1
  fx_spot_params: vec4<f32>, // x = dim (0..1), y = corner_radius_uv, z = 0, w = 0
  comp_pos: vec4<f32>,       // xyz = world center offset (m), w = enabled (1.0 or 0.0)
  comp_rot: vec4<f32>,       // x = cos(yaw), y = sin(yaw), z = cos(tilt), w = sin(tilt)
  comp_screen: vec4<f32>,    // x = scr_w_m, y = scr_h_m, z = case_w_m, w = case_h_m
  comp_bezel: vec4<f32>,     // x = bezel_top_m, y = bezel_bot_m, z = edge_m, w = body_thick_m
  comp_corners: vec4<f32>,   // x = scr_r_top, y = scr_r_bot, z = case_r_top, w = case_r_bot
  comp_cutout: vec4<f32>,    // x = kind, y = w/d_m, z = h/inset_m, w = cx_m or r_bot
  comp_cutout2: vec4<f32>,   // x = cy_m or cam_d, y = shell_kind, z = 0, w = 0
};

@group(0) @binding(0) var<uniform> u: SceneUniforms;
@group(0) @binding(1) var page_tex: texture_2d<f32>;
@group(0) @binding(2) var chrome_tex: texture_2d<f32>;
@group(0) @binding(3) var hdri_tex: texture_2d<f32>;
@group(0) @binding(4) var desk_tex: texture_2d<f32>;
@group(0) @binding(5) var aniso_samp: sampler;
@group(0) @binding(6) var hdri_samp: sampler;
@group(0) @binding(7) var desk_samp: sampler;
@group(0) @binding(8) var comp_page_tex: texture_2d<f32>;

const PI: f32 = 3.14159265359;
const INV_TWO_PI: f32 = 0.15915494309;
const INV_PI: f32 = 0.31830988618;

fn hdri_uv(dir: vec3<f32>) -> vec2<f32> {
  let ca = u.env_rot_cs.x;
  let sa = u.env_rot_cs.y;
  let d = vec3<f32>(ca * dir.x - sa * dir.z, dir.y, sa * dir.x + ca * dir.z);
  let hu = atan2(d.z, d.x) * INV_TWO_PI + 0.5;
  let hv = acos(clamp(d.y, -1.0, 1.0)) * INV_PI;
  return vec2<f32>(hu, hv);
}

fn sample_hdri_uv(uv: vec2<f32>, lod: f32) -> vec3<f32> {
  let c = textureSampleLevel(hdri_tex, hdri_samp, uv, max(lod - u.env_params.x, 0.0)).rgb * u.env_params.y;
  return c / (vec3<f32>(1.0) + c * 0.65);
}

fn sample_hdri(dir: vec3<f32>, lod: f32) -> vec3<f32> {
  return sample_hdri_uv(hdri_uv(dir), lod);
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
  let ct = u.env_rot_cs.z;
  let st = u.env_rot_cs.w;
  let ly_hinge = -(u.screen_dims.y * 0.5 + u.bezel_dims.y + u.bezel_dims.z);
  let hinge_y = ly_hinge * ct;
  let hinge_z = -ly_hinge * st;
  let base_d = u.chassis_dims.y;
  let base_t = u.chassis_dims.z;
  let lid_t = max(u.chassis_dims.w, u.cutout_extra.z);
  let shell_kind = u.cutout_extra.y;
  let y_top = hinge_y - 0.0005;
  var y_desk = y_top - base_t - 0.0018;
  var z_back = hinge_z - lid_t * 0.85;
  var z_front = z_back + base_d;
  if (shell_kind > 0.5 && shell_kind < 1.5) {
    // Studio Display: 88mm aluminum L-stand below bottom bezel
    y_desk = hinge_y - 0.088;
    z_back = hinge_z - 0.145;
    z_front = hinge_z + 0.045;
  } else if (shell_kind >= 1.5) {
    // Phone, Tablet, Foldable: resting right above desk plane
    y_desk = hinge_y - 0.002;
    z_back = hinge_z - lid_t - 0.015;
    z_front = hinge_z + 0.015;
  }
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

fn eval_cutout_mask(
  lx: f32,
  ly: f32,
  sw: f32,
  sh: f32,
  lw: f32,
  lh: f32,
  bezel_top: f32,
  bezel_bot: f32,
  c1: vec4<f32>,
  c2: vec4<f32>,
) -> f32 {
  let kind = c1.x;
  if (kind < 0.5) {
    return 1.0;
  }
  // Case top-left coordinates in metres (matches DeviceSpec millimeter origin)
  let lid_offset_y = (bezel_top - bezel_bot) * 0.5;
  let case_x = lx + lw * 0.5;
  let case_y = (lh * 0.5 + lid_offset_y) - ly;
  var d: f32 = 1.0;
  if (kind < 1.5) {
    // MacBook Notch centered at top of active screen
    let nw = c1.y;
    let nh = c1.z;
    let nr = c1.w;
    let top_y = sh * 0.5;
    let p = vec2<f32>(lx, ly - (top_y - nh * 0.5));
    d = sd_round_rect(p, vec2<f32>(nw * 0.5, nh * 0.5 + 0.002), vec4<f32>(0.0, nr, 0.0, nr));
  } else if (kind < 2.5) {
    // Dynamic Island pill
    let p = vec2<f32>(case_x - c1.w, case_y - c2.x);
    d = sd_round_rect_sym(p, vec2<f32>(c1.y * 0.5, c1.z * 0.5), c1.z * 0.5);
  } else if (kind < 3.5) {
    // MacBook Pro 16 Capsule
    let top_y = sh * 0.5 - c1.w - c1.z * 0.5;
    d = sd_round_rect_sym(vec2<f32>(lx, ly - top_y), vec2<f32>(c1.y * 0.5, c1.z * 0.5), c1.z * 0.5);
  } else {
    // CameraHole (circle)
    d = length(vec2<f32>(case_x - c1.w, case_y - c2.x)) - c1.y * 0.5;
  }
  return smoothstep(-0.00018, 0.00018, d);
}

fn apply_screen_fx(srgb_in: vec3<f32>, su: f32, sv: f32, screen_aspect: f32) -> vec3<f32> {
  var srgb = srgb_in;
  if (u.fx_spot_params.x > 0.001) {
    let center = (u.fx_spotlight.xy + u.fx_spotlight.zw) * 0.5;
    let half_sz = max((u.fx_spotlight.zw - u.fx_spotlight.xy) * 0.5, vec2<f32>(0.001));
    let p = vec2<f32>((su - center.x) * screen_aspect, sv - center.y);
    let b = vec2<f32>(half_sz.x * screen_aspect, half_sz.y);
    let r = min(u.fx_spot_params.y, min(b.x, b.y));
    let d = sd_round_rect_sym(p, b, r);
    let outside = smoothstep(-0.006, 0.006, d);
    srgb = srgb * (1.0 - outside * u.fx_spot_params.x);
  }
  if (u.fx_ripple.z > 0.001) {
    let prog = u.fx_ripple.z;
    let dp = vec2<f32>((su - u.fx_ripple.x) * screen_aspect, sv - u.fx_ripple.y);
    let k = 1.0 - pow(1.0 - clamp(prog, 0.0, 1.0), 3.0);
    let rad = u.fx_ripple.w * (0.18 + 0.82 * k);
    let ring = 1.0 - smoothstep(0.0015, 0.0045, abs(length(dp) - rad));
    let alpha = pow(1.0 - prog, 1.4) * ring;
    srgb = mix(srgb, vec3<f32>(1.0, 0.353, 0.212), clamp(alpha, 0.0, 1.0));
  }
  if (u.fx_cursor.z > 0.001) {
    let sc = max(u.fx_cursor.w, 0.2) * 0.032;
    let p = vec2<f32>((su - u.fx_cursor.x) * screen_aspect, sv - u.fx_cursor.y) / sc;
    // Crisp triangular arrow pointer with white outline in normalized cursor space
    if (p.x >= -0.15 && p.x <= 0.95 && p.y >= -0.15 && p.y <= 1.25) {
      let d_left = -p.x;
      let d_diag = (p.x - p.y * 0.72) * 0.81;
      let d_bot = p.y - (0.76 + p.x * 0.28);
      let d_head = max(max(d_left, d_diag), d_bot);
      let d_tail = sd_round_rect_sym(vec2<f32>(p.x - p.y * 0.36, p.y - 0.88), vec2<f32>(0.085, 0.22), 0.04);
      let d_arr = min(d_head, d_tail);
      let fill_a = 1.0 - smoothstep(-0.04, 0.04, d_arr);
      let stroke_a = 1.0 - smoothstep(0.04, 0.13, d_arr);
      let ptr_col = mix(vec3<f32>(1.0), vec3<f32>(0.07, 0.07, 0.08), fill_a);
      srgb = mix(srgb, ptr_col, stroke_a * u.fx_cursor.z);
    }
  }
  return srgb;
}

fn eval_keyboard_key(kx: f32, kz: f32, kb_w: f32, kb_d: f32) -> vec4<f32> {
  let row_h = kb_d / 6.0;
  let row_idx = clamp(i32(floor(kz / row_h)), 0, 5);
  let row_local_z = kz - f32(row_idx) * row_h;

  let unit = kb_w / 14.5;
  let xu = kx / unit;

  var k_start_u: f32 = 0.0;
  var k_end_u: f32 = 1.0;
  var z0: f32 = 0.0;
  var z1: f32 = row_h;
  var flag: f32 = 0.0;

  if (row_idx == 0) {
    if (xu < 1.5) {
      k_start_u = 0.0; k_end_u = 1.5;
    } else if (xu >= 13.5) {
      k_start_u = 13.5; k_end_u = 14.5; flag = 1.0;
    } else {
      let idx = floor(xu - 1.5);
      k_start_u = 1.5 + idx; k_end_u = k_start_u + 1.0;
    }
  } else if (row_idx == 1) {
    if (xu >= 13.0) {
      k_start_u = 13.0; k_end_u = 14.5;
    } else {
      let idx = floor(xu);
      k_start_u = idx; k_end_u = idx + 1.0;
    }
  } else if (row_idx == 2) {
    if (xu < 1.5) {
      k_start_u = 0.0; k_end_u = 1.5;
    } else {
      let idx = floor(xu - 1.5);
      k_start_u = 1.5 + idx; k_end_u = k_start_u + 1.0;
    }
  } else if (row_idx == 3) {
    if (xu < 1.75) {
      k_start_u = 0.0; k_end_u = 1.75;
    } else if (xu >= 12.75) {
      k_start_u = 12.75; k_end_u = 14.5;
    } else {
      let idx = floor(xu - 1.75);
      k_start_u = 1.75 + idx; k_end_u = k_start_u + 1.0;
    }
  } else if (row_idx == 4) {
    if (xu < 2.25) {
      k_start_u = 0.0; k_end_u = 2.25;
    } else if (xu >= 12.25) {
      k_start_u = 12.25; k_end_u = 14.5;
    } else {
      let idx = floor(xu - 2.25);
      k_start_u = 2.25 + idx; k_end_u = k_start_u + 1.0;
    }
  } else {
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
      k_start_u = 11.5; k_end_u = 12.5;
      z0 = row_h * 0.5; z1 = row_h;
    } else if (xu < 13.5) {
      k_start_u = 12.5; k_end_u = 13.5;
      if (row_local_z < row_h * 0.5) {
        z0 = 0.0; z1 = row_h * 0.5;
      } else {
        z0 = row_h * 0.5; z1 = row_h;
      }
    } else {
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

fn map_chassis(p: vec3<f32>, g: ChassisGeo) -> vec2<f32> {
  let ct = u.env_rot_cs.z;
  let st = u.env_rot_cs.w;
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
  let lid_t = max(max(u.chassis_dims.w, u.cutout_extra.z), 0.0044);
  let bevel = select(0.00055, 0.00095, u.cutout_extra.y >= 1.5);
  let d_lid = sd_extruded(lid_d2, lid_t * 0.5, lz + lid_t * 0.5 + 0.00015, bevel);

  var res = vec2<f32>(d_lid, 1.0);

  let shell_kind = u.cutout_extra.y;
  if (shell_kind > 0.5 && shell_kind < 1.5) {
    // Studio Display machined aluminum L-stand: vertical neck + flat foot resting on y_desk
    let neck_z = -lid_t - 0.030;
    let neck_h = max(g.hinge_y - g.y_desk + u.screen_dims.w * 0.16, 0.08);
    let neck_yc = g.y_desk + neck_h * 0.5 + 0.004;
    let neck_d2 = sd_round_rect_sym(vec2<f32>(p.x, p.y - neck_yc), vec2<f32>(0.070, neck_h * 0.5), 0.004);
    let d_neck = sd_extruded(neck_d2, 0.0042, p.z - neck_z, 0.0012);
    if (d_neck < res.x) {
      res = vec2<f32>(d_neck, 1.0);
    }
    let foot_zc = neck_z + 0.028;
    let foot_d2 = sd_round_rect_sym(vec2<f32>(p.x, p.z - foot_zc), vec2<f32>(0.098, 0.084), 0.006);
    let d_foot = sd_extruded(foot_d2, 0.0028, p.y - (g.y_desk + 0.0028), 0.0008);
    if (d_foot < res.x) {
      res = vec2<f32>(d_foot, 1.0);
    }
  } else if (shell_kind >= 1.5) {
    // Side hardware buttons on Phone / Tablet / Foldable rails
    let half_w = u.screen_dims.z * 0.5;
    let half_h = u.screen_dims.w * 0.5;
    let bz = lz + lid_t * 0.5;
    let d_pwr = sd_extruded(
      sd_round_rect_sym(vec2<f32>(ly - half_h * 0.18, bz), vec2<f32>(0.009, 0.0012), 0.0008),
      0.0011,
      lx - (half_w + 0.0004),
      0.0003,
    );
    let d_vu = sd_extruded(
      sd_round_rect_sym(vec2<f32>(ly - half_h * 0.28, bz), vec2<f32>(0.0055, 0.0012), 0.0008),
      0.0011,
      lx + (half_w + 0.0004),
      0.0003,
    );
    let d_vd = sd_extruded(
      sd_round_rect_sym(vec2<f32>(ly - half_h * 0.08, bz), vec2<f32>(0.0055, 0.0012), 0.0008),
      0.0011,
      lx + (half_w + 0.0004),
      0.0003,
    );
    let d_btn = min(d_pwr, min(d_vu, d_vd));
    if (d_btn < res.x) {
      res = vec2<f32>(d_btn, 1.0);
    }
  }

  if (u.chassis_dims.z > 0.001) {
    let base_w = u.chassis_dims.x;
    let base_d = u.chassis_dims.y;
    let base_t = u.chassis_dims.z;
    let base_r = u.chassis_extra.x;

    let y_norm = clamp((g.y_top - p.y) / base_t, 0.0, 1.0);
    let belly_curve = max(y_norm - 0.52, 0.0) / 0.48;
    let under_inset = belly_curve * belly_curve * 0.0075;

    let base_d2 = sd_round_rect_sym(
      vec2<f32>(p.x, p.z - g.z_center),
      vec2<f32>(base_w * 0.5 - under_inset, base_d * 0.5 - under_inset),
      max(base_r - under_inset * 0.6, 0.004),
    );
    var d_base = sd_extruded(base_d2, base_t * 0.5, p.y - g.y_center, 0.00075);

    let scoop_p = vec3<f32>(p.x, p.y - (g.y_top + 0.0004), p.z - (g.z_front + 0.0008));
    let scoop_d2 = sd_round_rect_sym(scoop_p.xz, vec2<f32>(0.044, 0.0042), 0.0038);
    let d_scoop = sd_extruded(scoop_d2, 0.0025, scoop_p.y, 0.0009);
    d_base = max(d_base, -d_scoop);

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

    var hit_port = false;
    let port_y = g.y_top - base_t * 0.42;
    if (abs(p.y - port_y) < 0.0045 && abs(abs(p.x) - base_w * 0.5) < 0.0045) {
      var d_port: f32 = 1.0;
      if (p.x > 0.0) {
        let d_hdmi = sd_extruded(sd_round_rect_sym(vec2<f32>(p.z - (g.z_back + 0.032), p.y - port_y), vec2<f32>(0.0072, 0.0022), 0.0006), 0.003, p.x - base_w * 0.5, 0.0002);
        let d_usbc = sd_extruded(sd_round_rect_sym(vec2<f32>(p.z - (g.z_back + 0.054), p.y - port_y), vec2<f32>(0.0044, 0.0014), 0.0012), 0.003, p.x - base_w * 0.5, 0.0002);
        let d_sd = sd_extruded(sd_round_rect_sym(vec2<f32>(p.z - (g.z_back + 0.080), p.y - port_y), vec2<f32>(0.0125, 0.0013), 0.0006), 0.003, p.x - base_w * 0.5, 0.0002);
        d_port = min(d_hdmi, min(d_usbc, d_sd));
      } else {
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

    let foot_x = abs(p.x) - (base_w * 0.5 - 0.028);
    let foot_z = abs(p.z - g.z_center) - (base_d * 0.5 - 0.026);
    let d_feet = sd_extruded(length(vec2<f32>(foot_x, foot_z)) - 0.009, 0.0012, p.y - (g.y_desk + 0.0010), 0.0004);
    if (d_feet < res.x) {
      res = vec2<f32>(d_feet, 3.0);
    }

    if (well_d2 < 0.002 && p.y > g.y_top - 0.0025 && p.y < g.y_top + 0.0025) {
      let kx = p.x + kb_w * 0.5;
      let kz = p.z - kb_z0;
      if (kx > 0.0 && kx < kb_w && kz > 0.0 && kz < kb_d) {
        let key_info = eval_keyboard_key(kx, kz, kb_w, kb_d);
        let d_cap = sd_extruded(key_info.x, 0.00055, p.y - (g.y_top - 0.00055), 0.00028);
        if (d_cap < res.x) {
          res = vec2<f32>(d_cap, 4.0);
        }
      }
    }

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
  let k1 = vec3<f32>( 1.0, -1.0, -1.0);
  let k2 = vec3<f32>(-1.0, -1.0,  1.0);
  let k3 = vec3<f32>(-1.0,  1.0, -1.0);
  let k4 = vec3<f32>( 1.0,  1.0,  1.0);
  // 4-tap tetrahedral SDF gradient (33% fewer evaluations than 6-tap central difference)
  return normalize(
    k1 * map_chassis(p + k1 * e, g).x +
    k2 * map_chassis(p + k2 * e, g).x +
    k3 * map_chassis(p + k3 * e, g).x +
    k4 * map_chassis(p + k4 * e, g).x
  );
}

fn shade_base_surface(p: vec3<f32>, n: vec3<f32>, rd: vec3<f32>, mat_id: f32, g: ChassisGeo) -> vec3<f32> {
  let is_silver = u.env_params.w > 0.5;
  var base_albedo = select(vec3<f32>(0.058, 0.060, 0.066), vec3<f32>(0.58, 0.59, 0.61), is_silver);
  var roughness: f32 = 0.25;
  var metallic: f32 = 0.88;
  var emissive = vec3<f32>(0.0);

  let kb_w = u.chassis_extra.y;
  let kb_d = u.chassis_extra.z;
  let kb_z0 = g.z_back + u.chassis_extra.w;
  let kb_zc = kb_z0 + kb_d * 0.5;

  if (mat_id > 3.5 && mat_id < 4.5) {
    let kx = p.x + kb_w * 0.5;
    let kz = p.z - kb_z0;
    let key_info = eval_keyboard_key(kx, kz, kb_w, kb_d);
    let edge = smoothstep(-0.0014, 0.0, key_info.x);
    base_albedo = mix(vec3<f32>(0.012, 0.012, 0.015), vec3<f32>(0.022, 0.024, 0.028), edge);
    roughness = 0.62;
    metallic = 0.04;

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
      base_albedo = vec3<f32>(0.007, 0.007, 0.009);
      roughness = 0.52;
      metallic = 0.22;
      let kx = p.x + kb_w * 0.5;
      let kz = p.z - kb_z0;
      if (kx > 0.0 && kx < kb_w && kz > 0.0 && kz < kb_d) {
        let key_info = eval_keyboard_key(kx, kz, kb_w, kb_d);
        let gap_glow = smoothstep(0.0012, 0.0, abs(key_info.x));
        emissive = vec3<f32>(0.032, 0.033, 0.036) * gap_glow;
      }
    } else {
      let spk_x_center = kb_w * 0.5 + 0.0135;
      let d_spk = sd_round_rect_sym(
        vec2<f32>(abs(p.x) - spk_x_center, p.z - kb_zc),
        vec2<f32>(0.0078, kb_d * 0.49),
        0.0022,
      );
      if (d_spk < 0.0) {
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

    let hinge_ao = smoothstep(0.0, 0.042, p.z - g.z_back);
    base_albedo = base_albedo * mix(0.68, 1.0, hinge_ao);
  }

  let v_dir = -rd;
  let r_dir = reflect(-v_dir, n);
  let ndotv = clamp(dot(n, v_dir), 0.0, 1.0);
  let f0 = mix(vec3<f32>(0.04), base_albedo, metallic);
  let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - ndotv, 5.0);

  let diff_env = sample_hdri(n, 7.5);
  let spec_lod = mix(1.6, 6.2, roughness);
  let spec_env = sample_hdri(r_dir, spec_lod);

  let diffuse = base_albedo * (1.0 - metallic) * diff_env * 0.85;
  let specular = spec_env * fresnel * mix(1.0, 0.25, roughness);
  return diffuse + specular + emissive;
}

fn shade_desk(p: vec3<f32>, rd: vec3<f32>, g: ChassisGeo, uv: vec2<f32>, duv_x: vec2<f32>, duv_y: vec2<f32>) -> vec3<f32> {
  let srgb = textureSampleGrad(desk_tex, desk_samp, uv, duv_x, duv_y).rgb;
  let albedo = pow(max(srgb, vec3<f32>(0.0)), vec3<f32>(2.2));

  let n = vec3<f32>(0.0, 1.0, 0.0);
  let v_dir = -rd;
  let r_dir = reflect(-v_dir, n);
  let ndotv = clamp(dot(n, v_dir), 0.0, 1.0);
  let fresnel = 0.03 + 0.25 * pow(1.0 - ndotv, 5.0);

  let diff_env = sample_hdri(n, 7.8);
  let spec_env = sample_hdri(r_dir, 4.8);

  var shadow: f32 = 1.0;
  let shell_kind = u.cutout_extra.y;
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
  } else if (shell_kind > 0.5 && shell_kind < 1.5) {
    let foot_zc = -max(u.cutout_extra.z, 0.016) - 0.002;
    let d_foot = sd_round_rect_sym(vec2<f32>(p.x, p.z - foot_zc), vec2<f32>(0.098, 0.084), 0.006);
    shadow = mix(0.10, 1.0, smoothstep(-0.006, 0.020, d_foot)) * mix(0.62, 1.0, smoothstep(-0.015, 0.11, d_foot));
  } else if (shell_kind >= 1.5) {
    let d_foot = sd_round_rect_sym(vec2<f32>(p.x, p.z - g.hinge_z), vec2<f32>(u.screen_dims.z * 0.48, max(u.cutout_extra.z, 0.008)), 0.004);
    shadow = mix(0.14, 1.0, smoothstep(-0.004, 0.014, d_foot)) * mix(0.68, 1.0, smoothstep(-0.01, 0.06, d_foot));
  }
  if (u.comp_pos.w > 0.5) {
    let cp = p.xz - u.comp_pos.xz;
    let d_comp = sd_round_rect_sym(cp, vec2<f32>(u.comp_screen.z * 0.5, max(u.comp_bezel.w * 1.5, 0.012)), 0.005);
    shadow = shadow * mix(0.18, 1.0, smoothstep(-0.004, 0.018, d_comp)) * mix(0.72, 1.0, smoothstep(-0.01, 0.07, d_comp));
  }

  let col = (albedo * diff_env * 0.92 + spec_env * fresnel * 0.45) * shadow;
  let dist_from_device = length(vec2<f32>(p.x, p.z - g.z_center));
  let horizon_fade = smoothstep(1.6, 2.8, dist_from_device);
  if (horizon_fade > 0.001) {
    let bg = sample_hdri(rd, 5.5);
    return mix(col, bg, horizon_fade);
  }
  return col;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let aspect = u.cam_right.w / u.cam_up.w;
  let ndc = vec2<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0);
  let rd = normalize(
    u.cam_right.xyz * (ndc.x * aspect * u.cam_pos.w) +
    u.cam_up.xyz * (ndc.y * u.cam_pos.w) +
    u.cam_fwd.xyz
  );
  let ro = u.cam_pos.xyz;

  let ct = u.env_rot_cs.z;
  let st = u.env_rot_cs.w;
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

  // Compute screen-space gradients in uniform control flow, then sample ONLY the texture actually hit
  let chrome_uv = vec2<f32>(su, clamp(sv / max(chrome_frac, 1e-4), 0.0, 1.0));
  let page_view_frac = clamp((sv - chrome_frac) / max(1.0 - chrome_frac, 1e-4), 0.0, 1.0);
  let page_y = u.page_params.x + page_view_frac * u.page_params.y;
  let page_uv = vec2<f32>(su, clamp(page_y / max(u.page_params.z, 1.0), 0.0, 1.0));

  let page_dx = dpdx(page_uv);
  let page_dy = dpdy(page_uv);
  let chrome_dx = dpdx(chrome_uv);
  let chrome_dy = dpdy(chrome_uv);

  var best_t: f32 = 1e6;
  var best_col = vec3<f32>(0.0);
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
      let r_uv = hdri_uv(r_dir);
      let ndotv = clamp(dot(sn, v_dir), 0.0, 1.0);
      let glare = u.env_params.z;

      var front_col: vec3<f32>;
      if (d_glass > 0.0) {
        let is_silver = u.env_params.w > 0.5;
        let rim_tint = select(vec3<f32>(0.18, 0.19, 0.21), vec3<f32>(0.62, 0.63, 0.65), is_silver);
        front_col = sample_hdri_uv(r_uv, 3.6) * rim_tint;
      } else {
        let fresnel = 0.025 + 0.35 * pow(1.0 - ndotv, 4.5);
        let glass_refl = (sample_hdri_uv(r_uv, 4.8) * 0.65 + sample_hdri_uv(r_uv, 6.8) * 0.35) * fresnel * glare;
        let wide_refl = sample_hdri_uv(r_uv, 7.5) * (0.004 * glare);
        let bezel_col = vec3<f32>(0.003, 0.003, 0.004) + glass_refl * 1.4 + wide_refl;
        if (d_screen > 0.0) {
          front_col = bezel_col;
        } else {
          var srgb: vec3<f32>;
          if (sv < chrome_frac) {
            srgb = textureSampleGrad(chrome_tex, aniso_samp, chrome_uv, chrome_dx, chrome_dy).rgb;
          } else {
            srgb = textureSampleGrad(page_tex, aniso_samp, page_uv, page_dx, page_dy).rgb;
          }
          srgb = apply_screen_fx(srgb, su, sv, sw / max(sh, 1e-4));
          let linear_screen = pow(max(srgb, vec3<f32>(0.0)), vec3<f32>(2.2)) * u.page_params.w;
          let view_falloff = mix(0.90, 1.0, pow(ndotv, 0.3));
          let screen_col = linear_screen * view_falloff + glass_refl + wide_refl;
          let cutout_mask = eval_cutout_mask(
            lx, ly, sw, sh, lw, lh, u.bezel_dims.x, u.bezel_dims.y, u.cutout_params, u.cutout_extra,
          );
          let edge_aa = smoothstep(0.0, -0.00018, d_screen) * cutout_mask;
          front_col = mix(bezel_col, screen_col, edge_aa);
        }
      }
      best_t = t_plane;
      best_col = front_col;
      best_depth = dot(hit_plane - ro, u.cam_fwd.xyz);
      hit_screen_front = true;
    }
  }

  // Uniform branch: completely skipped on standard film shots with desk/chassis disabled
  if (u.trackpad_dims.w > 0.5) {
    let g = compute_chassis_geo();
    let t_desk_raw = (g.y_desk - ro.y) / select(rd.y, -1e-5, abs(rd.y) < 1e-5);
    let desk_hit_p = ro + rd * max(t_desk_raw, 0.0);
    let desk_uv = vec2<f32>(desk_hit_p.x * 1.45 + 0.5, desk_hit_p.z * 1.45 + 0.5);
    let desk_dx = dpdx(desk_uv);
    let desk_dy = dpdy(desk_uv);

    if (rd.y < -1e-5 && t_desk_raw > 0.0 && t_desk_raw < best_t) {
      best_t = t_desk_raw;
      best_col = shade_desk(desk_hit_p, rd, g, desk_uv, desk_dx, desk_dy);
      best_depth = dot(desk_hit_p - ro, u.cam_fwd.xyz);
    }

    let half_w = max(u.chassis_dims.x, u.screen_dims.z) * 0.5 + 0.04;
    let bmin = vec3<f32>(-half_w, g.y_desk - 0.005, g.z_back - 0.16);
    let bmax = vec3<f32>(half_w, u.screen_dims.w * 0.55 + 0.03, g.z_front + 0.04);
    let box_hit = ray_aabb(ro, rd, bmin, bmax);

    if (box_hit.y > box_hit.x && box_hit.x < best_t) {
      let t_max = min(box_hit.y, best_t);
      var t = box_hit.x;
      for (var step: i32 = 0; step < 64; step = step + 1) {
        if (t >= t_max) {
          break;
        }
        let p = ro + rd * t;
        let m = map_chassis(p, g);
        if (m.x < 0.00028) {
          if (hit_screen_front && m.y < 1.5 && abs(t - t_plane) < 0.006) {
            break;
          }
          let n = calc_chassis_normal(p, g);
          var col: vec3<f32>;
          if (m.y > 4.5) {
            col = vec3<f32>(0.004, 0.004, 0.005) + sample_hdri(reflect(rd, n), 5.0) * 0.015;
          } else if (m.y > 3.5) {
            col = shade_base_surface(p, n, rd, m.y, g);
          } else if (m.y > 2.5) {
            col = vec3<f32>(0.008, 0.008, 0.010) + sample_hdri(reflect(rd, n), 5.5) * 0.03;
          } else if (m.y > 1.5) {
            col = shade_base_surface(p, n, rd, m.y, g);
          } else {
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

  // Uniform branch: optional companion device for multi-device 3D framing
  if (u.comp_pos.w > 0.5) {
    let cy = u.comp_rot.x;
    let sy_r = u.comp_rot.y;
    let ct_c = u.comp_rot.z;
    let st_c = u.comp_rot.w;
    let ro0 = ro - u.comp_pos.xyz;
    let cro = vec3<f32>(cy * ro0.x - sy_r * ro0.z, ro0.y, sy_r * ro0.x + cy * ro0.z);
    let crd = vec3<f32>(cy * rd.x - sy_r * rd.z, rd.y, sy_r * rd.x + cy * rd.z);
    let csy = vec3<f32>(0.0, ct_c, -st_c);
    let csn = vec3<f32>(0.0, st_c, ct_c);
    let cdenom = dot(crd, csn);
    let ct_plane = -dot(cro, csn) / select(cdenom, -1e-5, abs(cdenom) < 1e-5);
    let chit = cro + crd * max(ct_plane, 0.0);
    let clx = chit.x;
    let cly = dot(chit, csy);
    let csw = u.comp_screen.x;
    let csh = u.comp_screen.y;
    let clw = u.comp_screen.z;
    let clh = u.comp_screen.w;
    let cedge = u.comp_bezel.z;
    let c_uv = vec2<f32>(clamp(clx / csw + 0.5, 0.0, 1.0), clamp(0.5 - cly / csh, 0.0, 1.0));
    let c_dx = dpdx(c_uv);
    let c_dy = dpdy(c_uv);
    var c_hit_front = false;

    if (cdenom < -1e-5 && ct_plane > 0.0 && ct_plane < best_t) {
      let c_off = vec2<f32>(0.0, (u.comp_bezel.x - u.comp_bezel.y) * 0.5);
      let cd_lid = sd_round_rect(
        vec2<f32>(clx, cly) - c_off,
        vec2<f32>(clw * 0.5, clh * 0.5),
        vec4<f32>(u.comp_corners.z, u.comp_corners.w, u.comp_corners.z, u.comp_corners.w),
      );
      if (cd_lid <= 0.0) {
        let cd_scr = sd_round_rect(
          vec2<f32>(clx, cly),
          vec2<f32>(csw * 0.5, csh * 0.5),
          vec4<f32>(u.comp_corners.x, u.comp_corners.y, u.comp_corners.x, u.comp_corners.y),
        );
        let cd_glass = sd_round_rect(
          vec2<f32>(clx, cly) - c_off,
          vec2<f32>(clw * 0.5 - cedge, clh * 0.5 - cedge),
          vec4<f32>(max(u.comp_corners.z - cedge, 0.0), max(u.comp_corners.w - cedge, 0.0), max(u.comp_corners.z - cedge, 0.0), max(u.comp_corners.w - cedge, 0.0)),
        );
        let wn = vec3<f32>(sy_r * csn.z, csn.y, cy * csn.z);
        let v_dir = -rd;
        let r_uv = hdri_uv(reflect(-v_dir, wn));
        let ndotv = clamp(dot(wn, v_dir), 0.0, 1.0);
        let glare = u.env_params.z;
        var fcol: vec3<f32>;
        if (cd_glass > 0.0) {
          let is_silver = u.env_params.w > 0.5;
          let rim = select(vec3<f32>(0.18, 0.19, 0.21), vec3<f32>(0.62, 0.63, 0.65), is_silver);
          fcol = sample_hdri_uv(r_uv, 3.6) * rim;
        } else {
          let fresnel = 0.025 + 0.35 * pow(1.0 - ndotv, 4.5);
          let glass_refl = (sample_hdri_uv(r_uv, 4.8) * 0.65 + sample_hdri_uv(r_uv, 6.8) * 0.35) * fresnel * glare;
          let wide_refl = sample_hdri_uv(r_uv, 7.5) * (0.004 * glare);
          let bezel_col = vec3<f32>(0.003, 0.003, 0.004) + glass_refl * 1.4 + wide_refl;
          if (cd_scr > 0.0) {
            fcol = bezel_col;
          } else {
            let csrgb = textureSampleGrad(comp_page_tex, aniso_samp, c_uv, c_dx, c_dy).rgb;
            let lin = pow(max(csrgb, vec3<f32>(0.0)), vec3<f32>(2.2)) * u.page_params.w;
            let view_falloff = mix(0.90, 1.0, pow(ndotv, 0.3));
            let cmask = eval_cutout_mask(clx, cly, csw, csh, clw, clh, u.comp_bezel.x, u.comp_bezel.y, u.comp_cutout, u.comp_cutout2);
            let aa = smoothstep(0.0, -0.00018, cd_scr) * cmask;
            fcol = mix(bezel_col, lin * view_falloff + glass_refl + wide_refl, aa);
          }
        }
        best_t = ct_plane;
        best_col = fcol;
        best_depth = dot((ro + rd * ct_plane) - ro, u.cam_fwd.xyz);
        c_hit_front = true;
      }
    }

    let ct_body = max(u.comp_bezel.w, 0.005);
    let cbmin = vec3<f32>(-clw * 0.5 - 0.01, -clh * 0.55 - 0.01, -ct_body - clh * 0.25);
    let cbmax = vec3<f32>(clw * 0.5 + 0.01, clh * 0.55 + 0.01, clh * 0.25 + 0.01);
    let cbox = ray_aabb(cro, crd, cbmin, cbmax);
    if (cbox.y > cbox.x && cbox.x < best_t) {
      let c_off = vec2<f32>(0.0, (u.comp_bezel.x - u.comp_bezel.y) * 0.5);
      let t_max = min(cbox.y, best_t);
      var t = cbox.x;
      for (var step: i32 = 0; step < 36; step = step + 1) {
        if (t >= t_max) { break; }
        let p = cro + crd * t;
        let plx = p.x;
        let ply = dot(p, csy);
        let plz = dot(p, csn);
        let d2 = sd_round_rect(vec2<f32>(plx, ply) - c_off, vec2<f32>(clw * 0.5, clh * 0.5), vec4<f32>(u.comp_corners.z, u.comp_corners.w, u.comp_corners.z, u.comp_corners.w));
        let d = sd_extruded(d2, ct_body * 0.5, plz + ct_body * 0.5 + 0.00015, 0.0009);
        if (d < 0.00028) {
          if (c_hit_front && abs(t - ct_plane) < 0.004) { break; }
          let e = 0.00025;
          let gx = sd_extruded(sd_round_rect(vec2<f32>(plx + e, ply) - c_off, vec2<f32>(clw * 0.5, clh * 0.5), vec4<f32>(u.comp_corners.z, u.comp_corners.w, u.comp_corners.z, u.comp_corners.w)), ct_body * 0.5, plz + ct_body * 0.5 + 0.00015, 0.0009) - d;
          let gy = sd_extruded(sd_round_rect(vec2<f32>(plx, ply + e) - c_off, vec2<f32>(clw * 0.5, clh * 0.5), vec4<f32>(u.comp_corners.z, u.comp_corners.w, u.comp_corners.z, u.comp_corners.w)), ct_body * 0.5, plz + ct_body * 0.5 + 0.00015, 0.0009) - d;
          let gz = sd_extruded(d2, ct_body * 0.5, (plz + e) + ct_body * 0.5 + 0.00015, 0.0009) - d;
          let ln = normalize(vec3<f32>(gx, gy, gz));
          let wn0 = vec3<f32>(ln.x, ln.y * ct_c + ln.z * st_c, -ln.y * st_c + ln.z * ct_c);
          let wn = normalize(vec3<f32>(cy * wn0.x + sy_r * wn0.z, wn0.y, -sy_r * wn0.x + cy * wn0.z));
          let is_silver = u.env_params.w > 0.5;
          let albedo = select(vec3<f32>(0.07, 0.072, 0.078), vec3<f32>(0.58, 0.59, 0.61), is_silver);
          let ndotv = clamp(dot(wn, -rd), 0.0, 1.0);
          let fres = albedo + (vec3<f32>(1.0) - albedo) * pow(1.0 - ndotv, 5.0);
          best_t = t;
          best_col = sample_hdri(reflect(rd, wn), 3.0) * fres * 0.90 + albedo * sample_hdri(wn, 7.5) * 0.14;
          best_depth = dot((ro + rd * t) - ro, u.cam_fwd.xyz);
          break;
        }
        t = t + max(d * 0.88, 0.00045);
      }
    }
  }

  // Only sample room HDRI backdrop when ray missed all geometry
  if (best_t > 1e5) {
    best_col = sample_hdri(rd, 5.5);
  }

  // Pack signed Circle-of-Confusion (in full-res pixels) directly into scene_col.a
  // Negative = foreground (closer than focus), Positive = background (farther than focus)
  let signed_coc = clamp(
    ((best_depth - u.dof_params.x) / max(best_depth, 0.015)) * u.dof_params.y,
    -u.dof_params.z,
    u.dof_params.z,
  );
  return vec4<f32>(best_col, signed_coc);
}
";

pub(crate) const DOWNSAMPLE_MIPS_WGSL: &str = "
@group(0) @binding(0) var mip0: texture_2d<f32>;
@group(0) @binding(1) var mip1: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var mip2: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var mip3: texture_storage_2d<rgba16float, write>;
@group(0) @binding(4) var mip4: texture_storage_2d<rgba16float, write>;
@group(0) @binding(5) var mip5: texture_storage_2d<rgba16float, write>;

var<workgroup> sh1: array<vec4<f32>, 256>;
var<workgroup> sh2: array<vec4<f32>, 64>;
var<workgroup> sh3: array<vec4<f32>, 16>;
var<workgroup> sh4: array<vec4<f32>, 4>;

fn combine_quad(a: vec4<f32>, b: vec4<f32>, c: vec4<f32>, d: vec4<f32>) -> vec4<f32> {
  let rgb = (a.rgb + b.rgb + c.rgb + d.rgb) * 0.25;
  let avg_c = (a.a + b.a + c.a + d.a) * 0.25;
  let min_c = min(min(a.a, b.a), min(c.a, d.a));
  let coc = select(avg_c, min_c, min_c < 0.0 && abs(min_c) > abs(avg_c));
  return vec4<f32>(rgb, coc);
}

@compute @workgroup_size(16, 16, 1)
fn downsample(
  @builtin(global_invocation_id) gid: vec3<u32>,
  @builtin(local_invocation_id) lid: vec3<u32>,
  @builtin(workgroup_id) wid: vec3<u32>,
) {
  let d0 = vec2<i32>(textureDimensions(mip0, 0));
  let max0 = d0 - vec2<i32>(1);
  let p0 = vec2<i32>(gid.xy * 2u);
  let c00 = textureLoad(mip0, clamp(p0 + vec2<i32>(0, 0), vec2<i32>(0), max0), 0);
  let c10 = textureLoad(mip0, clamp(p0 + vec2<i32>(1, 0), vec2<i32>(0), max0), 0);
  let c01 = textureLoad(mip0, clamp(p0 + vec2<i32>(0, 1), vec2<i32>(0), max0), 0);
  let c11 = textureLoad(mip0, clamp(p0 + vec2<i32>(1, 1), vec2<i32>(0), max0), 0);

  let v1 = combine_quad(c00, c10, c01, c11);
  let d1 = textureDimensions(mip1);
  if (gid.x < d1.x && gid.y < d1.y) {
    textureStore(mip1, gid.xy, v1);
  }
  sh1[lid.y * 16u + lid.x] = v1;
  workgroupBarrier();

  if (lid.x < 8u && lid.y < 8u) {
    let sx = lid.x * 2u;
    let sy = lid.y * 2u;
    let v2 = combine_quad(
      sh1[sy * 16u + sx],
      sh1[sy * 16u + sx + 1u],
      sh1[(sy + 1u) * 16u + sx],
      sh1[(sy + 1u) * 16u + sx + 1u],
    );
    let p2 = wid.xy * 8u + lid.xy;
    let d2 = textureDimensions(mip2);
    if (p2.x < d2.x && p2.y < d2.y) {
      textureStore(mip2, p2, v2);
    }
    sh2[lid.y * 8u + lid.x] = v2;
  }
  workgroupBarrier();

  if (lid.x < 4u && lid.y < 4u) {
    let sx = lid.x * 2u;
    let sy = lid.y * 2u;
    let v3 = combine_quad(
      sh2[sy * 8u + sx],
      sh2[sy * 8u + sx + 1u],
      sh2[(sy + 1u) * 8u + sx],
      sh2[(sy + 1u) * 8u + sx + 1u],
    );
    let p3 = wid.xy * 4u + lid.xy;
    let d3 = textureDimensions(mip3);
    if (p3.x < d3.x && p3.y < d3.y) {
      textureStore(mip3, p3, v3);
    }
    sh3[lid.y * 4u + lid.x] = v3;
  }
  workgroupBarrier();

  if (lid.x < 2u && lid.y < 2u) {
    let sx = lid.x * 2u;
    let sy = lid.y * 2u;
    let v4 = combine_quad(
      sh3[sy * 4u + sx],
      sh3[sy * 4u + sx + 1u],
      sh3[(sy + 1u) * 4u + sx],
      sh3[(sy + 1u) * 4u + sx + 1u],
    );
    let p4 = wid.xy * 2u + lid.xy;
    let d4 = textureDimensions(mip4);
    if (p4.x < d4.x && p4.y < d4.y) {
      textureStore(mip4, p4, v4);
    }
    sh4[lid.y * 2u + lid.x] = v4;
  }
  workgroupBarrier();

  if (lid.x == 0u && lid.y == 0u) {
    let v5 = combine_quad(sh4[0], sh4[1], sh4[2], sh4[3]);
    let d5 = textureDimensions(mip5);
    if (wid.x < d5.x && wid.y < d5.y) {
      textureStore(mip5, wid.xy, v5);
    }
  }
}
";

pub(crate) const DOF_HALF_WGSL: &str = "
struct DofHalfUniforms {
  full_res: vec2<f32>,
  half_res: vec2<f32>,
  frame_seed: f32,
  _pad0: f32,
  _pad1: f32,
  _pad2: f32,
};

@group(0) @binding(0) var<uniform> u: DofHalfUniforms;
@group(0) @binding(1) var scene_col: texture_2d<f32>;
@group(0) @binding(2) var lin_samp: sampler;
@group(0) @binding(3) var dof_half_out: texture_storage_2d<rgba16float, write>;

// cos(2.39996323), sin(2.39996323) for trig-free Vogel spiral rotation
const GA_COS: f32 = -0.73736888;
const GA_SIN: f32 =  0.67549029;

fn hash12(p: vec2<f32>) -> f32 {
  var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
  p3 = p3 + vec3<f32>(dot(p3, vec3<f32>(p3.y, p3.z, p3.x) + vec3<f32>(33.33)));
  return fract((p3.x + p3.y) * p3.z);
}

@compute @workgroup_size(16, 16, 1)
fn dof_half(@builtin(global_invocation_id) gid: vec3<u32>) {
  let hdims = textureDimensions(dof_half_out);
  if (gid.x >= hdims.x || gid.y >= hdims.y) {
    return;
  }

  let pix = vec2<i32>(gid.xy);
  let max_pix = vec2<i32>(hdims) - vec2<i32>(1);
  let center = textureLoad(scene_col, pix, 1);
  let center_col = center.rgb;
  let center_scoc = center.a;
  let center_coc = abs(center_scoc);

  // 4-tap neighbor check in half-res space (±4 half-px = ±8 full-px) for foreground bleed
  var max_near_coc = center_coc;
  if (center_coc < 2.0) {
    let sl = textureLoad(scene_col, clamp(pix + vec2<i32>(-4, 0), vec2<i32>(0), max_pix), 1).a;
    let sr = textureLoad(scene_col, clamp(pix + vec2<i32>( 4, 0), vec2<i32>(0), max_pix), 1).a;
    let su = textureLoad(scene_col, clamp(pix + vec2<i32>( 0,-4), vec2<i32>(0), max_pix), 1).a;
    let sd = textureLoad(scene_col, clamp(pix + vec2<i32>( 0, 4), vec2<i32>(0), max_pix), 1).a;
    if (sl < center_scoc - 0.35) { max_near_coc = max(max_near_coc, abs(sl)); }
    if (sr < center_scoc - 0.35) { max_near_coc = max(max_near_coc, abs(sr)); }
    if (su < center_scoc - 0.35) { max_near_coc = max(max_near_coc, abs(su)); }
    if (sd < center_scoc - 0.35) { max_near_coc = max(max_near_coc, abs(sd)); }
  }

  if (max_near_coc <= 0.70) {
    textureStore(dof_half_out, gid.xy, vec4<f32>(center_col, 0.0));
    return;
  }

  let sample_count: i32 = select(
    select(12, 20, max_near_coc >= 4.5),
    28,
    max_near_coc >= 14.0,
  );
  let base_uv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / u.half_res;
  let inv_full = vec2<f32>(1.0) / u.full_res;
  let r_step = max_near_coc / sqrt(f32(sample_count));
  let rot_jitter = hash12(vec2<f32>(gid.xy) + vec2<f32>(u.frame_seed * 3.17, 7.13)) * 6.2831853;
  var dir = vec2<f32>(cos(rot_jitter), sin(rot_jitter));
  let base_lod = max(1.0, log2(max(r_step * 1.15, 1.0)));

  var acc = center_col;
  var w_sum: f32 = 1.0;

  for (var i: i32 = 1; i <= sample_count; i = i + 1) {
    dir = vec2<f32>(dir.x * GA_COS - dir.y * GA_SIN, dir.x * GA_SIN + dir.y * GA_COS);
    let r = sqrt(f32(i) - 0.5) * r_step;
    let uv = clamp(base_uv + dir * (r * inv_full), vec2<f32>(0.001), vec2<f32>(0.999));

    let s_pix = clamp(vec2<i32>(uv * u.half_res), vec2<i32>(0), max_pix);
    let s_scoc = textureLoad(scene_col, s_pix, 1).a;
    let s_coc = abs(s_scoc);
    let sample_lod = clamp(min(base_lod + 0.65, log2(max(s_coc * 0.52, 1.0))), 1.0, 5.0);
    let s_col = textureSampleLevel(scene_col, lin_samp, uv, sample_lod).rgb;

    let is_fg = s_scoc < center_scoc - 0.35;
    let coc_test = select(min(s_coc, center_coc), s_coc, is_fg);
    var w = smoothstep(r - 1.5, r + 1.5, coc_test);
    w = w / (0.35 + s_coc * 0.12);

    acc = acc + s_col * w;
    w_sum = w_sum + w;
  }

  let dof_col = acc / w_sum;
  let blend_alpha = smoothstep(0.65, 2.4, max_near_coc);
  textureStore(dof_half_out, gid.xy, vec4<f32>(dof_col, blend_alpha));
}
";

pub(crate) const FINISH_PACK_WGSL: &str = "
struct FinishPackUniforms {
  res: vec2<f32>,
  frame_seed: f32,
  grain_strength: f32,
  halation: f32,
  width: u32,
  height: u32,
  u_word_offset: u32,
  v_word_offset: u32,
  packed_nv12: u32,
  vignette: f32,
  tone: f32,      // 1 = film tone curve and tint, 0 = neutral
  ca_strength: f32,
  _pad0: f32,
  _pad1: f32,
  _pad2: f32,
};

override depth_of_field: bool;
@group(0) @binding(0) var<uniform> u: FinishPackUniforms;
@group(0) @binding(1) var scene_col: texture_2d<f32>;
@group(0) @binding(2) var dof_half_tex: texture_2d<f32>;
@group(0) @binding(3) var lin_samp: sampler;
@group(0) @binding(4) var<storage, read_write> out_words: array<u32>;
@group(0) @binding(5) var overlay_tex: texture_2d<f32>;

// The flat overlay, premultiplied sRGB, laid over the finished picture so it gets no
// vignette, tone or grain.
fn over_finished(srgb: vec3<f32>, pix: vec2<i32>) -> vec3<f32> {
  let o = textureLoad(overlay_tex, pix, 0);
  return srgb * (1.0 - o.a) + o.rgb;
}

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

fn sample_composited(uv: vec2<f32>) -> vec3<f32> {
  let sharp = textureSampleLevel(scene_col, lin_samp, uv, 0.0);
  if (!depth_of_field) { return sharp.rgb; }
  let dof = textureSampleLevel(dof_half_tex, lin_samp, uv, 0.0);
  let blend = max(dof.a, smoothstep(0.65, 2.4, abs(sharp.a)));
  return mix(sharp.rgb, dof.rgb, blend);
}

fn finish_pixel(px: f32, py: f32, inv_res: vec2<f32>, halo_add: vec3<f32>) -> vec3<f32> {
  let uv = vec2<f32>(px + 0.5, py + 0.5) * inv_res;
  let centered = uv - vec2<f32>(0.5);
  let r2 = dot(centered, centered);

  var col = sample_composited(uv);
  if (u.ca_strength > 0.0 && r2 > 0.03) {
    let ca_shift = centered * r2 * u.ca_strength;
    col.r = sample_composited(clamp(uv + ca_shift, vec2<f32>(0.0), vec2<f32>(1.0))).r;
    col.b = sample_composited(clamp(uv - ca_shift, vec2<f32>(0.0), vec2<f32>(1.0))).b;
  }

  col = col + halo_add;
  let film = u.tone > 0.5;
  col = select(col, col * vec3<f32>(1.01, 1.00, 0.99), film);
  let vig = 1.0 - smoothstep(0.22, 0.82, sqrt(r2)) * u.vignette;
  col = col * vig;

  let toned = vec3<f32>(tone_curve(col.r), tone_curve(col.g), tone_curve(col.b)) * 0.995 + vec3<f32>(0.003);
  col = select(col, toned, film);

  var srgb = pow(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));
  let pos = vec2<f32>(px + 0.5, py + 0.5);
  let g1 = hash12(pos + vec2<f32>(u.frame_seed * 17.31, u.frame_seed * 43.17));
  let g2 = hash12(pos * 0.73 + vec2<f32>(u.frame_seed * 29.7, u.frame_seed * 11.9));
  let grain = ((g1 + g2) - 1.0) * u.grain_strength;
  return over_finished(clamp(srgb + vec3<f32>(grain), vec3<f32>(0.0), vec3<f32>(1.0)), vec2<i32>(i32(px), i32(py)));
}

fn luma_bt709_tv(rgb: vec3<f32>) -> u32 {
  let y = 0.2126 * rgb.r + 0.7152 * rgb.g + 0.0722 * rgb.b;
  return u32(clamp(round(16.0 + 219.0 * y), 16.0, 235.0));
}

fn cb_cr_bt709_tv(rgb: vec3<f32>) -> vec2<u32> {
  let y = 0.2126 * rgb.r + 0.7152 * rgb.g + 0.0722 * rgb.b;
  let cb = u32(clamp(round(128.0 + 224.0 * ((rgb.b - y) / 1.8556)), 16.0, 240.0));
  let cr = u32(clamp(round(128.0 + 224.0 * ((rgb.r - y) / 1.5748)), 16.0, 240.0));
  return vec2<u32>(cb, cr);
}

// Each thread finishes and packs an 8x2 pixel tile directly into YUV420p or NV12
// (zero final_tex write/read roundtrip!)
@compute @workgroup_size(16, 8, 1)
fn finish_and_pack(@builtin(global_invocation_id) gid: vec3<u32>) {
  let w8 = u.width / 8u;
  let h2 = u.height / 2u;
  if (gid.x >= w8 || gid.y >= h2) {
    return;
  }

  let inv_res = vec2<f32>(1.0) / u.res;
  let base_x = gid.x * 8u;
  let base_y = gid.y * 2u;
  let py0 = f32(base_y);
  let py1 = f32(base_y + 1u);

  var y_r0_w0: u32 = 0u;
  var y_r0_w1: u32 = 0u;
  var y_r1_w0: u32 = 0u;
  var y_r1_w1: u32 = 0u;
  var u_pack: u32 = 0u;
  var v_pack: u32 = 0u;
  var nv12_w0: u32 = 0u;
  var nv12_w1: u32 = 0u;

  for (var k: u32 = 0u; k < 4u; k = k + 1u) {
    let qx = f32(base_x + k * 2u);
    var halo_add = vec3<f32>(0.0);
    if (u.halation > 0.001) {
      let q_uv = vec2<f32>(qx + 1.0, py0 + 1.0) * inv_res;
      let halo = textureSampleLevel(scene_col, lin_samp, q_uv, 3.2).rgb * 0.55
               + textureSampleLevel(scene_col, lin_samp, q_uv, 4.6).rgb * 0.45;
      halo_add = max(halo - vec3<f32>(0.08), vec3<f32>(0.0)) * u.halation;
    }

    let c00 = finish_pixel(qx,       py0, inv_res, halo_add);
    let c10 = finish_pixel(qx + 1.0, py0, inv_res, halo_add);
    let c01 = finish_pixel(qx,       py1, inv_res, halo_add);
    let c11 = finish_pixel(qx + 1.0, py1, inv_res, halo_add);

    let y00 = luma_bt709_tv(c00);
    let y10 = luma_bt709_tv(c10);
    let y01 = luma_bt709_tv(c01);
    let y11 = luma_bt709_tv(c11);

    if (k < 2u) {
      let sh = k * 16u;
      y_r0_w0 = y_r0_w0 | (y00 << sh) | (y10 << (sh + 8u));
      y_r1_w0 = y_r1_w0 | (y01 << sh) | (y11 << (sh + 8u));
    } else {
      let sh = (k - 2u) * 16u;
      y_r0_w1 = y_r0_w1 | (y00 << sh) | (y10 << (sh + 8u));
      y_r1_w1 = y_r1_w1 | (y01 << sh) | (y11 << (sh + 8u));
    }

    let cc = cb_cr_bt709_tv((c00 + c10 + c01 + c11) * 0.25);
    if (u.packed_nv12 != 0u) {
      let pair = cc.x | (cc.y << 8u);
      if (k < 2u) {
        nv12_w0 = nv12_w0 | (pair << (k * 16u));
      } else {
        nv12_w1 = nv12_w1 | (pair << ((k - 2u) * 16u));
      }
    } else {
      let sh = k * 8u;
      u_pack = u_pack | (cc.x << sh);
      v_pack = v_pack | (cc.y << sh);
    }
  }

  let w4 = u.width / 4u;
  let y_idx0 = base_y * w4 + gid.x * 2u;
  let y_idx1 = (base_y + 1u) * w4 + gid.x * 2u;
  out_words[y_idx0]      = y_r0_w0;
  out_words[y_idx0 + 1u] = y_r0_w1;
  out_words[y_idx1]      = y_r1_w0;
  out_words[y_idx1 + 1u] = y_r1_w1;

  if (u.packed_nv12 != 0u) {
    let uv_idx = u.u_word_offset + gid.y * w4 + gid.x * 2u;
    out_words[uv_idx]      = nv12_w0;
    out_words[uv_idx + 1u] = nv12_w1;
  } else {
    let idx = gid.y * w8 + gid.x;
    out_words[u.u_word_offset + idx] = u_pack;
    out_words[u.v_word_offset + idx] = v_pack;
  }
}
";

pub(crate) const FINISH_RGBA_WGSL: &str = "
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

struct FinishRgbaUniforms {
  res: vec2<f32>,
  frame_seed: f32,
  grain_strength: f32,
  halation: f32,
  vignette: f32,
  tone: f32,      // 1 = film tone curve and tint, 0 = neutral
  ca_strength: f32,
  depth_of_field: u32,
  _pad: u32,
};

@group(0) @binding(0) var<uniform> u: FinishRgbaUniforms;
@group(0) @binding(1) var scene_col: texture_2d<f32>;
@group(0) @binding(2) var dof_half_tex: texture_2d<f32>;
@group(0) @binding(3) var lin_samp: sampler;
@group(0) @binding(4) var overlay_tex: texture_2d<f32>;

// The flat overlay, premultiplied sRGB, laid over the finished picture so it gets no
// vignette, tone or grain.
fn over_finished(srgb: vec3<f32>, pix: vec2<i32>) -> vec3<f32> {
  let o = textureLoad(overlay_tex, pix, 0);
  return srgb * (1.0 - o.a) + o.rgb;
}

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

fn sample_composited(uv: vec2<f32>) -> vec3<f32> {
  let sharp = textureSampleLevel(scene_col, lin_samp, uv, 0.0);
  if (u.depth_of_field == 0u) { return sharp.rgb; }
  let dof = textureSampleLevel(dof_half_tex, lin_samp, uv, 0.0);
  let blend = max(dof.a, smoothstep(0.65, 2.4, abs(sharp.a)));
  return mix(sharp.rgb, dof.rgb, blend);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let centered = in.uv - vec2<f32>(0.5);
  let r2 = dot(centered, centered);

  var col = sample_composited(in.uv);
  if (u.ca_strength > 0.0 && r2 > 0.03) {
    let ca_shift = centered * r2 * u.ca_strength;
    col.r = sample_composited(clamp(in.uv + ca_shift, vec2<f32>(0.0), vec2<f32>(1.0))).r;
    col.b = sample_composited(clamp(in.uv - ca_shift, vec2<f32>(0.0), vec2<f32>(1.0))).b;
  }

  if (u.halation > 0.001) {
    let halo = textureSampleLevel(scene_col, lin_samp, in.uv, 3.2).rgb * 0.55
             + textureSampleLevel(scene_col, lin_samp, in.uv, 4.6).rgb * 0.45;
    col = col + max(halo - vec3<f32>(0.08), vec3<f32>(0.0)) * u.halation;
  }

  let film = u.tone > 0.5;
  col = select(col, col * vec3<f32>(1.01, 1.00, 0.99), film);
  let vig = 1.0 - smoothstep(0.22, 0.82, sqrt(r2)) * u.vignette;
  col = col * vig;

  let toned = vec3<f32>(tone_curve(col.r), tone_curve(col.g), tone_curve(col.b)) * 0.995 + vec3<f32>(0.003);
  col = select(col, toned, film);

  var srgb = pow(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));
  let g1 = hash12(in.pos.xy + vec2<f32>(u.frame_seed * 17.31, u.frame_seed * 43.17));
  let g2 = hash12(in.pos.xy * 0.73 + vec2<f32>(u.frame_seed * 29.7, u.frame_seed * 11.9));
  let grain = ((g1 + g2) - 1.0) * u.grain_strength;
  srgb = clamp(srgb + vec3<f32>(grain), vec3<f32>(0.0), vec3<f32>(1.0));

  return vec4<f32>(over_finished(srgb, vec2<i32>(in.pos.xy)), 1.0);
}
";

pub(crate) const STAGE_WGSL: &str = "
struct View {
  position: vec4<f32>,  // xyz = camera position, w = tan(vfov / 2)
  right: vec4<f32>,     // xyz = right, w = aspect
  up: vec4<f32>,        // xyz = up, w = near
  forward: vec4<f32>,   // xyz = forward, w = far
  dof: vec4<f32>,       // x = focus depth, y = coc scale (px), z = max blur (px)
  pool: vec4<f32>,      // xyz = light pool center, w = radius (0 = no pool)
};

struct Quad {
  center: vec4<f32>,    // xyz, w = opacity
  half_u: vec4<f32>,    // xyz, w = corner radius
  half_v: vec4<f32>,    // xyz, w = feather
  color: vec4<f32>,     // linear rgb (backing color under transparent texels), w = 1 when textured
  edge: vec4<f32>,      // rgb, w = hairline width (0 = none)
  wipe: vec4<f32>,      // x = boundary (u), y = +1 new image right of it / -1 left / 0 none,
                        // z = caret width (0 = none), w = caret glow radius
  caret: vec4<f32>,     // rgb, w = glow strength
  detail: vec4<f32>,    // u0, v0, u1, v1 of the detail patch (u1 <= u0 = none)
  extra: vec4<f32>,     // x = pool dim, y = pool spread, zw = surface size
};

@group(0) @binding(0) var<uniform> view: View;
@group(1) @binding(0) var<uniform> quad: Quad;
@group(2) @binding(0) var tex_prev: texture_2d<f32>;
@group(2) @binding(1) var tex_cur: texture_2d<f32>;
@group(2) @binding(2) var tex_detail: texture_2d<f32>;
@group(2) @binding(3) var samp: sampler;

struct VsOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
  @location(1) depth: f32,
  @location(2) world: vec3<f32>,
};

struct Out {
  @location(0) color: vec4<f32>,  // linear rgb, a = coverage
  @location(1) coc: vec4<f32>,    // r = signed blur radius (px), a = coverage
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  var corners = array<vec2<f32>, 6>(
    vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
  );
  let c = corners[vid];
  let world = quad.center.xyz + c.x * quad.half_u.xyz + c.y * quad.half_v.xyz;
  let d = world - view.position.xyz;
  let z = dot(d, view.forward.xyz);
  let near = view.up.w;
  let far = view.forward.w;
  var out: VsOut;
  // Clip space with w = view depth; depth maps [near, far] to [0, 1].
  out.pos = vec4<f32>(
    dot(d, view.right.xyz) / (view.position.w * view.right.w),
    dot(d, view.up.xyz) / view.position.w,
    far * (z - near) / (far - near),
    z,
  );
  out.uv = vec2<f32>(c.x * 0.5 + 0.5, 0.5 - c.y * 0.5);
  out.depth = z;
  out.world = world;
  return out;
}

@fragment
fn fs_main(in: VsOut) -> Out {
  let size = quad.extra.zw;
  let local = (in.uv - vec2<f32>(0.5)) * size;

  // Rounded rectangle, antialiased in screen space at any distance.
  let r = quad.half_u.w;
  let q = abs(local) - size * 0.5 + vec2<f32>(r);
  let sdf = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
  let soft = max(quad.half_v.w, max(fwidth(sdf), 1e-5));
  let coverage = 1.0 - smoothstep(-soft * 0.5, soft * 0.5, sdf);

  // Branch only on per-draw uniforms so texture derivatives stay well defined.
  var texel = vec4<f32>(quad.color.rgb, 1.0);
  if (quad.color.w > 0.5) {
    texel = textureSample(tex_cur, samp, in.uv);
    if (abs(quad.wipe.y) > 0.5) {
      let prev = textureSample(tex_prev, samp, in.uv);
      let revealed = select(in.uv.x <= quad.wipe.x, in.uv.x >= quad.wipe.x, quad.wipe.y > 0.0);
      texel = select(prev, texel, revealed);
    }
    if (quad.detail.z > quad.detail.x) {
      let span = max(quad.detail.zw - quad.detail.xy, vec2<f32>(1e-6));
      let detail = textureSample(tex_detail, samp, clamp((in.uv - quad.detail.xy) / span, vec2<f32>(0.0), vec2<f32>(1.0)));
      let in_detail = all(in.uv >= quad.detail.xy) && all(in.uv <= quad.detail.zw);
      texel = select(texel, detail, in_detail);
    }
  }
  var col = texel.rgb;

  // Warm key light: darker away from the pool around the camera target.
  if (view.pool.w > 0.0 && quad.extra.x > 0.0) {
    let rr = view.pool.w * quad.extra.y;
    let d = distance(in.world, view.pool.xyz);
    col = col * mix(1.0 - quad.extra.x, 1.0, exp(-d * d / (rr * rr)));
  }

  // Hairline just inside the edge.
  if (quad.edge.w > 0.0) {
    col = mix(col, quad.edge.rgb, smoothstep(-quad.edge.w, -quad.edge.w * 0.5, sdf));
  }

  // Caret riding the wipe boundary, with a soft glow.
  if (quad.wipe.z > 0.0) {
    let dx = abs(local.x - (quad.wipe.x - 0.5) * size.x);
    let k = smoothstep(quad.wipe.z, quad.wipe.z / 6.0, dx)
      + quad.caret.w * exp(-dx / max(quad.wipe.w, 1e-4));
    col = mix(col, quad.caret.rgb, clamp(k, 0.0, 1.0));
  }

  let a = coverage * quad.center.w * texel.a;
  // A transparent cutout must not reserve depth over geometry drawn behind it.
  if (a <= 0.0) { discard; }
  // Negative in front of the focus plane, positive behind it (the post chain's convention).
  let coc = clamp(
    (in.depth - view.dof.x) / max(in.depth, 1e-3) * view.dof.y,
    -view.dof.z,
    view.dof.z,
  );
  var out: Out;
  out.color = vec4<f32>(col, a);
  out.coc = vec4<f32>(coc, 0.0, 0.0, a);
  return out;
}
";

pub(crate) const SPRITE_WGSL: &str = "
struct Sprite {
  rect: vec4<f32>,    // x0, y0, x1, y1 in output pixels
  color: vec4<f32>,   // linear rgb, w = mode (0=rect, 1=image, 2=ripple, 3=spotlight)
  params: vec4<f32>,  // x = opacity, y = blur (px), zw = output size (px)
  shape: vec4<f32>,   // ripple: (radius, width, 0, 0) | spotlight: hole (x0, y0, x1, y1)
  extra: vec4<f32>,   // spotlight: (corner_radius, feather, 0, 0)
};

@group(0) @binding(0) var<uniform> sprite: Sprite;
@group(1) @binding(0) var tex_prev: texture_2d<f32>;
@group(1) @binding(1) var tex: texture_2d<f32>;
@group(1) @binding(2) var tex_detail: texture_2d<f32>;
@group(1) @binding(3) var samp: sampler;

struct VsOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

// cos/sin of the golden angle, to step around a Vogel spiral without trig in the loop.
const GA_COS: f32 = -0.73736888;
const GA_SIN: f32 = 0.67549029;
const TAPS: i32 = 16;

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  var corners = array<vec2<f32>, 6>(
    vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
  );
  let c = corners[vid];
  let px = mix(sprite.rect.xy, sprite.rect.zw, c);
  let ndc = px / sprite.params.zw * 2.0 - vec2<f32>(1.0);
  var out: VsOut;
  out.pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
  out.uv = c;
  return out;
}

fn srgb_encode(c: vec3<f32>) -> vec3<f32> {
  let lo = c * 12.92;
  let hi = 1.055 * pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
  return select(hi, lo, c <= vec3<f32>(0.0031308));
}

// Premultiplied sRGB for the overlay layer, so layers blend the way CSS and canvas do, in sRGB.
// The finish lays the layer over the finished picture.
@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let mode = sprite.color.w;
  let size_px = max(sprite.rect.zw - sprite.rect.xy, vec2<f32>(1.0));
  var texel = vec4<f32>(sprite.color.rgb, 1.0);
  if (mode > 2.5) {
    let px = mix(sprite.rect.xy, sprite.rect.zw, in.uv);
    let hole_center = (sprite.shape.xy + sprite.shape.zw) * 0.5;
    let hole_half = max((sprite.shape.zw - sprite.shape.xy) * 0.5, vec2<f32>(0.5));
    let r = min(sprite.extra.x, min(hole_half.x, hole_half.y));
    let q = abs(px - hole_center) - hole_half + vec2<f32>(r);
    let sdf = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
    let soft = max(sprite.extra.y, 1.0);
    texel.a = smoothstep(-soft * 0.5, soft * 0.5, sdf);
  } else if (mode > 1.5) {
    let p = (in.uv - vec2<f32>(0.5)) * size_px;
    let d = abs(length(p) - sprite.shape.x) - sprite.shape.y * 0.5;
    let aa = max(fwidth(d), 0.75);
    texel.a = 1.0 - smoothstep(-aa, aa, d);
  } else if (mode > 0.5) {
    let blur = sprite.params.y;
    if (blur > 0.25) {
      let texels_per_px = f32(textureDimensions(tex).x) / size_px.x;
      let lod = log2(max(1.0, blur * texels_per_px / 3.0));
      var dir = vec2<f32>(1.0, 0.0);
      var rgb = vec3<f32>(0.0);
      var alpha = 0.0;
      for (var i = 0; i < TAPS; i = i + 1) {
        dir = vec2<f32>(dir.x * GA_COS - dir.y * GA_SIN, dir.x * GA_SIN + dir.y * GA_COS);
        let r = sqrt((f32(i) + 0.5) / f32(TAPS)) * blur;
        let s = textureSampleLevel(tex, samp, in.uv + dir * r / size_px, lod);
        rgb = rgb + s.rgb * s.a;
        alpha = alpha + s.a;
      }
      texel = vec4<f32>(rgb / max(alpha, 1e-5), alpha / f32(TAPS));
    } else {
      texel = textureSampleLevel(tex, samp, in.uv, 0.0);
    }
  }
  let a = texel.a * sprite.params.x;
  return vec4<f32>(srgb_encode(texel.rgb) * a, a);
}
";

pub(crate) const STAGE_PACK_WGSL: &str = "
@group(0) @binding(0) var color_tex: texture_2d<f32>;
@group(0) @binding(1) var coc_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4<f32> {
  var positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>( 3.0, -1.0),
    vec2<f32>(-1.0,  3.0),
  );
  return vec4<f32>(positions[vid], 0.0, 1.0);
}

// Linear rgb + signed blur radius in alpha, the post chain's input.
@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
  let p = vec2<i32>(pos.xy);
  return vec4<f32>(textureLoad(color_tex, p, 0).rgb, textureLoad(coc_tex, p, 0).r);
}
";
